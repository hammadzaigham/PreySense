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

use preysense_platform::windows::Win32::Foundation::{
    COLORREF, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use preysense_platform::windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HDC, PAINTSTRUCT,
    ScreenToClient,
};
use preysense_platform::windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use preysense_platform::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use preysense_platform::windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use preysense_platform::windows::Win32::UI::Controls::MARGINS;
use preysense_platform::windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR,
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HICON, HTCLIENT, HWND_MESSAGE, IDC_ARROW,
    IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LR_SHARED, LoadCursorW, LoadImageW, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassExW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WINDOWPOS, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_DWMCOMPOSITIONCHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_GETOBJECT, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WM_PRINT, WM_PRINTCLIENT, WM_RBUTTONUP, WM_SETCURSOR, WM_SHOWWINDOW, WM_SIZE, WM_THEMECHANGED,
    WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR, w};

use crate::dpi::{
    DipPoint, DipRect, DipSize, DpiScale, PxRect, PxSize, clamp_rect_to_work_area, dpi_for_window,
    monitor_work_area_for_rect,
};
use crate::renderer::{DashboardRenderer, RendererBackendMode};
use crate::theme::Rgba;
use crate::uia::{self, UiaTreeStore};

const WINDOW_CLASS_NAME: PCWSTR = w!("PreySense.NativeWindow");
const MESSAGE_CLASS_NAME: PCWSTR = w!("PreySense.MessageWindow");
const DWM_COLOR_NONE: u32 = 0xFFFF_FFFE;
const CF_UNICODETEXT_FMT: u32 = 13;
const WM_TIMER_MOTION_ID: usize = 0x5053_0001;
const WHEEL_DELTA_NOTCH: i32 = 120;

static REGISTER_CLASSES: Once = Once::new();

/// Native window backdrop mode matching `NativeWindowBackdrop.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackdropMode {
    #[default]
    Solid,
    GlassAcrylic,
    Mica,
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

/// Applies Win11 rounded corners, immersive dark mode, no border outline,
/// native DWM drop shadow (`DwmExtendFrameIntoClientArea`), and Glass/Mica
/// backdrop with automatic solid fallback.
pub fn apply_dwm_attributes(
    hwnd: HWND,
    requested: BackdropMode,
    is_light: bool,
) -> BackdropApplyReport {
    if hwnd.is_invalid() {
        return BackdropApplyReport {
            rounded_corners: false,
            dark_mode: false,
            material_applied: false,
            fell_back_to_solid: requested != BackdropMode::Solid,
        };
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

    let margins = match effective {
        BackdropMode::Solid => MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 1,
        },
        BackdropMode::GlassAcrylic | BackdropMode::Mica => MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        },
    };
    // SAFETY: `margins` is a valid stack `MARGINS` struct on a live HWND.
    let frame_ok = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok() };

    let backdrop_val: i32 = match effective {
        BackdropMode::Solid => DWMSBT_NONE.0,
        BackdropMode::GlassAcrylic => DWMSBT_TRANSIENTWINDOW.0,
        BackdropMode::Mica => DWMSBT_MAINWINDOW.0,
    };
    // SAFETY: Passing a 4-byte stack `i32` matching `DWMWA_SYSTEMBACKDROP_TYPE`.
    let backdrop_ok = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop_val as *const i32).cast(),
            core::mem::size_of::<i32>() as u32,
        )
        .is_ok()
    };

    let mut fell_back =
        requested != BackdropMode::Solid && (!can_material || !frame_ok || !backdrop_ok);
    if fell_back && effective != BackdropMode::Solid {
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

    BackdropApplyReport {
        rounded_corners: corner_ok,
        dark_mode: dark_ok,
        material_applied: !fell_back && effective != BackdropMode::Solid,
        fell_back_to_solid: fell_back,
    }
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

    /// Reports the active text caret/input rectangle (DIPs) for IMM32/TSF IME
    /// composition & candidate window positioning.
    fn ime_caret_rect(&self) -> Option<DipRect> {
        None
    }
}

/// Owned native Win32 window state + lazy Direct2D renderer + UIA provider store.
pub struct WindowHost {
    hwnd: HWND,
    config: WindowConfig,
    dpi: DpiScale,
    renderer: DashboardRenderer,
    uia_store: Arc<Mutex<UiaTreeStore>>,
    timer_armed: bool,
    dwm_applied: bool,
    backdrop_report: BackdropApplyReport,
}

impl core::fmt::Debug for WindowHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WindowHost")
            .field("hwnd", &self.hwnd.0)
            .field("dpi", &self.dpi)
            .field("timer_armed", &self.timer_armed)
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

    pub fn set_theme(&mut self, solid_bg: Rgba, is_light: bool, backdrop: BackdropMode) {
        if self.dwm_applied
            && self.config.solid_background == solid_bg
            && self.config.is_light_theme == is_light
            && self.config.backdrop == backdrop
        {
            return;
        }
        self.config.solid_background = solid_bg;
        self.config.is_light_theme = is_light;
        self.config.backdrop = backdrop;
        self.backdrop_report = apply_dwm_attributes(self.hwnd, backdrop, is_light);
        self.dwm_applied = true;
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
        // SAFETY: Shows the owned window; non-activating callers keep foreground focus intact.
        unsafe {
            let _ = ShowWindow(
                self.hwnd,
                if activate { SW_SHOW } else { SW_SHOWNOACTIVATE },
            );
        }
    }

    /// Hides the window and immediately releases all Direct2D/GPU surfaces so
    /// tray-only mode retains zero graphics allocations.
    pub fn hide_and_release_surfaces(&mut self) {
        self.disarm_motion_timer();
        self.renderer.release_surface();
        // SAFETY: Hides the owned window handle.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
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
                SWP_NOMOVE | SWP_NOZORDER,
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
        let ms = interval_ms.max(1);
        // SAFETY: Valid HWND and timer ID; Windows coalesces repeated `SetTimer` calls.
        let id = unsafe { SetTimer(Some(self.hwnd), WM_TIMER_MOTION_ID, ms, None) };
        self.timer_armed = id != 0;
    }

    /// Immediately kills the motion timer when idle so zero wakeups occur.
    pub fn disarm_motion_timer(&mut self) {
        if self.timer_armed {
            // SAFETY: Kills the previously armed timer on the owned HWND.
            let _ = unsafe { KillTimer(Some(self.hwnd), WM_TIMER_MOTION_ID) };
            self.timer_armed = false;
        }
    }

    pub fn is_timer_armed(&self) -> bool {
        self.timer_armed
    }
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
        timer_armed: false,
        dwm_applied: false,
        backdrop_report: BackdropApplyReport {
            rounded_corners: false,
            dark_mode: false,
            material_applied: false,
            fell_back_to_solid: false,
        },
    });
    let thunk = Box::new(WindowCell {
        inner: RefCell::new(WindowThunk { host, handler }),
        destroy_pending: Cell::new(false),
    });
    let raw_thunk = Box::into_raw(thunk);

    let mut style: WINDOW_STYLE =
        WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut ex_style: WINDOW_EX_STYLE = if config.show_in_taskbar {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };
    if config.topmost {
        ex_style |= WS_EX_TOPMOST;
    }
    let title = HSTRING::from(config.title.as_str());
    let init_px =
        DpiScale::STANDARD.dip_to_px_size(DipSize::new(config.width_dip, config.height_dip));
    let _ = &mut style;

    // SAFETY: `raw_thunk` is transferred to `WM_NCCREATE` and reclaimed strictly in `WM_NCDESTROY`.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            ex_style,
            WINDOW_CLASS_NAME,
            &title,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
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

/// Reads plain Unicode text from the Windows clipboard (`CF_UNICODETEXT`).
pub fn clipboard_get_text(owner: HWND) -> Option<String> {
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
    struct DeferredDestroyGuard(*mut WindowCell);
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
                    if let Some(work) = monitor_work_area_for_rect(proposed) {
                        let clamped = clamp_rect_to_work_area(proposed, work);
                        if clamped.left != left || clamped.top != top {
                            pos.x = clamped.left;
                            pos.y = clamped.top;
                            pos.flags &= !SWP_NOMOVE;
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
        let clamped = monitor_work_area_for_rect(PxRect::from_win32(suggested))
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
                SWP_NOZORDER,
            );
        }
        // Re-read `GWLP_USERDATA` in case `SetWindowPos` triggered synchronous `WM_NCDESTROY`.
        // SAFETY: Reads pointer installed on `hwnd`; returns early if cleared during destruction.
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != raw as isize {
            return LRESULT(0);
        }
        let _destroy_guard = DeferredDestroyGuard(raw);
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
        // Re-entrant message while an outer frame already holds `&mut WindowThunk`.
        // SAFETY: Delegate without fabricating an aliasing mutable reference.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    // Declare guard BEFORE moving `thunk_guard` into the inner block so `thunk_guard`
    // ALWAYS drops before `DeferredDestroyGuard::drop` runs (including on unwind).
    let _destroy_guard = DeferredDestroyGuard(raw);
    let mut thunk_guard = thunk_guard;
    {
        let thunk = &mut *thunk_guard;

        match msg {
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
                    // Hidden: release all GPU/Direct2D surfaces so tray-only mode stays zero-surface.
                    thunk.host.disarm_motion_timer();
                    thunk.host.renderer.release_surface();
                } else {
                    thunk.host.backdrop_report = apply_dwm_attributes(
                        hwnd,
                        thunk.host.config.backdrop,
                        thunk.host.config.is_light_theme,
                    );
                    thunk.host.dwm_applied = true;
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
                LRESULT(0)
            }
            WM_SIZE => {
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
            WM_DWMCOMPOSITIONCHANGED | WM_THEMECHANGED => {
                thunk.host.backdrop_report = apply_dwm_attributes(
                    hwnd,
                    thunk.host.config.backdrop,
                    thunk.host.config.is_light_theme,
                );
                thunk.host.dwm_applied = true;
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::ThemeChanged);
                crate::renderer::invalidate_all(hwnd);
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) != 0;
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::Activated { active });
                LRESULT(0)
            }
            WM_CLOSE => {
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::CloseRequested);
                LRESULT(0)
            }
            WM_DESTROY => {
                thunk.host.disarm_motion_timer();
                thunk.host.renderer.release_all();
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == WM_TIMER_MOTION_ID => {
                thunk
                    .handler
                    .on_event(&mut thunk.host, WindowEvent::MotionTick);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    // SAFETY: Explicitly assigns standard arrow cursor inside the client area
                    // so Windows clears the launch `IDC_APPSTARTING` busy pointer.
                    unsafe {
                        if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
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
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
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
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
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
                if (lparam.0 as u32 & GCS_RESULTSTR.0) != 0
                    && let Some(text) = read_ime_string(hwnd, GCS_RESULTSTR)
                {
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
                // SAFETY: Let IMM32 continue standard TSF/composition handling.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_IME_ENDCOMPOSITION => {
                thunk.handler.on_event(&mut thunk.host, WindowEvent::ImeEnd);
                // SAFETY: Standard cleanup in `DefWindowProcW`.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            // SAFETY: Unhandled messages forward directly to `DefWindowProcW`.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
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
}
