//! Native Win32 window host with DWM rounded corners/shadows/Glass backdrop
//! (solid fallback on Win10/unsupported), zero-flash `WM_ERASEBKGND`,
//! Per-Monitor V2 `WM_DPICHANGED`, work-area clamping, clipboard, keyboard/mouse/wheel,
//! IMM32/TSF IME composition positioning, `WM_GETOBJECT` UIA routing,
//! demand-driven one-shot animation timer, zero GPU surfaces when hidden, and
//! `catch_unwind` guarding every `wndproc` boundary.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use preysense_platform::windows::Win32::Foundation::{
    COLORREF, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use preysense_platform::windows::Win32::Graphics::Dwm::{
    DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, HDC,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT, ScreenToClient,
};
use preysense_platform::windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use preysense_platform::windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use preysense_platform::windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use preysense_platform::windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId,
};
use preysense_platform::windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use preysense_platform::windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR,
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow,
};
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use preysense_platform::windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETSTATE, ABM_GETTASKBARPOS, ABS_AUTOHIDE,
    APPBARDATA, SHAppBarMessage,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GWLP_USERDATA, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HICON, HTCAPTION, HTCLIENT, HWND_MESSAGE,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM, IMAGE_ICON, IsIconic,
    IsWindowVisible, KillTimer,
    LR_DEFAULTCOLOR,
    LR_SHARED, LWA_ALPHA, LoadCursorW, LoadImageW, MA_NOACTIVATE, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassExW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SPI_SETCLIENTAREAANIMATION, SW_HIDE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, SIZE_MINIMIZED, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE,
    WINDOWPOS, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_DPICHANGED, WM_DWMCOMPOSITIONCHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_GETOBJECT, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_PRINT, WM_PRINTCLIENT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SHOWWINDOW, WM_SIZE,
    WM_SYSKEYDOWN, WM_THEMECHANGED, WM_TIMER,
    WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR, s, w};

use crate::dpi::{
    DipPoint, DipRect, DipSize, DpiScale, PxRect, PxSize, clamp_rect_to_work_area, dpi_for_window,
    monitor_work_area_for_rect,
};
use crate::renderer::{DashboardRenderer, RendererBackendMode};
use crate::theme::{Rgba, ThemeTokens};
use crate::uia::{self, UiaTreeStore};

const WINDOW_CLASS_NAME: PCWSTR = w!("PreySense.NativeWindow");
const MESSAGE_CLASS_NAME: PCWSTR = w!("PreySense.MessageWindow");
const DWM_COLOR_NONE: u32 = 0xFFFF_FFFE;
const CF_UNICODETEXT_FMT: u32 = 13;
const WM_TIMER_MOTION_ID: usize = 0x5053_0001;
// Only the application's message pump opts in. Standalone windows and test
// hosts keep their native WM_TIMER path.
thread_local! {
    static MOTION_WINDOWS: RefCell<Option<Vec<(HWND, Instant)>>> = const { RefCell::new(None) };
}

#[derive(Debug)]
pub struct MotionPump(std::marker::PhantomData<std::rc::Rc<()>>);

impl MotionPump {
    pub fn install() -> Self {
        MOTION_WINDOWS.with_borrow_mut(|windows| {
            assert!(windows.is_none());
            *windows = Some(Vec::new());
        });
        Self(std::marker::PhantomData)
    }

    pub fn deadline(&self) -> Option<Instant> {
        MOTION_WINDOWS.with_borrow(|list| list.as_ref()?.iter().map(|&(_, at)| at).min())
    }

    pub fn dispatch_due(&self, now: Instant) {
        // Release the list borrow before calling a window. It may rearm, close,
        // or cancel another window during dispatch.
        while let Some(hwnd) = MOTION_WINDOWS.with_borrow_mut(|list| {
            let list = list.as_mut()?;
            let index = list.iter().position(|&(_, at)| at <= now)?;
            Some(list.swap_remove(index).0)
        }) {
            // SAFETY: This UI thread owns the window and removes it on WM_DESTROY.
            let _ = unsafe {
                preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    hwnd,
                    WM_TIMER,
                    Some(WPARAM(WM_TIMER_MOTION_ID)),
                    None,
                )
            };
        }
    }
}

impl Drop for MotionPump {
    fn drop(&mut self) {
        MOTION_WINDOWS.with_borrow_mut(|list| *list = None);
    }
}

const WHEEL_DELTA_NOTCH: i32 = 120;
/// Minimum physical-pixel clearance preserved along an auto-hidden taskbar edge so
/// borderless `WS_POPUP` windows never match `rcMonitor` or cover the taskbar trigger strip.
const AUTOHIDE_TASKBAR_MARGIN_PX: i32 = 2;
/// Offscreen DIP point for clearing hover when no drag is active.
const POINTER_LEAVE_SENTINEL: DipPoint = DipPoint::new(-10_000.0, -10_000.0);

/// Shrinks `work` by `AUTOHIDE_TASKBAR_MARGIN_PX` along the auto-hidden taskbar's edge
/// when `work` reaches that monitor boundary (i.e. `rcWork == rcMonitor` on that edge).
pub(crate) fn apply_autohide_taskbar_inset(
    mut work: PxRect,
    monitor: PxRect,
    taskbar_edge: u32,
    taskbar_rect: PxRect,
) -> PxRect {
    let on_this_monitor = taskbar_rect.right > monitor.left
        && taskbar_rect.left < monitor.right
        && taskbar_rect.bottom > monitor.top
        && taskbar_rect.top < monitor.bottom;
    if !on_this_monitor {
        return work;
    }
    match taskbar_edge {
        ABE_BOTTOM if work.bottom >= monitor.bottom => {
            work.bottom = (monitor.bottom - AUTOHIDE_TASKBAR_MARGIN_PX).max(work.top + 1);
        }
        ABE_TOP if work.top <= monitor.top => {
            work.top = (monitor.top + AUTOHIDE_TASKBAR_MARGIN_PX).min(work.bottom - 1);
        }
        ABE_LEFT if work.left <= monitor.left => {
            work.left = (monitor.left + AUTOHIDE_TASKBAR_MARGIN_PX).min(work.right - 1);
        }
        ABE_RIGHT if work.right >= monitor.right => {
            work.right = (monitor.right - AUTOHIDE_TASKBAR_MARGIN_PX).max(work.left + 1);
        }
        _ => {}
    }
    work
}

/// Returns the monitor work area for `proposed`, reserving a 2px strip along the
/// auto-hidden taskbar edge when `ABS_AUTOHIDE` is active so borderless `WS_POPUP`
/// windows never trigger Explorer's fullscreen suppression or block taskbar reveal.
fn effective_work_area_for_rect(proposed: PxRect) -> Option<PxRect> {
    let native = proposed.to_win32();
    // SAFETY: Stack `RECT` and initialized `MONITORINFO` for `MonitorFromRect`/`GetMonitorInfoW`.
    let (work, monitor) = unsafe {
        let mon = MonitorFromRect(&native, MONITOR_DEFAULTTONEAREST);
        if mon.is_invalid() {
            return monitor_work_area_for_rect(proposed);
        }
        let mut info = MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return monitor_work_area_for_rect(proposed);
        }
        (
            PxRect::from_win32(info.rcWork),
            PxRect::from_win32(info.rcMonitor),
        )
    };
    let mut abd = APPBARDATA {
        cbSize: core::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: `abd.cbSize` is initialized to exact struct size for `SHAppBarMessage`.
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) };
    if (state & ABS_AUTOHIDE as usize) == 0 {
        return Some(work);
    }
    // SAFETY: Queries auto-hide taskbar edge and bounding rectangle.
    let got_pos = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) };
    if got_pos == 0 {
        return Some(work);
    }
    Some(apply_autohide_taskbar_inset(
        work,
        monitor,
        abd.uEdge,
        PxRect::from_win32(abd.rc),
    ))
}

static REGISTER_CLASSES: Once = Once::new();

/// Native window backdrop mode (`Solid` or `GlassAcrylic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackdropMode {
    #[default]
    Solid,
    GlassAcrylic,
}

/// Result of attempting to apply native DWM window attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackdropApplyReport {
    pub rounded_corners: bool,
    pub dark_mode: bool,
    pub material_applied: bool,
    pub fell_back_to_solid: bool,
}

/// Native Windows 11 22H2+ check (build >= 22621) for `DWMWA_SYSTEMBACKDROP_TYPE`.
pub fn is_glass_backdrop_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        // Query via `RtlGetVersion` directly from `ntdll.dll` so we never depend on
        // compatibility-shimmed `GetVersionExW`.
        #[repr(C)]
        struct OsVersionInfoW {
            os_version_info_size: u32,
            major_version: u32,
            minor_version: u32,
            build_number: u32,
            platform_id: u32,
            sz_csd_version: [u16; 128],
        }
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> i32;
        }
        let mut info = OsVersionInfoW {
            os_version_info_size: core::mem::size_of::<OsVersionInfoW>() as u32,
            major_version: 0,
            minor_version: 0,
            build_number: 0,
            platform_id: 0,
            sz_csd_version: [0; 128],
        };
        // SAFETY: `info.os_version_info_size` is initialized to the exact struct size.
        let status = unsafe { RtlGetVersion(&mut info) };
        status == 0
            && (info.major_version > 10 || (info.major_version == 10 && info.build_number >= 22621))
    })
}

fn backdrop_margins(mode: BackdropMode) -> MARGINS {
    match mode {
        BackdropMode::Solid => MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 1,
        },
        BackdropMode::GlassAcrylic => MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        },
    }
}

fn dwm_system_backdrop_type(mode: BackdropMode) -> i32 {
    match mode {
        BackdropMode::Solid => DWMSBT_NONE.0,
        BackdropMode::GlassAcrylic => DWMSBT_TRANSIENTWINDOW.0,
    }
}

/// Computes the Direct2D clear color for a window host based on its active DWM backdrop.
/// Centralizes Acrylic tinted clears and solid fallbacks.
pub fn backdrop_clear_color(
    backdrop: BackdropMode,
    theme: &ThemeTokens,
    material_applied: bool,
) -> Rgba {
    if material_applied {
        match backdrop {
            BackdropMode::GlassAcrylic => theme.window_shell_bg,
            BackdropMode::Solid => theme.window_shell_bg.with_alpha(255),
        }
    } else {
        theme.window_shell_bg.with_alpha(255)
    }
}

/// Dark Acrylic tint matching `ThemeTokens` (`#141418`, alpha `0x8C`, ABGR byte order).
const ACRYLIC_DARK_TINT_ABGR: u32 = 0x8C18_1414;
/// Light Acrylic tint matching frosted white (`#F3F3F7`, alpha `0xB8`, ABGR byte order).
const ACRYLIC_LIGHT_TINT_ABGR: u32 = 0xB8F7_F3F3;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

fn set_window_composition_attribute_fn() -> Option<SetWindowCompositionAttributeFn> {
    static FN: OnceLock<Option<SetWindowCompositionAttributeFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        // SAFETY: Looks up `user32!SetWindowCompositionAttribute` dynamically so fallback
        // to official `DWMWA_SYSTEMBACKDROP_TYPE` always works if absent.
        unsafe {
            let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
            let proc = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))?;
            Some(core::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                SetWindowCompositionAttributeFn,
            >(proc))
        }
    })
}

fn set_accent_policy(hwnd: HWND, state: u32, flags: u32, gradient_color: u32) -> bool {
    let Some(f) = set_window_composition_attribute_fn() else {
        return false;
    };
    let mut policy = AccentPolicy {
        accent_state: state,
        accent_flags: flags,
        gradient_color,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: (&mut policy as *mut AccentPolicy).cast(),
        cb_data: core::mem::size_of::<AccentPolicy>(),
    };
    // SAFETY: `hwnd` is a valid live window handle and `data` points to valid stack structs.
    unsafe { f(hwnd, &mut data) != 0 }
}

fn acrylic_tint_abgr(is_light: bool) -> u32 {
    if is_light {
        ACRYLIC_LIGHT_TINT_ABGR
    } else {
        ACRYLIC_DARK_TINT_ABGR
    }
}

/// Applies Win11 rounded corners, immersive dark mode, no border outline,
/// native DWM drop shadow (`DwmExtendFrameIntoClientArea`), and GlassAcrylic
/// backdrop with automatic solid fallback.
/// Uses `WCA_ACCENT_POLICY` (`ACCENT_ENABLE_ACRYLICBLURBEHIND`) for `GlassAcrylic` so
/// inactive/unfocused windows stay blurred simultaneously instead of dropping to flat `#2C2C2C`.
pub fn apply_dwm_attributes(
    hwnd: HWND,
    requested: BackdropMode,
    is_light: bool,
) -> BackdropApplyReport {
    apply_dwm_attributes_inner(hwnd, requested, is_light).0
}

fn apply_dwm_attributes_inner(
    hwnd: HWND,
    requested: BackdropMode,
    is_light: bool,
) -> (BackdropApplyReport, bool) {
    if hwnd.is_invalid() {
        return (
            BackdropApplyReport {
                rounded_corners: false,
                dark_mode: false,
                material_applied: false,
                fell_back_to_solid: requested != BackdropMode::Solid,
            },
            false,
        );
    }
    let can_material = requested != BackdropMode::Solid && is_glass_backdrop_supported();
    let effective = if can_material {
        requested
    } else {
        BackdropMode::Solid
    };

    let dark: i32 = if is_light { 0 } else { 1 };
    // SAFETY: Passing a 4-byte stack `i32` matching `DWMWA_USE_IMMERSIVE_DARK_MODE`.
    let dark_ok = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            core::mem::size_of::<i32>() as u32,
        )
        .is_ok()
    };

    let margins = backdrop_margins(effective);
    // SAFETY: `margins` is a valid stack `MARGINS` struct on a live HWND.
    let frame_ok = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok() };

    let mut accent_acrylic = false;
    let mut backdrop_ok = false;
    if effective == BackdropMode::GlassAcrylic && frame_ok {
        accent_acrylic = set_accent_policy(
            hwnd,
            ACCENT_ENABLE_ACRYLICBLURBEHIND,
            0,
            acrylic_tint_abgr(is_light),
        );
        if accent_acrylic {
            // Clear DWM system backdrop so Win11 doesn't fight `ACCENT_ENABLE_ACRYLICBLURBEHIND`
            // or replace unfocused windows with the flat `#2C2C2C` fallback.
            let none = DWMSBT_NONE.0;
            // SAFETY: Valid stack `i32` for `DWMWA_SYSTEMBACKDROP_TYPE`.
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&none as *const i32).cast(),
                    core::mem::size_of::<i32>() as u32,
                );
            }
            backdrop_ok = true;
        }
    } else {
        let _ = set_accent_policy(hwnd, ACCENT_DISABLED, 0, 0);
    }

    if !accent_acrylic {
        let backdrop_val: i32 = dwm_system_backdrop_type(effective);
        // SAFETY: Passing a 4-byte stack `i32` matching `DWMWA_SYSTEMBACKDROP_TYPE`.
        backdrop_ok = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop_val as *const i32).cast(),
                core::mem::size_of::<i32>() as u32,
            )
            .is_ok()
        };
    }

    let mut fell_back =
        requested != BackdropMode::Solid && (!can_material || !frame_ok || !backdrop_ok);
    if fell_back && effective != BackdropMode::Solid {
        let _ = set_accent_policy(hwnd, ACCENT_DISABLED, 0, 0);
        accent_acrylic = false;
        let none = DWMSBT_NONE.0;
        let solid_margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 1,
        };
        // SAFETY: Reverts DWM material back to solid cleanly on unsupported/failed calls.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&none as *const i32).cast(),
                core::mem::size_of::<i32>() as u32,
            );
            let _ = DwmExtendFrameIntoClientArea(hwnd, &solid_margins);
        }
    } else if requested != BackdropMode::Solid && !can_material {
        fell_back = true;
    }

    let rounded = DWMWCP_ROUND.0;
    // SAFETY: Passing a 4-byte stack `i32` matching `DWMWA_WINDOW_CORNER_PREFERENCE`.
    let corner_ok = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&rounded as *const i32).cast(),
            core::mem::size_of::<i32>() as u32,
        )
        .is_ok()
    };

    let no_border = DWM_COLOR_NONE;
    // SAFETY: Passing a 4-byte stack `u32` matching `DWMWA_BORDER_COLOR`.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&no_border as *const u32).cast(),
            core::mem::size_of::<u32>() as u32,
        )
    };

    // Notify DWM to recompute the non-client backdrop frame immediately on live HWNDs.
    // SAFETY: Owned live window handle; `SWP_FRAMECHANGED` preserves size, position, and Z-order.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }

    (
        BackdropApplyReport {
            rounded_corners: corner_ok,
            dark_mode: dark_ok,
            material_applied: !fell_back && effective != BackdropMode::Solid,
            fell_back_to_solid: fell_back,
        },
        accent_acrylic,
    )
}

/// Configuration for creating a non-resizable borderless PreySense native window.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width_dip: f32,
    pub height_dip: f32,
    pub min_width_dip: f32,
    pub max_width_dip: f32,
    pub max_height_dip: f32,
    pub backdrop: BackdropMode,
    pub is_light_theme: bool,
    pub solid_background: Rgba,
    pub show_in_taskbar: bool,
    pub topmost: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "PreySense".to_string(),
            width_dip: 440.0,
            height_dip: 520.0,
            min_width_dip: 320.0,
            max_width_dip: 1200.0,
            max_height_dip: 1000.0,
            backdrop: BackdropMode::Solid,
            is_light_theme: false,
            solid_background: Rgba::from_rgb(0x18, 0x18, 0x18),
            show_in_taskbar: true,
            topmost: false,
        }
    }
}

/// Normalized input/lifecycle events delivered to a `WindowEventHandler`.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowEvent {
    Created {
        dpi: DpiScale,
    },
    Resized {
        size_px: PxSize,
        dpi: DpiScale,
    },
    DpiChanged {
        dpi: DpiScale,
    },
    Activated {
        active: bool,
    },
    CloseRequested,
    PointerMove {
        pt: DipPoint,
    },
    PointerDown {
        pt: DipPoint,
        button: MouseButton,
        double_click: bool,
    },
    PointerUp {
        pt: DipPoint,
        button: MouseButton,
    },
    /// Capture was lost. Discard the gesture without committing its draft.
    PointerCancelled,
    MouseWheel {
        pt: DipPoint,
        delta_notches: f32,
    },
    KeyDown {
        vk: u16,
        repeat: bool,
    },
    KeyUp {
        vk: u16,
    },
    TextChar {
        ch: char,
    },
    ImeComposition {
        text: String,
        committed: bool,
    },
    ImeEnd,
    MotionTick,
    Paint {
        size_px: PxSize,
        dpi: DpiScale,
    },
    ThemeChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
}

/// Trait implemented by PreySense window controllers.
pub trait WindowEventHandler {
    fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent);

    /// Only shortcut recorders should consume Alt combinations. Otherwise let Windows handle them.
    fn on_alt_key_down(&mut self, _host: &mut WindowHost, _vk: u16) -> bool {
        false
    }

    /// Reports the active text caret/input rectangle (DIPs) for IMM32/TSF IME
    /// composition & candidate window positioning.
    fn ime_caret_rect(&self) -> Option<DipRect> {
        None
    }

    /// Returns `true` when `pt` (client DIPs) lies inside a draggable title-bar
    /// region so `WM_NCHITTEST` returns `HTCAPTION` for native OS window dragging.
    fn is_title_bar_drag_hit(&self, _pt: DipPoint) -> bool {
        false
    }
}

/// Owned native Win32 window state + lazy Direct2D renderer + UIA provider store.
/// Client-area mouse pointer shape managed by `WindowHost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorKind {
    #[default]
    Arrow,
    IBeam,
    Hand,
}

impl CursorKind {
    fn to_win32_id(self) -> PCWSTR {
        match self {
            Self::Arrow => IDC_ARROW,
            Self::IBeam => IDC_IBEAM,
            Self::Hand => IDC_HAND,
        }
    }
}

pub struct WindowHost {
    hwnd: HWND,
    config: WindowConfig,
    dpi: DpiScale,
    renderer: DashboardRenderer,
    uia_store: Arc<Mutex<UiaTreeStore>>,
    motion_deadline: Option<Instant>,
    dwm_applied: bool,
    backdrop_report: BackdropApplyReport,
    accent_acrylic_applied: bool,
    mouse_tracking: bool,
    pointer_captured: bool,
    high_surrogate: Option<u16>,
    transition_layered_applied: bool,
    cursor: CursorKind,
}

impl core::fmt::Debug for WindowHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WindowHost")
            .field("hwnd", &self.hwnd.0)
            .field("dpi", &self.dpi)
            .field("timer_armed", &self.is_timer_armed())
            .field("has_surface", &self.renderer.has_surface())
            .finish()
    }
}

impl WindowHost {
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn dpi(&self) -> DpiScale {
        self.dpi
    }

    pub fn config(&self) -> &WindowConfig {
        &self.config
    }

    pub fn renderer_mut(&mut self) -> &mut DashboardRenderer {
        &mut self.renderer
    }

    pub fn uia_store(&self) -> &Arc<Mutex<UiaTreeStore>> {
        &self.uia_store
    }

    pub fn backdrop_report(&self) -> BackdropApplyReport {
        self.backdrop_report
    }

    /// Returns the Direct2D clear color for this window, avoiding double-tinting when
    /// `ACCENT_ENABLE_ACRYLICBLURBEHIND` already applies the frosted tint in DWM.
    pub fn backdrop_clear_color(&self, theme: &ThemeTokens) -> Rgba {
        if self.accent_acrylic_applied && self.backdrop_report.material_applied {
            Rgba::TRANSPARENT
        } else {
            backdrop_clear_color(
                self.config.backdrop,
                theme,
                self.backdrop_report.material_applied,
            )
        }
    }

    fn apply_backdrop(&mut self, backdrop: BackdropMode, is_light: bool) {
        let (report, accent_acrylic) = apply_dwm_attributes_inner(self.hwnd, backdrop, is_light);
        self.backdrop_report = report;
        self.accent_acrylic_applied = accent_acrylic;
        self.dwm_applied = true;
    }

    pub fn set_theme(&mut self, solid_bg: Rgba, is_light: bool, backdrop: BackdropMode) {
        if self.dwm_applied
            && self.config.solid_background == solid_bg
            && self.config.is_light_theme == is_light
            && self.config.backdrop == backdrop
        {
            return;
        }
        if backdrop != BackdropMode::Solid {
            self.clear_transition_opacity();
        }
        self.config.solid_background = solid_bg;
        self.config.is_light_theme = is_light;
        self.config.backdrop = backdrop;
        self.apply_backdrop(backdrop, is_light);
        crate::renderer::invalidate_all(self.hwnd);
    }

    pub fn client_size_px(&self) -> PxSize {
        let mut rect = RECT::default();
        // SAFETY: `self.hwnd` is a valid live window handle.
        if unsafe { GetClientRect(self.hwnd, &mut rect).is_ok() } {
            PxSize {
                width: (rect.right - rect.left).max(0),
                height: (rect.bottom - rect.top).max(0),
            }
        } else {
            PxSize::default()
        }
    }

    pub fn show(&mut self, activate: bool) {
        if activate {
            bring_window_to_foreground(self.hwnd);
        } else {
            // SAFETY: Shows the owned window without activating foreground focus.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// Switches the client-area pointer shape (`Arrow`, `IBeam`, or `Hand`).
    /// Applies immediately via `SetCursor` when the pointer is already inside the window.
    pub fn set_cursor(&mut self, cursor: CursorKind) {
        if self.cursor == cursor {
            return;
        }
        self.cursor = cursor;
        // SAFETY: Updates the active thread cursor immediately to match the hovered control.
        unsafe {
            if let Ok(hcursor) = LoadCursorW(None, cursor.to_win32_id()) {
                let _ = SetCursor(Some(hcursor));
            }
        }
    }

    /// Switches the client-area pointer between standard arrow and I-beam text cursor.
    /// Applies immediately via `SetCursor` when the pointer is already inside the window.
    pub fn set_text_cursor(&mut self, use_text: bool) {
        self.set_cursor(if use_text {
            CursorKind::IBeam
        } else {
            CursorKind::Arrow
        });
    }

    /// Applies temporary `WS_EX_LAYERED` window alpha strictly during open/close transitions.
    /// Keeps `WS_EX_LAYERED` stable across fade frames on Solid windows and strips it only
    /// after the window is hidden (`hide_and_release_surfaces`) or switches to a DWM material.
    pub fn set_transition_opacity(&mut self, opacity: f32) {
        let clamped = opacity.clamp(0.0, 1.0);
        // Never toggle `WS_EX_LAYERED` on DWM Acrylic windows; Windows re-creates
        // the compositor backdrop surface and flashes opaque during show/hide transitions.
        // The initial alpha is applied before WM_SHOWWINDOW negotiates the backdrop.
        let uses_dwm_material = self.config.backdrop != BackdropMode::Solid
            && (!self.dwm_applied || self.backdrop_report.material_applied);
        if uses_dwm_material || self.hwnd.is_invalid() {
            self.clear_transition_opacity();
            return;
        }
        if clamped >= 0.999 {
            if self.transition_layered_applied {
                // SAFETY: Restores opaque alpha while keeping `WS_EX_LAYERED` stable until hidden.
                unsafe {
                    let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 255, LWA_ALPHA);
                }
            }
            return;
        }
        if !self.transition_layered_applied {
            // SAFETY: Reads extended style of owned live HWND.
            let ex_style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) };
            if (ex_style & WS_EX_LAYERED.0 as isize) != 0 {
                return;
            }
            // SAFETY: Temporarily enables `WS_EX_LAYERED` for the open/close fade.
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as isize);
            }
            // SAFETY: Confirms the OS accepted `WS_EX_LAYERED`.
            let applied = (unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) }
                & WS_EX_LAYERED.0 as isize)
                != 0;
            if !applied {
                return;
            }
            self.transition_layered_applied = true;
        }
        let alpha = (clamped * 255.0).round().clamp(0.0, 255.0) as u8;
        // SAFETY: Applies temporary alpha to our owned layered HWND.
        if unsafe { SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA) }.is_err()
        {
            self.clear_transition_opacity();
        }
    }

    /// Restores full opacity and removes `WS_EX_LAYERED` when owned by transition fade.
    pub fn clear_transition_opacity(&mut self) {
        if !self.transition_layered_applied {
            return;
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Restores opaque alpha and removes temporary `WS_EX_LAYERED`.
            unsafe {
                let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 255, LWA_ALPHA);
                let ex_style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(
                    self.hwnd,
                    GWL_EXSTYLE,
                    ex_style & !(WS_EX_LAYERED.0 as isize),
                );
            }
        }
        self.transition_layered_applied = false;
    }

    /// Hides the window and immediately releases all Direct2D/GPU surfaces so
    /// tray-only mode retains zero graphics allocations.
    pub fn hide_and_release_surfaces(&mut self) {
        // SAFETY: Hides before stripping `WS_EX_LAYERED` so the final frame never flashes opaque.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        // WM_SHOWWINDOW is reentrant when hiding inside the event handler.
        self.release_hidden_state();
    }

    fn release_hidden_state(&mut self) {
        self.mouse_tracking = false;
        self.cursor = CursorKind::Arrow;
        self.high_surrogate = None;
        if std::mem::take(&mut self.pointer_captured) {
            // SAFETY: Only release capture belonging to this HWND.
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        self.disarm_motion_timer();
        self.renderer.release_surface();
        self.clear_transition_opacity();
    }

    pub fn set_size_constraints(
        &mut self,
        min_width_dip: f32,
        max_width_dip: f32,
        max_height_dip: f32,
    ) {
        self.config.min_width_dip = min_width_dip.max(1.0);
        self.config.max_width_dip = max_width_dip.max(self.config.min_width_dip);
        self.config.max_height_dip = max_height_dip.max(1.0);
    }

    pub fn set_size_dip(&mut self, size: DipSize) {
        let px = self.dpi.dip_to_px_size(size);
        // SAFETY: Updates size of owned window without moving or changing Z-order.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                px.width.max(1),
                px.height.max(1),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_position_and_size_px(&mut self, rect: PxRect, show: bool) {
        let flags = if show {
            SWP_NOZORDER | SWP_SHOWWINDOW
        } else {
            SWP_NOZORDER
        };
        // SAFETY: Positions owned window inside clamped screen coordinates.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.left,
                rect.top,
                rect.width().max(1),
                rect.height().max(1),
                flags,
            );
        }
    }

    /// Arms a single demand-driven timer ONLY when animations/debounces are pending.
    pub fn arm_motion_timer(&mut self, interval_ms: u32) {
        self.arm_motion_deadline(
            Instant::now() + Duration::from_millis(u64::from(interval_ms.max(1))),
        );
    }

    pub fn arm_motion_deadline(&mut self, deadline: Instant) {
        if !self.hwnd.is_invalid() && !is_window_visible_and_not_minimized(self.hwnd) {
            self.disarm_motion_timer();
            return;
        }
        let now = Instant::now();
        let deadline = deadline.max(now + Duration::from_millis(1));
        // SetTimer replaces an existing timer and restarts its countdown. Frequent
        // input and paints must never postpone the next frame or debounce.
        if self.motion_deadline.is_some_and(|armed| armed <= deadline) {
            return;
        }
        if MOTION_WINDOWS.with_borrow_mut(|list| {
            let Some(list) = list else { return false };
            if let Some((_, at)) = list.iter_mut().find(|(hwnd, _)| *hwnd == self.hwnd) {
                *at = deadline;
            } else {
                list.push((self.hwnd, deadline));
            }
            true
        }) {
            self.motion_deadline = Some(deadline);
            return;
        }
        let ms = (deadline - now)
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u32::MAX as u128) as u32;
        // SAFETY: Valid HWND and timer ID on the owning UI thread.
        let id = unsafe { SetTimer(Some(self.hwnd), WM_TIMER_MOTION_ID, ms, None) };
        if id != 0 {
            self.motion_deadline = Some(deadline);
        }
    }

    /// Immediately kills the motion timer when idle so zero wakeups occur.
    pub fn disarm_motion_timer(&mut self) {
        if self.motion_deadline.take().is_some() {
            if MOTION_WINDOWS.with_borrow_mut(|list| {
                let Some(list) = list else { return false };
                list.retain(|(hwnd, _)| *hwnd != self.hwnd);
                true
            }) {
                return;
            }
            // SAFETY: Kills the previously armed timer on the owned HWND.
            let _ = unsafe { KillTimer(Some(self.hwnd), WM_TIMER_MOTION_ID) };
        }
    }

    pub fn is_timer_armed(&self) -> bool {
        self.motion_deadline.is_some()
    }
}

fn is_native_window_hwnd(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut buf = [0u16; 64];
    // SAFETY: Queries the class name of `hwnd` into a fixed stack UTF-16 buffer.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    // SAFETY: `WINDOW_CLASS_NAME` is a valid static null-terminated wide string literal.
    let expected = unsafe { WINDOW_CLASS_NAME.as_wide() };
    buf[..len] == *expected
}

/// Returns `true` when `hwnd` is currently minimized (`IsIconic`).
pub fn is_window_minimized(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: Read-only Win32 query on a live window handle.
    unsafe { IsIconic(hwnd).as_bool() }
}

/// Returns `true` when `hwnd` is visible and not minimized.
pub fn is_window_visible_and_not_minimized(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: Read-only Win32 queries on a live window handle.
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}

/// Returns `true` when the current foreground window belongs to this process.
pub fn is_current_process_foreground() -> bool {
    // SAFETY: Read-only query of the foreground HWND and its owning PID.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut pid: u32 = 0;
        if GetWindowThreadProcessId(fg, Some(&mut pid)) == 0 || pid == 0 {
            return false;
        }
        pid == std::process::id()
    }
}

/// Shows/restores `hwnd` and raises it visibly to the front.
///
/// Tries plain `SetForegroundWindow` first; only when Windows' foreground lock
/// blocks activation (e.g. background `WH_KEYBOARD_LL` / HID Predator key or
/// second-instance wake) does it briefly attach input queues and pulse Z-order
/// (`HWND_TOPMOST` -> `HWND_NOTOPMOST`, preserving existing topmost windows) so
/// the window never appears only in the taskbar behind a maximized app and
/// never remains stuck topmost over dialogs or subwindows.
pub fn bring_window_to_foreground(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    struct AttachGuard {
        fg_thread: u32,
        cur_thread: u32,
    }
    impl Drop for AttachGuard {
        fn drop(&mut self) {
            // SAFETY: Balances the matching successful `AttachThreadInput(..., true)`.
            unsafe {
                let _ = AttachThreadInput(self.fg_thread, self.cur_thread, false);
            }
        }
    }

    let cmd = if is_window_minimized(hwnd) {
        SW_RESTORE
    } else {
        SW_SHOW
    };
    // SAFETY: Operates strictly on a valid caller-owned window handle.
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() == hwnd {
            return;
        }

        let is_already_topmost =
            (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize) != 0;
        let fg = GetForegroundWindow();
        let fg_thread = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let cur_thread = GetCurrentThreadId();
        let _attach = if fg_thread != 0
            && fg_thread != cur_thread
            && AttachThreadInput(fg_thread, cur_thread, true).as_bool()
        {
            Some(AttachGuard {
                fg_thread,
                cur_thread,
            })
        } else {
            None
        };

        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
        if !is_already_topmost {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if !is_already_topmost {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// Arms the one-shot demand-driven motion timer on an owned native window handle.
/// Returns `false` if the handle is invalid, foreign, destroyed, or currently borrowed.
pub fn request_motion_tick_for_hwnd(hwnd: HWND, delay_ms: u32) -> bool {
    if !is_native_window_hwnd(hwnd) {
        return false;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return false;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY` zeroes user data.
    let cell = unsafe { &*raw };
    let Ok(mut thunk) = cell.inner.try_borrow_mut() else {
        return false;
    };
    thunk.host.arm_motion_timer(delay_ms);
    thunk.host.is_timer_armed()
}

/// Applies temporary transition alpha on an owned native window handle.
pub fn set_transition_opacity_for_hwnd(hwnd: HWND, opacity: f32) {
    if !is_native_window_hwnd(hwnd) {
        return;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY`.
    let cell = unsafe { &*raw };
    if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
        thunk.host.set_transition_opacity(opacity);
    }
}

/// Applies theme background and DWM backdrop attributes immediately on an owned native window
/// handle (e.g. before re-showing a window after a Solid ↔ Glass theme switch).
/// Returns `true` when the attributes were applied synchronously (not skipped due to borrow/invalid hwnd).
pub fn set_theme_for_hwnd(hwnd: HWND, solid_bg: Rgba, is_light: bool, backdrop: BackdropMode) -> bool {
    if !is_native_window_hwnd(hwnd) {
        return false;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return false;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY`.
    let cell = unsafe { &*raw };
    if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
        thunk.host.set_theme(solid_bg, is_light, backdrop);
        return true;
    }
    false
}

/// Updates `WM_GETMINMAXINFO` width/height constraints on an owned native window handle.
pub fn set_size_constraints_for_hwnd(
    hwnd: HWND,
    min_width_dip: f32,
    max_width_dip: f32,
    max_height_dip: f32,
) {
    if !is_native_window_hwnd(hwnd) {
        return;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY`.
    let cell = unsafe { &*raw };
    if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
        thunk
            .host
            .set_size_constraints(min_width_dip, max_width_dip, max_height_dip);
    }
}

/// Updates the native Win32 title text on an owned window handle.
pub fn set_title_for_hwnd(hwnd: HWND, title: &str) {
    if !is_native_window_hwnd(hwnd) {
        return;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY`.
    let cell = unsafe { &*raw };
    if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
        thunk.host.config.title = title.to_owned();
    }
    let wide = HSTRING::from(title);
    // SAFETY: Valid owned window handle and null-terminated UTF-16 title string.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
    }
}

/// Disarms any active motion timer on an owned native window handle.
pub fn disarm_motion_timer_for_hwnd(hwnd: HWND) {
    if !is_native_window_hwnd(hwnd) {
        return;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY` zeroes user data.
    let cell = unsafe { &*raw };
    if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
        thunk.host.disarm_motion_timer();
    }
}

/// Returns whether the owned native window currently has `WM_TIMER_MOTION_ID` armed.
pub fn is_motion_timer_armed_for_hwnd(hwnd: HWND) -> bool {
    if !is_native_window_hwnd(hwnd) {
        return false;
    }
    // SAFETY: `is_native_window_hwnd` confirmed `GWLP_USERDATA` belongs to `WindowCell`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        return false;
    }
    // SAFETY: Valid `WindowCell` on the owning UI thread until `WM_NCDESTROY` zeroes user data.
    let cell = unsafe { &*raw };
    cell.inner
        .try_borrow()
        .is_ok_and(|thunk| thunk.host.is_timer_armed())
}

struct WindowThunk {
    host: Box<WindowHost>,
    handler: Box<dyn WindowEventHandler>,
}

/// Prevents re-entrant aliasing UB (`&mut WindowThunk`) and defers `Box` deallocation
/// if `WM_NCDESTROY` fires synchronously inside a `WindowEventHandler::on_event` call.
struct WindowCell {
    inner: RefCell<WindowThunk>,
    destroy_pending: Cell<bool>,
    needs_repaint: Cell<bool>,
}

fn ensure_classes_registered() {
    REGISTER_CLASSES.call_once(|| {
        // SAFETY: Registers process-wide window classes with `GetModuleHandleW(None)`.
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let app_icon_id = PCWSTR(core::ptr::without_provenance::<u16>(1));
            let big_icon = LoadImageW(
                Some(hinst.into()),
                app_icon_id,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default();
            let small_icon = LoadImageW(
                Some(hinst.into()),
                app_icon_id,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            )
            .map(|h| HICON(h.0))
            .unwrap_or(big_icon);
            let wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(native_wndproc),
                hInstance: hinst.into(),
                hIcon: big_icon,
                hIconSm: small_icon,
                hCursor: arrow,
                lpszClassName: WINDOW_CLASS_NAME,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let msg_wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(message_only_wndproc),
                hInstance: hinst.into(),
                lpszClassName: MESSAGE_CLASS_NAME,
                ..Default::default()
            };
            RegisterClassExW(&msg_wc);
        }
    });
}

/// Creates a native non-resizable borderless window with zero GPU surface created
/// until the first paint (safe to construct lazily or keep hidden).
pub fn create_window(
    config: WindowConfig,
    backend_mode: RendererBackendMode,
    handler: Box<dyn WindowEventHandler>,
) -> Option<HWND> {
    ensure_classes_registered();
    let uia_store = Arc::new(Mutex::new(UiaTreeStore::new(HWND::default(), 1)));
    let host = Box::new(WindowHost {
        hwnd: HWND::default(),
        config: config.clone(),
        dpi: DpiScale::STANDARD,
        renderer: DashboardRenderer::new(backend_mode),
        uia_store,
        motion_deadline: None,
        dwm_applied: false,
        backdrop_report: BackdropApplyReport {
            rounded_corners: false,
            dark_mode: false,
            material_applied: false,
            fell_back_to_solid: false,
        },
        accent_acrylic_applied: false,
        mouse_tracking: false,
        pointer_captured: false,
        high_surrogate: None,
        transition_layered_applied: false,
        cursor: CursorKind::Arrow,
    });
    let thunk = Box::new(WindowCell {
        inner: RefCell::new(WindowThunk { host, handler }),
        destroy_pending: Cell::new(false),
        needs_repaint: Cell::new(false),
    });
    let raw_thunk = Box::into_raw(thunk);

    let style: WINDOW_STYLE =
        WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut ex_style: WINDOW_EX_STYLE = if config.show_in_taskbar {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };
    if config.topmost {
        ex_style |= WS_EX_TOPMOST;
        if !config.show_in_taskbar {
            // Non-taskbar topmost transient surfaces (e.g. ModeToast) must stay
            // click-through and non-activating so they never steal focus or interfere
            // with taskbar auto-hide hover strips.
            ex_style |= WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        }
    }
    let title = HSTRING::from(config.title.as_str());
    let init_px =
        DpiScale::STANDARD.dip_to_px_size(DipSize::new(config.width_dip, config.height_dip));

    // SAFETY: `raw_thunk` is transferred to `WM_NCCREATE` and reclaimed strictly in `WM_NCDESTROY`.
    // Use explicit `(0, 0)` origin because `CW_USEDEFAULT` is invalid for `WS_POPUP`.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            ex_style,
            WINDOW_CLASS_NAME,
            &title,
            style,
            0,
            0,
            init_px.width.max(1),
            init_px.height.max(1),
            None,
            None,
            Some(hinst.into()),
            Some(raw_thunk.cast()),
        )
    };

    match hwnd {
        Ok(h) if !h.is_invalid() => Some(h),
        _ => {
            // SAFETY: Window creation failed before `WM_NCDESTROY`, so reclaim `raw_thunk` here.
            unsafe { drop(Box::from_raw(raw_thunk)) };
            None
        }
    }
}

/// Runs a standard blocking Win32 message loop (zero polling, zero idle CPU).
pub fn run_message_loop() -> i32 {
    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard blocking `GetMessageW` loop until `WM_QUIT` (`0`) or error (`-1`).
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0).0 };
        if status <= 0 {
            return msg.wParam.0 as i32;
        }
        // SAFETY: Dispatches retrieved message to target window procedure.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn post_quit(exit_code: i32) {
    // SAFETY: Posts `WM_QUIT` to the current thread's message queue.
    unsafe { PostQuitMessage(exit_code) };
}

/// Lightweight message-only window (`HWND_MESSAGE`) for tray-only mode.
/// Allocates ZERO Direct2D, DirectWrite, D3D11, or DXGI resources.
#[derive(Debug)]
pub struct MessageOnlyWindow {
    hwnd: HWND,
}

impl MessageOnlyWindow {
    pub fn create(title: &str) -> Option<Self> {
        ensure_classes_registered();
        let title_h = HSTRING::from(title);
        // SAFETY: Creates a hidden `HWND_MESSAGE` window with zero GPU surface.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                MESSAGE_CLASS_NAME,
                &title_h,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?
        };
        if hwnd.is_invalid() {
            None
        } else {
            Some(Self { hwnd })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for MessageOnlyWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Destroys the owned message-only HWND once.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

/// RAII wrapper for Win32 `HIMC` input method context.
struct ImmContextGuard {
    hwnd: HWND,
    himc: preysense_platform::windows::Win32::UI::Input::Ime::HIMC,
}

impl ImmContextGuard {
    fn acquire(hwnd: HWND) -> Option<Self> {
        // SAFETY: Queries the active IME context for a live window handle.
        let himc = unsafe { ImmGetContext(hwnd) };
        if himc.is_invalid() {
            None
        } else {
            Some(Self { hwnd, himc })
        }
    }
}

impl Drop for ImmContextGuard {
    fn drop(&mut self) {
        // SAFETY: Balances `ImmGetContext` with `ImmReleaseContext` on the same HWND.
        unsafe {
            let _ = ImmReleaseContext(self.hwnd, self.himc);
        }
    }
}

fn update_ime_position(hwnd: HWND, caret_dip: DipRect, dpi: DpiScale) {
    let Some(imm) = ImmContextGuard::acquire(hwnd) else {
        return;
    };
    let px = dpi.dip_to_px_rect(caret_dip);
    let comp = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: px.left,
            y: px.top,
        },
        rcArea: px.to_win32(),
    };
    let cand = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_EXCLUDE,
        ptCurrentPos: POINT {
            x: px.left,
            y: px.bottom,
        },
        rcArea: px.to_win32(),
    };
    // SAFETY: Valid `HIMC` and stack `COMPOSITIONFORM` / `CANDIDATEFORM` pointers.
    unsafe {
        let _ = ImmSetCompositionWindow(imm.himc, &comp);
        let _ = ImmSetCandidateWindow(imm.himc, &cand);
    }
}

fn read_ime_string(
    hwnd: HWND,
    flag: preysense_platform::windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
) -> Option<String> {
    let imm = ImmContextGuard::acquire(hwnd)?;
    // SAFETY: First call queries required byte length; second copies UTF-16 code units directly
    // into an aligned `Vec<u16>` buffer.
    unsafe {
        let byte_len = ImmGetCompositionStringW(imm.himc, flag, None, 0);
        if byte_len <= 0 {
            return None;
        }
        let u16_cap = (byte_len as usize).div_ceil(2);
        let mut words = vec![0u16; u16_cap];
        let written = ImmGetCompositionStringW(
            imm.himc,
            flag,
            Some(words.as_mut_ptr().cast::<c_void>()),
            (u16_cap * 2) as u32,
        );
        if written <= 0 {
            return None;
        }
        let u16_count = ((written as usize) / 2).min(words.len());
        Some(String::from_utf16_lossy(&words[..u16_count]))
    }
}

fn resolve_clipboard_owner(owner: HWND) -> HWND {
    if !owner.is_invalid() {
        return owner;
    }
    // SAFETY: Read-only Win32 query for this thread's active window.
    let active = unsafe {
        preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow()
    };
    if !active.is_invalid() {
        active
    } else {
        owner
    }
}

/// Reads plain Unicode text from the Windows clipboard (`CF_UNICODETEXT`).
pub fn clipboard_get_text(owner: HWND) -> Option<String> {
    let owner = resolve_clipboard_owner(owner);
    // SAFETY: Opens clipboard, locks `CF_UNICODETEXT` handle, copies UTF-16 bounded by
    // `GlobalSize` before unlocking & closing.
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT_FMT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let max_bytes = GlobalSize(hglobal);
            let max_units = (max_bytes / core::mem::size_of::<u16>()).min(1_048_576);
            if max_units == 0 {
                return None;
            }
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                return None;
            }
            let wide = ptr.cast::<u16>();
            let mut len = 0usize;
            while len < max_units && *wide.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(core::slice::from_raw_parts(wide, len));
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Writes plain Unicode text to the Windows clipboard (`CF_UNICODETEXT`).
pub fn clipboard_set_text(owner: HWND, text: &str) -> bool {
    let owner = resolve_clipboard_owner(owner);
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * core::mem::size_of::<u16>();
    // SAFETY: Allocates moveable global memory, populates null-terminated UTF-16, and transfers
    // ownership to the OS clipboard strictly on `SetClipboardData` success (freeing on failure).
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let ok = (|| -> bool {
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let dst = GlobalLock(hmem);
            if dst.is_null() {
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            core::ptr::copy_nonoverlapping(wide.as_ptr(), dst.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(hmem);
            if EmptyClipboard().is_err()
                || SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hmem.0))).is_err()
            {
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            true
        })();
        let _ = CloseClipboard();
        ok
    }
}

fn loword(v: isize) -> i32 {
    (v & 0xFFFF) as i16 as i32
}

fn hiword(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn message_only_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Delegates cleanly inside `catch_unwind` so no panic ever crosses the Win32 boundary.
    catch_unwind(AssertUnwindSafe(|| unsafe {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or(LRESULT(0))
}

unsafe extern "system" fn native_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Win32 message procedure owning `WindowThunk` from `WM_NCCREATE` to `WM_NCDESTROY`.
        unsafe { dispatch_native_message(hwnd, msg, wparam, lparam) }
    }));
    result.unwrap_or(LRESULT(0))
}

unsafe fn dispatch_native_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: `lparam` points to a valid `CREATESTRUCTW` during `WM_NCCREATE`.
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut WindowCell;
        if !ptr.is_null() {
            // SAFETY: Initializes HWND pointer in user data and sets back-reference on host/UIA store.
            unsafe {
                let mut thunk = (*ptr).inner.borrow_mut();
                thunk.host.hwnd = hwnd;
                thunk.host.dpi = dpi_for_window(hwnd);
                if let Ok(mut store) = thunk.host.uia_store.lock() {
                    store.set_hwnd(hwnd);
                }
                drop(thunk);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        // SAFETY: Allow window creation to proceed.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Reads our owned `WindowCell` pointer installed in `WM_NCCREATE`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCell;
    if raw.is_null() {
        // SAFETY: No state attached yet; delegate to default window procedure.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if msg == WM_NCDESTROY {
        // Destruction can be reentrant while the host is already borrowed.
        MOTION_WINDOWS.with_borrow_mut(|list| {
            if let Some(list) = list {
                list.retain(|(owner, _)| *owner != hwnd);
            }
        });
        // SAFETY: Zero `GWLP_USERDATA` immediately so re-entrant calls cannot reach `raw`.
        unsafe {
            (*raw).destroy_pending.set(true);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        let free_now = {
            // SAFETY: `raw` remains valid until freed once here or by the outermost active borrow.
            let cell = unsafe { &*raw };
            if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
                thunk.host.disarm_motion_timer();
                thunk.host.renderer.release_all();
                true
            } else {
                false
            }
        };
        if free_now {
            // SAFETY: No borrow is active and `GWLP_USERDATA` is already zeroed.
            unsafe { drop(Box::from_raw(raw)) };
        }
        // SAFETY: Forward final teardown to `DefWindowProcW`.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: `raw` remains live for the duration of this outermost dispatch frame because
    // `WM_NCDESTROY` defers `Box::from_raw` while `inner` is borrowed.
    struct DeferredDestroyGuard(*mut WindowCell, HWND);
    impl Drop for DeferredDestroyGuard {
        fn drop(&mut self) {
            // SAFETY: Only the outermost borrow owner can observe `destroy_pending` with `try_borrow_mut` succeeding.
            unsafe {
                if (*self.0).destroy_pending.get() {
                    let release_and_free = {
                        if let Ok(mut thunk) = (*self.0).inner.try_borrow_mut() {
                            thunk.host.disarm_motion_timer();
                            thunk.host.renderer.release_all();
                            true
                        } else {
                            false
                        }
                    };
                    if release_and_free {
                        drop(Box::from_raw(self.0));
                    }
                } else if (*self.0).needs_repaint.get()
                    && let Ok(_borrow) = (*self.0).inner.try_borrow()
                {
                    (*self.0).needs_repaint.set(false);
                    if !self.1.is_invalid() {
                        crate::renderer::invalidate_all(self.1);
                    }
                }
            }
        }
    }

    // Fast path for `WM_GETOBJECT` without holding a mutable borrow across COM calls.
    if msg == WM_GETOBJECT {
        let store = {
            // SAFETY: `raw` is live while `GWLP_USERDATA` is non-null.
            let cell = unsafe { &*raw };
            cell.inner
                .try_borrow()
                .ok()
                .map(|t| Arc::clone(&t.host.uia_store))
        };
        if let Some(store) = store
            && let Some(lr) = uia::handle_wm_getobject(hwnd, msg, wparam, lparam, &store)
        {
            return lr;
        }
    }

    // `WM_WINDOWPOSCHANGING` needs no `WindowThunk` borrow, so it stays effective even when
    // triggered synchronously by `SetWindowPos` inside `on_event`.
    if msg == WM_WINDOWPOSCHANGING && lparam.0 != 0 {
        // SAFETY: `lparam` points to `WINDOWPOS` during `WM_WINDOWPOSCHANGING`.
        let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
        let showing = (pos.flags & SWP_SHOWWINDOW) != Default::default();
        let sizing = (pos.flags & SWP_NOSIZE) == Default::default();
        if showing || sizing {
            let mut cur = RECT::default();
            // SAFETY: Valid live HWND.
            if unsafe { GetWindowRect(hwnd, &mut cur).is_ok() } {
                let moving = (pos.flags & SWP_NOMOVE) == Default::default();
                let left = if moving { pos.x } else { cur.left };
                let top = if moving { pos.y } else { cur.top };
                let w = if sizing { pos.cx } else { cur.right - cur.left };
                let h = if sizing { pos.cy } else { cur.bottom - cur.top };
                if w > 0 && h > 0 {
                    let proposed = PxRect::new(left, top, left + w, top + h);
                    if let Some(work) = effective_work_area_for_rect(proposed) {
                        let clamped = clamp_rect_to_work_area(proposed, work);
                        if clamped.left != left || clamped.top != top {
                            pos.x = clamped.left;
                            pos.y = clamped.top;
                            pos.flags &= !SWP_NOMOVE;
                        }
                        if clamped.width() != w || clamped.height() != h {
                            pos.cx = clamped.width().max(1);
                            pos.cy = clamped.height().max(1);
                            pos.flags &= !SWP_NOSIZE;
                        }
                    }
                }
            }
        }
        return LRESULT(0);
    }

    // `WM_DPICHANGED` calls `SetWindowPos`, which synchronously re-enters `WM_SIZE` /
    // `WM_WINDOWPOSCHANGING`; perform `SetWindowPos` with no live `&mut WindowThunk`.
    if msg == WM_DPICHANGED && lparam.0 != 0 {
        let new_dpi = DpiScale::new(
            (wparam.0 & 0xFFFF) as u32,
            ((wparam.0 >> 16) & 0xFFFF) as u32,
        );
        // SAFETY: `lparam` points to Windows-suggested `RECT` for the new monitor DPI.
        let suggested = unsafe { *(lparam.0 as *const RECT) };
        let clamped = effective_work_area_for_rect(PxRect::from_win32(suggested))
            .map_or(PxRect::from_win32(suggested), |work| {
                clamp_rect_to_work_area(PxRect::from_win32(suggested), work)
            });
        {
            // SAFETY: `raw` is live until this scope and any outer borrow finish.
            let cell = unsafe { &*raw };
            if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
                thunk.host.dpi = new_dpi;
            }
        }
        // SAFETY: Positions owned window with no active `RefMut<WindowThunk>` held.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                clamped.left,
                clamped.top,
                clamped.width().max(1),
                clamped.height().max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        // Re-read `GWLP_USERDATA` in case `SetWindowPos` triggered synchronous `WM_NCDESTROY`.
        // SAFETY: Reads pointer installed on `hwnd`; returns early if cleared during destruction.
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != raw as isize {
            return LRESULT(0);
        }
        let _destroy_guard = DeferredDestroyGuard(raw, hwnd);
        // SAFETY: `raw` is guaranteed live until `_destroy_guard` drops.
        let cell = unsafe { &*raw };
        if let Ok(mut thunk) = cell.inner.try_borrow_mut() {
            let _ = thunk.host.renderer.resize(
                PxSize {
                    width: clamped.width(),
                    height: clamped.height(),
                },
                new_dpi,
            );
            let thunk = &mut *thunk;
            thunk
                .handler
                .on_event(&mut thunk.host, WindowEvent::DpiChanged { dpi: new_dpi });
            crate::renderer::invalidate_all(hwnd);
        }
        return LRESULT(0);
    }

    // SAFETY: `raw` is live for this scope; `DeferredDestroyGuard` handles any re-entrant
    // `WM_NCDESTROY` triggered inside `handler.on_event`.
    let Ok(thunk_guard) = (unsafe { (*raw).inner.try_borrow_mut() }) else {
        // Re-entrant `WM_PAINT` while an outer frame holds `&mut WindowThunk` must not
        // silently lose its frame when `DefWindowProcW` validates the region.
        if msg == WM_PAINT {
            // SAFETY: `raw` is live for this dispatch frame; `needs_repaint` is a `Cell`.
            unsafe { (*raw).needs_repaint.set(true) };
        }
        // SAFETY: Delegate without fabricating an aliasing mutable reference.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    // Declare guard BEFORE moving `thunk_guard` into the inner block so `thunk_guard`
    // ALWAYS drops before `DeferredDestroyGuard::drop` runs (including on unwind).
    let _destroy_guard = DeferredDestroyGuard(raw, hwnd);
    let mut thunk_guard = thunk_guard;
    {
        let thunk = &mut *thunk_guard;

        match msg {
            WM_CREATE => {
                let dpi = thunk.host.dpi;
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::Created { dpi });
                LRESULT(0)
            }
            WM_ERASEBKGND => {
                // Zero-flash erase: fill solid theme background directly; skip erase on Glass.
                if thunk.host.config.backdrop != BackdropMode::Solid
                    && thunk.host.backdrop_report.material_applied
                {
                    return LRESULT(1);
                }
                let hdc =
                    preysense_platform::windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut c_void);
                let mut client = RECT::default();
                // SAFETY: Paints client area using valid GDI HDC from `WM_ERASEBKGND` and deletes brush immediately.
                unsafe {
                    if !hdc.is_invalid() && GetClientRect(hwnd, &mut client).is_ok() {
                        let brush = CreateSolidBrush(COLORREF(
                            thunk.host.config.solid_background.to_colorref(),
                        ));
                        if !brush.is_invalid() {
                            let _ = FillRect(hdc, &client, brush);
                            let _ = DeleteObject(brush.into());
                        }
                    }
                }
                LRESULT(1)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: Paired `BeginPaint` / `EndPaint` validates the dirty region for Direct2D.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut ps);
                }
                let size_px = thunk.host.client_size_px();
                let dpi = thunk.host.dpi;
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::Paint { size_px, dpi });
                // SAFETY: Balances `BeginPaint`.
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_PRINT | WM_PRINTCLIENT => {
                let hdc = HDC(wparam.0 as *mut c_void);
                if !hdc.is_invalid() {
                    let size_px = thunk.host.client_size_px();
                    let dpi = thunk.host.dpi;
                    thunk.host.renderer.set_print_dc(Some(hdc));
                    thunk
                        .handler
                        .on_event(&mut thunk.host, WindowEvent::Paint { size_px, dpi });
                    thunk.host.renderer.set_print_dc(None);
                }
                LRESULT(0)
            }
            WM_SHOWWINDOW => {
                if wparam.0 == 0 {
                    thunk.host.release_hidden_state();
                } else if !thunk.host.dwm_applied {
                    let backdrop = thunk.host.config.backdrop;
                    let is_light = thunk.host.config.is_light_theme;
                    thunk.host.apply_backdrop(backdrop, is_light);
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO if lparam.0 != 0 => {
                // SAFETY: `lparam` points to `MINMAXINFO` during `WM_GETMINMAXINFO`.
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                let dpi = thunk.host.dpi;
                mmi.ptMinTrackSize.x = dpi.dip_to_px_x(thunk.host.config.min_width_dip).max(1);
                mmi.ptMaxTrackSize.x = dpi.dip_to_px_x(thunk.host.config.max_width_dip).max(1);
                mmi.ptMaxTrackSize.y = dpi.dip_to_px_y(thunk.host.config.max_height_dip).max(1);
                let mut wr = RECT::default();
                // SAFETY: Queries current bounds to constrain maximize rect within auto-hide-safe work area.
                if unsafe { GetWindowRect(hwnd, &mut wr).is_ok() }
                    && let Some(work) = effective_work_area_for_rect(PxRect::from_win32(wr))
                {
                    mmi.ptMaxPosition.x = work.left;
                    mmi.ptMaxPosition.y = work.top;
                    mmi.ptMaxSize.x = work.width().max(1);
                    mmi.ptMaxSize.y = work.height().max(1);
                    mmi.ptMaxTrackSize.x = mmi.ptMaxTrackSize.x.min(work.width().max(1));
                    mmi.ptMaxTrackSize.y = mmi.ptMaxTrackSize.y.min(work.height().max(1));
                }
                LRESULT(0)
            }
            WM_MOVE => {
                let mut rect = RECT::default();
                // SAFETY: Query the same physical screen origin used to build the UIA tree.
                if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
                    && let Ok(mut store) = thunk.host.uia_store.lock()
                {
                    store.move_to(rect.left, rect.top);
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if wparam.0 == SIZE_MINIMIZED as usize {
                    thunk.host.disarm_motion_timer();
                }
                let size_px = PxSize {
                    width: (lparam.0 & 0xFFFF) as u16 as i32,
                    height: ((lparam.0 >> 16) & 0xFFFF) as u16 as i32,
                };
                let dpi = thunk.host.dpi;
                let _ = thunk.host.renderer.resize(size_px, dpi);
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::Resized { size_px, dpi });
                LRESULT(0)
            }
            WM_SETTINGCHANGE if wparam.0 == SPI_SETCLIENTAREAANIMATION.0 as usize => {
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::ThemeChanged);
                LRESULT(0)
            }
            WM_DWMCOMPOSITIONCHANGED | WM_THEMECHANGED => {
                let backdrop = thunk.host.config.backdrop;
                let is_light = thunk.host.config.is_light_theme;
                thunk.host.apply_backdrop(backdrop, is_light);
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::ThemeChanged);
                crate::renderer::invalidate_all(hwnd);
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) != 0;
                if !active {
                    thunk.host.high_surrogate = None;
                }
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::Activated { active });
                // SAFETY: Default activation assigns keyboard focus to the active HWND.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_CLOSE => {
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::CloseRequested);
                LRESULT(0)
            }
            WM_DESTROY => {
                thunk.host.mouse_tracking = false;
                if thunk.host.pointer_captured {
                    thunk.host.pointer_captured = false;
                    // SAFETY: Releases capture only if this HWND currently holds it.
                    unsafe {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                }
                thunk.host.disarm_motion_timer();
                thunk.host.renderer.release_all();
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => {
                // SAFETY: Reads ex-style bit to preserve non-activating transient windows.
                let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
                if (ex_style & WS_EX_NOACTIVATE.0 as isize) != 0 {
                    LRESULT(MA_NOACTIVATE as isize)
                } else {
                    // SAFETY: Standard mouse activation for interactive windows.
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                }
            }
            WM_TIMER if wparam.0 == WM_TIMER_MOTION_ID => {
                // KillTimer does not remove an already queued WM_TIMER.
                if !thunk.host.is_timer_armed() {
                    return LRESULT(0);
                }
                // Strictly one-shot: kill before dispatch so idle windows or early returns
                // never retain a repeating Win32 timer.
                thunk.host.disarm_motion_timer();
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::MotionTick);
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: loword(lparam.0),
                    y: hiword(lparam.0),
                };
                // SAFETY: `hwnd` is live and `pt` is a valid stack `POINT`.
                if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
                    let size_px = thunk.host.client_size_px();
                    if pt.x >= 0 && pt.y >= 0 && pt.x < size_px.width && pt.y < size_px.height {
                        let dpi = thunk.host.dpi;
                        let dip_pt = DipPoint::new(dpi.px_to_dip_x(pt.x), dpi.px_to_dip_y(pt.y));
                        if thunk.handler.is_title_bar_drag_hit(dip_pt) {
                            return LRESULT(HTCAPTION as isize);
                        }
                    }
                }
                // SAFETY: Non-drag client regions fall through to `DefWindowProcW` (`HTCLIENT`).
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    let cursor_id = thunk.host.cursor.to_win32_id();
                    // SAFETY: Explicitly assigns arrow, I-beam, or hand pointer inside the
                    // client area so Windows clears the launch `IDC_APPSTARTING` busy pointer
                    // and switches cleanly over editable inputs, buttons, and dropdowns.
                    unsafe {
                        if let Ok(cursor) = LoadCursorW(None, cursor_id) {
                            let _ = SetCursor(Some(cursor));
                        }
                    }
                    LRESULT(1)
                } else {
                    // SAFETY: Delegates non-client cursor regions to default Win32 handling.
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                }
            }
            WM_MOUSEMOVE => {
                if !thunk.host.mouse_tracking {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: Registers one-shot `WM_MOUSELEAVE` notification for this live HWND.
                    if unsafe { TrackMouseEvent(&mut tme).is_ok() } {
                        thunk.host.mouse_tracking = true;
                    }
                }
                let dpi = thunk.host.dpi;
                let pt = DipPoint::new(
                    dpi.px_to_dip_x(loword(lparam.0)),
                    dpi.px_to_dip_y(hiword(lparam.0)),
                );
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::PointerMove { pt });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                thunk.host.mouse_tracking = false;
                if !thunk.host.pointer_captured {
                    thunk.handler.on_event(
                        &mut thunk.host,
                        WindowEvent::PointerMove {
                            pt: POINTER_LEAVE_SENTINEL,
                        },
                    );
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                // Capture mouse so slider/scrollbar/color-wheel drags stay smooth outside bounds.
                thunk.host.pointer_captured = true;
                // SAFETY: Valid live HWND capturing pointer during left-button drag.
                unsafe {
                    let _ = SetCapture(hwnd);
                }
                let dpi = thunk.host.dpi;
                let pt = DipPoint::new(
                    dpi.px_to_dip_x(loword(lparam.0)),
                    dpi.px_to_dip_y(hiword(lparam.0)),
                );
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::PointerDown {
                        pt,
                        button: MouseButton::Left,
                        double_click: msg == WM_LBUTTONDBLCLK,
                    },
                );
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if thunk.host.pointer_captured {
                    thunk.host.pointer_captured = false;
                    // SAFETY: Releases capture cleanly before delivering `PointerUp`.
                    unsafe {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                }
                let dpi = thunk.host.dpi;
                let pt = DipPoint::new(
                    dpi.px_to_dip_x(loword(lparam.0)),
                    dpi.px_to_dip_y(hiword(lparam.0)),
                );
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::PointerUp {
                        pt,
                        button: MouseButton::Left,
                    },
                );
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if thunk.host.pointer_captured && lparam.0 != (hwnd.0 as isize) {
                    thunk.host.pointer_captured = false;
                    thunk.handler.on_event(&mut thunk.host, WindowEvent::PointerCancelled);
                }
                LRESULT(0)
            }
            WM_CANCELMODE => {
                if thunk.host.pointer_captured {
                    thunk.host.pointer_captured = false;
                    // SAFETY: Releases capture on OS cancel mode (e.g. modal dialog / Alt+Tab).
                    unsafe {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                    thunk.handler.on_event(&mut thunk.host, WindowEvent::PointerCancelled);
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                let dpi = thunk.host.dpi;
                let pt = DipPoint::new(
                    dpi.px_to_dip_x(loword(lparam.0)),
                    dpi.px_to_dip_y(hiword(lparam.0)),
                );
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::PointerDown {
                        pt,
                        button: MouseButton::Right,
                        double_click: false,
                    },
                );
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let dpi = thunk.host.dpi;
                let pt = DipPoint::new(
                    dpi.px_to_dip_x(loword(lparam.0)),
                    dpi.px_to_dip_y(hiword(lparam.0)),
                );
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::PointerUp {
                        pt,
                        button: MouseButton::Right,
                    },
                );
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let dpi = thunk.host.dpi;
                let raw_delta = hiword(wparam.0 as isize);
                let notches = raw_delta as f32 / WHEEL_DELTA_NOTCH as f32;
                let mut client_pt = POINT {
                    x: loword(lparam.0),
                    y: hiword(lparam.0),
                };
                // Win32 delivers `WM_MOUSEWHEEL` coordinates in screen space; convert to client DIPs.
                // SAFETY: `hwnd` is live and `client_pt` is a valid stack `POINT`.
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut client_pt);
                }
                let pt = DipPoint::new(dpi.px_to_dip_x(client_pt.x), dpi.px_to_dip_y(client_pt.y));
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::MouseWheel {
                        pt,
                        delta_notches: notches,
                    },
                );
                LRESULT(0)
            }
            // Bit 29 distinguishes Alt combinations from F10 and other system key messages.
            WM_SYSKEYDOWN
                if lparam.0 & (1 << 29) != 0
                    && thunk.handler.on_alt_key_down(&mut thunk.host, wparam.0 as u16) =>
            {
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let repeat = (lparam.0 & (1 << 30)) != 0;
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::KeyDown {
                        vk: wparam.0 as u16,
                        repeat,
                    },
                );
                LRESULT(0)
            }
            WM_KEYUP => {
                thunk.handler.on_event(
                    &mut thunk.host,
                    WindowEvent::KeyUp {
                        vk: wparam.0 as u16,
                    },
                );
                LRESULT(0)
            }
            WM_CHAR => {
                let unit = wparam.0 as u16;
                let high = thunk.host.high_surrogate.take();
                let ch = match unit {
                    0xd800..=0xdbff => {
                        thunk.host.high_surrogate = Some(unit);
                        None
                    }
                    0xdc00..=0xdfff => high.and_then(|hi| {
                        char::decode_utf16([hi, unit]).next()?.ok()
                    }),
                    _ => char::from_u32(u32::from(unit)),
                };
                if let Some(ch) = ch {
                    thunk
                        .handler
                        .on_event(&mut thunk.host, WindowEvent::TextChar { ch });
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                if let Some(caret) = thunk.handler.ime_caret_rect() {
                    update_ime_position(hwnd, caret, thunk.host.dpi);
                }
                // SAFETY: Let IMM32 proceed with composition window management.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_IME_COMPOSITION => {
                if let Some(caret) = thunk.handler.ime_caret_rect() {
                    update_ime_position(hwnd, caret, thunk.host.dpi);
                }
                let mut remaining = lparam;
                if (lparam.0 as u32 & GCS_RESULTSTR.0) != 0
                    && let Some(text) = read_ime_string(hwnd, GCS_RESULTSTR)
                {
                    // Consume the committed string exactly once. Default handling
                    // would turn the same result into WM_IME_CHAR / WM_CHAR.
                    remaining.0 &= !(GCS_RESULTSTR.0 as isize);
                    thunk.host.high_surrogate = None;
                    thunk.handler.on_event(
                        &mut thunk.host,
                        WindowEvent::ImeComposition {
                            text,
                            committed: true,
                        },
                    );
                }
                if (lparam.0 as u32 & GCS_COMPSTR.0) != 0
                    && let Some(text) = read_ime_string(hwnd, GCS_COMPSTR)
                {
                    thunk.handler.on_event(
                        &mut thunk.host,
                        WindowEvent::ImeComposition {
                            text,
                            committed: false,
                        },
                    );
                }
                if remaining.0 == 0 && lparam.0 != 0 {
                    return LRESULT(0);
                }
                // SAFETY: Let IMM32 manage pending composition and cancellation.
                unsafe { DefWindowProcW(hwnd, msg, wparam, remaining) }
            }
            WM_IME_ENDCOMPOSITION => {
                thunk.handler.on_event(&mut thunk.host, WindowEvent::ImeEnd);
                // SAFETY: Standard cleanup in `DefWindowProcW`.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => {
                // Default processing can run a modal move loop or synchronously send
                // WM_CLOSE, WM_MOVE, WM_SIZE and WM_CHAR. Let those messages dispatch
                // normally, even if they destroy the window before this call returns.
                drop(thunk_guard);
                drop(_destroy_guard);
                // SAFETY: No outstanding borrow or deferred access to the window cell.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_only_window_creates_and_drops_cleanly_without_gpu() {
        let msg_win = MessageOnlyWindow::create("PreySense.TrayTest");
        assert!(msg_win.is_some());
        let w = msg_win.unwrap();
        assert!(!w.hwnd().is_invalid());
        drop(w);
    }

    #[test]
    fn glass_support_probe_is_deterministic() {
        let a = is_glass_backdrop_supported();
        let b = is_glass_backdrop_supported();
        assert_eq!(a, b);
    }

    #[test]
    fn acrylic_maps_to_transientwindow_and_uses_extended_frame_margins() {
        assert_eq!(dwm_system_backdrop_type(BackdropMode::Solid), DWMSBT_NONE.0);
        assert_eq!(
            dwm_system_backdrop_type(BackdropMode::GlassAcrylic),
            DWMSBT_TRANSIENTWINDOW.0
        );

        let solid = backdrop_margins(BackdropMode::Solid);
        assert_eq!(
            (
                solid.cxLeftWidth,
                solid.cxRightWidth,
                solid.cyTopHeight,
                solid.cyBottomHeight
            ),
            (0, 0, 0, 1)
        );
        let acrylic = backdrop_margins(BackdropMode::GlassAcrylic);
        assert_eq!(
            (
                acrylic.cxLeftWidth,
                acrylic.cxRightWidth,
                acrylic.cyTopHeight,
                acrylic.cyBottomHeight
            ),
            (-1, -1, -1, -1)
        );

        let invalid = apply_dwm_attributes(HWND::default(), BackdropMode::GlassAcrylic, false);
        assert!(!invalid.material_applied);
        assert!(invalid.fell_back_to_solid);
    }

    #[test]
    fn synchronous_destroy_inside_on_event_frees_window_cell() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct SelfDestroyingHandler {
            dropped: Arc<AtomicBool>,
        }
        impl Drop for SelfDestroyingHandler {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::SeqCst);
            }
        }
        impl WindowEventHandler for SelfDestroyingHandler {
            fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent) {
                if matches!(event, WindowEvent::CloseRequested) {
                    // SAFETY: Synchronously destroys the owned HWND inside `on_event`.
                    unsafe {
                        let _ = DestroyWindow(host.hwnd());
                    }
                }
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(SelfDestroyingHandler {
                dropped: Arc::clone(&dropped),
            }),
        )
        .expect("window creation should succeed");

        // SAFETY: Sends `WM_CLOSE` synchronously to our freshly created test window.
        unsafe {
            let _ = SendMessageW(hwnd, WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        assert!(
            dropped.load(Ordering::SeqCst),
            "WindowCell must be freed after deferred WM_NCDESTROY"
        );
        // SAFETY: Queries cleared user-data slot on destroyed HWND (returns 0 if invalid).
        assert_eq!(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }, 0);
    }

    #[test]
    fn system_close_reaches_handler_without_destroying_window() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            SC_CLOSE, SendMessageW, WM_SYSCOMMAND,
        };
        use std::sync::atomic::{AtomicBool, Ordering};

        struct CloseHandler(Arc<AtomicBool>);
        impl WindowEventHandler for CloseHandler {
            fn on_event(&mut self, _host: &mut WindowHost, event: WindowEvent) {
                if event == WindowEvent::CloseRequested {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
        }
        let closed = Arc::new(AtomicBool::new(false));
        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(CloseHandler(Arc::clone(&closed))),
        )
        .unwrap();
        // SAFETY: Exercise the native system-menu close path on our own HWND.
        unsafe {
            let _ = SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_CLOSE as usize)), None);
            let _ = DestroyWindow(hwnd);
        }
        assert!(closed.load(Ordering::SeqCst));
    }

    #[test]
    fn initial_glass_fade_does_not_install_layered_style_before_show() {
        struct EmptyHandler;
        impl WindowEventHandler for EmptyHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }
        let hwnd = create_window(
            WindowConfig {
                backdrop: BackdropMode::GlassAcrylic,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(EmptyHandler),
        )
        .unwrap();
        set_transition_opacity_for_hwnd(hwnd, 0.65);
        // SAFETY: Read the ex-style of our newly created, still-hidden HWND.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        // SAFETY: Release the test HWND.
        unsafe { let _ = DestroyWindow(hwnd); }
        assert_eq!(style & WS_EX_LAYERED.0 as isize, 0);
    }

    #[test]
    fn shared_motion_pump_dispatches_only_due_windows_and_cancels_on_destroy() {
        struct Empty;
        impl WindowEventHandler for Empty {
            fn on_event(&mut self, _: &mut WindowHost, _: WindowEvent) {}
        }
        let pump = MotionPump::install();
        let window = || {
            create_window(
                WindowConfig::default(),
                RendererBackendMode::Software,
                Box::new(Empty),
            )
            .unwrap()
        };
        let first = window();
        let second = window();
        // Hidden windows must refuse motion timer arming.
        assert!(!request_motion_tick_for_hwnd(first, 15));
        // SAFETY: Shows owned test windows without stealing focus.
        unsafe {
            let _ = ShowWindow(first, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(second, SW_SHOWNOACTIVATE);
        }
        assert!(request_motion_tick_for_hwnd(first, 15));
        let due = pump.deadline().unwrap();
        assert!(request_motion_tick_for_hwnd(first, 80));
        assert!(request_motion_tick_for_hwnd(second, 100));
        assert_eq!(pump.deadline(), Some(due));
        pump.dispatch_due(due);
        assert!(!is_motion_timer_armed_for_hwnd(first));
        assert!(is_motion_timer_armed_for_hwnd(second));
        // SAFETY: Both HWNDs are owned by this test on the calling thread.
        unsafe {
            let _ = DestroyWindow(first);
            let _ = DestroyWindow(second);
        }
        assert!(pump.deadline().is_none());
    }

    #[test]
    fn motion_timer_is_strictly_one_shot_and_cleared_after_tick() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct OneShotHandler {
            ticks: Arc<AtomicUsize>,
        }
        impl WindowEventHandler for OneShotHandler {
            fn on_event(&mut self, _host: &mut WindowHost, event: WindowEvent) {
                if matches!(event, WindowEvent::MotionTick) {
                    self.ticks.fetch_add(1, Ordering::SeqCst);
                }
            }
        }

        let ticks = Arc::new(AtomicUsize::new(0));
        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(OneShotHandler {
                ticks: Arc::clone(&ticks),
            }),
        )
        .expect("window creation should succeed");

        assert!(!is_motion_timer_armed_for_hwnd(hwnd));
        // Hidden windows must refuse motion timer arming.
        assert!(!request_motion_tick_for_hwnd(hwnd, 25));
        // SAFETY: Shows owned test window without stealing focus.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        assert!(request_motion_tick_for_hwnd(hwnd, 25));
        assert!(is_motion_timer_armed_for_hwnd(hwnd));
        let deadline = || {
            // SAFETY: The test owns this window and reads its state between callbacks.
            let cell = unsafe { &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowCell) };
            cell.inner.borrow().host.motion_deadline
        };
        let first = deadline();
        assert!(request_motion_tick_for_hwnd(hwnd, 500));
        assert_eq!(deadline(), first, "a later frame request must not restart the timer");

        // SAFETY: Dispatches the motion timer message synchronously to our owned test HWND.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_TIMER,
                Some(WPARAM(WM_TIMER_MOTION_ID)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(ticks.load(Ordering::SeqCst), 1);
        assert!(
            !is_motion_timer_armed_for_hwnd(hwnd),
            "one-shot WM_TIMER_MOTION_ID must be killed when handler does not re-arm"
        );

        // SAFETY: A second queued WM_TIMER can arrive even after KillTimer.
        unsafe {
            let _ = SendMessageW(hwnd, WM_TIMER, Some(WPARAM(WM_TIMER_MOTION_ID)), None);
            let _ = DestroyWindow(hwnd);
        }
        assert_eq!(ticks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn create_window_dispatches_created_event_with_dpi() {
        use std::sync::atomic::{AtomicU32, Ordering};

        struct CreatedHandler {
            created_dpi_x: Arc<AtomicU32>,
        }
        impl WindowEventHandler for CreatedHandler {
            fn on_event(&mut self, _host: &mut WindowHost, event: WindowEvent) {
                if let WindowEvent::Created { dpi } = event {
                    self.created_dpi_x.store(dpi.dpi_x, Ordering::SeqCst);
                }
            }
        }

        let created_dpi_x = Arc::new(AtomicU32::new(0));
        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(CreatedHandler {
                created_dpi_x: Arc::clone(&created_dpi_x),
            }),
        )
        .expect("window creation should succeed");

        assert!(
            created_dpi_x.load(Ordering::SeqCst) > 0,
            "WM_CREATE must dispatch WindowEvent::Created so handlers bind UIA callbacks"
        );

        // SAFETY: Cleans up the owned test window.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn bring_window_to_foreground_shows_without_leaving_sticky_topmost() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("window creation should succeed");

        bring_window_to_foreground(hwnd);
        // SAFETY: Read-only Win32 queries on our owned live test HWND.
        unsafe {
            assert!(IsWindowVisible(hwnd).as_bool());
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            assert_eq!(
                ex_style & WS_EX_TOPMOST.0 as isize,
                0,
                "bring_window_to_foreground must not leave non-topmost windows stuck WS_EX_TOPMOST"
            );
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn autohide_taskbar_inset_reserves_edge_margin_without_shrinking_docked_work_area() {
        let monitor = PxRect::new(0, 0, 1920, 1080);
        let tb_bottom = PxRect::new(0, 1078, 1920, 1080);
        // Auto-hide active: rcWork == rcMonitor -> reserve 2px at bottom edge.
        let autohide_work = apply_autohide_taskbar_inset(monitor, monitor, ABE_BOTTOM, tb_bottom);
        assert_eq!(autohide_work.bottom, 1080 - AUTOHIDE_TASKBAR_MARGIN_PX);
        assert_eq!(autohide_work.top, 0);

        // Normal docked taskbar: rcWork already stops at 1032 -> untouched.
        let docked_work = PxRect::new(0, 0, 1920, 1032);
        assert_eq!(
            apply_autohide_taskbar_inset(docked_work, monitor, ABE_BOTTOM, tb_bottom),
            docked_work
        );

        // Auto-hide on top/left/right edges reserves 2px on the matching edge.
        assert_eq!(
            apply_autohide_taskbar_inset(monitor, monitor, ABE_TOP, PxRect::new(0, 0, 1920, 2)).top,
            AUTOHIDE_TASKBAR_MARGIN_PX
        );
        assert_eq!(
            apply_autohide_taskbar_inset(monitor, monitor, ABE_LEFT, PxRect::new(0, 0, 2, 1080))
                .left,
            AUTOHIDE_TASKBAR_MARGIN_PX
        );
        assert_eq!(
            apply_autohide_taskbar_inset(
                monitor,
                monitor,
                ABE_RIGHT,
                PxRect::new(1918, 0, 1920, 1080)
            )
            .right,
            1920 - AUTOHIDE_TASKBAR_MARGIN_PX
        );
    }

    #[test]
    fn topmost_tool_window_sets_noactivate_transparent_and_rejects_mouse_activation() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        let hwnd = create_window(
            WindowConfig {
                show_in_taskbar: false,
                topmost: true,
                ..WindowConfig::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("toast window creation should succeed");

        // SAFETY: Read-only ex-style query and `WM_MOUSEACTIVATE` check on owned test HWND.
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            assert_ne!(ex_style & WS_EX_TOOLWINDOW.0 as isize, 0);
            assert_ne!(ex_style & WS_EX_TOPMOST.0 as isize, 0);
            assert_ne!(ex_style & WS_EX_NOACTIVATE.0 as isize, 0);
            assert_ne!(ex_style & WS_EX_TRANSPARENT.0 as isize, 0);
            let ma = SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0)));
            assert_eq!(ma.0, MA_NOACTIVATE as isize);
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn mouse_leave_and_capture_changed_clear_hover_and_end_active_drag() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        struct PointerRecorder {
            events: Arc<Mutex<Vec<WindowEvent>>>,
        }
        impl WindowEventHandler for PointerRecorder {
            fn on_event(&mut self, _host: &mut WindowHost, event: WindowEvent) {
                if matches!(
                    event,
                    WindowEvent::PointerMove { .. }
                        | WindowEvent::PointerDown { .. }
                        | WindowEvent::PointerUp { .. }
                        | WindowEvent::PointerCancelled
                ) {
                    self.events.lock().unwrap().push(event);
                }
            }
        }

        let events = Arc::new(Mutex::new(Vec::new()));
        let hwnd = create_window(
            WindowConfig::default(),
            RendererBackendMode::Software,
            Box::new(PointerRecorder {
                events: Arc::clone(&events),
            }),
        )
        .expect("window creation should succeed");

        // SAFETY: Sends synthetic pointer messages to our owned test HWND.
        unsafe {
            let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(LPARAM(0x0010_0010)));
            let _ = SendMessageW(hwnd, WM_MOUSELEAVE, Some(WPARAM(0)), Some(LPARAM(0)));
            // Losing capture must never look like a release at the minimum slider position.
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(LPARAM(0x0010_0010)));
            let _ = SendMessageW(hwnd, WM_CAPTURECHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(LPARAM(0x0010_0010)));
            let _ = SendMessageW(hwnd, WM_CANCELMODE, Some(WPARAM(0)), Some(LPARAM(0)));
            let _ = SendMessageW(hwnd, WM_RBUTTONDOWN, Some(WPARAM(0)), Some(LPARAM(0x0012_0014)));
            let _ = DestroyWindow(hwnd);
        }

        let log = events.lock().unwrap();
        assert!(log.iter().any(|e| matches!(e, WindowEvent::PointerMove { pt } if *pt == POINTER_LEAVE_SENTINEL)));
        assert_eq!(log.iter().filter(|e| matches!(e, WindowEvent::PointerCancelled)).count(), 2);
        assert!(!log.iter().any(|e| matches!(e, WindowEvent::PointerUp { .. })));
        assert!(log.iter().any(|e| matches!(e, WindowEvent::PointerDown { button: MouseButton::Right, double_click: false, .. })));
    }
}
