//! Native Win32 click-through layered overlay window, premultiplied 32-bpp DIB
//! backing surface, monitor queries, and WinEvent foreground notifications.
//!
//! Mirrors `PreySense.Overlay/NativeMethods.cs`,
//! `PreySense.Overlay/OsdNativeForm.cs`, and
//! `PreySense.Core/Services/ForegroundWindowEvents.cs`.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};

use preysense_platform::windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, ReleaseDC, SelectObject,
};
use preysense_platform::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use preysense_platform::windows::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWL_EXSTYLE, GetCursorPos,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId, HWND_TOPMOST,
    LoadCursorW, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetWindowLongW, SetWindowPos, ShowWindow,
    ULW_ALPHA, UpdateLayeredWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETCURSOR, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use preysense_platform::windows_core::{PCWSTR, w};

/// Window style for the frameless native HUD overlay.
pub const OVERLAY_WINDOW_STYLE: WINDOW_STYLE = WS_POPUP;

/// Click-through, non-activating, topmost, layered tool-window extended styles.
pub const OVERLAY_WINDOW_EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0
        | WS_EX_TOOLWINDOW.0
        | WS_EX_LAYERED.0
        | WS_EX_NOACTIVATE.0
        | WS_EX_TRANSPARENT.0,
);

/// Custom window messages queued to the overlay message loop.
pub const WM_OVERLAY_FOREGROUND_CHANGED: u32 = 0x8000 + 91;
pub const WM_OVERLAY_REPAINT: u32 = 0x8000 + 92;
pub const WM_OVERLAY_TICK: u32 = 0x8000 + 93;
pub const WM_OVERLAY_DISPLAY_CHANGED: u32 = 0x8000 + 94;

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
const OVERLAY_WINDOW_CLASS: PCWSTR = w!("PreySenseOverlayWindow");
const OVERLAY_WINDOW_TITLE: PCWSTR = w!("FloatingNativeWindow");

static REGISTER_CLASS_ONCE: Once = Once::new();

/// Ensures `OVERLAY_WINDOW_CLASS` is registered once per process.
fn ensure_window_class() {
    REGISTER_CLASS_ONCE.call_once(|| {
        // SAFETY: Registers a standard process-local window class with valid module handle
        // and static `wnd_proc`.
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst,
                lpszClassName: OVERLAY_WINDOW_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        }
    });
}

/// Premultiplied 32-bpp top-down DIB backing surface bound to a memory `HDC`
/// for Direct2D `ID2D1DCRenderTarget` rendering and `UpdateLayeredWindow`.
pub struct DibSurface {
    hdc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl std::fmt::Debug for DibSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DibSurface")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl DibSurface {
    /// Allocates a new 32-bpp BGRA top-down premultiplied DIB section.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        // SAFETY: Acquires screen DC briefly to create a compatible memory DC and DIB section,
        // releasing the screen DC immediately on all paths.
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            let _ = ReleaseDC(None, screen_dc);
            if mem_dc.is_invalid() {
                return None;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative height selects top-down row order matching Direct2D coordinates.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut c_void = ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            if bitmap.is_invalid() || bits.is_null() {
                let _ = DeleteDC(mem_dc);
                return None;
            }

            let old_obj = SelectObject(mem_dc, bitmap.into());
            Some(Self {
                hdc: mem_dc,
                bitmap,
                old_obj,
                bits: bits as *mut u8,
                width,
                height,
            })
        }
    }

    pub const fn hdc(&self) -> HDC {
        self.hdc
    }

    pub const fn width(&self) -> i32 {
        self.width
    }

    pub const fn height(&self) -> i32 {
        self.height
    }

    /// Clears all BGRA pixels to fully transparent `(0, 0, 0, 0)`.
    pub fn clear_transparent(&mut self) {
        let len = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        // SAFETY: `self.bits` owns `width * height * 4` writable bytes from `CreateDIBSection`.
        unsafe {
            ptr::write_bytes(self.bits, 0, len);
        }
    }

    /// Returns a read-only slice over the premultiplied BGRA pixel buffer (top-down).
    pub fn pixels_bgra(&self) -> &[u8] {
        let len = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        // SAFETY: `self.bits` is valid for `len` bytes for the lifetime of `&self`.
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }

    /// Reads `(b, g, r, a)` at `(x, y)` or `None` when out of bounds.
    pub fn pixel_bgra(&self, x: i32, y: i32) -> Option<(u8, u8, u8, u8)> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let px = self.pixels_bgra();
        Some((px[idx], px[idx + 1], px[idx + 2], px[idx + 3]))
    }

    /// Presents the DIB surface to a layered window using `ULW_ALPHA`.
    pub fn present_to_layered_window(&self, hwnd: HWND, x: i32, y: i32, source_alpha: u8) -> bool {
        if hwnd.is_invalid() {
            return false;
        }
        // SAFETY: Acquires screen DC, calls `UpdateLayeredWindow` with premultiplied alpha
        // blend descriptor, and always releases the screen DC.
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return false;
            }
            let dst = POINT { x, y };
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: source_alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ok = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                Some(&dst),
                Some(&size),
                Some(self.hdc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            let _ = ReleaseDC(None, screen_dc);
            ok
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object before deleting the owned bitmap and memory DC.
        unsafe {
            if !self.old_obj.is_invalid() {
                let _ = SelectObject(self.hdc, self.old_obj);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.hdc.is_invalid() {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

/// Callback invoked from the Win32 window procedure for overlay messages.
/// Wrapped in `catch_unwind` at the FFI boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayWindowMessage {
    Repaint,
    Tick,
    DisplaySettingsChanged,
    ForegroundChanged,
    NcDestroy,
    SetCursor,
    MouseWheel { delta: i16 },
    MiddleButtonDown,
    LeftButtonDown,
    MouseMove,
    LeftButtonUp,
}

type MessageHandler = Box<dyn FnMut(OverlayWindowMessage) -> Option<LRESULT>>;

/// Safe RAII wrapper around the native click-through layered Win32 overlay `HWND`.
///
/// Creating `OsdWindow` performs zero Win32 allocations; the `HWND` is created
/// lazily only when [`show`](Self::show) is called and destroyed on [`destroy`](Self::destroy)
/// or drop.
pub struct OsdWindow {
    hwnd: HWND,
    location: (i32, i32),
    size: (i32, i32),
    alpha: u8,
    handler: Option<Box<RefCell<MessageHandler>>>,
}

impl std::fmt::Debug for OsdWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OsdWindow")
            .field("has_hwnd", &self.has_handle())
            .field("location", &self.location)
            .field("size", &self.size)
            .field("alpha", &self.alpha)
            .finish()
    }
}

impl Default for OsdWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl OsdWindow {
    pub const fn new() -> Self {
        Self {
            hwnd: HWND(ptr::null_mut()),
            location: (50, 50),
            size: (350, 50),
            alpha: 255,
            handler: None,
        }
    }

    pub const fn has_handle(&self) -> bool {
        !self.hwnd.0.is_null()
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub const fn location(&self) -> (i32, i32) {
        self.location
    }

    pub const fn size(&self) -> (i32, i32) {
        self.size
    }

    pub const fn alpha(&self) -> u8 {
        self.alpha
    }

    pub fn set_alpha(&mut self, alpha: u8) {
        self.alpha = alpha;
    }

    pub fn set_message_handler<F>(&mut self, handler: F)
    where
        F: FnMut(OverlayWindowMessage) -> Option<LRESULT> + 'static,
    {
        let boxed: MessageHandler = Box::new(handler);
        let holder = Box::new(RefCell::new(boxed));
        if self.has_handle() {
            // SAFETY: Updates GWLP_USERDATA with pointer to heap-allocated `RefCell<MessageHandler>`
            // kept alive by `self.handler` until after `DestroyWindow`.
            unsafe {
                let _ = set_window_user_data(self.hwnd, holder.as_ref() as *const _ as isize);
            }
        }
        self.handler = Some(holder);
    }

    /// Clears the cached `HWND` after an external `WM_NCDESTROY` so `show()` can recreate it.
    pub fn reset_handle(&mut self) {
        self.hwnd = HWND(ptr::null_mut());
    }

    /// Creates the native layered window if not already created, clamped inside
    /// the primary monitor bounds, and shows it without activating foreground.
    pub fn show(&mut self) -> bool {
        if !self.has_handle() && !self.create_window_only() {
            return false;
        }
        // SAFETY: `SW_SHOWNOACTIVATE` displays the overlay without stealing focus.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        true
    }

    pub fn hide(&self) {
        if !self.has_handle() {
            return;
        }
        // SAFETY: Hides the valid overlay window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn post_message(&self, msg: u32) -> bool {
        if !self.has_handle() {
            return false;
        }
        // SAFETY: Posts an asynchronous custom message to our owned overlay HWND.
        unsafe { PostMessageW(Some(self.hwnd), msg, WPARAM(0), LPARAM(0)).is_ok() }
    }

    pub fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.location = (x, y);
        self.size = (width, height);
        if self.has_handle() {
            // SAFETY: Moves/resizes without changing Z-order or activating foreground.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn set_bounds_core(&mut self, x: i32, y: i32, width: i32, height: i32) {
        if self.location == (x, y) && self.size == (width, height) {
            return;
        }
        if self.has_handle() {
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
            if self.location == (x, y) {
                flags |= SWP_NOMOVE;
            }
            if self.size == (width, height) {
                flags |= SWP_NOSIZE;
            }
            // SAFETY: Updates valid HWND geometry without activating foreground.
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, x, y, width, height, flags);
            }
        }
        self.location = (x, y);
        self.size = (width, height);
    }

    pub fn set_transparent_style(&self, transparent: bool) {
        if !self.has_handle() {
            return;
        }
        // SAFETY: Toggles only `WS_EX_TRANSPARENT` while preserving all other ex-style bits.
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            let next = if transparent {
                style | WS_EX_TRANSPARENT.0 as i32
            } else {
                style & !(WS_EX_TRANSPARENT.0 as i32)
            };
            let _ = SetWindowLongW(self.hwnd, GWL_EXSTYLE, next);
        }
    }

    pub fn ensure_topmost(&self) {
        if !self.has_handle() {
            return;
        }
        // SAFETY: Only calls `SetWindowPos(HWND_TOPMOST)` when another window sits above us.
        unsafe {
            let prev = GetWindow(self.hwnd, GW_HWNDPREV).unwrap_or_default();
            if !prev.0.is_null() {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn capture_mouse(&self) {
        if self.has_handle() {
            // SAFETY: Captures mouse input during explicit Ctrl+Shift+Alt drag.
            unsafe {
                let _ = SetCapture(self.hwnd);
            }
        }
    }

    pub fn release_mouse() {
        // SAFETY: Releases active mouse capture when drag ends.
        unsafe {
            let _ = ReleaseCapture();
        }
    }

    pub fn set_cursor_shape(size_all: bool) {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            IDC_ARROW, IDC_HAND, IDC_SIZEALL,
        };
        let id = if size_all {
            IDC_SIZEALL
        } else if are_drag_keys_down() {
            IDC_HAND
        } else {
            IDC_ARROW
        };
        // SAFETY: Loads a standard system cursor and applies it immediately.
        unsafe {
            if let Ok(cursor) = LoadCursorW(None, id) {
                let _ = SetCursor(Some(cursor));
            }
        }
    }

    /// Destroys the underlying `HWND` and clears any registered user-data pointer.
    pub fn destroy(&mut self) {
        if !self.has_handle() {
            return;
        }
        let hwnd = self.hwnd;
        self.hwnd = HWND(ptr::null_mut());
        // SAFETY: Clears GWLP_USERDATA before destroying the window so `WM_NCDESTROY`
        // cannot dereference a dropped handler.
        unsafe {
            let _ = set_window_user_data(hwnd, 0);
            let _ = DestroyWindow(hwnd);
        }
        self.handler = None;
    }

    fn create_window_only(&mut self) -> bool {
        ensure_window_class();
        let bounds = primary_monitor_bounds();
        let (mut x, mut y) = self.location;
        let (w, h) = self.size;
        if x + w > bounds.right() {
            x = bounds.right() - w;
        }
        if y + h > bounds.bottom() {
            y = bounds.bottom() - h;
        }
        self.location = (x, y);

        let user_data = self
            .handler
            .as_ref()
            .map_or(ptr::null(), |b| b.as_ref() as *const _ as *const c_void);

        // SAFETY: Creates a native click-through layered popup window with no parent
        // and no activation. Class is already registered by `ensure_window_class`.
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into();
            let Ok(hwnd) = CreateWindowExW(
                OVERLAY_WINDOW_EX_STYLE,
                OVERLAY_WINDOW_CLASS,
                OVERLAY_WINDOW_TITLE,
                OVERLAY_WINDOW_STYLE,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst),
                Some(user_data),
            ) else {
                return false;
            };
            if hwnd.0.is_null() {
                return false;
            }
            if !user_data.is_null() {
                let _ = set_window_user_data(hwnd, user_data as isize);
            }
            self.hwnd = hwnd;
            true
        }
    }
}

impl Drop for OsdWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(target_pointer_width = "64")]
unsafe fn set_window_user_data(hwnd: HWND, value: isize) -> isize {
    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
        GWLP_USERDATA, SetWindowLongPtrW,
    };
    // SAFETY: Caller ensures `hwnd` is valid and `value` is either 0 or a live pinned pointer.
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, value) }
}

#[cfg(target_pointer_width = "64")]
unsafe fn get_window_user_data(hwnd: HWND) -> isize {
    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
        GWLP_USERDATA, GetWindowLongPtrW,
    };
    // SAFETY: Caller ensures `hwnd` is valid.
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mapped = match msg {
            WM_OVERLAY_REPAINT => Some(OverlayWindowMessage::Repaint),
            WM_OVERLAY_TICK => Some(OverlayWindowMessage::Tick),
            WM_OVERLAY_DISPLAY_CHANGED => Some(OverlayWindowMessage::DisplaySettingsChanged),
            WM_OVERLAY_FOREGROUND_CHANGED => Some(OverlayWindowMessage::ForegroundChanged),
            WM_NCDESTROY => Some(OverlayWindowMessage::NcDestroy),
            WM_SETCURSOR => Some(OverlayWindowMessage::SetCursor),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                Some(OverlayWindowMessage::MouseWheel { delta })
            }
            WM_MBUTTONDOWN => Some(OverlayWindowMessage::MiddleButtonDown),
            WM_LBUTTONDOWN => Some(OverlayWindowMessage::LeftButtonDown),
            WM_MOUSEMOVE => Some(OverlayWindowMessage::MouseMove),
            WM_LBUTTONUP => Some(OverlayWindowMessage::LeftButtonUp),
            _ => None,
        };

        if let Some(ev) = mapped {
            // SAFETY: Reads our own window's GWLP_USERDATA pointer; cleared prior to destroy.
            let ptr_val = unsafe { get_window_user_data(hwnd) };
            if ptr_val != 0 {
                // SAFETY: Pointer refers to live `RefCell<MessageHandler>` owned by `OsdWindow`.
                // `try_borrow_mut` prevents aliasing UB if the handler re-entrantly dispatches
                // another Win32 message on the same window.
                let handler_cell = unsafe { &*(ptr_val as *const RefCell<MessageHandler>) };
                if let Ok(mut handler) = handler_cell.try_borrow_mut()
                    && let Some(custom_result) = handler(ev)
                {
                    return custom_result;
                }
            }
        }

        // SAFETY: Delegates unhandled messages to the default Win32 window procedure.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }));

    result.unwrap_or(LRESULT(0))
}

/// Returns `true` when `Ctrl+Shift+Alt` are all held simultaneously.
pub fn are_drag_keys_down() -> bool {
    // SAFETY: Queries current keyboard async key state without mutating state.
    unsafe {
        (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
            && (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
            && (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0
    }
}

/// Returns the current cursor position in virtual-screen coordinates.
pub fn cursor_position() -> crate::layout::PointI {
    let mut pt = POINT::default();
    // SAFETY: Writes into valid stack-allocated `POINT`.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    crate::layout::PointI::new(pt.x, pt.y)
}

/// Returns the bounding rectangle of the monitor containing `point` (falling back
/// to the primary monitor).
pub fn monitor_bounds_at(point: crate::layout::PointI) -> crate::layout::RectI {
    // SAFETY: Queries monitor bounds for the given virtual-screen point.
    unsafe {
        let hmon = MonitorFromPoint(
            POINT {
                x: point.x,
                y: point.y,
            },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            return crate::layout::RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
    }
    crate::layout::RectI::new(0, 0, 1920, 1080)
}

/// Returns the bounding rectangle of the primary monitor.
pub fn primary_monitor_bounds() -> crate::layout::RectI {
    monitor_bounds_at(crate::layout::PointI::new(0, 0))
}

/// Queries the current foreground window and its owning process ID.
pub fn foreground_window_and_pid() -> (isize, u32) {
    // SAFETY: Reads the current foreground HWND and its process ID.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return (0, 0);
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (hwnd.0 as isize, pid)
    }
}

/// Looks up a process base name (without `.exe` extension) for a given PID.
pub fn process_name_for_pid(pid: u32) -> Option<String> {
    use preysense_platform::windows::Win32::Foundation::CloseHandle;
    use preysense_platform::windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    if pid == 0 {
        return None;
    }
    // SAFETY: Opens process with minimal query rights, reads image path, always closes handle.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            preysense_platform::windows_core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let slice = &buf[..len as usize];
        let start = slice
            .iter()
            .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
            .map_or(0, |pos| pos + 1);
        let file = &slice[start..];
        let stem = if file.len() >= 4
            && file[file.len() - 4] == b'.' as u16
            && (file[file.len() - 3] | 0x20) == b'e' as u16
            && (file[file.len() - 2] | 0x20) == b'x' as u16
            && (file[file.len() - 1] | 0x20) == b'e' as u16
        {
            &file[..file.len() - 4]
        } else {
            file
        };
        Some(String::from_utf16_lossy(stem))
    }
}

// ---------------------------------------------------------------------------
// ForegroundWindowEvents (RAII WinEventHook wrapper)
// ---------------------------------------------------------------------------

struct HookSharedState {
    current_window: AtomicIsize,
    disposed: AtomicBool,
    on_change: Box<dyn Fn(isize) + Send + Sync>,
}

/// Active WinEvent `EVENT_SYSTEM_FOREGROUND` notification hook owned by the
/// caller's Windows message loop.
pub struct ForegroundWindowEvents {
    hook: HWINEVENTHOOK,
    shared: Arc<HookSharedState>,
}

impl std::fmt::Debug for ForegroundWindowEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundWindowEvents")
            .field("is_available", &self.is_available())
            .field("current_window", &self.current_window())
            .finish()
    }
}

type ForegroundHookRegistry = Mutex<Vec<(usize, Arc<HookSharedState>)>>;

/// Registry mapping live `HWINEVENTHOOK` handles to `Arc<HookSharedState>`.
/// Avoids raw-pointer UAF on concurrent/re-entrant `Drop` and supports multiple instances.
fn active_foreground_hooks() -> &'static ForegroundHookRegistry {
    static HOOKS: OnceLock<ForegroundHookRegistry> = OnceLock::new();
    HOOKS.get_or_init(|| Mutex::new(Vec::new()))
}

impl ForegroundWindowEvents {
    pub fn start<F>(on_change: F) -> Self
    where
        F: Fn(isize) + Send + Sync + 'static,
    {
        let (initial, _) = foreground_window_and_pid();
        let shared = Arc::new(HookSharedState {
            current_window: AtomicIsize::new(initial),
            disposed: AtomicBool::new(false),
            on_change: Box::new(on_change),
        });

        // SAFETY: Registers an out-of-context foreground WinEvent hook whose static callback
        // is wrapped in `catch_unwind`, clones `Arc<HookSharedState>` from the registry, and
        // checks `disposed` before invoking the user callback.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_callback),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };

        if !hook.0.is_null() {
            let mut hooks = active_foreground_hooks()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            hooks.push((hook.0 as usize, Arc::clone(&shared)));
        }

        Self { hook, shared }
    }

    pub const fn is_available(&self) -> bool {
        !self.hook.0.is_null()
    }

    pub fn current_window(&self) -> isize {
        self.shared.current_window.load(Ordering::Acquire)
    }

    pub fn refresh(&self) {
        if self.shared.disposed.load(Ordering::Acquire) {
            return;
        }
        let (hwnd, _) = foreground_window_and_pid();
        self.shared.current_window.store(hwnd, Ordering::Release);
        (self.shared.on_change)(hwnd);
    }
}

impl Drop for ForegroundWindowEvents {
    fn drop(&mut self) {
        self.shared.disposed.store(true, Ordering::Release);
        if !self.hook.0.is_null() {
            let hook_key = self.hook.0 as usize;
            {
                let mut hooks = active_foreground_hooks()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                hooks.retain(|(id, _)| *id != hook_key);
            }
            // SAFETY: Unhooks the WinEvent hook owned by this instance. Any in-flight callback
            // holds its own `Arc<HookSharedState>` clone and observes `disposed == true`.
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
            self.hook = HWINEVENTHOOK(ptr::null_mut());
        }
    }
}

unsafe extern "system" fn win_event_callback(
    hook: HWINEVENTHOOK,
    event_type: u32,
    hwnd: HWND,
    _object_id: i32,
    _child_id: i32,
    _thread: u32,
    _time: u32,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if event_type != EVENT_SYSTEM_FOREGROUND || hook.0.is_null() {
            return;
        }
        let state = {
            let hooks = active_foreground_hooks()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            hooks
                .iter()
                .find(|(id, _)| *id == hook.0 as usize)
                .map(|(_, s)| Arc::clone(s))
        };
        let Some(state) = state else {
            return;
        };
        if state.disposed.load(Ordering::Acquire) {
            return;
        }
        let raw_hwnd = hwnd.0 as isize;
        state.current_window.store(raw_hwnd, Ordering::Release);
        (state.on_change)(raw_hwnd);
    }));
}
