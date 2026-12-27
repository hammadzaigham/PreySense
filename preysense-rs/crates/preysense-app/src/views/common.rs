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
use preysense_platform::windows::Win32::Foundation::{HWND, RECT};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetWindowRect};
use preysense_ui::controls::{InteractionState, ScrollViewState, ThemedIcon, WindowTitleBar};
use preysense_ui::dpi::{
    DipPoint, DipRect, DipSize, DpiScale, PxPoint, PxRect, center_in_work_area,
    monitor_work_area_for_window, primary_work_area, work_area_max_dip,
};
use preysense_ui::layout::LayoutTree;
use preysense_ui::renderer::{
    Canvas, RenderError, RendererBackendMode, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
    invalidate_all,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaNodeSnapshot, UiaRangeState, UiaTreeStore};
use preysense_ui::window::{
    BackdropMode, MouseButton, WindowConfig, WindowEvent, WindowEventHandler, WindowHost,
    create_window,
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
    KeepRefreshRate,
    RevertRefreshRate,

    // Settings
    SetRunOnStartup(bool),
    SetStartMinimized(bool),
    SetMinimizeToTrayOnClose(bool),
    SetUpdateCheckFrequency(UpdateCheckFrequency),
    SetAutoRefreshOnAc(Option<u32>),
    SetAutoRefreshOnBattery(Option<u32>),
    SetBatteryChargeLimit(bool),
    SetLcdOverdrive(bool),
    SetUsbChargingCutoff(u8),
    SetAcDefaultMode(PowerMode),
    SetBatteryDefaultMode(PowerMode),
    SetDebugLogging(bool),
    ExportConfigV4,
    ResetConfigToDefaults,
    CheckForUpdates,

    // Personalization
    SetLanguage(Locale),
    SetTemperatureUnit(TemperatureUnit),
    SetApplicationTheme(ApplicationTheme),
    SetBackdropMode(BackdropMode),
    SetReducedMotion(bool),
    SetGlassAccentHex(String),
    SetBootAnimationAndSound(bool),
    ChooseCustomBootLogo,
    RestoreCustomBootLogo,
    OpenCustomThemeEditor,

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
    RefreshBattery,

    // Diagnostics
    RefreshDiagnostics,
    GenerateDiagnosticsReport,
    CopySanitizedDiagnosticsReport,
    ExportSanitizedDiagnosticsReport,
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
    pub glass_supported: bool,
    pub reduced_motion: bool,
    pub app_version: &'static str,
    pub max_work_height_dip: f32,
}

impl ViewContext {
    pub fn new(surface: WindowSurfaceId, theme: ThemeTokens, locale: Locale) -> Self {
        let glass_supported = theme.is_glass_active;
        Self {
            theme,
            locale,
            dpi: DpiScale::STANDARD,
            spec: spec_for(surface),
            glass_supported,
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

    pub fn backdrop_mode(&self) -> BackdropMode {
        if self.theme.is_glass_active && self.glass_supported {
            BackdropMode::GlassAcrylic
        } else {
            BackdropMode::Solid
        }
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
    fn handle_text_char(&mut self, _ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }
    fn handle_ime_composition(
        &mut self,
        _text: &str,
        _committed: bool,
        _ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        Vec::new()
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
}

/// Shared adapter binding a `NativeView` into `preysense_ui::window::WindowHost`.
struct NativeViewHandler<V: NativeView> {
    shared: Arc<Mutex<SharedViewState<V>>>,
}

struct SharedViewState<V: NativeView> {
    view: V,
    ctx: ViewContext,
    actions: Vec<ViewAction>,
    last_frame: Option<ViewFrame>,
    surface_active: bool,
    visible: bool,
}

impl<V: NativeView> WindowEventHandler for NativeViewHandler<V> {
    fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent) {
        let Ok(mut state) = self.shared.lock() else {
            return;
        };
        match event {
            WindowEvent::Created { dpi } => {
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
                sync_uia_from_hwnd(host, &state);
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
                sync_uia_from_hwnd(host, &state);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Resized { .. } => {
                sync_uia_from_hwnd(host, &state);
            }
            WindowEvent::CloseRequested => {
                let id = state.view.surface_id();
                state.actions.push(ViewAction::CloseWindow(id));
                state.surface_active = false;
                state.visible = false;
                host.hide_and_release_surfaces();
            }
            WindowEvent::PointerMove { pt } => {
                let ctx = state.ctx.clone();
                if state.view.handle_pointer_move(pt, &ctx) {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::PointerDown { pt, button, .. } => {
                let ctx = state.ctx.clone();
                let emitted = state.view.handle_pointer_down(pt, button, &ctx);
                let repaint = !emitted.is_empty();
                state.actions.extend(emitted);
                if repaint {
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::PointerUp { pt, button } => {
                let ctx = state.ctx.clone();
                let emitted = state.view.handle_pointer_up(pt, button, &ctx);
                let repaint = !emitted.is_empty();
                state.actions.extend(emitted);
                if repaint {
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::MouseWheel { pt, delta_notches } => {
                let ctx = state.ctx.clone();
                if state.view.handle_mouse_wheel(pt, delta_notches, &ctx) {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::KeyDown { vk, .. } => {
                let ctx = state.ctx.clone();
                let emitted = state.view.handle_key_down(vk, &ctx);
                let repaint = !emitted.is_empty();
                state.actions.extend(emitted);
                if repaint {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::TextChar { ch } => {
                let ctx = state.ctx.clone();
                let emitted = state.view.handle_text_char(ch, &ctx);
                let repaint = !emitted.is_empty();
                state.actions.extend(emitted);
                if repaint {
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::ImeComposition { text, committed } => {
                let ctx = state.ctx.clone();
                let emitted = state.view.handle_ime_composition(&text, committed, &ctx);
                state.actions.extend(emitted);
                invalidate_all(host.hwnd());
            }
            WindowEvent::ImeEnd => {
                let ctx = state.ctx.clone();
                let _ = state.view.handle_ime_composition("", true, &ctx);
                invalidate_all(host.hwnd());
            }
            WindowEvent::MotionTick => {
                let emitted = state.view.poll_pending(Instant::now());
                let had_emitted = !emitted.is_empty();
                state.actions.extend(emitted);
                if let Some(deadline) = state.view.next_deadline() {
                    let wait_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .clamp(16, 500) as u32;
                    host.arm_motion_timer(wait_ms);
                } else {
                    host.disarm_motion_timer();
                }
                if had_emitted {
                    invalidate_all(host.hwnd());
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
                let backdrop = state.ctx.backdrop_mode();
                let transparent = backdrop != BackdropMode::Solid;
                let clear = if transparent {
                    state.ctx.theme.window_shell_bg
                } else {
                    state.ctx.theme.window_shell_bg.with_alpha(255)
                };
                let ctx_clone = state.ctx.clone();
                let hwnd = host.hwnd();
                let draw_res = host.renderer_mut().render_frame(
                    hwnd,
                    size_px,
                    dpi,
                    transparent,
                    clear,
                    |canvas| state.view.paint(canvas, &frame, &ctx_clone),
                );
                state.surface_active = host.renderer_mut().has_surface();
                if draw_res.is_ok() {
                    state.last_frame = Some(frame);
                    sync_uia_from_hwnd(host, &state);
                }
                if let Some(deadline) = state.view.next_deadline() {
                    let wait_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .clamp(16, 500) as u32;
                    host.arm_motion_timer(wait_ms);
                } else {
                    host.disarm_motion_timer();
                }
            }
            WindowEvent::ThemeChanged => {
                invalidate_all(host.hwnd());
            }
            WindowEvent::Activated { .. } | WindowEvent::KeyUp { .. } => {}
        }
    }

    fn ime_caret_rect(&self) -> Option<DipRect> {
        let state = self.shared.lock().ok()?;
        state.view.ime_caret_rect(&state.ctx)
    }
}

fn sync_uia_from_hwnd<V: NativeView>(host: &WindowHost, state: &SharedViewState<V>) {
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
    if let Ok(mut store) = host.uia_store().lock() {
        frame.sync_uia_store(&mut store, state.ctx.spec, origin, state.ctx.dpi);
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
        Self {
            shared: Arc::new(Mutex::new(SharedViewState {
                view,
                ctx,
                actions: Vec::new(),
                last_frame: None,
                surface_active: false,
                visible: false,
            })),
            hwnd: None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.shared.lock().ok().is_some_and(|s| s.visible)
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
        let mut state = self.shared.lock().expect("view state mutex poisoned");
        f(&mut state.view)
    }

    pub fn set_context(&self, ctx: ViewContext) {
        if let Ok(mut state) = self.shared.lock() {
            state.ctx = ctx;
        }
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            invalidate_all(hwnd);
        }
    }

    pub fn drain_actions(&self) -> Vec<ViewAction> {
        self.shared
            .lock()
            .ok()
            .map(|mut s| std::mem::take(&mut s.actions))
            .unwrap_or_default()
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
                    backdrop: state.ctx.backdrop_mode(),
                    is_light_theme: state.ctx.theme.is_light,
                    solid_background: state.ctx.theme.window_shell_bg.with_alpha(255),
                    show_in_taskbar: spec.show_in_taskbar,
                    topmost: spec.id == WindowSurfaceId::ModeToast,
                };
                state.last_frame = Some(init_frame);
                (cfg, spec.activates_on_show)
            };
            let handler = Box::new(NativeViewHandler {
                shared: Arc::clone(&self.shared),
            });
            let Some(hwnd) = create_window(config, RendererBackendMode::Software, handler) else {
                return false;
            };
            if let Some(work) = monitor_work_area_for_window(hwnd).or_else(primary_work_area)
                && let Ok(state) = self.shared.lock()
            {
                let px = state.ctx.dpi.dip_to_px_size(
                    state
                        .last_frame
                        .as_ref()
                        .map(|f| f.window_size)
                        .unwrap_or_else(|| {
                            state
                                .view
                                .build_frame(&state.ctx, state.ctx.max_work_height_dip)
                                .window_size
                        }),
                );
                let pos = center_in_work_area(px, work);
                // SAFETY: Positions owned window centered inside clamped monitor work area.
                unsafe {
                    let _ = preysense_platform::windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        hwnd,
                        None,
                        pos.x,
                        pos.y,
                        px.width.max(1),
                        px.height.max(1),
                        preysense_platform::windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                            | preysense_platform::windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                    );
                }
            }
            // SAFETY: Shows window with `SW_SHOW` or `SW_SHOWNOACTIVATE` matching `WindowSurfaceSpec`.
            unsafe {
                let cmd = if activates {
                    preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOW
                } else {
                    preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE
                };
                let _ = preysense_platform::windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd, cmd,
                );
            }
            self.hwnd = Some(hwnd);
            if let Ok(mut state) = self.shared.lock() {
                state.visible = true;
            }
            invalidate_all(hwnd);
            return true;
        }

        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            let activates = self
                .shared
                .lock()
                .ok()
                .is_none_or(|s| s.ctx.spec.activates_on_show);
            // SAFETY: Re-shows existing owned window handle.
            unsafe {
                let cmd = if activates {
                    preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOW
                } else {
                    preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE
                };
                let _ = preysense_platform::windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd, cmd,
                );
            }
            if let Ok(mut state) = self.shared.lock() {
                state.visible = true;
            }
            invalidate_all(hwnd);
            true
        } else {
            false
        }
    }

    /// Hides the window and destroys all GPU/Direct2D surfaces (zero graphics retained).
    pub fn hide(&mut self) {
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            // SAFETY: `SW_HIDE` triggers `WM_SHOWWINDOW(false)` which releases D2D surfaces.
            unsafe {
                let _ = preysense_platform::windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
        if let Ok(mut state) = self.shared.lock() {
            state.surface_active = false;
            state.visible = false;
        }
    }

    /// Destroys the native window handle and releases all graphics/DWrite resources.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take()
            && !hwnd.is_invalid()
        {
            // SAFETY: Destroys owned window handle; `WM_NCDESTROY` frees all D2D resources.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        if let Ok(mut state) = self.shared.lock() {
            state.surface_active = false;
            state.last_frame = None;
            state.visible = false;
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
    canvas.fill_rounded_rect(
        rect,
        RadiiTokens::TELEMETRY_PILL,
        ctx.theme.elevated_card_bg,
    )?;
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
    canvas.fill_rounded_rect(rect, 4.0, bg)?;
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

/// Draws a quiet auto-scrollbar along the right edge of `viewport` when content overflows.
pub fn draw_scrollbar_if_needed(
    canvas: &mut Canvas<'_>,
    viewport: DipRect,
    scroll: ScrollViewState,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    let track = DipRect::new(
        viewport.right() - 8.0,
        viewport.y + 4.0,
        8.0,
        (viewport.height - 8.0).max(0.0),
    );
    scroll.draw_scrollbar(canvas, track, &ctx.theme, false, false)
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
        let count = para.chars().count().max(1);
        lines += count.div_ceil(chars_per_line);
    }
    lines.max(1)
}

/// Draws a simple rounded color swatch square with subtle border.
pub fn draw_color_swatch(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    color: Rgba,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, 3.0, color)?;
    canvas.stroke_rounded_rect(rect, 3.0, ctx.theme.border_main, 1.0)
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
