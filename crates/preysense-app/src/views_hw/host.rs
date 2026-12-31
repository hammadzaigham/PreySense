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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::views::common::{
    append_actions, apply_content_resize_pos, cursor_for_control, restore_uia_focus, uia_action_id,
    uia_slider_x,
};
use preysense_platform::windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use preysense_platform::windows::Win32::Graphics::Gdi::UpdateWindow;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetClientRect, GetForegroundWindow, GetWindowRect, PostMessageW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, WM_NULL,
};
use preysense_ui::controls::ThemedIcon;
use preysense_ui::dpi::{
    DipPoint, DipRect, DipSize, PxRect, center_in_work_area, dpi_for_window,
    monitor_work_area_for_window, primary_work_area, work_area_max_dip,
};
use preysense_ui::motion::{MotionEngine, WindowTransitionState, animations_allowed_for};
use preysense_ui::renderer::{Canvas, RenderError, RendererBackendMode, invalidate_all};
use preysense_ui::theme::{Rgba, SpacingTokens, ThemeTokens};
use preysense_ui::uia::{UiaAction, UiaControlKind, UiaTreeStore};
use preysense_ui::window::{
    CursorKind, MouseButton, WindowEvent, WindowEventHandler, WindowHost,
    bring_window_to_foreground, create_window, disarm_motion_timer_for_hwnd, is_window_minimized,
    request_motion_tick_for_hwnd, set_size_constraints_for_hwnd, set_theme_for_hwnd,
    set_title_for_hwnd, set_transition_opacity_for_hwnd,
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
    clamp_hw_window_size_to_work(
        spec,
        measured_height_dip,
        DipSize::new(f32::MAX, max_work_height_dip),
    )
}

/// Clamps both width and height to the current monitor work area.
pub fn clamp_hw_window_size_to_work(
    spec: &WindowSurfaceSpec,
    measured_height_dip: f32,
    max_work: DipSize,
) -> DipSize {
    let min_w = spec.min_width_dip.unwrap_or(spec.width_dip) as f32;
    let max_w = spec
        .max_width_dip
        .unwrap_or(spec.width_dip)
        .max(spec.width_dip) as f32;
    let preferred_w = (spec.width_dip as f32).clamp(min_w, max_w);
    let width = preferred_w.min(max_work.width.max(1.0)).max(1.0);
    let min_h = SpacingTokens::TITLE_BAR_HEIGHT + 40.0;
    let cap_h = spec
        .max_height_dip
        .map(|h| (h as f32).min(max_work.height))
        .unwrap_or(max_work.height)
        .max(min_h);
    let height = match spec.height_dip {
        Some(fixed_h) => (fixed_h as f32).min(cap_h),
        None => measured_height_dip.min(cap_h).max(min_h),
    };
    DipSize::new(width, height)
}

fn work_area_max_size(ctx: &HwViewContext) -> DipSize {
    work_area_max_dip(
        ctx.work_area,
        ctx.dpi,
        preysense_ui::dpi::WORK_AREA_MARGIN_DIP,
    )
}

/// Reserved node ID for `HwViewWindow` root-content transitions.
const HW_TRANSITION_NODE_ID: u64 = 0xFFFF_FFFE_0000_0002;

struct SharedHwViewState<V: HwViewSurface + ?Sized> {
    ctx: HwViewContext,
    actions: Vec<HwViewAction>,
    uia_queue: Arc<Mutex<Vec<(UiaAction, String)>>>,
    uia_handler_bound: bool,
    uia_focus: Option<u64>,
    last_bounds: Option<DipRect>,
    last_auto_pos: Option<(i32, i32)>,
    surface_active: bool,
    visible: bool,
    paint_retry_pending: bool,
    close_hovered: bool,
    close_pressed: bool,
    reduced_motion: bool,
    motion: MotionEngine,
    transition: WindowTransitionState,
    enter_needs_rebase: bool,
    pending_close: bool,
    theme_dirty: bool,
    requested_tick_deadline: Option<Instant>,
    caret_blink_deadline: Option<Instant>,
    last_scrollbar_track: Option<DipRect>,
    scrollbar_hovered: bool,
    #[cfg(test)]
    ignore_os_reduced_motion: bool,
    // Keep the view last so the event handler can borrow this same allocation
    // as a trait object while the window retains typed access to the view.
    view: V,
}

impl<V: HwViewSurface + ?Sized> SharedHwViewState<V> {
    fn sync_animations_allowed(&mut self) {
        #[cfg(test)]
        let allowed = if self.ignore_os_reduced_motion {
            !self.reduced_motion
        } else {
            animations_allowed_for(self.reduced_motion)
        };
        #[cfg(not(test))]
        let allowed = animations_allowed_for(self.reduced_motion);
        self.motion.set_animations_allowed(allowed);
        self.view.set_motion_allowed(allowed);
    }

    fn next_motion_deadline(&self, now: Instant) -> Option<Instant> {
        if !self.visible && !self.transition.is_exiting {
            return None;
        }
        let motion_dl = self.motion.next_deadline(now);
        let view_dl = self.view.next_deadline();
        let combined = match (motion_dl, view_dl) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let combined = match (combined, self.requested_tick_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match (combined, self.caret_blink_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn sync_motion_timer(&self, host: &mut WindowHost) {
        let now = Instant::now();
        if let Some(deadline) = self.next_motion_deadline(now) {
            host.arm_motion_deadline(deadline);
        } else {
            host.disarm_motion_timer();
        }
    }

    fn tick_transition(&mut self, now: Instant) -> (bool, bool) {
        if self.motion.is_idle() && !self.transition.is_exiting {
            return (false, false);
        }
        let was_exiting = self.transition.is_exiting;
        let updates = self.motion.tick(now);
        let had_updates = !updates.is_empty();
        for update in updates {
            self.transition.apply_update(update);
        }
        let exit_finished =
            was_exiting && !self.motion.has_active_for_node(self.transition.node_id);
        (had_updates, exit_finished)
    }

    fn finish_exit(&mut self, host: &mut WindowHost) {
        self.enter_needs_rebase = false;
        if std::mem::take(&mut self.pending_close) {
            let id = self.view.surface_id();
            self.actions.push(HwViewAction::CloseWindow(id));
        }
        self.mark_hidden();
        host.hide_and_release_surfaces();
    }

    fn begin_exit(&mut self, host: &mut WindowHost, emit_close_when_done: bool, now: Instant) {
        self.sync_animations_allowed();
        self.enter_needs_rebase = false;
        if emit_close_when_done {
            self.pending_close = true;
        }
        let hwnd = host.hwnd();
        let minimized = !hwnd.is_invalid() && is_window_minimized(hwnd);
        if !self.motion.animations_allowed()
            || hwnd.is_invalid()
            || minimized
            || (!self.visible && !self.transition.is_exiting)
        {
            self.finish_exit(host);
            return;
        }
        if !self.transition.is_exiting {
            self.visible = false;
            self.requested_tick_deadline = None;
            self.transition.play_exit(&mut self.motion, now);
        }
        self.sync_motion_timer(host);
        invalidate_all(hwnd);
    }

    fn prepare_show(&mut self, now: Instant) -> bool {
        if self.visible {
            return self.next_motion_deadline(now).is_some();
        }
        if let Ok(mut queue) = self.uia_queue.lock() {
            queue.clear();
        }
        self.uia_focus = None;
        self.close_hovered = false;
        self.close_pressed = false;
        self.sync_animations_allowed();
        self.pending_close = false;
        let was_exiting = self.transition.is_exiting;
        if was_exiting {
            self.view.cancel_pointer();
            self.enter_needs_rebase = false;
        } else {
            self.transition.prepare_enter(&mut self.motion, true);
            self.enter_needs_rebase = self.motion.animations_allowed();
        }
        self.transition.play_enter(&mut self.motion, now);
        self.visible = true;
        self.view.on_shown();
        self.next_motion_deadline(now).is_some()
    }

    fn request_hide(&mut self, has_live_hwnd: bool, minimized: bool, now: Instant) -> bool {
        self.sync_animations_allowed();
        self.enter_needs_rebase = false;
        if !has_live_hwnd
            || minimized
            || !self.motion.animations_allowed()
            || (!self.visible && !self.transition.is_exiting)
        {
            self.pending_close = false;
            self.mark_hidden();
            return false;
        }
        if !self.transition.is_exiting {
            self.visible = false;
            self.pending_close = false;
            self.requested_tick_deadline = None;
            self.transition.play_exit(&mut self.motion, now);
        }
        true
    }

    fn current_bounds(&self) -> DipRect {
        if let Some(b) = self.last_bounds {
            return b;
        }
        let spec = self.view.spec();
        let size = clamp_hw_window_size_to_work(
            spec,
            self.view.measure_height_dip(&self.ctx),
            work_area_max_size(&self.ctx),
        );
        DipRect::new(0.0, 0.0, size.width, size.height)
    }

    fn mark_hidden(&mut self) {
        self.uia_focus = None;
        self.enter_needs_rebase = false;
        self.caret_blink_deadline = None;
        self.scrollbar_hovered = false;
        self.last_scrollbar_track = None;
        self.transition.cancel(&mut self.motion);
        self.motion.clear_all();
        self.requested_tick_deadline = None;
        self.surface_active = false;
        self.visible = false;
        self.close_hovered = false;
        self.close_pressed = false;
        self.view.on_hidden();
    }
}

struct HwViewHandler {
    shared: Rc<RefCell<SharedHwViewState<dyn HwViewSurface>>>,
}

impl SharedHwViewState<dyn HwViewSurface> {
    fn drain_actions(&mut self, hwnd: Option<HWND>) -> Vec<HwViewAction> {
        let queued = self
            .uia_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if self.visible
            && !queued.is_empty()
            && let Some(hwnd) = hwnd.filter(|h| !h.is_invalid())
        {
            let bounds = self.current_bounds();
            let dpi = self.ctx.dpi;
            let ctx = &self.ctx;
            let mut changed = false;
            let client_px = dpi.dip_to_px_rect(bounds);
            let mut tree = UiaTreeStore::new(hwnd, 0);
            for (act, target) in queued {
                let id = uia_action_id(&act);
                // Earlier actions can change tabs, expanders, filters and hardware gates.
                // Resolve each target against the current layout, relative to the client.
                tree.clear();
                self.view.register_uia(&mut tree, ctx, client_px);
                if let Some(node) = tree.get(id)
                    && node.automation_id == target
                    && node.is_enabled
                    && !node.is_offscreen
                    && !node.is_read_only
                {
                    if matches!(act, UiaAction::SetFocus(_)) {
                        if node.is_keyboard_focusable {
                            self.uia_focus = Some(id);
                            if node.control_type == UiaControlKind::Edit {
                                self.view.handle_uia_edit(&node.automation_id, None);
                            }
                            changed = true;
                        }
                        continue;
                    }
                    if let UiaAction::SetValue(_, ref text) = act
                        && node.control_type == UiaControlKind::Edit
                    {
                        if self.view.handle_uia_edit(&node.automation_id, Some(text)) {
                            self.uia_focus = Some(id);
                            changed = true;
                        }
                        continue;
                    }
                    if node.bounds_screen_px == client_px {
                        continue;
                    }
                    let rect = dpi.px_to_dip_rect(node.bounds_screen_px);
                    let mut pt = DipPoint::new(rect.center_x(), rect.center_y());
                    if matches!(act, UiaAction::SetRangeValue(..) | UiaAction::SetValue(..)) {
                        if node.control_type != UiaControlKind::Slider {
                            continue;
                        }
                        if let UiaAction::SetRangeValue(_, value) = act
                            && self.view.handle_uia_range_value(&node.automation_id, value, ctx)
                        {
                            changed = true;
                            continue;
                        }
                        let Some(x) = node
                            .range_value
                            .and_then(|range| uia_slider_x(&act, range, rect))
                        else {
                            continue;
                        };
                        pt.x = x;
                    }
                    if hit_test_title_bar_close(bounds, pt) {
                        let surface_id = self.view.surface_id();
                        self.actions.push(HwViewAction::CloseWindow(surface_id));
                    } else {
                        self.view
                            .handle_pointer_down(pt, MouseButton::Left, bounds, ctx);
                        self.view
                            .handle_pointer_up(pt, MouseButton::Left, bounds, ctx);
                    }
                    changed = true;
                }
            }
            if changed {
                invalidate_all(hwnd);
            }
        }
        append_actions(&mut self.actions, self.view.drain_actions());
        std::mem::take(&mut self.actions)
    }
}

impl WindowEventHandler for HwViewHandler {
    fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent) {
        let Ok(mut guard) = self.shared.try_borrow_mut() else {
            return;
        };
        let state = &mut *guard;
        match event {
            WindowEvent::Created { dpi } => {
                if !state.uia_handler_bound {
                    let store_arc = host.uia_store();
                    let tree = Arc::downgrade(store_arc);
                    let q = Arc::clone(&state.uia_queue);
                    let hwnd_raw = host.hwnd().0 as isize;
                    if let Ok(mut store) = store_arc.lock() {
                        store.set_action_handler(move |act| {
                            // A virtualized grid can reuse a node ID for a different game.
                            let Some(tree) = tree.upgrade() else { return };
                            let Some(target) = tree.lock().ok().and_then(|s| {
                                s.get(uia_action_id(&act))
                                    .filter(|n| n.is_enabled && !n.is_offscreen)
                                    .map(|n| n.automation_id.clone())
                            }) else {
                                return;
                            };
                            if let Ok(mut v) = q.lock() {
                                v.push((act, target));
                            }
                            // SAFETY: Posts wake-only WM_NULL to owned window so UI thread drains
                            // queued UIA action safely without violating single-threaded `Rc` state.
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as *mut core::ffi::c_void)),
                                    WM_NULL,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        });
                        state.uia_handler_bound = true;
                    }
                }
                state.ctx.dpi = dpi;
                crate::services::window_surface_diagnostics::log_host_snapshot_if_enabled(
                    host,
                    "created",
                    spec_for(state.view.surface_id()).automation_id,
                    state.visible,
                    true,
                    f64::from(state.transition.window_alpha),
                    false,
                );
                let _ = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let spec = state.view.spec();
                let size = clamp_hw_window_size_to_work(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    work_area_max_size(&state.ctx),
                );
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                host.set_size_dip(size);
                sync_uia_from_hwnd(host, state);
            }
            WindowEvent::DpiChanged { dpi } => {
                state.ctx.dpi = dpi;
                let _ = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let spec = state.view.spec();
                let size = clamp_hw_window_size_to_work(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    work_area_max_size(&state.ctx),
                );
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                host.set_size_dip(size);
                sync_uia_from_hwnd(host, state);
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
                sync_uia_from_hwnd(host, state);
                invalidate_all(host.hwnd());
            }
            WindowEvent::CloseRequested => {
                state.begin_exit(host, true, Instant::now());
            }
            WindowEvent::PointerCancelled => {
                state.close_pressed = false;
                state.close_hovered = false;
                if state.scrollbar_hovered {
                    state.scrollbar_hovered = false;
                    preysense_ui::controls::ScrollViewState::sync_scrollbar_expand(
                        &mut state.motion,
                        crate::views::common::SHARED_SCROLLBAR_NODE_ID,
                        false,
                        Instant::now(),
                    );
                }
                state.last_scrollbar_track = None;
                state.view.cancel_pointer();
                host.set_cursor(CursorKind::Arrow);
                state.sync_motion_timer(host);
                invalidate_all(host.hwnd());
            }
            WindowEvent::PointerMove { pt } => {
                if state.transition.is_exiting {
                    host.set_cursor(CursorKind::Arrow);
                    return;
                }
                let next_sb = state.last_scrollbar_track.is_some_and(|r| r.contains(pt));
                let sb_changed = next_sb != state.scrollbar_hovered;
                if sb_changed {
                    state.scrollbar_hovered = next_sb;
                    preysense_ui::controls::ScrollViewState::sync_scrollbar_expand(
                        &mut state.motion,
                        crate::views::common::SHARED_SCROLLBAR_NODE_ID,
                        next_sb,
                        Instant::now(),
                    );
                }
                let bounds = state.current_bounds();
                let over_close = hit_test_title_bar_close(bounds, pt);
                let mut repaint = sb_changed;
                if over_close != state.close_hovered {
                    state.close_hovered = over_close;
                    repaint = true;
                }
                let ctx = &state.ctx;
                // Moving onto the close button must also clear the previous control's hover.
                repaint |= state.view.handle_pointer_move(pt, bounds, ctx);
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, state);
                    invalidate_all(host.hwnd());
                }
                host.set_cursor(cursor_for_hw_view(host, state, pt, bounds, over_close));
                state.sync_motion_timer(host);
            }
            WindowEvent::PointerDown { pt, button, .. } => {
                state.uia_focus = None;
                if state.transition.is_exiting {
                    return;
                }
                let bounds = state.current_bounds();
                if button == MouseButton::Left && hit_test_title_bar_close(bounds, pt) {
                    state.close_pressed = true;
                    state.close_hovered = true;
                    host.set_cursor(CursorKind::Hand);
                    invalidate_all(host.hwnd());
                    return;
                }
                let ctx = &state.ctx;
                let mut repaint = state.view.handle_pointer_down(pt, button, bounds, ctx);
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, state);
                    sync_uia_from_hwnd(host, state);
                    invalidate_all(host.hwnd());
                }
                let over_close = hit_test_title_bar_close(bounds, pt);
                host.set_cursor(cursor_for_hw_view(host, state, pt, bounds, over_close));
                state.sync_motion_timer(host);
            }
            WindowEvent::PointerUp { pt, button } => {
                if state.transition.is_exiting {
                    return;
                }
                let bounds = state.current_bounds();
                if button == MouseButton::Left && state.close_pressed {
                    state.close_pressed = false;
                    if hit_test_title_bar_close(bounds, pt) {
                        state.begin_exit(host, true, Instant::now());
                        return;
                    }
                    invalidate_all(host.hwnd());
                    return;
                }
                let ctx = &state.ctx;
                let mut repaint = state.view.handle_pointer_up(pt, button, bounds, ctx);
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, state);
                    sync_uia_from_hwnd(host, state);
                    invalidate_all(host.hwnd());
                }
                let over_close = hit_test_title_bar_close(bounds, pt);
                host.set_cursor(cursor_for_hw_view(host, state, pt, bounds, over_close));
                state.sync_motion_timer(host);
            }
            WindowEvent::MouseWheel { pt, delta_notches } => {
                if state.transition.is_exiting {
                    return;
                }
                let bounds = state.current_bounds();
                let ctx = &state.ctx;
                let mut repaint = state
                    .view
                    .handle_mouse_wheel(pt, delta_notches, bounds, ctx);
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_uia_from_hwnd(host, state);
                    invalidate_all(host.hwnd());
                }
                state.sync_motion_timer(host);
            }
            WindowEvent::KeyDown { vk, .. } | WindowEvent::KeyUp { vk } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let mut repaint = if matches!(event, WindowEvent::KeyUp { .. }) {
                    if !state.view.handle_key_up(vk, ctx) {
                        return;
                    }
                    true
                } else {
                    state.view.handle_key_down(vk, ctx)
                };
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, state);
                    sync_uia_from_hwnd(host, state);
                    invalidate_all(host.hwnd());
                }
                state.sync_motion_timer(host);
            }
            WindowEvent::TextChar { .. }
            | WindowEvent::ImeComposition {
                committed: true, ..
            } => {
                if state.transition.is_exiting {
                    return;
                }
                let mut repaint = match event {
                    WindowEvent::TextChar { ch } => state.view.handle_char(ch),
                    WindowEvent::ImeComposition { text, .. } => {
                        let mut changed = false;
                        for ch in text.chars() {
                            changed |= state.view.handle_char(ch);
                        }
                        changed
                    }
                    _ => unreachable!(),
                };
                if queue_input_actions(host, state, &mut repaint) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, state);
                    sync_uia_from_hwnd(host, state);
                    invalidate_all(host.hwnd());
                }
                state.sync_motion_timer(host);
            }
            WindowEvent::Paint { .. } | WindowEvent::MotionTick
                if !state.visible && !state.transition.is_exiting => {}
            WindowEvent::Paint { size_px, dpi } => {
                state.ctx.dpi = dpi;
                let _ = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let bounds = DipRect::new(
                    0.0,
                    0.0,
                    dpi.px_to_dip_x(size_px.width).max(0.0),
                    dpi.px_to_dip_y(size_px.height).max(0.0),
                );
                let backdrop = state.ctx.theme.window_backdrop();
                let theme_swapped = std::mem::take(&mut state.theme_dirty);
                if theme_swapped {
                    host.set_theme(
                        state.ctx.theme.window_shell_bg.with_alpha(255),
                        state.ctx.theme.is_light,
                        backdrop,
                    );
                    state.motion.set_suspended_for_theme_change(true);
                }
                let transparent = host.backdrop_report().material_applied;
                let tr = state.transition;
                let content_alpha = crate::views::common::transition_content_alpha(
                    transparent,
                    tr.window_alpha,
                    tr.is_exiting,
                );
                let clear = crate::views::common::fade_clear_color(
                    host.backdrop_clear_color(&state.ctx.theme),
                    content_alpha,
                );
                let close_hovered = state.close_hovered;
                let close_pressed = state.close_pressed;
                let hwnd = host.hwnd();
                let mut sb_track = None;
                let draw_res = host.renderer_mut().render_frame(
                    hwnd,
                    size_px,
                    dpi,
                    transparent,
                    clear,
                    |canvas| {
                        let pushed_opacity = canvas.push_opacity_layer(bounds, content_alpha);
                        let has_transform =
                            (tr.scale - 1.0).abs() > 0.0005 || tr.offset_y.abs() > 0.05;
                        if has_transform {
                            canvas.push_transform(
                                tr.content_transform_matrix(bounds.center_x(), bounds.center_y()),
                            );
                        }
                        let res = (|| -> Result<(), RenderError> {
                            preysense_ui::controls::inputs::begin_caret_blink_frame();
                            let sb_expand = crate::views::common::scrollbar_expand_value(
                                &state.motion,
                                crate::views::common::SHARED_SCROLLBAR_NODE_ID,
                                state.scrollbar_hovered,
                            );
                            crate::views::common::begin_scrollbar_frame(sb_expand);
                            let _motion_scope =
                                preysense_ui::motion::enter_draw_motion_scope(&mut state.motion);
                            state.view.draw(canvas, bounds, &state.ctx)?;
                            drop(_motion_scope);
                            sb_track = crate::views::common::take_scrollbar_track();
                            if close_hovered || close_pressed {
                                draw_close_button_feedback(
                                    canvas,
                                    bounds,
                                    close_pressed,
                                    &state.ctx.theme,
                                )?;
                            }
                            Ok(())
                        })();
                        if has_transform {
                            canvas.pop_transform();
                        }
                        if pushed_opacity {
                            canvas.pop_opacity_layer();
                        }
                        res
                    },
                );
                if theme_swapped {
                    state.motion.set_suspended_for_theme_change(false);
                }
                if draw_res.is_ok() {
                    state.paint_retry_pending = false;
                    state.last_scrollbar_track = sb_track;
                    if std::mem::take(&mut state.enter_needs_rebase) {
                        state
                            .transition
                            .play_enter(&mut state.motion, Instant::now());
                    }
                    host.set_transition_opacity(tr.window_alpha);
                } else {
                    host.renderer_mut().release_surface();
                    if !state.paint_retry_pending {
                        state.paint_retry_pending = true;
                        invalidate_all(hwnd);
                    }
                }
                state.surface_active = host.renderer_mut().has_surface();
                if draw_res.is_ok() {
                    state.last_bounds = Some(bounds);
                    state.caret_blink_deadline =
                        preysense_ui::controls::inputs::next_caret_blink_deadline(Instant::now());
                    if tr.window_alpha >= 0.999 && !state.transition.is_exiting {
                        sync_uia_from_hwnd(host, state);
                    }
                }
                state.sync_motion_timer(host);
            }
            WindowEvent::MotionTick => {
                let now = Instant::now();
                let (tr_changed, exit_finished) = state.tick_transition(now);
                if exit_finished {
                    state.finish_exit(host);
                    return;
                }
                host.set_transition_opacity(state.transition.window_alpha);
                let view_changed = state.view.poll_motion(now);
                if view_changed {
                    sync_height_to_content_host(host, state);
                }
                let had_active_motion = state.motion.has_active();
                let mut requested_fired = false;
                if let Some(dl) = state.requested_tick_deadline
                    && now >= dl
                {
                    state.requested_tick_deadline = None;
                    requested_fired = true;
                }
                let mut caret_blink_fired = false;
                if let Some(dl) = state.caret_blink_deadline
                    && now >= dl
                {
                    state.caret_blink_deadline = None;
                    caret_blink_fired = true;
                }
                state.sync_motion_timer(host);
                if tr_changed || view_changed || had_active_motion || requested_fired || caret_blink_fired
                {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::ThemeChanged => {
                state.sync_animations_allowed();
                if !state.motion.animations_allowed() {
                    if state.transition.is_exiting {
                        state.finish_exit(host);
                        return;
                    }
                    state.enter_needs_rebase = false;
                    state.transition.cancel(&mut state.motion);
                    host.clear_transition_opacity();
                }
                state.sync_motion_timer(host);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Activated { active } => {
                state.actions.push(HwViewAction::WindowActivated(active));
            }
            WindowEvent::ImeComposition {
                committed: false, ..
            }
            | WindowEvent::ImeEnd => {}
        }
    }

    fn is_title_bar_drag_hit(&self, pt: DipPoint) -> bool {
        let Ok(state) = self.shared.try_borrow() else {
            return false;
        };
        if state.view.surface_id() == crate::window_specs::WindowSurfaceId::ModeToast {
            return false;
        }
        let bounds = state.current_bounds();
        pt.y >= 0.0
            && pt.y < SpacingTokens::TITLE_BAR_HEIGHT
            && pt.x >= 0.0
            && pt.x < bounds.width
            && !hit_test_title_bar_close(bounds, pt)
            && !state.view.hit_test_title_bar_control(pt, bounds)
    }
}

/// Moves each action once. Only a close in this input batch can start an exit.
fn queue_input_actions<V: HwViewSurface + ?Sized>(
    host: &mut WindowHost,
    state: &mut SharedHwViewState<V>,
    repaint: &mut bool,
) -> bool {
    let emitted = state.view.drain_actions();
    if emitted.is_empty() {
        return false;
    }
    *repaint = true;
    let self_id = state.view.surface_id();
    let closes_self = emitted
        .iter()
        .any(|a| matches!(a, HwViewAction::CloseWindow(id) if *id == self_id));
    append_actions(&mut state.actions, emitted);
    if closes_self {
        state.sync_animations_allowed();
        let hwnd = host.hwnd();
        let minimized = !hwnd.is_invalid() && is_window_minimized(hwnd);
        if state.motion.animations_allowed() && !hwnd.is_invalid() && !minimized {
            // Defer emitting `CloseWindow(self_id)` until the 120 ms exit animation finishes
            // so the coordinator does not synchronously destroy the HWND mid-fade.
            state
                .actions
                .retain(|a| !matches!(a, HwViewAction::CloseWindow(id) if *id == self_id));
            state.begin_exit(host, true, Instant::now());
        } else {
            state.mark_hidden();
            host.hide_and_release_surfaces();
        }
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

fn spec_constraints_dip(
    spec: &WindowSurfaceSpec,
    size: DipSize,
    max_work_height_dip: f32,
) -> (f32, f32, f32) {
    let min_w = (spec.min_width_dip.unwrap_or(spec.width_dip) as f32).min(size.width);
    let max_w = spec
        .max_width_dip
        .unwrap_or(spec.width_dip)
        .max(spec.width_dip) as f32;
    let max_h = spec
        .max_height_dip
        .map(|h| (h as f32).min(max_work_height_dip))
        .unwrap_or(max_work_height_dip);
    (min_w, max_w, max_h)
}

fn sync_height_to_content_host<V: HwViewSurface + ?Sized>(
    host: &mut WindowHost,
    state: &mut SharedHwViewState<V>,
) {
    let spec = state.view.spec();
    if spec.height_dip.is_some() {
        return;
    }
    let max_work_h = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
    let target = clamp_hw_window_size_to_work(
        spec,
        state.view.measure_height_dip(&state.ctx),
        work_area_max_size(&state.ctx),
    );
    let (min_w, max_w, max_h) = spec_constraints_dip(spec, target, max_work_h);
    host.set_size_constraints(min_w, max_w, max_h);
    let current = state.current_bounds();
    if (target.height - current.height).abs() > 0.5 || (target.width - current.width).abs() > 0.5 {
        state.last_bounds = Some(DipRect::new(0.0, 0.0, target.width, target.height));
        let target_px = state.ctx.dpi.dip_to_px_size(target);
        state.last_auto_pos = apply_content_resize_pos(
            host.hwnd(),
            target_px,
            Some(state.ctx.work_area),
            state.last_auto_pos,
            false,
            false,
        );
    }
}

fn cursor_for_hw_view<V: HwViewSurface + ?Sized>(
    host: &WindowHost,
    state: &SharedHwViewState<V>,
    pt: DipPoint,
    bounds: DipRect,
    over_close: bool,
) -> CursorKind {
    let ctx = &state.ctx;
    if over_close {
        return CursorKind::Hand;
    }
    if state.view.wants_text_cursor(pt, bounds, ctx) {
        return CursorKind::IBeam;
    }
    if let Some(cursor) = state.view.cursor_hint(pt, bounds, ctx) {
        return cursor;
    }
    let mut rect = RECT::default();
    let (ox, oy) = if !host.hwnd().is_invalid()
        // SAFETY: Queries screen origin of the owned live HWND.
        && unsafe { GetWindowRect(host.hwnd(), &mut rect).is_ok() }
    {
        (rect.left, rect.top)
    } else {
        (0, 0)
    };
    let sx = (ox + ctx.dpi.dip_to_px_x(pt.x)) as f64;
    let sy = (oy + ctx.dpi.dip_to_px_y(pt.y)) as f64;
    if let Ok(store) = host.uia_store().lock()
        && let Some(id) = store.hit_test_screen(sx, sy)
        && let Some(node) = store.get(id)
    {
        return cursor_for_control(node.control_type, node.is_enabled);
    }
    CursorKind::Arrow
}

fn sync_uia_from_hwnd<V: HwViewSurface + ?Sized>(host: &WindowHost, state: &SharedHwViewState<V>) {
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
        store.clear();
        state.view.register_uia(&mut store, &state.ctx, origin_px);
        restore_uia_focus(&mut store, state.uia_focus);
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
        let allowed = animations_allowed_for(false);
        Self {
            shared: Rc::new(RefCell::new(SharedHwViewState {
                view,
                ctx,
                actions: Vec::new(),
                uia_queue: Arc::new(Mutex::new(Vec::new())),
                uia_handler_bound: false,
                uia_focus: None,
                last_bounds: None,
                last_auto_pos: None,
                surface_active: false,
                visible: false,
                paint_retry_pending: false,
                close_hovered: false,
                close_pressed: false,
                reduced_motion: false,
                motion: MotionEngine::new(allowed),
                transition: WindowTransitionState::identity(HW_TRANSITION_NODE_ID),
                enter_needs_rebase: false,
                pending_close: false,
                theme_dirty: false,
                requested_tick_deadline: None,
                caret_blink_deadline: None,
                last_scrollbar_track: None,
                scrollbar_hovered: false,
                #[cfg(test)]
                ignore_os_reduced_motion: false,
            })),
            hwnd: None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.shared.borrow().visible
    }

    pub fn is_exiting(&self) -> bool {
        self.shared.borrow().transition.is_exiting
    }

    pub fn reduced_motion(&self) -> bool {
        self.shared.borrow().reduced_motion
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        let (hide_now, snap, idle) = {
            let mut state = self.shared.borrow_mut();
            let state = &mut *state;
            state.reduced_motion = reduced;
            state.sync_animations_allowed();
            let snap = !state.motion.animations_allowed();
            let hide_now = snap && state.transition.is_exiting;
            if hide_now {
                if std::mem::take(&mut state.pending_close) {
                    let id = state.view.surface_id();
                    state.actions.push(HwViewAction::CloseWindow(id));
                }
                state.mark_hidden();
            } else if snap {
                state.enter_needs_rebase = false;
                state.transition.cancel(&mut state.motion);
            }
            (
                hide_now,
                snap,
                snap && state.next_motion_deadline(Instant::now()).is_none(),
            )
        };
        if let Some(hwnd) = self.hwnd.filter(|h| !h.is_invalid()) {
            if idle {
                disarm_motion_timer_for_hwnd(hwnd);
            }
            if hide_now {
                // SAFETY: Immediately hides owned window and releases D2D surfaces.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            } else {
                if snap {
                    set_transition_opacity_for_hwnd(hwnd, 1.0);
                }
                invalidate_all(hwnd);
            }
        }
    }

    /// Requests a single demand-driven `MotionTick` repaint after `delay_ms`
    /// (for animated previews such as Effect Gallery) with zero idle polling.
    /// Ignored when the window is hidden or has no live HWND; automatically cleared
    /// once the tick fires, on `hide()`, `close()`, or `Drop`.
    pub fn request_motion_tick_in(&self, delay_ms: u32) {
        let Some(hwnd) = self.hwnd.filter(|h| !h.is_invalid()) else {
            return;
        };
        let wait_ms = {
            let mut state = self.shared.borrow_mut();
            if !state.visible && !state.transition.is_exiting {
                return;
            }
            let now = Instant::now();
            let target = now + Duration::from_millis(delay_ms.max(1) as u64);
            state.requested_tick_deadline = Some(match state.requested_tick_deadline {
                Some(existing) => existing.min(target),
                None => target,
            });
            state
                .next_motion_deadline(now)
                .map(|dl| dl.saturating_duration_since(now).as_millis().clamp(1, 500) as u32)
        };
        if let Some(ms) = wait_ms {
            let _ = request_motion_tick_for_hwnd(hwnd, ms);
        }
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

    pub fn set_context(&self, mut ctx: HwViewContext) {
        let (reduced, visible, theme_update) = {
            let mut state = self.shared.borrow_mut();
            if self.hwnd.is_some() {
                ctx.dpi = state.ctx.dpi;
                ctx.work_area = state.ctx.work_area;
            }
            let bg = ctx.theme.window_shell_bg.with_alpha(255);
            let is_light = ctx.theme.is_light;
            let backdrop = ctx.theme.window_backdrop();
            state.ctx = ctx;
            state.theme_dirty = true;
            (state.reduced_motion, state.visible, (bg, is_light, backdrop))
        };
        self.set_reduced_motion(reduced);
        if visible {
            if let Some(hwnd) = self.hwnd
                && !hwnd.is_invalid()
                && set_theme_for_hwnd(hwnd, theme_update.0, theme_update.1, theme_update.2)
            {
                self.shared.borrow_mut().theme_dirty = false;
            }
            self.invalidate();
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
        let mut client = RECT::default();
        // SAFETY: Compares against actual live client pixels so stale cached bounds
        // never suppress `SetWindowPos`.
        let actual_px = unsafe {
            GetClientRect(hwnd, &mut client)
                .ok()
                .map(|()| (client.right - client.left, client.bottom - client.top))
        };
        let (target_px, constraints, title, work_area, last_auto_pos) = {
            let mut state = self.shared.borrow_mut();
            let spec = state.view.spec();
            if spec.height_dip.is_some() {
                return;
            }
            let max_work_h = refresh_work_area_and_max_height(hwnd, &mut state.ctx);
            let target = clamp_hw_window_size_to_work(
                spec,
                state.view.measure_height_dip(&state.ctx),
                work_area_max_size(&state.ctx),
            );
            let constraints = spec_constraints_dip(spec, target, max_work_h);
            let title = state.view.title(&state.ctx);
            let target_px = state.ctx.dpi.dip_to_px_size(target);
            let (cur_w, cur_h) = actual_px.unwrap_or_else(|| {
                let b = state.current_bounds();
                let prev = state
                    .ctx
                    .dpi
                    .dip_to_px_size(DipSize::new(b.width, b.height));
                (prev.width, prev.height)
            });
            state.last_bounds = Some(DipRect::new(0.0, 0.0, target.width, target.height));
            if (target_px.height - cur_h).abs() <= 1 && (target_px.width - cur_w).abs() <= 1 {
                set_size_constraints_for_hwnd(hwnd, constraints.0, constraints.1, constraints.2);
                set_title_for_hwnd(hwnd, &title);
                return;
            }
            (
                target_px,
                constraints,
                title,
                state.ctx.work_area,
                state.last_auto_pos,
            )
        };
        set_size_constraints_for_hwnd(hwnd, constraints.0, constraints.1, constraints.2);
        set_title_for_hwnd(hwnd, &title);
        let new_auto =
            apply_content_resize_pos(hwnd, target_px, Some(work_area), last_auto_pos, false, false);
        self.shared.borrow_mut().last_auto_pos = new_auto;
        invalidate_all(hwnd);
    }

    pub fn drain_actions(&self) -> Vec<HwViewAction> {
        let mut state = self.shared.borrow_mut();
        let state: &mut SharedHwViewState<dyn HwViewSurface> = &mut *state;
        state.drain_actions(self.hwnd)
    }

    /// Lazily constructs the native Win32 window (software Direct2D baseline) and shows it.
    pub fn show(&mut self) -> bool {
        if self.hwnd.is_none() {
            let (cfg, activates) = {
                let mut state = self.shared.borrow_mut();
                if let Some(work) = primary_work_area() {
                    state.ctx.work_area = work;
                }
                let spec = state.view.spec();
                let size = clamp_hw_window_size_to_work(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    work_area_max_size(&state.ctx),
                );
                let mut cfg = window_config_for(spec.id, &state.ctx, state.view.title(&state.ctx));
                cfg.width_dip = size.width;
                cfg.height_dip = size.height;
                cfg.min_width_dip =
                    (spec.min_width_dip.unwrap_or(spec.width_dip) as f32).min(size.width);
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
                state.theme_dirty = false;
                (cfg, spec.activates_on_show)
            };

            let handler = Box::new(HwViewHandler {
                shared: self.shared.clone(),
            });
            let Some(hwnd) = create_window(cfg, RendererBackendMode::Software, handler) else {
                return false;
            };

            let (target_px, start_alpha, needs_tick) = {
                let mut state = self.shared.borrow_mut();
                let dpi = dpi_for_window(hwnd);
                state.ctx.dpi = dpi;
                let _ = refresh_work_area_and_max_height(hwnd, &mut state.ctx);
                let spec = state.view.spec();
                let size = clamp_hw_window_size_to_work(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    work_area_max_size(&state.ctx),
                );
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                let needs_tick = state.prepare_show(Instant::now());
                (
                    (dpi.dip_to_px_size(size), state.ctx.work_area),
                    state.transition.window_alpha,
                    needs_tick,
                )
            };

            let pos = center_in_work_area(target_px.0, target_px.1);
            self.shared.borrow_mut().last_auto_pos = Some((pos.x, pos.y));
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
            set_transition_opacity_for_hwnd(hwnd, start_alpha);
            if activates {
                bring_window_to_foreground(hwnd);
            } else {
                // SAFETY: Shows owned window without activating foreground focus.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            self.hwnd = Some(hwnd);
            invalidate_all(hwnd);
            // Paint first frame immediately instead of waiting for post-show work.
            // SAFETY: Triggers synchronous `WM_PAINT` on our owned, just-shown window.
            unsafe {
                let _ = UpdateWindow(hwnd);
            }
            if needs_tick {
                let _ = request_motion_tick_for_hwnd(hwnd, 16);
            }
            return true;
        }

        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            let already_open = {
                let state = self.shared.borrow();
                (state.visible && !state.transition.is_exiting && !state.theme_dirty)
                    .then(|| state.view.spec().activates_on_show)
            };
            if let Some(activates) = already_open {
                if activates {
                    bring_window_to_foreground(hwnd);
                }
                return true;
            }
            let (
                theme_update,
                activates,
                start_alpha,
                needs_tick,
                target_px,
                constraints,
                title,
                work_area,
                last_auto_pos,
                force_recenter,
            ) = {
                let mut state = self.shared.borrow_mut();
                let dpi = dpi_for_window(hwnd);
                state.ctx.dpi = dpi;
                let spec = state.view.spec();
                let was_visible = state.visible;
                let fg_work = (spec.id == crate::window_specs::WindowSurfaceId::QuickGaming
                    && !was_visible)
                    .then(|| {
                        // SAFETY: Queries current foreground window handle for monitor lookup.
                        let fg = unsafe { GetForegroundWindow() };
                        (!fg.is_invalid())
                            .then(|| monitor_work_area_for_window(fg))
                            .flatten()
                    })
                    .flatten();
                let max_work_h = if let Some(w) = fg_work {
                    state.ctx.work_area = w;
                    state.ctx.max_work_height_dip()
                } else {
                    refresh_work_area_and_max_height(hwnd, &mut state.ctx)
                };
                let size = clamp_hw_window_size_to_work(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    work_area_max_size(&state.ctx),
                );
                let constraints = spec_constraints_dip(spec, size, max_work_h);
                let title = state.view.title(&state.ctx);
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                let theme_update = std::mem::take(&mut state.theme_dirty).then(|| {
                    (
                        state.ctx.theme.window_shell_bg.with_alpha(255),
                        state.ctx.theme.is_light,
                        state.ctx.theme.window_backdrop(),
                    )
                });
                let needs_tick = state.prepare_show(Instant::now());
                (
                    theme_update,
                    spec.activates_on_show,
                    state.transition.window_alpha,
                    needs_tick,
                    dpi.dip_to_px_size(size),
                    constraints,
                    title,
                    state.ctx.work_area,
                    state.last_auto_pos,
                    fg_work.is_some(),
                )
            };
            if let Some((bg, is_light, backdrop)) = theme_update {
                set_theme_for_hwnd(hwnd, bg, is_light, backdrop);
            }
            set_size_constraints_for_hwnd(hwnd, constraints.0, constraints.1, constraints.2);
            set_title_for_hwnd(hwnd, &title);
            let new_auto = apply_content_resize_pos(
                hwnd,
                target_px,
                Some(work_area),
                last_auto_pos,
                force_recenter,
                false,
            );
            self.shared.borrow_mut().last_auto_pos = new_auto;
            set_transition_opacity_for_hwnd(hwnd, start_alpha);
            if activates {
                bring_window_to_foreground(hwnd);
            } else {
                // SAFETY: Re-shows owned window without activating foreground focus.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            invalidate_all(hwnd);
            // Paint cached frame immediately on re-show instead of waiting for next loop tick.
            // SAFETY: Triggers synchronous `WM_PAINT` on our owned, just-shown window.
            unsafe {
                let _ = UpdateWindow(hwnd);
            }
            if needs_tick {
                let _ = request_motion_tick_for_hwnd(hwnd, 16);
            }
            true
        } else {
            false
        }
    }

    /// Starts the smooth `120 ms` exit transition when animations are allowed, releasing
    /// Direct2D/GPU surfaces and invoking `view.on_hidden()` once exit completes (or
    /// immediately under reduced motion / when no live window exists).
    pub fn hide(&mut self) {
        let hwnd_opt = self.hwnd.filter(|h| !h.is_invalid());
        let minimized = hwnd_opt.is_some_and(is_window_minimized);
        let animate =
            self.shared
                .borrow_mut()
                .request_hide(hwnd_opt.is_some(), minimized, Instant::now());
        if let Some(hwnd) = hwnd_opt {
            if animate {
                invalidate_all(hwnd);
                let _ = request_motion_tick_for_hwnd(hwnd, 16);
            } else {
                disarm_motion_timer_for_hwnd(hwnd);
                // SAFETY: `SW_HIDE` triggers `WM_SHOWWINDOW(false)` releasing D2D surfaces.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }

    /// Immediately cancels any transition, destroys the native window handle, releases all
    /// D2D/DWrite/GPU resources, and invokes `view.on_hidden()`.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take()
            && !hwnd.is_invalid()
        {
            disarm_motion_timer_for_hwnd(hwnd);
            // SAFETY: Destroys owned window handle; `WM_NCDESTROY` frees all D2D/DWrite state.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        let mut state = self.shared.borrow_mut();
        state.pending_close = false;
        state.last_bounds = None;
        state.uia_handler_bound = false;
        state.uia_queue = Arc::new(Mutex::new(Vec::new()));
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
    fn hw_view_window_re_show_reactivates_artwork_caches_after_hide() {
        let now = std::time::Instant::now();

        let mut games_win = HwViewWindow::new(
            crate::views_hw::GamesLibraryView::new(),
            HwViewContext::default(),
        );
        let _ = games_win.shared.borrow_mut().prepare_show(now);
        assert!(games_win.with_view(|v| v.artwork_cache.is_active()));
        games_win.hide();
        assert!(games_win.with_view(|v| !v.artwork_cache.is_active()));
        let _ = games_win.shared.borrow_mut().prepare_show(now);
        assert!(games_win.with_view(|v| v.artwork_cache.is_active()));

        let mut cfg_win = HwViewWindow::new(
            crate::views_hw::GameConfigView::new(
                "g1",
                crate::views_hw::GameConfigView::default_draft("Game", "C:\\game.exe"),
            ),
            HwViewContext::default(),
        );
        let _ = cfg_win.shared.borrow_mut().prepare_show(now);
        assert!(cfg_win.with_view(|v| v.artwork_cache.is_active()));
        cfg_win.hide();
        assert!(cfg_win.with_view(|v| !v.artwork_cache.is_active()));
        let _ = cfg_win.shared.borrow_mut().prepare_show(now);
        assert!(cfg_win.with_view(|v| v.artwork_cache.is_active()));

        let mut quick_win = HwViewWindow::new(
            crate::views_hw::QuickGamingView::new(),
            HwViewContext::default(),
        );
        let _ = quick_win.shared.borrow_mut().prepare_show(now);
        assert!(quick_win.with_view(|v| v.controller.is_active() && v.artwork_cache.is_active()));
        quick_win.hide();
        assert!(quick_win.with_view(|v| !v.controller.is_active() && !v.artwork_cache.is_active()));
        let _ = quick_win.shared.borrow_mut().prepare_show(now);
        assert!(quick_win.with_view(|v| v.controller.is_active() && v.artwork_cache.is_active()));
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

        let tuning = spec_for(WindowSurfaceId::ModeSettings);
        let wide = clamp_hw_window_size_to_work(tuning, 800.0, DipSize::new(1400.0, 900.0));
        assert_eq!(wide.width, 1056.0);
        let narrow = clamp_hw_window_size_to_work(tuning, 800.0, DipSize::new(800.0, 600.0));
        assert_eq!(narrow.width, 800.0);
        assert_eq!(narrow.height, 600.0);
    }

    #[test]
    fn dormant_software_renderer_starts_and_stays_clean_after_hidden_frame() {
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        assert!(!renderer.has_surface());
        renderer.release_all();
        assert!(!renderer.has_surface());
    }

    #[test]
    fn hw_view_state_defers_hide_until_exit_finishes_and_supports_interruptible_show() {
        let mut state = SharedHwViewState {
            view: MetricsView::new(),
            ctx: HwViewContext::default(),
            actions: Vec::new(),
            last_bounds: None,
            last_auto_pos: None,
            surface_active: true,
            visible: false,
            paint_retry_pending: false,
            close_hovered: false,
            close_pressed: false,
            reduced_motion: false,
            motion: MotionEngine::new(true),
            transition: WindowTransitionState::identity(HW_TRANSITION_NODE_ID),
            enter_needs_rebase: false,
            pending_close: false,
            theme_dirty: false,
            requested_tick_deadline: None,
            caret_blink_deadline: None,
            last_scrollbar_track: None,
            scrollbar_hovered: false,
            ignore_os_reduced_motion: true,
            uia_queue: Arc::new(Mutex::new(Vec::new())),
            uia_handler_bound: false,
            uia_focus: None,
        };
        let t0 = Instant::now();
        assert!(state.prepare_show(t0));
        assert!(state.visible);
        assert!(state.enter_needs_rebase);
        assert_eq!(state.transition.opacity, 1.0);
        assert_eq!(
            state.transition.window_alpha,
            WindowTransitionState::ENTER_START_ALPHA
        );
        assert!(!state.motion.is_idle());
        assert!(state.request_hide(true, false, t0 + Duration::from_millis(40)));
        assert!(!state.enter_needs_rebase);
        assert!(!state.visible);
        assert!(state.transition.is_exiting);
        // Surface stays alive until exit finishes.
        assert!(state.surface_active);

        let t_mid = t0 + Duration::from_millis(90);
        let (_, done) = state.tick_transition(t_mid);
        assert!(!done);
        let mid_alpha = state.transition.window_alpha;
        // Re-show interrupts exit seamlessly from displayed state without rebasing.
        assert!(state.prepare_show(t_mid));
        assert!(state.visible);
        assert!(!state.transition.is_exiting);
        assert!(!state.enter_needs_rebase);
        assert_eq!(state.transition.window_alpha, mid_alpha);
        assert!(
            !state
                .tick_transition(t_mid + preysense_ui::motion::DURATION_WINDOW_ENTER)
                .1
        );
        assert!(state.transition.is_identity());
        assert!(state.motion.is_idle());
        assert!(!state.prepare_show(t_mid + Duration::from_millis(200)));
        assert!(state.transition.is_identity());

        // Full exit completes at 120ms.
        let t_exit = t_mid + Duration::from_millis(220);
        assert!(state.request_hide(true, false, t_exit));
        assert!(
            state
                .tick_transition(t_exit + preysense_ui::motion::DURATION_WINDOW_EXIT)
                .1
        );
        state.mark_hidden();
        assert!(!state.surface_active);
        assert!(!state.transition.is_exiting);
        assert!(state.requested_tick_deadline.is_none());
        assert!(state.motion.is_idle());
    }

    #[test]
    fn hw_view_window_request_motion_tick_is_one_shot_and_cleared_on_hide_and_close() {
        use preysense_platform::windows::Win32::Foundation::{LPARAM, WPARAM};
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_TIMER};

        let mut win = HwViewWindow::new(MetricsView::new(), HwViewContext::default());
        win.set_reduced_motion(true);
        // Hidden window ignores tick requests and arms zero timers.
        win.request_motion_tick_in(16);
        assert!(!win.has_hwnd());

        assert!(win.show());
        let hwnd = win.hwnd().expect("hwnd created");
        assert!(win.is_visible());
        assert!(!preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));

        win.request_motion_tick_in(1);
        assert!(preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));
        std::thread::sleep(Duration::from_millis(5));
        // SAFETY: Fires the one-shot motion timer synchronously on our owned test HWND.
        unsafe {
            let _ = SendMessageW(hwnd, WM_TIMER, Some(WPARAM(0x5053_0001)), Some(LPARAM(0)));
        }
        assert!(
            !preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd),
            "requested motion tick must clear itself and disarm the timer after firing"
        );
        assert!(win.shared.borrow().requested_tick_deadline.is_none());

        // Scheduling again and hiding immediately clears the deadline and timer.
        win.request_motion_tick_in(50);
        win.set_reduced_motion(true);
        assert!(preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));
        win.hide();
        assert!(!win.is_visible());
        assert!(!win.is_exiting());
        assert!(win.shared.borrow().requested_tick_deadline.is_none());
        assert!(!preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));
        win.close();
    }

    #[test]
    fn hw_view_window_routes_wm_char_into_active_surface() {
        use preysense_platform::windows::Win32::Foundation::{LPARAM, WPARAM};
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_CHAR};

        let mut win = HwViewWindow::new(
            crate::views_hw::GamesLibraryView::new(),
            HwViewContext::default(),
        );
        win.set_reduced_motion(true);
        assert!(win.show());
        let hwnd = win.hwnd().expect("hwnd created");

        // A stale target must not redirect an edit to the new occupant of its node ID.
        let queue = Arc::clone(&win.shared.borrow().uia_queue);
        queue.lock().unwrap().extend([
            (
                UiaAction::SetValue(1702, "stale".into()),
                "Games.OldTarget".into(),
            ),
            (UiaAction::SetFocus(1702), "Games.SearchBox".into()),
        ]);
        let _ = win.drain_actions();
        assert!(
            win.with_view(|v| v.search_box.inner.focused && v.search_box.inner.text().is_empty())
        );
        for ch in "hades🚀".encode_utf16() {
            // SAFETY: Dispatches WM_CHAR synchronously to our owned test HWND.
            unsafe {
                let _ = SendMessageW(hwnd, WM_CHAR, Some(WPARAM(ch as usize)), Some(LPARAM(0)));
            }
        }
        assert_eq!(
            win.with_view(|v| v.search_box.inner.text().to_string()),
            "hades🚀"
        );
        win.close();
    }
}
