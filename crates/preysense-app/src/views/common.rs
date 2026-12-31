//! Shared view infrastructure, typed `ViewAction` dispatch, `ViewContext`,
//! layout/paint/hit-test/UIA helpers, and lazy `NativeViewWindow` wrapper
//! preserving zero-graphics residency in tray-only mode.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use preysense_config::themes::ApplicationPalette;
use preysense_contracts::{
    ApplicationTheme, GpuModeTile, ModeKeyBehavior, PowerMode, RuntimeCapabilityState,
    TemperatureUnit, UpdateCheckFrequency,
};
use preysense_i18n::{Locale, StringKey};
use preysense_platform::windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use preysense_platform::windows::Win32::Graphics::Gdi::UpdateWindow;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetClientRect, GetCursorPos, GetWindowRect, PostMessageW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, WM_NULL,
};
use preysense_ui::controls::{InteractionState, ScrollViewState, ThemedIcon, WindowTitleBar};
use preysense_ui::dpi::{
    DipPoint, DipRect, DipSize, DpiScale, PxPoint, PxRect, PxSize, center_in_work_area,
    dpi_for_window, monitor_work_area_for_point, monitor_work_area_for_window, primary_work_area,
    work_area_max_dip,
};
use preysense_ui::layout::LayoutTree;
use preysense_ui::motion::{MotionEngine, WindowTransitionState, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, RendererBackendMode, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
    invalidate_all,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_ui::uia::{UiaAction, UiaControlKind, UiaNodeSnapshot, UiaRangeState, UiaTreeStore};
use preysense_ui::window::{
    CursorKind, MouseButton, WindowConfig, WindowEvent, WindowEventHandler, WindowHost,
    bring_window_to_foreground, create_window, disarm_motion_timer_for_hwnd, is_window_minimized,
    request_motion_tick_for_hwnd, set_theme_for_hwnd, set_transition_opacity_for_hwnd,
};

use crate::diagnostics_view_state::DiagnosticsSection;
use crate::hotkey_capture::KeyboardShortcut;
use crate::hotkey_codes::HotkeyAction;
use crate::window_specs::{SizePolicy, WindowSurfaceId, WindowSurfaceSpec, spec_for};

/// Virtual key constants used by native view keyboard handlers.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
}

/// Typed actions emitted by UI views back to the application coordinator.
/// Views never perform direct EC, WMI, driver, or config-file writes.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewAction {
    // Lifecycle
    CloseWindow(WindowSurfaceId),
    OpenWindow(WindowSurfaceId),
    QuitApplication,

    // Dashboard
    SetPowerMode(PowerMode),
    SetGpuMuxMode(GpuModeTile),
    SetAutoRefreshRate(bool),
    SelectDisplay(String),
    SelectRefreshRateHz(u32),

    // Settings
    SetRunOnStartup(bool),
    SetUpdateCheckFrequency(UpdateCheckFrequency),
    SetBatteryChargeLimit(bool),
    SetLcdOverdrive(bool),
    SetUsbChargingCutoff(u8),
    SetAcDefaultMode(PowerMode),
    SetBatteryDefaultMode(PowerMode),
    SetAdapterPowerLimitPreset(usize),
    SetDebugLogging(bool),
    ResetConfigToDefaults,
    CheckForUpdates,

    // Personalization
    SetLanguage(Locale),
    SetTemperatureUnit(TemperatureUnit),
    SetApplicationTheme(ApplicationTheme),
    SetGlassAccentHex(String),
    SetBootAnimationAndSound(bool),
    ChooseCustomBootLogo,
    RestoreCustomBootLogo,

    // Custom theme
    ApplyCustomTheme(ApplicationPalette),
    ResetCustomTheme,

    // Hotkeys
    BeginHotkeyCapture {
        action: HotkeyAction,
        predator_chord: bool,
    },
    CancelHotkeyCapture,
    ClearHotkey(HotkeyAction),
    AssignHotkey {
        action: HotkeyAction,
        shortcut: KeyboardShortcut,
    },
    AssignPredatorKey {
        action: HotkeyAction,
        virtual_key: u32,
    },
    SetModeKeyBehavior(ModeKeyBehavior),
    ResetHotkeysToDefault,

    // Modal
    ModalConfirm,
    ModalSecondary,
    ModalCancel,
    ModalDismiss,

    // Mode toast
    ToastDismissed,

    // Update
    UpdateCheckNow,
    UpdateDownload,
    UpdateInstallAndRestart,
    UpdateSkipVersion(String),
    UpdateLater,
    UpdateCancel,
    UpdateRetry,
    OpenTrustedHttpsUrl(String),

    // Battery
    StartBatteryCalibration,
    StopBatteryCalibration,

    // Diagnostics
    GenerateDiagnosticsReport,
    OpenLogsFolder,
    ClearLogs,
    ToggleDiagnosticsSection(DiagnosticsSection),
}

/// Shared rendering/localization/theme context supplied to every view.
#[derive(Debug, Clone)]
pub struct ViewContext {
    pub theme: ThemeTokens,
    pub locale: Locale,
    pub dpi: DpiScale,
    pub spec: &'static WindowSurfaceSpec,
    pub reduced_motion: bool,
    pub app_version: &'static str,
    pub max_work_height_dip: f32,
}

impl ViewContext {
    pub fn new(surface: WindowSurfaceId, theme: ThemeTokens, locale: Locale) -> Self {
        Self {
            theme,
            locale,
            dpi: DpiScale::STANDARD,
            spec: spec_for(surface),
            reduced_motion: false,
            app_version: preysense_defs::APP_VERSION,
            max_work_height_dip: 900.0,
        }
    }

    pub fn for_surface(&self, surface: WindowSurfaceId) -> Self {
        let mut copy = self.clone();
        copy.spec = spec_for(surface);
        copy
    }

    pub fn tr(&self, key: StringKey) -> &'static str {
        preysense_i18n::get(self.locale, key)
    }

    pub fn tr_fmt(&self, key: StringKey, args: &[&str]) -> String {
        preysense_i18n::format_key(self.locale, key, args)
    }

    pub fn window_title(&self, page_key: StringKey) -> String {
        preysense_i18n::window_title(self.locale, page_key)
    }

    pub fn window_subtitle(&self, page_key: StringKey) -> String {
        preysense_i18n::window_subtitle(self.locale, page_key)
    }

    /// Computes clamped single-pass window size for `SizeToContent="Height"` surfaces.
    pub fn clamp_content_size(
        &self,
        desired_width: f32,
        desired_height: f32,
        max_work_h: f32,
    ) -> DipSize {
        let min_w = self.spec.min_width_dip.unwrap_or(self.spec.width_dip) as f32;
        let max_w = self
            .spec
            .max_width_dip
            .unwrap_or(self.spec.width_dip.max(desired_width.round() as u32))
            as f32;
        let w = match self.spec.size_policy {
            SizePolicy::ContentWidth | SizePolicy::ContentWidthAndHeight => {
                desired_width.clamp(min_w, max_w)
            }
            SizePolicy::ContentHeight | SizePolicy::FixedViewport => self.spec.width_dip as f32,
        };
        let cap_h = self
            .spec
            .max_height_dip
            .map(|h| (h as f32).min(max_work_h))
            .unwrap_or(max_work_h)
            .max(40.0);
        let h = match self.spec.height_dip {
            Some(fixed_h) => (fixed_h as f32).min(cap_h),
            None => desired_height
                .min(cap_h)
                .max(SpacingTokens::TITLE_BAR_HEIGHT + 40.0),
        };
        DipSize::new(w, h)
    }
}

/// Snapshot metadata for one interactive or accessible control inside a `ViewFrame`.
#[derive(Debug, Clone)]
pub struct ControlRecord {
    pub id: u64,
    pub automation_id: String,
    pub name: String,
    pub help_text: String,
    pub kind: UiaControlKind,
    pub rect: DipRect,
    pub is_enabled: bool,
    pub is_offscreen: bool,
    pub is_keyboard_focusable: bool,
    pub has_keyboard_focus: bool,
    pub value: Option<String>,
    pub is_read_only: bool,
    pub toggle_state: Option<bool>,
    pub range_value: Option<UiaRangeState>,
    pub is_selected: Option<bool>,
}

impl ControlRecord {
    pub fn button(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        enabled: bool,
    ) -> Self {
        Self {
            id,
            automation_id: automation_id.into(),
            name: name.into(),
            help_text: String::new(),
            kind: UiaControlKind::Button,
            rect,
            is_enabled: enabled,
            is_offscreen: false,
            is_keyboard_focusable: enabled,
            has_keyboard_focus: false,
            value: None,
            is_read_only: true,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        }
    }

    pub fn toggle(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        checked: bool,
        enabled: bool,
    ) -> Self {
        let mut c = Self::button(id, automation_id, name, rect, enabled);
        c.kind = UiaControlKind::CheckBox;
        c.toggle_state = Some(checked);
        c
    }

    pub fn combo(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        value: impl Into<String>,
        enabled: bool,
    ) -> Self {
        let mut c = Self::button(id, automation_id, name, rect, enabled);
        c.kind = UiaControlKind::ComboBox;
        c.value = Some(value.into());
        c
    }

    pub fn slider(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        range: UiaRangeState,
        enabled: bool,
    ) -> Self {
        let mut c = Self::button(id, automation_id, name, rect, enabled);
        c.kind = UiaControlKind::Slider;
        c.range_value = Some(range);
        c.value = Some(format!("{:.0}", range.value));
        c.is_read_only = false;
        c
    }

    pub fn text(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        value: Option<String>,
    ) -> Self {
        Self {
            id,
            automation_id: automation_id.into(),
            name: name.into(),
            help_text: String::new(),
            kind: UiaControlKind::Text,
            rect,
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: false,
            has_keyboard_focus: false,
            value,
            is_read_only: true,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        }
    }

    pub fn edit(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        value: impl Into<String>,
        focused: bool,
    ) -> Self {
        Self {
            id,
            automation_id: automation_id.into(),
            name: name.into(),
            help_text: String::new(),
            kind: UiaControlKind::Edit,
            rect,
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: focused,
            value: Some(value.into()),
            is_read_only: false,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        }
    }

    pub fn progress(
        id: u64,
        automation_id: impl Into<String>,
        name: impl Into<String>,
        rect: DipRect,
        value: f64,
        max: f64,
    ) -> Self {
        Self {
            id,
            automation_id: automation_id.into(),
            name: name.into(),
            help_text: String::new(),
            kind: UiaControlKind::ProgressBar,
            rect,
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: false,
            has_keyboard_focus: false,
            value: None,
            is_read_only: true,
            toggle_state: None,
            range_value: Some(UiaRangeState {
                value,
                min: 0.0,
                max,
                small_change: 1.0,
                large_change: 10.0,
            }),
            is_selected: None,
        }
    }

    pub fn with_selected(mut self, selected: bool) -> Self {
        self.is_selected = Some(selected);
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help_text = help.into();
        self
    }
}

/// Appends visible rows of an open `DropdownPopup` to `frame.controls` so UIA and screen
/// readers can enumerate and invoke popup options using `<automation_prefix>.Item.<i>`.
pub fn push_popup_item_controls<S: AsRef<str>>(
    frame: &mut ViewFrame,
    next_id: &mut u64,
    automation_prefix: &str,
    popup: &preysense_ui::controls::DropdownPopup,
    items: &[S],
) {
    let inner = popup.inner_rect();
    for (i, label) in items.iter().enumerate() {
        if let Some(clipped) = popup.row_rect(i).intersect(inner) {
            frame.controls.push(ControlRecord::button(
                *next_id,
                format!("{automation_prefix}.Item.{i}"),
                label.as_ref().to_string(),
                clipped,
                true,
            ));
            *next_id += 1;
        }
    }
}

/// Output of a retained-mode single-pass view layout computation.
#[derive(Debug)]
pub struct ViewFrame {
    pub window_size: DipSize,
    pub title_bar_rect: DipRect,
    pub header_rect: Option<DipRect>,
    pub scroll_viewport: Option<DipRect>,
    pub content_height: f32,
    pub footer_rect: Option<DipRect>,
    pub controls: Vec<ControlRecord>,
    pub uia_root_name: String,
    pub layout_tree: LayoutTree,
}

impl ViewFrame {
    pub fn empty(window_size: DipSize, root_name: impl Into<String>) -> Self {
        Self {
            window_size,
            title_bar_rect: DipRect::new(
                0.0,
                0.0,
                window_size.width,
                SpacingTokens::TITLE_BAR_HEIGHT,
            ),
            header_rect: None,
            scroll_viewport: None,
            content_height: 0.0,
            footer_rect: None,
            controls: Vec::new(),
            uia_root_name: root_name.into(),
            layout_tree: LayoutTree::new(),
        }
    }

    /// Synchronizes the entire `ViewFrame` control tree into `UiaTreeStore`.
    pub fn sync_uia_store(
        &self,
        store: &mut UiaTreeStore,
        spec: &WindowSurfaceSpec,
        origin_screen_px: PxPoint,
        dpi: DpiScale,
    ) {
        store.clear();
        let root_id = 1u64;
        let child_ids: Vec<u64> = self.controls.iter().map(|c| c.id).collect();
        let win_px = dpi.dip_to_px_size(self.window_size);
        let root_bounds = PxRect::new(
            origin_screen_px.x,
            origin_screen_px.y,
            origin_screen_px.x + win_px.width,
            origin_screen_px.y + win_px.height,
        );
        store.set_root(root_id);
        store.upsert(UiaNodeSnapshot {
            id: root_id,
            parent_id: None,
            child_ids,
            automation_id: spec.automation_id.to_string(),
            name: self.uia_root_name.clone(),
            help_text: String::new(),
            control_type: UiaControlKind::Window,
            bounds_screen_px: root_bounds,
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            value: None,
            is_read_only: true,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        });

        let mut focused = None;
        for ctrl in &self.controls {
            if ctrl.has_keyboard_focus {
                focused = Some(ctrl.id);
            }
            let local_px = dpi.dip_to_px_rect(ctrl.rect);
            let screen_px = PxRect::new(
                origin_screen_px.x + local_px.left,
                origin_screen_px.y + local_px.top,
                origin_screen_px.x + local_px.right,
                origin_screen_px.y + local_px.bottom,
            );
            store.upsert(UiaNodeSnapshot {
                id: ctrl.id,
                parent_id: Some(root_id),
                child_ids: Vec::new(),
                automation_id: ctrl.automation_id.clone(),
                name: ctrl.name.clone(),
                help_text: ctrl.help_text.clone(),
                control_type: ctrl.kind,
                bounds_screen_px: screen_px,
                is_enabled: ctrl.is_enabled,
                is_offscreen: ctrl.is_offscreen,
                is_keyboard_focusable: ctrl.is_keyboard_focusable,
                has_keyboard_focus: ctrl.has_keyboard_focus,
                value: ctrl.value.clone(),
                is_read_only: ctrl.is_read_only,
                toggle_state: ctrl.toggle_state,
                range_value: ctrl.range_value,
                is_selected: ctrl.is_selected,
            });
        }
        store.set_focus(focused);
    }

    /// Keep scrolled controls out of fixed title and footer hit targets and UIA bounds.
    pub(super) fn clip_content_controls(&mut self, viewport: DipRect) {
        for ctrl in &mut self.controls {
            if ctrl.automation_id == "BtnClose" {
                continue;
            }
            ctrl.rect = ctrl.rect.intersect(viewport).unwrap_or(DipRect::ZERO);
            ctrl.is_offscreen |= ctrl.rect.is_empty();
        }
    }

    pub(super) fn scroll_by_wheel(
        &self,
        scroll: &mut ScrollViewState,
        pt: DipPoint,
        delta_notches: f32,
    ) -> bool {
        let Some(viewport) = self.scroll_viewport.filter(|vp| vp.contains(pt)) else {
            return false;
        };
        scroll.viewport_height = viewport.height;
        scroll.content_height = self.content_height;
        let previous = scroll.scroll_y;
        scroll.scroll_by(-delta_notches * 48.0);
        (scroll.scroll_y - previous).abs() > 0.1
    }

    pub fn find_control(&self, automation_id: &str) -> Option<&ControlRecord> {
        self.controls
            .iter()
            .find(|c| c.automation_id == automation_id)
    }

    pub fn hit_control(&self, pt: DipPoint) -> Option<&ControlRecord> {
        self.controls
            .iter()
            .rev()
            .find(|c| !c.is_offscreen && c.rect.contains(pt))
    }
}

/// Returns the work area of the monitor under the pointer, falling back to primary.
pub(crate) fn pointer_or_primary_work_area() -> Option<PxRect> {
    let mut pt = POINT::default();
    // SAFETY: Queries current desktop cursor position into stack-allocated `POINT`.
    if unsafe { GetCursorPos(&mut pt).is_ok() } {
        return monitor_work_area_for_point(PxPoint { x: pt.x, y: pt.y }).or_else(primary_work_area);
    }
    primary_work_area()
}

/// Resizes and positions `hwnd` after a content-size change.
///
/// If `force_recenter` is true OR the window is still sitting at `last_auto_pos`
/// (meaning the user hasn't dragged it elsewhere), it stays dead-center inside
/// `work_opt`. Otherwise its top-left origin is preserved and clamped into `work_opt`
/// so growing content never pushes it off-screen or behind the taskbar.
pub(crate) fn apply_content_resize_pos(
    hwnd: HWND,
    target_px: PxSize,
    work_opt: Option<PxRect>,
    last_auto_pos: Option<(i32, i32)>,
    force_recenter: bool,
    is_toast: bool,
) -> Option<(i32, i32)> {
    let work = work_opt
        .or_else(|| monitor_work_area_for_window(hwnd))
        .or_else(primary_work_area)?;
    let w = target_px.width.max(1);
    let h = target_px.height.max(1);
    if is_toast {
        let pos = crate::views::ModeToastView::bottom_center_position_px(target_px, work);
        // SAFETY: Resizes and anchors owned ModeToast at bottom-center without activation.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                pos.x,
                pos.y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: Queries current outer bounds of owned live HWND.
    let current = if unsafe { GetWindowRect(hwnd, &mut rect).is_ok() } {
        crate::dwm_bounds::PxRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    } else {
        crate::dwm_bounds::PxRect {
            left: work.left,
            top: work.top,
            right: work.left.saturating_add(w),
            bottom: work.top.saturating_add(h),
        }
    };
    let recenter =
        force_recenter || crate::dwm_bounds::should_auto_recenter(last_auto_pos, current);
    let work_bounds = crate::dwm_bounds::PxRect {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    };
    let placement =
        crate::dwm_bounds::reposition_for_content_resize(current, w, h, work_bounds, recenter);
    // SAFETY: Positions/resizes owned window inside clamped monitor work area without activation.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            placement.x,
            placement.y,
            placement.width.max(1),
            placement.height.max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    recenter.then_some((placement.x, placement.y))
}

/// Reuse the first batch's allocation and preserve the order of later input.
pub(crate) fn append_actions<T>(out: &mut Vec<T>, batch: Vec<T>) {
    if batch.is_empty() {
        return;
    }
    if out.is_empty() {
        *out = batch;
    } else {
        out.extend(batch);
    }
}

/// Maps a hit-tested UIA control type to the expected client-area pointer shape.
pub(crate) fn cursor_for_control(kind: UiaControlKind, is_enabled: bool) -> CursorKind {
    if !is_enabled {
        return CursorKind::Arrow;
    }
    match kind {
        UiaControlKind::Edit | UiaControlKind::PasswordEdit => CursorKind::IBeam,
        UiaControlKind::Button
        | UiaControlKind::ComboBox
        | UiaControlKind::CheckBox
        | UiaControlKind::Slider
        | UiaControlKind::ListItem
        | UiaControlKind::TabItem => CursorKind::Hand,
        _ => CursorKind::Arrow,
    }
}

fn cursor_for_view<V: NativeView + ?Sized>(state: &SharedViewState<V>, pt: DipPoint) -> CursorKind {
    if state.view.has_open_popup() {
        return if state.view.is_popup_item_hovered() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
    }
    state
        .last_frame
        .as_ref()
        .and_then(|f| f.hit_control(pt))
        .map_or(CursorKind::Arrow, |c| cursor_for_control(c.kind, c.is_enabled))
}

/// Core retained-mode native view contract implemented by all 10 Group-1 windows.
pub trait NativeView: Send + 'static {
    fn surface_id(&self) -> WindowSurfaceId;
    fn title(&self, ctx: &ViewContext) -> String;
    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame;
    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError>;
    fn handle_pointer_move(&mut self, _pt: DipPoint, _ctx: &ViewContext) -> bool {
        false
    }
    fn handle_pointer_down(
        &mut self,
        _pt: DipPoint,
        _button: MouseButton,
        _ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        Vec::new()
    }
    fn handle_pointer_up(
        &mut self,
        _pt: DipPoint,
        _button: MouseButton,
        _ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        Vec::new()
    }
    fn handle_mouse_wheel(
        &mut self,
        _pt: DipPoint,
        _delta_notches: f32,
        _ctx: &ViewContext,
    ) -> bool {
        false
    }
    fn handle_key_down(&mut self, _vk: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }
    fn handle_alt_key_down(&mut self, _vk: u16) -> Option<ViewAction> {
        None
    }
    fn handle_text_char(&mut self, _ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }
    fn handle_ime_composition(
        &mut self,
        text: &str,
        committed: bool,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if !committed {
            return Vec::new();
        }
        text.chars()
            .flat_map(|ch| self.handle_text_char(ch, ctx))
            .collect()
    }
    fn ime_caret_rect(&self, _ctx: &ViewContext) -> Option<DipRect> {
        None
    }
    fn poll_pending(&mut self, _now: Instant) -> Vec<ViewAction> {
        Vec::new()
    }
    fn next_deadline(&self) -> Option<Instant> {
        None
    }
    /// Returns `true` when active internal motion can change window size
    /// (e.g. expanding/collapsing sections). Defaults to `false` so non-resizing
    /// ticks avoid a redundant `build_frame` before `WM_PAINT`.
    fn has_resizing_motion(&self) -> bool {
        false
    }
    fn on_focus_lost(&mut self) -> Vec<ViewAction> {
        Vec::new()
    }
    fn has_open_popup(&self) -> bool {
        false
    }
    fn is_popup_item_hovered(&self) -> bool {
        false
    }
    fn cancel_pointer(&mut self) {}
    fn set_motion_allowed(&mut self, _allowed: bool) {}
    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        Vec::new()
    }
}

/// Reserved node ID for `NativeViewWindow` root-content transitions.
const NATIVE_TRANSITION_NODE_ID: u64 = 0xFFFF_FFFE_0000_0001;

/// Shared adapter binding a `NativeView` into `preysense_ui::window::WindowHost`.
struct NativeViewHandler {
    shared: Arc<Mutex<SharedViewState<dyn NativeView>>>,
}

struct SharedViewState<V: NativeView + ?Sized> {
    ctx: ViewContext,
    actions: Vec<ViewAction>,
    uia_queue: Arc<Mutex<Vec<UiaAction>>>,
    uia_handler_bound: bool,
    uia_focus: Option<u64>,
    last_uia_digest: std::cell::Cell<Option<u64>>,
    last_frame: Option<ViewFrame>,
    last_auto_pos: Option<(i32, i32)>,
    surface_active: bool,
    visible: bool,
    paint_retry_pending: bool,
    motion: MotionEngine,
    transition: WindowTransitionState,
    enter_needs_rebase: bool,
    pending_close: bool,
    theme_dirty: bool,
    caret_blink_deadline: Option<Instant>,
    last_scrollbar_track: Option<DipRect>,
    scrollbar_hovered: bool,
    #[cfg(test)]
    ignore_os_reduced_motion: bool,
    // Keep the view last so the event handler can borrow this same allocation
    // as a trait object while the window retains typed access to the view.
    view: V,
}

impl<V: NativeView + ?Sized> SharedViewState<V> {
    fn sync_animations_allowed(&mut self) {
        #[cfg(test)]
        let allowed = if self.ignore_os_reduced_motion {
            !self.ctx.reduced_motion
        } else {
            animations_allowed_for(self.ctx.reduced_motion)
        };
        #[cfg(not(test))]
        let allowed = animations_allowed_for(self.ctx.reduced_motion);
        self.motion.set_animations_allowed(allowed);
        self.view.set_motion_allowed(allowed);
    }

    fn next_motion_deadline(&self, now: Instant) -> Option<Instant> {
        if !self.visible && !self.transition.is_exiting {
            return None;
        }
        let view_dl = self.view.next_deadline();
        let tr_dl = self.motion.next_deadline(now);
        let combined = match (view_dl, tr_dl) {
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

    fn mark_hidden(&mut self) {
        self.uia_focus = None;
        self.enter_needs_rebase = false;
        self.caret_blink_deadline = None;
        self.scrollbar_hovered = false;
        self.last_scrollbar_track = None;
        self.transition.cancel(&mut self.motion);
        self.motion.clear_all();
        self.surface_active = false;
        self.visible = false;
        let hidden_actions = self.view.on_hidden();
        append_actions(&mut self.actions, hidden_actions);
    }

    fn finish_exit(&mut self, host: &mut WindowHost) {
        self.mark_hidden();
        if std::mem::take(&mut self.pending_close) {
            let id = self.view.surface_id();
            self.actions.push(ViewAction::CloseWindow(id));
        }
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
        self.sync_animations_allowed();
        self.pending_close = false;
        let was_exiting = self.transition.is_exiting;
        if was_exiting {
            self.view.cancel_pointer();
            self.enter_needs_rebase = false;
        } else {
            let scale_content = self.ctx.spec.id != WindowSurfaceId::ModeToast;
            self.transition
                .prepare_enter(&mut self.motion, scale_content);
            self.enter_needs_rebase = self.motion.animations_allowed();
        }
        self.transition.play_enter(&mut self.motion, now);
        self.visible = true;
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
            self.transition.play_exit(&mut self.motion, now);
        }
        true
    }
}

impl SharedViewState<dyn NativeView> {
    fn drain_actions(&mut self, hwnd: Option<HWND>) -> Vec<ViewAction> {
        let queued: Vec<UiaAction> = self
            .uia_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if self.visible && !queued.is_empty() {
            let ctx = &self.ctx;
            let mut frame = self
                .last_frame
                .take()
                .unwrap_or_else(|| self.view.build_frame(ctx, ctx.max_work_height_dip));
            let mut changed = false;
            for act in queued {
                let id = uia_action_id(&act);
                let Some(ctrl) = frame
                    .controls
                    .iter()
                    .find(|ctrl| ctrl.id == id && ctrl.is_enabled && !ctrl.is_offscreen)
                else {
                    continue;
                };
                let mut pt = DipPoint::new(ctrl.rect.center_x(), ctrl.rect.center_y());
                match &act {
                    UiaAction::SetFocus(_) => {
                        if !ctrl.is_keyboard_focusable {
                            continue;
                        }
                        self.uia_focus = Some(id);
                        changed = true;
                        if ctrl.kind != UiaControlKind::Edit {
                            continue;
                        }
                    }
                    UiaAction::SetValue(_, _)
                        if ctrl.kind == UiaControlKind::Edit && !ctrl.is_read_only => {}
                    UiaAction::SetRangeValue(..) | UiaAction::SetValue(..) => {
                        if ctrl.kind != UiaControlKind::Slider || ctrl.is_read_only {
                            continue;
                        }
                        let Some(x) = ctrl
                            .range_value
                            .and_then(|range| uia_slider_x(&act, range, ctrl.rect))
                        else {
                            continue;
                        };
                        pt.x = x;
                    }
                    _ => {}
                }
                let down = self.view.handle_pointer_down(pt, MouseButton::Left, ctx);
                let up = self.view.handle_pointer_up(pt, MouseButton::Left, ctx);
                append_actions(&mut self.actions, down);
                append_actions(&mut self.actions, up);
                if let UiaAction::SetValue(_, text) = act
                    && ctrl.kind == UiaControlKind::Edit
                {
                    self.uia_focus = Some(id);
                    for _ in ctrl.value.as_deref().unwrap_or_default().chars() {
                        for key in [vk::BACK, vk::DELETE] {
                            let actions = self.view.handle_key_down(key, ctx);
                            append_actions(&mut self.actions, actions);
                        }
                    }
                    for ch in text.chars() {
                        let actions = self.view.handle_text_char(ch, ctx);
                        append_actions(&mut self.actions, actions);
                    }
                }
                changed = true;
                frame = self.view.build_frame(ctx, ctx.max_work_height_dip);
            }
            self.last_frame = Some(frame);
            if changed
                && let Some(hwnd) = hwnd
                && !hwnd.is_invalid()
            {
                invalidate_all(hwnd);
            }
        }
        std::mem::take(&mut self.actions)
    }
}

impl WindowEventHandler for NativeViewHandler {
    fn on_alt_key_down(&mut self, host: &mut WindowHost, vk: u16) -> bool {
        let Ok(mut state) = self.shared.try_lock() else {
            return false;
        };
        if !state.transition.is_exiting && let Some(action) = state.view.handle_alt_key_down(vk) {
            state.actions.push(action);
            invalidate_all(host.hwnd());
            return true;
        }
        false
    }

    fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent) {
        let Ok(mut guard) = self.shared.lock() else {
            return;
        };
        let state = &mut *guard;
        match event {
            WindowEvent::Created { dpi } => {
                if !state.uia_handler_bound {
                    let q = Arc::clone(&state.uia_queue);
                    let hwnd_raw = host.hwnd().0 as isize;
                    if let Ok(mut store) = host.uia_store().lock() {
                        store.set_action_handler(move |act| {
                            if let Ok(mut v) = q.lock() {
                                v.push(act);
                            }
                            // SAFETY: Posts wake-only WM_NULL to owned window so UI thread drains
                            // the queued UIA action promptly with zero cross-thread view locking.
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
                    state.ctx.spec.automation_id,
                    state.visible,
                    true,
                    f64::from(state.transition.window_alpha),
                    state.ctx.spec.id == WindowSurfaceId::ModeToast,
                );
                let max_h = monitor_work_area_for_window(host.hwnd())
                    .or_else(primary_work_area)
                    .map(|w| work_area_max_dip(w, dpi, 16.0).height)
                    .unwrap_or(900.0);
                state.ctx.max_work_height_dip = max_h;
                if state.last_frame.is_none() {
                    let frame = state.view.build_frame(&state.ctx, max_h);
                    let win_size = frame.window_size;
                    state.last_frame = Some(frame);
                    host.set_size_dip(win_size);
                }
            }
            WindowEvent::DpiChanged { dpi } => {
                state.ctx.dpi = dpi;
                let max_h = monitor_work_area_for_window(host.hwnd())
                    .or_else(primary_work_area)
                    .map(|w| work_area_max_dip(w, dpi, 16.0).height)
                    .unwrap_or(900.0);
                state.ctx.max_work_height_dip = max_h;
                let frame = state.view.build_frame(&state.ctx, max_h);
                let win_size = frame.window_size;
                state.last_frame = Some(frame);
                host.set_size_dip(win_size);
                sync_uia_from_hwnd(host, state);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Resized { .. } => {
                sync_uia_from_hwnd(host, state);
            }
            WindowEvent::CloseRequested => {
                state.begin_exit(host, true, Instant::now());
            }
            WindowEvent::PointerCancelled => {
                state.view.cancel_pointer();
                if state.scrollbar_hovered {
                    state.scrollbar_hovered = false;
                    ScrollViewState::sync_scrollbar_expand(
                        &mut state.motion,
                        SHARED_SCROLLBAR_NODE_ID,
                        false,
                        Instant::now(),
                    );
                }
                state.last_scrollbar_track = None;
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
                    ScrollViewState::sync_scrollbar_expand(
                        &mut state.motion,
                        SHARED_SCROLLBAR_NODE_ID,
                        next_sb,
                        Instant::now(),
                    );
                }
                let ctx = &state.ctx;
                if state.view.handle_pointer_move(pt, ctx) || sb_changed {
                    invalidate_all(host.hwnd());
                }
                host.set_cursor(cursor_for_view(state, pt));
                state.sync_motion_timer(host);
            }
            WindowEvent::PointerDown { pt, button, .. } => {
                state.uia_focus = None;
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let emitted = state.view.handle_pointer_down(pt, button, ctx);
                append_actions(&mut state.actions, emitted);
                host.set_cursor(cursor_for_view(state, pt));
                sync_uia_from_hwnd(host, state);
                invalidate_all(host.hwnd());
                state.sync_motion_timer(host);
            }
            WindowEvent::PointerUp { pt, button } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let prev_size = state.last_frame.as_ref().map(|f| f.window_size);
                let emitted = state.view.handle_pointer_up(pt, button, ctx);
                append_actions(&mut state.actions, emitted);
                let resize_info = if ctx.spec.size_policy != SizePolicy::FixedViewport {
                    let frame = state.view.build_frame(ctx, ctx.max_work_height_dip);
                    let new_size = frame.window_size;
                    state.last_frame = Some(frame);
                    let changed = prev_size.is_none_or(|p| {
                        (new_size.height - p.height).abs() > 0.5
                            || (new_size.width - p.width).abs() > 0.5
                    });
                    changed.then(|| {
                        (
                            ctx.dpi.dip_to_px_size(new_size),
                            state.last_auto_pos,
                            ctx.spec.id == WindowSurfaceId::ModeToast,
                        )
                    })
                } else {
                    None
                };
                host.set_cursor(cursor_for_view(state, pt));
                sync_uia_from_hwnd(host, state);
                let hwnd = host.hwnd();
                invalidate_all(hwnd);
                state.sync_motion_timer(host);
                drop(guard);
                if let Some((target_px, last_auto_pos, is_toast)) = resize_info
                    && !hwnd.is_invalid()
                {
                    let new_auto = apply_content_resize_pos(
                        hwnd,
                        target_px,
                        None,
                        last_auto_pos,
                        false,
                        is_toast,
                    );
                    if let Ok(mut s) = self.shared.lock() {
                        s.last_auto_pos = new_auto;
                    }
                }
            }
            WindowEvent::MouseWheel { pt, delta_notches } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                if state.view.handle_mouse_wheel(pt, delta_notches, ctx) {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::KeyDown { vk, .. } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let emitted = state.view.handle_key_down(vk, ctx);
                append_actions(&mut state.actions, emitted);
                invalidate_all(host.hwnd());
                state.sync_motion_timer(host);
            }
            WindowEvent::TextChar { ch } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let emitted = state.view.handle_text_char(ch, ctx);
                append_actions(&mut state.actions, emitted);
                invalidate_all(host.hwnd());
            }
            WindowEvent::ImeComposition { text, committed } => {
                if state.transition.is_exiting {
                    return;
                }
                let ctx = &state.ctx;
                let emitted = state.view.handle_ime_composition(&text, committed, ctx);
                append_actions(&mut state.actions, emitted);
                state.sync_motion_timer(host);
                invalidate_all(host.hwnd());
            }
            WindowEvent::ImeEnd => {
                let ctx = &state.ctx;
                let _ = state.view.handle_ime_composition("", true, ctx);
                state.sync_motion_timer(host);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Paint { .. } | WindowEvent::MotionTick
                if !state.visible && !state.transition.is_exiting => {}
            WindowEvent::MotionTick => {
                let now = Instant::now();
                let (tr_changed, exit_finished) = state.tick_transition(now);
                if exit_finished {
                    state.finish_exit(host);
                    return;
                }
                if state.ctx.spec.id != WindowSurfaceId::ModeToast {
                    host.set_transition_opacity(state.transition.window_alpha);
                }
                let had_resizing_motion = state.view.has_resizing_motion();
                let had_active_motion = state.motion.has_active();
                let had_view_motion = state.view.next_deadline().is_some();
                let prev_size = state.last_frame.as_ref().map(|f| f.window_size);
                let emitted = state.view.poll_pending(now);
                let had_emitted = !emitted.is_empty();
                append_actions(&mut state.actions, emitted);
                let mut caret_blink_fired = false;
                if let Some(dl) = state.caret_blink_deadline
                    && now >= dl
                {
                    state.caret_blink_deadline = None;
                    caret_blink_fired = true;
                }
                let resize_info = if (had_resizing_motion || had_emitted)
                    && state.ctx.spec.size_policy != SizePolicy::FixedViewport
                {
                    let ctx = &state.ctx;
                    let frame = state.view.build_frame(ctx, ctx.max_work_height_dip);
                    let new_size = frame.window_size;
                    state.last_frame = Some(frame);
                    let changed = prev_size.is_none_or(|p| {
                        (new_size.height - p.height).abs() > 0.5
                            || (new_size.width - p.width).abs() > 0.5
                    });
                    changed.then(|| {
                        (
                            ctx.dpi.dip_to_px_size(new_size),
                            state.last_auto_pos,
                            ctx.spec.id == WindowSurfaceId::ModeToast,
                        )
                    })
                } else {
                    None
                };
                state.sync_motion_timer(host);
                let hwnd = host.hwnd();
                if tr_changed
                    || had_emitted
                    || had_active_motion
                    || had_view_motion
                    || caret_blink_fired
                {
                    invalidate_all(hwnd);
                }
                drop(guard);
                if let Some((target_px, last_auto_pos, is_toast)) = resize_info
                    && !hwnd.is_invalid()
                {
                    let new_auto = apply_content_resize_pos(
                        hwnd,
                        target_px,
                        None,
                        last_auto_pos,
                        false,
                        is_toast,
                    );
                    if let Ok(mut s) = self.shared.lock() {
                        s.last_auto_pos = new_auto;
                    }
                }
            }
            WindowEvent::Paint { size_px, dpi } => {
                state.ctx.dpi = dpi;
                let max_h = monitor_work_area_for_window(host.hwnd())
                    .or_else(primary_work_area)
                    .map(|w| work_area_max_dip(w, dpi, 16.0).height)
                    .unwrap_or(900.0);
                state.ctx.max_work_height_dip = max_h;
                let frame = state.view.build_frame(&state.ctx, max_h);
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
                let content_alpha =
                    transition_content_alpha(transparent, tr.window_alpha, tr.is_exiting);
                let clear = fade_clear_color(
                    host.backdrop_clear_color(&state.ctx.theme),
                    content_alpha,
                );
                let bounds = DipRect::new(
                    0.0,
                    0.0,
                    dpi.px_to_dip_x(size_px.width).max(0.0),
                    dpi.px_to_dip_y(size_px.height).max(0.0),
                );
                let ctx = &state.ctx;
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
                        preysense_ui::controls::inputs::begin_caret_blink_frame();
                        let sb_expand = scrollbar_expand_value(
                            &state.motion,
                            SHARED_SCROLLBAR_NODE_ID,
                            state.scrollbar_hovered,
                        );
                        begin_scrollbar_frame(sb_expand);
                        let _motion_scope =
                            preysense_ui::motion::enter_draw_motion_scope(&mut state.motion);
                        let res = state.view.paint(canvas, &frame, ctx);
                        drop(_motion_scope);
                        sb_track = take_scrollbar_track();
                        if has_transform {
                            canvas.pop_transform();
                        }
                        if pushed_opacity {
                            canvas.pop_opacity_layer();
                        }
                        res?;
                        Ok(())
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
                    if ctx.spec.id != WindowSurfaceId::ModeToast {
                        host.set_transition_opacity(tr.window_alpha);
                    }
                } else {
                    host.renderer_mut().release_surface();
                    if !state.paint_retry_pending {
                        state.paint_retry_pending = true;
                        invalidate_all(hwnd);
                    }
                }
                state.surface_active = host.renderer_mut().has_surface();
                if draw_res.is_ok() {
                    state.last_frame = Some(frame);
                    state.caret_blink_deadline =
                        preysense_ui::controls::inputs::next_caret_blink_deadline(Instant::now());
                    if tr.window_alpha >= 0.999 && !state.transition.is_exiting {
                        sync_uia_from_hwnd(host, state);
                    }
                }
                state.sync_motion_timer(host);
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
            WindowEvent::Activated { active: false } => {
                let emitted = state.view.on_focus_lost();
                append_actions(&mut state.actions, emitted);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Activated { active: true } => {}
            WindowEvent::KeyUp { .. } => {}
        }
    }

    fn ime_caret_rect(&self) -> Option<DipRect> {
        let state = self.shared.lock().ok()?;
        state.view.ime_caret_rect(&state.ctx)
    }

    fn is_title_bar_drag_hit(&self, pt: DipPoint) -> bool {
        let Ok(state) = self.shared.try_lock() else {
            return false;
        };
        if state.ctx.spec.id == WindowSurfaceId::ModeToast {
            return false;
        }
        if let Some(frame) = state.last_frame.as_ref() {
            frame.title_bar_rect.contains(pt)
                && !frame
                    .controls
                    .iter()
                    .any(|c| c.is_enabled && !c.is_offscreen && c.rect.contains(pt))
        } else {
            let win_w = state.ctx.spec.width_dip as f32;
            pt.y >= 0.0
                && pt.y < SpacingTokens::TITLE_BAR_HEIGHT
                && pt.x >= 0.0
                && pt.x < (win_w - SpacingTokens::CLOSE_BUTTON_WIDTH).max(0.0)
        }
    }
}

pub(crate) fn uia_action_id(action: &UiaAction) -> u64 {
    match action {
        UiaAction::Invoke(id)
        | UiaAction::Toggle(id)
        | UiaAction::Select(id)
        | UiaAction::SetFocus(id)
        | UiaAction::SetRangeValue(id, _)
        | UiaAction::SetValue(id, _) => *id,
    }
}

pub(crate) fn uia_slider_x(
    action: &UiaAction,
    range: UiaRangeState,
    track: DipRect,
) -> Option<f32> {
    let value = match action {
        UiaAction::SetRangeValue(_, value) => *value,
        UiaAction::SetValue(_, text) => text.trim().trim_end_matches('%').trim().parse().ok()?,
        _ => return None,
    };
    let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
    if !value.is_finite() || range.max <= range.min || track.width <= inset * 2.0 {
        return None;
    }
    let ratio = ((value - range.min) / (range.max - range.min)).clamp(0.0, 1.0);
    Some(track.x + inset + ratio as f32 * (track.width - inset * 2.0))
}

pub(crate) fn restore_uia_focus(store: &mut UiaTreeStore, focus: Option<u64>) {
    if let Some(mut node) = focus
        .and_then(|id| store.get(id))
        .filter(|node| node.is_enabled && !node.is_offscreen && node.is_keyboard_focusable)
        .cloned()
    {
        node.has_keyboard_focus = true;
        store.set_focus(Some(node.id));
        store.upsert(node);
    }
}

/// Computes the Direct2D content opacity used during exit transitions when a DWM
/// material (GlassAcrylic) suppresses `WS_EX_LAYERED` window alpha.
/// Entrance keeps `1.0` so startup Frame 0 never allocates an offscreen software D2D layer.
pub(crate) fn transition_content_alpha(
    transparent: bool,
    window_alpha: f32,
    is_exiting: bool,
) -> f32 {
    if transparent && is_exiting && window_alpha < 0.999 {
        window_alpha.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Scales the Direct2D clear color's alpha by `content_alpha` so the tinted Glass shell
/// fades cleanly alongside its contents during show/hide transitions.
pub(crate) fn fade_clear_color(clear: Rgba, content_alpha: f32) -> Rgba {
    if content_alpha < 0.999 {
        clear.with_alpha((f32::from(clear.a) * content_alpha.clamp(0.0, 1.0)).round() as u8)
    } else {
        clear
    }
}

fn compute_uia_digest(
    frame: &ViewFrame,
    spec: &WindowSurfaceSpec,
    origin: PxPoint,
    dpi: DpiScale,
    focus: Option<u64>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    spec.automation_id.hash(&mut h);
    origin.x.hash(&mut h);
    origin.y.hash(&mut h);
    dpi.dpi_x.hash(&mut h);
    dpi.dpi_y.hash(&mut h);
    focus.hash(&mut h);
    frame.window_size.width.to_bits().hash(&mut h);
    frame.window_size.height.to_bits().hash(&mut h);
    frame.uia_root_name.hash(&mut h);
    frame.controls.len().hash(&mut h);
    for c in &frame.controls {
        c.id.hash(&mut h);
        c.automation_id.hash(&mut h);
        c.name.hash(&mut h);
        c.help_text.hash(&mut h);
        (c.kind as u8).hash(&mut h);
        c.rect.x.to_bits().hash(&mut h);
        c.rect.y.to_bits().hash(&mut h);
        c.rect.width.to_bits().hash(&mut h);
        c.rect.height.to_bits().hash(&mut h);
        c.is_enabled.hash(&mut h);
        c.is_offscreen.hash(&mut h);
        c.is_keyboard_focusable.hash(&mut h);
        c.has_keyboard_focus.hash(&mut h);
        c.value.hash(&mut h);
        c.is_read_only.hash(&mut h);
        c.toggle_state.hash(&mut h);
        c.is_selected.hash(&mut h);
        if let Some(r) = c.range_value {
            r.value.to_bits().hash(&mut h);
            r.min.to_bits().hash(&mut h);
            r.max.to_bits().hash(&mut h);
            r.small_change.to_bits().hash(&mut h);
            r.large_change.to_bits().hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
    }
    h.finish()
}

fn sync_uia_from_hwnd<V: NativeView + ?Sized>(host: &WindowHost, state: &SharedViewState<V>) {
    let Some(frame) = state.last_frame.as_ref() else {
        return;
    };
    let mut rect = RECT::default();
    let origin = if !host.hwnd().is_invalid()
        // SAFETY: Queries screen origin of owned live HWND.
        && unsafe { GetWindowRect(host.hwnd(), &mut rect).is_ok() }
    {
        PxPoint {
            x: rect.left,
            y: rect.top,
        }
    } else {
        PxPoint { x: 0, y: 0 }
    };
    let digest = compute_uia_digest(frame, state.ctx.spec, origin, state.ctx.dpi, state.uia_focus);
    if state.last_uia_digest.get() == Some(digest) {
        return;
    }
    if let Ok(mut store) = host.uia_store().lock() {
        frame.sync_uia_store(&mut store, state.ctx.spec, origin, state.ctx.dpi);
        restore_uia_focus(&mut store, state.uia_focus);
        state.last_uia_digest.set(Some(digest));
    }
}

/// Lazy native Win32 window wrapper: creates NO HWND, NO D2D surface, and NO
/// DirectWrite factory until `show()` is called, and releases all GPU/D2D
/// surfaces immediately when `hide()` or `close()` runs.
pub struct NativeViewWindow<V: NativeView> {
    shared: Arc<Mutex<SharedViewState<V>>>,
    hwnd: Option<HWND>,
}

impl<V: NativeView> core::fmt::Debug for NativeViewWindow<V> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NativeViewWindow")
            .field("visible", &self.is_visible())
            .field("has_hwnd", &self.hwnd.is_some())
            .field("has_graphics_surface", &self.has_graphics_surface())
            .finish()
    }
}

impl<V: NativeView> NativeViewWindow<V> {
    /// Constructs a dormant window wrapper with ZERO Win32 HWND or GPU allocations.
    pub fn new(view: V, ctx: ViewContext) -> Self {
        let allowed = animations_allowed_for(ctx.reduced_motion);
        Self {
            shared: Arc::new(Mutex::new(SharedViewState {
                view,
                ctx,
                actions: Vec::new(),
                uia_queue: Arc::new(Mutex::new(Vec::new())),
                uia_handler_bound: false,
                uia_focus: None,
                last_uia_digest: std::cell::Cell::new(None),
                last_frame: None,
                last_auto_pos: None,
                surface_active: false,
                visible: false,
                paint_retry_pending: false,
                motion: MotionEngine::new(allowed),
                transition: WindowTransitionState::identity(NATIVE_TRANSITION_NODE_ID),
                enter_needs_rebase: false,
                pending_close: false,
                theme_dirty: false,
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
        self.shared.lock().ok().is_some_and(|s| s.visible)
    }

    pub fn is_exiting(&self) -> bool {
        self.shared
            .lock()
            .ok()
            .is_some_and(|s| s.transition.is_exiting)
    }

    pub fn has_hwnd(&self) -> bool {
        self.hwnd.is_some_and(|h| !h.is_invalid())
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.hwnd.filter(|h| !h.is_invalid())
    }

    pub fn has_graphics_surface(&self) -> bool {
        self.shared.lock().ok().is_some_and(|s| s.surface_active)
    }

    pub fn with_view<R>(&self, f: impl FnOnce(&V) -> R) -> R {
        let state = self.shared.lock().expect("view state mutex poisoned");
        f(&state.view)
    }

    pub fn with_view_mut<R>(&self, f: impl FnOnce(&mut V) -> R) -> R {
        let (result, motion_action) = {
            let mut state = self.shared.lock().expect("view state mutex poisoned");
            let result = f(&mut state.view);
            let motion_action = if let Some(hwnd) = self.hwnd.filter(|h| !h.is_invalid()) {
                if state.visible || state.transition.is_exiting {
                    let now = Instant::now();
                    match state.next_motion_deadline(now) {
                        Some(dl) => {
                            let wait_ms =
                                dl.saturating_duration_since(now).as_millis().clamp(1, 500) as u32;
                            Some((hwnd, Some(wait_ms)))
                        }
                        None => Some((hwnd, None)),
                    }
                } else {
                    Some((hwnd, None))
                }
            } else {
                None
            };
            (result, motion_action)
        };
        if let Some((hwnd, wait_ms)) = motion_action {
            if let Some(ms) = wait_ms {
                let _ = request_motion_tick_for_hwnd(hwnd, ms);
            } else {
                disarm_motion_timer_for_hwnd(hwnd);
            }
        }
        result
    }

    pub fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            invalidate_all(hwnd);
        }
    }

    /// Resizes content-sized Group-1 windows (e.g., `Battery.Window` when off-UI health
    /// details arrive, or `Diagnostics.Window` when expanders toggle) without stealing focus.
    pub fn sync_height_to_content(&self) {
        self.sync_height_internal(false);
    }

    /// Resizes a content-sized window and recenters it inside its monitor work area
    /// (used for initial population so periodic refreshes never move a user-dragged window).
    pub fn sync_height_to_content_centered(&self) {
        self.sync_height_internal(true);
    }

    fn sync_height_internal(&self, recenter: bool) {
        let Some(hwnd) = self.hwnd.filter(|h| !h.is_invalid()) else {
            return;
        };
        let mut client = RECT::default();
        // SAFETY: Queries actual live client size of our owned HWND so a preceding
        // `WM_PAINT` that cached the new desired `last_frame.window_size` never
        // suppresses `SetWindowPos`.
        let actual_px = unsafe {
            GetClientRect(hwnd, &mut client)
                .ok()
                .map(|()| (client.right - client.left, client.bottom - client.top))
        };
        let work = monitor_work_area_for_window(hwnd).or_else(primary_work_area);
        let (target_px, is_toast, last_auto_pos) = {
            let mut state = match self.shared.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
            let spec = state.ctx.spec;
            if spec.size_policy == crate::window_specs::SizePolicy::FixedViewport {
                return;
            }
            let max_h = work
                .map(|w| work_area_max_dip(w, state.ctx.dpi, 16.0).height)
                .unwrap_or(900.0);
            state.ctx.max_work_height_dip = max_h;
            let frame = state.view.build_frame(&state.ctx, max_h);
            let target = frame.window_size;
            let target_px = state.ctx.dpi.dip_to_px_size(target);
            let (cur_w, cur_h) = actual_px.unwrap_or_else(|| {
                let prev = state
                    .last_frame
                    .as_ref()
                    .map(|f| state.ctx.dpi.dip_to_px_size(f.window_size))
                    .unwrap_or(target_px);
                (prev.width, prev.height)
            });
            state.last_frame = Some(frame);
            if !recenter
                && (target_px.height - cur_h).abs() <= 1
                && (target_px.width - cur_w).abs() <= 1
            {
                return;
            }
            (
                target_px,
                spec.id == WindowSurfaceId::ModeToast,
                state.last_auto_pos,
            )
        };
        let new_auto =
            apply_content_resize_pos(hwnd, target_px, work, last_auto_pos, recenter, is_toast);
        if let Ok(mut state) = self.shared.lock() {
            state.last_auto_pos = new_auto;
        }
        invalidate_all(hwnd);
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        let (hide_now, snap, idle) = {
            let Ok(mut state) = self.shared.lock() else {
                return;
            };
            let state = &mut *state;
            state.ctx.reduced_motion = reduced;
            state.sync_animations_allowed();
            let snap = !state.motion.animations_allowed();
            let hide_now = snap && state.transition.is_exiting;
            if hide_now {
                state.mark_hidden();
                if std::mem::take(&mut state.pending_close) {
                    let id = state.view.surface_id();
                    state.actions.push(ViewAction::CloseWindow(id));
                }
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
                // SAFETY: Immediately hides the owned window and triggers surface release.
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

    pub fn set_context(&self, mut ctx: ViewContext) {
        let reduced = ctx.reduced_motion;
        let (visible, theme_update) = if let Ok(mut state) = self.shared.lock() {
            if self.hwnd.is_some() {
                ctx.dpi = state.ctx.dpi;
                ctx.max_work_height_dip = state.ctx.max_work_height_dip;
            }
            let bg = ctx.theme.window_shell_bg.with_alpha(255);
            let is_light = ctx.theme.is_light;
            let backdrop = ctx.theme.window_backdrop();
            state.ctx = ctx;
            state.theme_dirty = true;
            (state.visible, (bg, is_light, backdrop))
        } else {
            return;
        };
        self.set_reduced_motion(reduced);
        if visible
            && let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            if preysense_ui::window::set_theme_for_hwnd(
                hwnd,
                theme_update.0,
                theme_update.1,
                theme_update.2,
            ) && let Ok(mut state) = self.shared.lock()
            {
                state.theme_dirty = false;
            }
            invalidate_all(hwnd);
        }
    }

    pub fn drain_actions(&self) -> Vec<ViewAction> {
        let Ok(mut state) = self.shared.lock() else {
            return Vec::new();
        };
        let state: &mut SharedViewState<dyn NativeView> = &mut *state;
        state.drain_actions(self.hwnd)
    }

    /// Lazily constructs the native Win32 window (software D2D baseline) and shows it.
    pub fn show(&mut self) -> bool {
        if self.hwnd.is_none() {
            let (config, activates) = {
                let Ok(mut state) = self.shared.lock() else {
                    return false;
                };
                let max_h = primary_work_area()
                    .map(|w| work_area_max_dip(w, state.ctx.dpi, 16.0).height)
                    .unwrap_or(900.0);
                state.ctx.max_work_height_dip = max_h;
                let spec = state.ctx.spec;
                let init_frame = state.view.build_frame(&state.ctx, max_h);
                let cfg = WindowConfig {
                    title: state.view.title(&state.ctx),
                    width_dip: init_frame.window_size.width,
                    height_dip: init_frame.window_size.height,
                    min_width_dip: spec.min_width_dip.unwrap_or(spec.width_dip) as f32,
                    max_width_dip: spec.max_width_dip.unwrap_or(1400) as f32,
                    max_height_dip: spec.max_height_dip.unwrap_or(1200) as f32,
                    backdrop: state.ctx.theme.window_backdrop(),
                    is_light_theme: state.ctx.theme.is_light,
                    solid_background: state.ctx.theme.window_shell_bg.with_alpha(255),
                    show_in_taskbar: spec.show_in_taskbar,
                    topmost: spec.id == WindowSurfaceId::ModeToast,
                };
                state.theme_dirty = false;
                state.last_frame = Some(init_frame);
                (cfg, spec.activates_on_show)
            };
            let handler = Box::new(NativeViewHandler {
                shared: self.shared.clone(),
            });
            let Some(hwnd) = create_window(config, RendererBackendMode::Software, handler) else {
                return false;
            };
            if let Some(work) = monitor_work_area_for_window(hwnd).or_else(primary_work_area)
                && let Ok(mut state) = self.shared.lock()
            {
                let is_toast = state.ctx.spec.id == WindowSurfaceId::ModeToast;
                let live_dpi = dpi_for_window(hwnd);
                let max_h = work_area_max_dip(work, live_dpi, 16.0).height;
                let reuse_init = state.ctx.dpi == live_dpi
                    && (state.ctx.max_work_height_dip - max_h).abs() <= 0.5
                    && state.last_frame.is_some();
                state.ctx.dpi = live_dpi;
                state.ctx.max_work_height_dip = max_h;
                let px = if reuse_init {
                    live_dpi.dip_to_px_size(state.last_frame.as_ref().unwrap().window_size)
                } else {
                    let frame = state.view.build_frame(&state.ctx, max_h);
                    let px = live_dpi.dip_to_px_size(frame.window_size);
                    state.last_frame = Some(frame);
                    px
                };
                let pos = if is_toast {
                    crate::views::ModeToastView::bottom_center_position_px(px, work)
                } else {
                    center_in_work_area(px, work)
                };
                state.last_auto_pos = (!is_toast).then_some((pos.x, pos.y));
                drop(state);
                // SAFETY: Positions owned window centered inside clamped monitor work area.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        pos.x,
                        pos.y,
                        px.width.max(1),
                        px.height.max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            let (is_toast, start_alpha, needs_tick) = self
                .shared
                .lock()
                .ok()
                .map(|mut state| {
                    let is_toast = state.ctx.spec.id == WindowSurfaceId::ModeToast;
                    let needs_tick = state.prepare_show(Instant::now());
                    (is_toast, state.transition.window_alpha, needs_tick)
                })
                .unwrap_or((false, 1.0, false));
            if !is_toast {
                set_transition_opacity_for_hwnd(hwnd, start_alpha);
            }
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
            // Paint the first frame immediately instead of waiting for post-show startup work.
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
            let already_open = self
                .shared
                .lock()
                .ok()
                .filter(|state| state.visible && !state.transition.is_exiting && !state.theme_dirty)
                .map(|state| state.ctx.spec.activates_on_show);
            if let Some(activates) = already_open {
                if activates {
                    bring_window_to_foreground(hwnd);
                }
                return true;
            }
            let (theme_update, activates, is_toast, start_alpha, needs_tick, reshow_pos) = {
                let Ok(mut state) = self.shared.lock() else {
                    return false;
                };
                let theme_update = std::mem::take(&mut state.theme_dirty).then(|| {
                    (
                        state.ctx.theme.window_shell_bg.with_alpha(255),
                        state.ctx.theme.is_light,
                        state.ctx.theme.window_backdrop(),
                    )
                });
                let spec_id = state.ctx.spec.id;
                let is_toast = spec_id == WindowSurfaceId::ModeToast;
                let was_visible = state.visible;
                let work = if spec_id == WindowSurfaceId::Dashboard && !was_visible {
                    pointer_or_primary_work_area()
                } else {
                    monitor_work_area_for_window(hwnd).or_else(primary_work_area)
                };
                let dpi = dpi_for_window(hwnd);
                state.ctx.dpi = dpi;
                let reshow_pos = if let Some(w) = work {
                    let max_h = work_area_max_dip(w, dpi, 16.0).height;
                    state.ctx.max_work_height_dip = max_h;
                    let frame = state.view.build_frame(&state.ctx, max_h);
                    let px = dpi.dip_to_px_size(frame.window_size);
                    state.last_frame = Some(frame);
                    Some((
                        px,
                        w,
                        state.last_auto_pos,
                        spec_id == WindowSurfaceId::Dashboard && !was_visible,
                    ))
                } else {
                    None
                };
                let needs_tick = state.prepare_show(Instant::now());
                (
                    theme_update,
                    state.ctx.spec.activates_on_show,
                    is_toast,
                    state.transition.window_alpha,
                    needs_tick,
                    reshow_pos,
                )
            };
            if let Some((bg, is_light, backdrop)) = theme_update {
                set_theme_for_hwnd(hwnd, bg, is_light, backdrop);
            }
            if let Some((px, w, last_auto_pos, force_recenter)) = reshow_pos {
                let new_auto =
                    apply_content_resize_pos(hwnd, px, Some(w), last_auto_pos, force_recenter, is_toast);
                if let Ok(mut state) = self.shared.lock() {
                    state.last_auto_pos = new_auto;
                }
            }
            if !is_toast {
                set_transition_opacity_for_hwnd(hwnd, start_alpha);
            }
            if activates {
                bring_window_to_foreground(hwnd);
            } else {
                // SAFETY: Re-shows owned window without activating foreground focus.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            invalidate_all(hwnd);
            // Paint the cached frame immediately on re-show instead of waiting for
            // post-show hardware/mode sync work.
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
    /// GPU/Direct2D surfaces once exit completes (or immediately under reduced motion).
    pub fn hide(&mut self) {
        let hwnd_opt = self.hwnd.filter(|h| !h.is_invalid());
        let minimized = hwnd_opt.is_some_and(is_window_minimized);
        let animate = self
            .shared
            .lock()
            .ok()
            .is_some_and(|mut s| s.request_hide(hwnd_opt.is_some(), minimized, Instant::now()));
        if let Some(hwnd) = hwnd_opt {
            if animate {
                invalidate_all(hwnd);
                let _ = request_motion_tick_for_hwnd(hwnd, 16);
            } else {
                disarm_motion_timer_for_hwnd(hwnd);
                // SAFETY: `SW_HIDE` triggers `WM_SHOWWINDOW(false)` which releases D2D surfaces.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }

    /// Immediately cancels any transition, destroys the native window handle, and releases
    /// all graphics/DWrite resources.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take()
            && !hwnd.is_invalid()
        {
            disarm_motion_timer_for_hwnd(hwnd);
            // SAFETY: Destroys owned window handle; `WM_NCDESTROY` frees all D2D resources.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        if let Ok(mut state) = self.shared.lock() {
            let state = &mut *state;
            state.pending_close = false;
            state.last_frame = None;
            state.uia_handler_bound = false;
            state.uia_queue = Arc::new(Mutex::new(Vec::new()));
            state.mark_hidden();
        }
    }
}

impl<V: NativeView> Drop for NativeViewWindow<V> {
    fn drop(&mut self) {
        self.close();
    }
}

// ============================================================================
// Shared Drawing & Layout Helpers
// ============================================================================

/// Returns all 7 locales with native autonyms matching `LocalizationService`.
pub fn all_locale_autonyms() -> Vec<String> {
    Locale::ALL
        .iter()
        .map(|l| l.display_name().to_string())
        .collect()
}

/// Maps `PowerMode` to its canonical Lucide icon key.
pub const fn power_mode_icon(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Eco => "Lucide.Leaf",
        PowerMode::Quiet => "Lucide.Wind",
        PowerMode::Balanced => "Lucide.Scale",
        PowerMode::Performance => "Lucide.Gauge",
        PowerMode::Turbo => "Lucide.Zap",
    }
}

/// Maps `PowerMode` to its canonical localized label key.
pub const fn power_mode_label_key(mode: PowerMode) -> StringKey {
    match mode {
        PowerMode::Eco => StringKey::Eco,
        PowerMode::Quiet => StringKey::Quiet,
        PowerMode::Balanced => StringKey::Balanced,
        PowerMode::Performance => StringKey::Performance,
        PowerMode::Turbo => StringKey::Turbo,
    }
}

/// Maps `GpuModeTile` to its canonical Lucide icon key.
pub const fn gpu_tile_icon(tile: GpuModeTile) -> &'static str {
    match tile {
        GpuModeTile::Auto => "Lucide.WandSparkles",
        GpuModeTile::Optimus => "Mode.OptimusGpu",
        GpuModeTile::Dgpu => "Lucide.Gamepad2",
        GpuModeTile::IgpuOnly => "Lucide.Cpu",
        GpuModeTile::DgpuOnly => "Lucide.CircuitBoard",
    }
}

/// Maps `GpuModeTile` to its canonical localized label key.
pub const fn gpu_tile_label_key(tile: GpuModeTile) -> StringKey {
    match tile {
        GpuModeTile::Auto => StringKey::Auto,
        GpuModeTile::Optimus => StringKey::Optimus,
        GpuModeTile::Dgpu => StringKey::Advanced_Optimus,
        GpuModeTile::IgpuOnly => StringKey::iGPU_Only,
        GpuModeTile::DgpuOnly => StringKey::dGPU_Only,
    }
}

/// Draws the standard `WindowTitleBar` with top-right `X` (never footer Close).
pub fn draw_title_bar(
    canvas: &mut Canvas<'_>,
    bar_rect: DipRect,
    title: &str,
    subtitle: &str,
    close_state: InteractionState,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let tb = WindowTitleBar {
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        close_state,
        close_automation_id: "BtnClose".to_string(),
    };
    tb.draw(canvas, bar_rect, &ctx.theme, ctx.locale.code())
}

/// Standard inset header hit/hover band rect for collapsible section cards.
pub fn expander_header_band_rect(card_rect: DipRect) -> DipRect {
    DipRect::new(
        card_rect.x + 6.0,
        card_rect.y + 4.0,
        (card_rect.width - 12.0).max(0.0),
        38.0,
    )
}

/// Draws a standard section header with optional muted icon and optional right telemetry pill.
pub fn draw_section_header(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    icon_key: Option<&'static str>,
    title: &str,
    pill_text: Option<&str>,
    pill_color: Option<Rgba>,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let mut x = rect.x;
    if let Some(key) = icon_key {
        let ir = DipRect::new(x, rect.center_y() - 7.0, 14.0, 14.0);
        ThemedIcon::stroke(key).draw(canvas, ir, ctx.theme.text_muted)?;
        x += 20.0;
    }
    let pill_w = if let Some(text) = pill_text {
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true);
        let m = canvas
            .text_cache_mut()
            .measure_text(text, &fmt, rect.width * 0.65, 24.0, None)?;
        (m.width + 16.0).min(rect.width * 0.68)
    } else {
        0.0
    };
    let title_w = (rect.right() - x - if pill_w > 0.0 { pill_w + 8.0 } else { 0.0 }).max(0.0);
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_SECTION,
        TextWeight::SemiBold,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    canvas.draw_text(
        title,
        DipRect::new(x, rect.y, title_w, rect.height),
        &fmt,
        ctx.theme.text_primary,
        None,
    )?;
    if let Some(text) = pill_text {
        let pill_rect = DipRect::new(rect.right() - pill_w, rect.center_y() - 11.0, pill_w, 22.0);
        draw_telemetry_pill(canvas, pill_rect, text, pill_color, ctx)?;
    }
    Ok(())
}

/// Draws a quiet elevated telemetry pill (`DashboardTelemetryPillStyle`).
pub fn draw_telemetry_pill(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    text: &str,
    fg_override: Option<Rgba>,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    draw_telemetry_pill_with_bg(
        canvas,
        rect,
        text,
        fg_override,
        ctx.theme.elevated_card_bg,
        ctx,
    )
}

/// Draws a telemetry pill with an explicit background color (e.g. when its parent card is hovered).
pub fn draw_telemetry_pill_with_bg(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    text: &str,
    fg_override: Option<Rgba>,
    bg: Rgba,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, RadiiTokens::TELEMETRY_PILL, bg)?;
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Medium,
        ctx.locale.code(),
    )
    .with_tabular(true)
    .with_align(TextAlign::Center, VerticalAlign::Center)
    .with_ellipsis(true);
    canvas.draw_text(
        text,
        DipRect::new(
            rect.x + 6.0,
            rect.y,
            (rect.width - 12.0).max(0.0),
            rect.height,
        ),
        &fmt,
        fg_override.unwrap_or(ctx.theme.text_primary),
        None,
    )
}

/// Draws a 3-state capability badge (`Available` / `Unavailable` / `TemporarilyInaccessible`).
pub fn draw_capability_badge(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    state: RuntimeCapabilityState,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let (bg, fg, label) = match state {
        RuntimeCapabilityState::Available => (
            ctx.theme.success_surface,
            ctx.theme.success_text,
            ctx.tr(StringKey::Diag_Supported),
        ),
        RuntimeCapabilityState::Unavailable => (
            ctx.theme.elevated_card_bg,
            ctx.theme.text_muted,
            ctx.tr(StringKey::Diag_Unsupported),
        ),
        RuntimeCapabilityState::TemporarilyInaccessible => (
            ctx.theme.warning_surface_subtle,
            ctx.theme.warning_text,
            ctx.tr(StringKey::Diag_Unavailable),
        ),
    };
    canvas.fill_rounded_rect(rect, RadiiTokens::TELEMETRY_PILL, bg)?;
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CHART_LABEL,
        TextWeight::SemiBold,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Center, VerticalAlign::Center)
    .with_ellipsis(true);
    canvas.draw_text(label, rect, &fmt, fg, None)
}

/// Draws a quiet auto-scrollbar centered inside the 14 DIP right gutter between
/// cards and the window edge when content overflows.
pub(super) fn scrollbar_track(viewport: DipRect) -> DipRect {
    DipRect::new(
        viewport.right() - 11.0,
        viewport.y + 4.0,
        8.0,
        (viewport.height - 8.0).max(0.0),
    )
}

pub(crate) const SHARED_SCROLLBAR_NODE_ID: u64 = 0xFFFF_FFFE_0000_0003;

std::thread_local! {
    static ACTIVE_SCROLLBAR_EXPAND: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
    static DRAWN_SCROLLBAR_TRACK: std::cell::Cell<Option<DipRect>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn begin_scrollbar_frame(expand: f32) {
    ACTIVE_SCROLLBAR_EXPAND.with(|s| s.set(expand.clamp(0.0, 1.0)));
    DRAWN_SCROLLBAR_TRACK.with(|s| s.set(None));
}

pub(crate) fn active_scrollbar_expand() -> f32 {
    ACTIVE_SCROLLBAR_EXPAND.with(std::cell::Cell::get)
}

pub(crate) fn record_scrollbar_track(track: DipRect) {
    DRAWN_SCROLLBAR_TRACK.with(|s| s.set(Some(track)));
}

pub(crate) fn take_scrollbar_track() -> Option<DipRect> {
    ACTIVE_SCROLLBAR_EXPAND.with(|s| s.set(0.0));
    DRAWN_SCROLLBAR_TRACK.with(|s| s.replace(None))
}

pub(crate) fn scrollbar_expand_value(motion: &MotionEngine, node_id: u64, hovered: bool) -> f32 {
    let resting = if hovered { 1.0 } else { 0.0 };
    if !motion.animations_allowed() {
        return resting;
    }
    motion
        .current_float(preysense_ui::motion::TrackKey::new(
            node_id,
            preysense_ui::motion::AnimatedProperty::Progress,
        ))
        .unwrap_or(resting)
        .clamp(0.0, 1.0)
}

pub fn draw_scrollbar_if_needed(
    canvas: &mut Canvas<'_>,
    viewport: DipRect,
    scroll: ScrollViewState,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let track = scrollbar_track(viewport);
    if scroll.max_scroll() > 0.5 {
        record_scrollbar_track(track);
    }
    scroll.draw_scrollbar_with_expand(canvas, track, &ctx.theme, false, active_scrollbar_expand())
}

/// Draws wrapped body/caption text inside `rect`.
pub fn draw_wrapped_text(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    text: &str,
    size_dip: f32,
    weight: TextWeight,
    color: Rgba,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        size_dip,
        weight,
        ctx.locale.code(),
    )
    .with_wrap(true)
    .with_align(TextAlign::Leading, VerticalAlign::Top);
    canvas.draw_text(text, rect, &fmt, color, None)
}

/// Estimates wrapped text height deterministically without requiring DirectWrite factory init
/// (used for headless layout tests and zero-graphics sizing).
pub fn estimate_wrapped_lines(text: &str, width_dip: f32, avg_char_dip: f32) -> usize {
    if text.is_empty() {
        return 1;
    }
    let chars_per_line = (width_dip / avg_char_dip.max(4.0)).floor().max(1.0) as usize;
    let mut lines = 0usize;
    for para in text.split('\n') {
        let weighted_len: usize = para
            .chars()
            .map(|ch| {
                let code = ch as u32;
                if matches!(
                    code,
                    0x1100..=0x115F
                        | 0x2E80..=0xA4CF
                        | 0xAC00..=0xD7A3
                        | 0xF900..=0xFAFF
                        | 0xFE10..=0xFE6F
                        | 0xFF00..=0xFF60
                        | 0xFFE0..=0xFFE6
                        | 0x20000..=0x2FFFD
                ) {
                    2
                } else {
                    1
                }
            })
            .sum();
        lines += weighted_len.max(1).div_ceil(chars_per_line);
    }
    lines.max(1)
}

/// Draws a crisp 1px subtle horizontal separator inside a card.
pub fn draw_separator(
    canvas: &mut Canvas<'_>,
    x: f32,
    y: f32,
    width: f32,
    theme: &ThemeTokens,
) -> Result<(), RenderError> {
    let sy = y.floor() + 0.5;
    canvas.draw_line(
        DipPoint::new(x, sy),
        DipPoint::new(x + width.max(0.0), sy),
        theme.separator,
        1.0,
        false,
    )
}

/// Draws a simple rounded color swatch square with subtle border.
pub fn draw_color_swatch(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    color: Rgba,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    preysense_ui::controls::draw_color_swatch(canvas, rect, color, 3.0, &ctx.theme)
}

/// Helper to create a standard close-button `ControlRecord` matching `WindowTitleBar`.
pub fn title_bar_close_record(id: u64, bar_rect: DipRect, ctx: &ViewContext) -> ControlRecord {
    let close_rect = DipRect::new(
        bar_rect.right() - SpacingTokens::CLOSE_BUTTON_WIDTH,
        bar_rect.y,
        SpacingTokens::CLOSE_BUTTON_WIDTH,
        SpacingTokens::TITLE_BAR_HEIGHT,
    );
    ControlRecord::button(id, "BtnClose", ctx.tr(StringKey::Close), close_rect, true)
}

/// Standard `WindowFooterSurface` geometry at the bottom of a fixed-width view.
pub fn footer_rect_for_window(win_size: DipSize) -> DipRect {
    let m = SpacingTokens::WINDOW_FOOTER_MARGIN;
    let fh = preysense_ui::controls::WindowFooterSurface::desired_height();
    DipRect::new(
        m.left,
        win_size.height - m.bottom - fh,
        (win_size.width - m.horizontal()).max(0.0),
        fh,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_ui::motion::DURATION_WINDOW_EXIT;
    use std::time::Duration;

    struct DummyView;

    impl NativeView for DummyView {
        fn surface_id(&self) -> WindowSurfaceId {
            WindowSurfaceId::Settings
        }
        fn title(&self, _ctx: &ViewContext) -> String {
            "Dummy".into()
        }
        fn build_frame(&self, _ctx: &ViewContext, _max_h: f32) -> ViewFrame {
            ViewFrame::empty(DipSize::new(400.0, 300.0), "Dummy")
        }
        fn paint(
            &self,
            _canvas: &mut Canvas<'_>,
            _frame: &ViewFrame,
            _ctx: &ViewContext,
        ) -> Result<(), RenderError> {
            Ok(())
        }
    }

    #[test]
    fn native_view_state_handles_interruptible_enter_exit_and_reduced_motion() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut state = SharedViewState {
            view: DummyView,
            ctx,
            actions: Vec::new(),
            last_uia_digest: std::cell::Cell::new(None),
            last_frame: None,
            last_auto_pos: None,
            surface_active: true,
            visible: false,
            paint_retry_pending: false,
            motion: MotionEngine::new(true),
            transition: WindowTransitionState::identity(NATIVE_TRANSITION_NODE_ID),
            enter_needs_rebase: false,
            pending_close: false,
            theme_dirty: false,
            caret_blink_deadline: None,
            last_scrollbar_track: None,
            scrollbar_hovered: false,
            ignore_os_reduced_motion: true,
            uia_queue: Arc::new(Mutex::new(Vec::new())),
            uia_handler_bound: false,
            uia_focus: None,
        };
        let t0 = Instant::now();

        // Show starts the fast StrongEaseOut enter transition and requests rebase on first paint.
        assert!(state.prepare_show(t0));
        assert!(state.visible);
        assert!(state.enter_needs_rebase);
        assert_eq!(state.transition.opacity, 1.0);
        assert_eq!(
            state.transition.window_alpha,
            WindowTransitionState::ENTER_START_ALPHA
        );
        assert_eq!(state.transition.scale, WindowTransitionState::ENTER_SCALE);
        assert_eq!(
            state.transition.offset_y,
            WindowTransitionState::ENTER_OFFSET_Y
        );
        assert!(!state.motion.is_idle());

        // Hide starts the 120ms exit transition and clears any pending enter rebase.
        let t1 = t0 + Duration::from_millis(20);
        assert!(state.request_hide(true, false, t1));
        assert!(!state.enter_needs_rebase);
        assert!(!state.visible);
        assert!(state.transition.is_exiting);
        let (changed, exit_done) = state.tick_transition(t1 + Duration::from_millis(40));
        assert!(changed && !exit_done);
        assert!(state.transition.offset_y > 0.0);

        // Re-showing during exit interrupts seamlessly from current state and clears pending close.
        state.pending_close = true;
        let t2 = t1 + Duration::from_millis(40);
        let mid_alpha = state.transition.window_alpha;
        assert!(state.prepare_show(t2));
        assert!(state.visible);
        assert!(!state.transition.is_exiting);
        assert!(!state.enter_needs_rebase);
        assert!(!state.pending_close);
        assert_eq!(state.transition.window_alpha, mid_alpha);
        assert!(
            !state
                .tick_transition(t2 + preysense_ui::motion::DURATION_WINDOW_ENTER)
                .1
        );
        assert!(state.transition.is_identity());
        assert!(state.motion.is_idle());
        assert!(!state.prepare_show(t2 + Duration::from_millis(200)));
        assert!(state.transition.is_identity());

        // Completing exit sets exit_finished after 120ms.
        let t3 = t2 + Duration::from_millis(250);
        assert!(state.request_hide(true, false, t3));
        assert!(!state.tick_transition(t3 + Duration::from_millis(60)).1);
        assert!(state.tick_transition(t3 + DURATION_WINDOW_EXIT).1);
        assert!(state.motion.is_idle());

        // Reduced motion disables deferred hide and snaps immediately.
        state.visible = true;
        state.ctx.reduced_motion = true;
        assert!(!state.request_hide(true, false, t3));
        assert!(!state.visible);
        assert!(!state.transition.is_exiting);
        assert!(state.motion.is_idle());
    }

    #[test]
    fn hotkey_alt_p_reaches_foreground_recording_without_a_hook() {
        use crate::views::HotkeysView;
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            SendMessageW, WM_SYSKEYDOWN,
        };

        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut win = NativeViewWindow::new(HotkeysView::default(), ctx.clone());
        win.hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(NativeViewHandler {
                shared: win.shared.clone(),
            }),
        );
        let hwnd = win.hwnd().unwrap();
        let send = |vk, flags| {
            // SAFETY: Send a key message only to the hidden test window on this thread.
            unsafe { SendMessageW(hwnd, WM_SYSKEYDOWN, Some(WPARAM(vk)), Some(LPARAM(flags))) };
        };
        send(0x50, 1 << 29);
        assert!(win.drain_actions().is_empty());
        win.with_view_mut(|view| {
            let frame = view.build_frame(&ctx, 900.0);
            let rect = frame.find_control("Hotkeys.Global.Dashboard").unwrap().rect;
            let pt = DipPoint::new(rect.center_x(), rect.center_y());
            view.handle_pointer_down(pt, MouseButton::Left, &ctx);
            view.handle_pointer_up(pt, MouseButton::Left, &ctx);
            assert!(view.is_recording());
        });
        send(0x79, 0); // F10 without Alt also uses WM_SYSKEYDOWN.
        assert!(win.with_view(|view| view.is_recording()));
        send(0x50, 1 << 29);
        assert!(matches!(
            win.drain_actions().as_slice(),
            [ViewAction::AssignHotkey { action: HotkeyAction::Dashboard, shortcut }]
                if shortcut.virtual_key == 0x50 && shortcut.modifiers & crate::hotkey_capture::MOD_ALT != 0
        ));
        win.close();
    }

    #[test]
    fn native_view_window_reduced_motion_snaps_and_leaves_no_timer() {
        let mut ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        ctx.reduced_motion = true;
        let mut win = NativeViewWindow::new(DummyView, ctx);
        assert!(win.show());
        let hwnd = win.hwnd().expect("hwnd created");
        assert!(win.is_visible());
        assert!(!win.is_exiting());
        assert!(!preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));

        win.hide();
        assert!(!win.is_visible());
        assert!(!win.is_exiting());
        assert!(!win.has_graphics_surface());
        assert!(!preysense_ui::window::is_motion_timer_armed_for_hwnd(hwnd));
        win.close();
    }

    #[test]
    fn native_view_title_bar_drag_excludes_close_button_body_and_toast() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut frame = ViewFrame::empty(DipSize::new(620.0, 400.0), "Diagnostics");
        frame
            .controls
            .push(title_bar_close_record(1, frame.title_bar_rect, &ctx));
        let handler = NativeViewHandler {
            shared: Arc::new(Mutex::new(SharedViewState {
                view: DummyView,
                ctx,
                actions: Vec::new(),
                last_frame: Some(frame),
                last_auto_pos: None,
                surface_active: false,
                visible: true,
                paint_retry_pending: false,
                motion: MotionEngine::new(false),
                transition: WindowTransitionState::identity(NATIVE_TRANSITION_NODE_ID),
                enter_needs_rebase: false,
                pending_close: false,
                theme_dirty: false,
            caret_blink_deadline: None,
                last_scrollbar_track: None,
                scrollbar_hovered: false,
                ignore_os_reduced_motion: false,
                uia_queue: Arc::new(Mutex::new(Vec::new())),
                uia_handler_bound: false,
                uia_focus: None,
                last_uia_digest: std::cell::Cell::new(None),
            })),
        };
        assert!(handler.is_title_bar_drag_hit(DipPoint::new(100.0, 12.0)));
        assert!(!handler.is_title_bar_drag_hit(DipPoint::new(605.0, 12.0)));
        assert!(!handler.is_title_bar_drag_hit(DipPoint::new(100.0, 80.0)));

        let toast_ctx = ViewContext::new(
            WindowSurfaceId::ModeToast,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let toast_handler = NativeViewHandler {
            shared: Arc::new(Mutex::new(SharedViewState {
                view: DummyView,
                ctx: toast_ctx,
                actions: Vec::new(),
                last_uia_digest: std::cell::Cell::new(None),
                last_frame: None,
                last_auto_pos: None,
                surface_active: false,
                visible: true,
                paint_retry_pending: false,
                motion: MotionEngine::new(false),
                transition: WindowTransitionState::identity(NATIVE_TRANSITION_NODE_ID),
                enter_needs_rebase: false,
                pending_close: false,
                theme_dirty: false,
            caret_blink_deadline: None,
                last_scrollbar_track: None,
                scrollbar_hovered: false,
                ignore_os_reduced_motion: false,
                uia_queue: Arc::new(Mutex::new(Vec::new())),
                uia_handler_bound: false,
                uia_focus: None,
            })),
        };
        assert!(!toast_handler.is_title_bar_drag_hit(DipPoint::new(20.0, 12.0)));
    }

    #[test]
    fn scrollbar_track_is_centered_in_right_gutter_without_touching_card_or_window_edge() {
        let viewport = DipRect::new(0.0, 32.0, 620.0, 400.0);
        let card_right = viewport.right() - 14.0;
        let track = scrollbar_track(viewport);
        assert_eq!(track.width, 8.0);
        assert_eq!(track.center_x(), (card_right + viewport.right()) * 0.5);
        assert!(track.x > card_right);
        assert!(track.right() < viewport.right());
    }

    #[test]
    fn shared_scrollbar_hover_motion_records_track_animates_expand_and_settles_idle() {
        begin_scrollbar_frame(0.0);
        let track = DipRect::new(609.0, 36.0, 8.0, 392.0);
        record_scrollbar_track(track);
        assert_eq!(take_scrollbar_track(), Some(track));
        assert_eq!(take_scrollbar_track(), None);

        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();
        ScrollViewState::sync_scrollbar_expand(&mut motion, SHARED_SCROLLBAR_NODE_ID, true, t0);
        assert!(motion.has_active_for_node(SHARED_SCROLLBAR_NODE_ID));
        let _ = motion.tick(t0 + std::time::Duration::from_millis(60));
        let mid = scrollbar_expand_value(&motion, SHARED_SCROLLBAR_NODE_ID, true);
        assert!(mid > 0.3 && mid < 1.0);
        let _ = motion.tick(t0 + preysense_ui::motion::DURATION_HOVER);
        assert_eq!(scrollbar_expand_value(&motion, SHARED_SCROLLBAR_NODE_ID, true), 1.0);
        assert!(motion.is_idle());

        motion.set_animations_allowed(false);
        ScrollViewState::sync_scrollbar_expand(
            &mut motion,
            SHARED_SCROLLBAR_NODE_ID,
            false,
            t0 + std::time::Duration::from_millis(200),
        );
        assert_eq!(scrollbar_expand_value(&motion, SHARED_SCROLLBAR_NODE_ID, false), 0.0);
        assert!(motion.is_idle());
    }

    #[test]
    fn sync_height_to_content_resizes_hwnd_even_when_last_frame_is_already_new_size() {
        struct GrowableView(Arc<Mutex<f32>>);
        impl NativeView for GrowableView {
            fn surface_id(&self) -> WindowSurfaceId {
                WindowSurfaceId::Diagnostics
            }
            fn title(&self, _ctx: &ViewContext) -> String {
                "Grow".into()
            }
            fn build_frame(&self, _ctx: &ViewContext, _max_h: f32) -> ViewFrame {
                let h = *self.0.lock().unwrap();
                ViewFrame::empty(DipSize::new(620.0, h), "Grow")
            }
            fn paint(
                &self,
                _canvas: &mut Canvas<'_>,
                _frame: &ViewFrame,
                _ctx: &ViewContext,
            ) -> Result<(), RenderError> {
                Ok(())
            }
        }

        let height = Arc::new(Mutex::new(300.0_f32));
        let mut ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        ctx.reduced_motion = true;
        let mut win = NativeViewWindow::new(GrowableView(Arc::clone(&height)), ctx);
        assert!(win.show());
        let hwnd = win.hwnd().expect("hwnd created");

        *height.lock().unwrap() = 460.0;
        // Simulate WM_PAINT having already stored the desired 460 DIP frame before
        // sync_height_to_content() runs.
        {
            let mut st = win.shared.lock().unwrap();
            let frame = st.view.build_frame(&st.ctx, st.ctx.max_work_height_dip);
            st.last_frame = Some(frame);
        }
        win.sync_height_to_content();
        let mut rect = RECT::default();
        // SAFETY: Valid owned HWND.
        assert!(unsafe { GetClientRect(hwnd, &mut rect).is_ok() });
        let dpi = preysense_ui::dpi::dpi_for_window(hwnd);
        let expected_h = dpi.dip_to_px_y(460.0);
        assert!(
            ((rect.bottom - rect.top) - expected_h).abs() <= 2,
            "expected resized height {expected_h}px, got {}px",
            rect.bottom - rect.top
        );
        win.close();
    }

    #[test]
    fn cursor_for_control_maps_buttons_dropdowns_and_edits() {
        assert_eq!(cursor_for_control(UiaControlKind::Button, true), CursorKind::Hand);
        assert_eq!(cursor_for_control(UiaControlKind::ComboBox, true), CursorKind::Hand);
        assert_eq!(cursor_for_control(UiaControlKind::ListItem, true), CursorKind::Hand);
        assert_eq!(cursor_for_control(UiaControlKind::Edit, true), CursorKind::IBeam);
        assert_eq!(cursor_for_control(UiaControlKind::PasswordEdit, true), CursorKind::IBeam);
        assert_eq!(cursor_for_control(UiaControlKind::Text, true), CursorKind::Arrow);
        assert_eq!(cursor_for_control(UiaControlKind::Group, true), CursorKind::Arrow);
        assert_eq!(cursor_for_control(UiaControlKind::Button, false), CursorKind::Arrow);
        assert_eq!(cursor_for_control(UiaControlKind::ComboBox, false), CursorKind::Arrow);
        assert_eq!(cursor_for_control(UiaControlKind::Edit, false), CursorKind::Arrow);
    }

    #[test]
    fn glass_transition_fades_content_and_clear_color_without_affecting_solid() {
        let base_clear = Rgba::from_rgba(0x14, 0x14, 0x18, 0xA0);
        // Solid windows keep full D2D content opacity (WS_EX_LAYERED handles window fade).
        assert_eq!(transition_content_alpha(false, 0.4, true), 1.0);
        assert_eq!(fade_clear_color(base_clear, 1.0), base_clear);
        // Entrance on Glass/Acrylic stays opaque so startup never allocates an offscreen layer.
        assert_eq!(transition_content_alpha(true, 0.35, false), 1.0);
        // Exit on Glass/Acrylic skips WS_EX_LAYERED, so content and clear tint fade via D2D.
        assert!((transition_content_alpha(true, 0.5, true) - 0.5).abs() < 0.001);
        assert_eq!(fade_clear_color(base_clear, 0.5).a, 0x50);
        assert_eq!(transition_content_alpha(true, 0.0, true), 0.0);
        assert_eq!(fade_clear_color(base_clear, 0.0).a, 0);
        assert_eq!(transition_content_alpha(true, 1.0, true), 1.0);
    }
}
