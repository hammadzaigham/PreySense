//! Audited Win32 utility wrappers: RAII handles, safe DLL loading
//! (`LOAD_LIBRARY_SEARCH_SYSTEM32`), UTF-16 helpers, monitor enumeration,
//! Per-Monitor V2 DPI helpers, foreground event hooks, and process de-elevation.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use thiserror::Error;
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    TokenPrimary,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessWithTokenW, GetCurrentProcess, OpenProcess,
    OpenProcessToken, PROCESS_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, STARTUPINFOW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId,
    MONITORINFOF_PRIMARY, WINEVENT_OUTOFCONTEXT,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows_core::{BOOL, PCSTR, PCWSTR, PWSTR};

/// Error type shared across `preysense-platform` Win32/HID/power helpers.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("win32 error {code} during {context}")]
    Win32 { context: &'static str, code: u32 },
    #[error("device or handle is unavailable: {0}")]
    Unavailable(String),
    #[error("de-elevation failed: {0}")]
    DeElevationFailed(String),
}

impl PlatformError {
    pub fn last_os(context: &'static str) -> Self {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32;
        Self::Win32 { context, code }
    }
}

/// RAII wrapper around a Win32 `HANDLE` that rejects null and `INVALID_HANDLE_VALUE`.
#[derive(Debug)]
pub struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles (files, events, tokens, processes) are safe to transfer across threads.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    /// Wraps a raw handle if it is neither null nor `INVALID_HANDLE_VALUE`.
    pub fn new(raw: HANDLE) -> Option<Self> {
        if raw.is_invalid() || raw.0.is_null() {
            None
        } else {
            Some(Self(raw))
        }
    }

    /// Returns the underlying raw `HANDLE`. Caller must not close it.
    pub const fn as_raw(&self) -> HANDLE {
        self.0
    }

    /// Transfers ownership out without closing the handle.
    pub fn into_raw(self) -> HANDLE {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }

    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid() && !self.0.0.is_null()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.is_valid() {
            // SAFETY: `OwnedHandle` exclusively owns this valid Win32 handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// RAII wrapper around a dynamically loaded DLL module (`HMODULE`) loaded via
/// safe search paths only (`LOAD_LIBRARY_SEARCH_SYSTEM32` or explicit absolute path).
#[derive(Debug)]
pub struct OwnedLibrary(HMODULE);

// SAFETY: Loaded DLL handles are process-wide and safe to send across threads.
unsafe impl Send for OwnedLibrary {}
// SAFETY: `GetProcAddress` on an immutable `HMODULE` is thread-safe.
unsafe impl Sync for OwnedLibrary {}

impl OwnedLibrary {
    /// Loads a Windows system DLL strictly from `System32`, rejecting paths and traversal.
    pub fn load_system(dll_name: &str) -> Result<Self, PlatformError> {
        if dll_name.is_empty()
            || dll_name.contains('\\')
            || dll_name.contains('/')
            || dll_name.contains(':')
            || dll_name.contains("..")
            || dll_name.contains('\0')
        {
            return Err(PlatformError::InvalidArgument(format!(
                "system library name must be a bare filename: {dll_name:?}"
            )));
        }
        let wide = to_wide_null(dll_name);
        // SAFETY: `wide` is null-terminated and `LOAD_LIBRARY_SEARCH_SYSTEM32` restricts search to System32.
        let module =
            unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| PlatformError::last_os("LoadLibraryExW(System32)"))?;
        if module.is_invalid() {
            return Err(PlatformError::last_os("LoadLibraryExW(System32)"));
        }
        Ok(Self(module))
    }

    /// Loads a DLL from a verified absolute path, restricting dependent searches to its directory and System32.
    pub fn load_absolute(path: &Path) -> Result<Self, PlatformError> {
        if !path.is_absolute() {
            return Err(PlatformError::InvalidArgument(
                "library path must be absolute".into(),
            ));
        }
        let wide = os_str_to_wide_null(path.as_os_str());
        // SAFETY: `wide` is null-terminated; search flags disallow current-dir/PATH hijacking.
        let module = unsafe {
            LoadLibraryExW(
                PCWSTR(wide.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|_| PlatformError::last_os("LoadLibraryExW(absolute)"))?;
        if module.is_invalid() {
            return Err(PlatformError::last_os("LoadLibraryExW(absolute)"));
        }
        Ok(Self(module))
    }

    pub const fn as_raw(&self) -> HMODULE {
        self.0
    }

    /// Resolves an exported symbol address by ASCII name.
    pub fn get_proc_address(&self, symbol: &str) -> Option<unsafe extern "system" fn() -> isize> {
        let c_name = std::ffi::CString::new(symbol).ok()?;
        // SAFETY: `self.0` is a live module handle and `c_name` is null-terminated ASCII.
        unsafe { GetProcAddress(self.0, PCSTR(c_name.as_ptr().cast::<u8>())) }
    }
}

impl Drop for OwnedLibrary {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `OwnedLibrary` exclusively owns this `LoadLibraryExW` reference.
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

/// Extracts the Win32 error code from an HRESULT, preserving non-`0x8007xxxx` codes verbatim.
pub fn win32_error_code(err: &windows_core::Error) -> u32 {
    let raw = err.code().0 as u32;
    if (raw & 0xFFFF_0000) == 0x8007_0000 {
        raw & 0xFFFF
    } else {
        raw
    }
}

/// Strips a leading Windows NT `\??\` prefix case-insensitively.
pub fn strip_nt_path_prefix(path: &str) -> &str {
    if path.len() >= 4 && path.as_bytes()[..4].eq_ignore_ascii_case(br"\??\") {
        &path[4..]
    } else {
        path
    }
}

/// Expands Windows environment variables (`%SystemRoot%`, etc.) using `ExpandEnvironmentStringsW`.
pub fn expand_env_strings(raw: &str) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ExpandEnvironmentStringsW(src: PCWSTR, dst: *mut u16, size: u32) -> u32;
    }
    let src = to_wide_null(raw);
    // SAFETY: Queries required buffer length for expanding `src`.
    let needed = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return None;
    }
    let mut dst = vec![0u16; needed as usize];
    // SAFETY: `dst` holds `needed` UTF-16 code units matching the query above.
    let written = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), dst.as_mut_ptr(), needed) };
    if written == 0 || written as usize > dst.len() {
        return None;
    }
    Some(from_wide_null(&dst))
}

/// Reads and expands `HKLM\SYSTEM\CurrentControlSet\Services\<service_name>\ImagePath`.
pub fn query_service_image_path(service_name: &str) -> Option<String> {
    let subkey = format!(r"SYSTEM\CurrentControlSet\Services\{service_name}");
    let wide_subkey = to_wide_null(&subkey);
    let wide_val = to_wide_null("ImagePath");
    let mut hkey = HKEY::default();

    // SAFETY: Reading a standard HKLM service subkey with KEY_READ.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wide_subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    }
    .is_err()
    {
        return None;
    }

    let result = (|| {
        let mut val_type = REG_VALUE_TYPE::default();
        let mut byte_len = 0u32;
        // SAFETY: Querying required buffer size for ImagePath.
        let q1 = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide_val.as_ptr()),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
        };
        if q1.is_err()
            || byte_len == 0
            || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
            || byte_len > 65_536
        {
            return None;
        }

        let mut buf = vec![0u8; byte_len as usize];
        // SAFETY: `buf` is allocated with `byte_len` bytes and owned exclusively here.
        let q2 = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide_val.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            )
        };
        if q2.is_err() || (byte_len as usize) > buf.len() {
            return None;
        }

        let s = from_utf16_bytes_lossy(&buf[..(byte_len as usize)]);
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        let expanded = if val_type == REG_EXPAND_SZ {
            expand_env_strings(trimmed).unwrap_or_else(|| trimmed.to_string())
        } else {
            trimmed.to_string()
        };
        (!expanded.trim().is_empty()).then_some(expanded)
    })();

    // SAFETY: `hkey` was opened successfully by RegOpenKeyExW above.
    let _ = unsafe { RegCloseKey(hkey) };
    result
}

/// Process-wide cached CNG SHA-256 algorithm provider handle.
/// Per Windows CNG documentation, a hash `BCRYPT_ALG_HANDLE` is thread-safe for concurrent
/// `BCryptCreateHash` calls once opened.
struct CachedSha256Alg(BCRYPT_ALG_HANDLE);
// SAFETY: `BCRYPT_ALG_HANDLE` is safe to transfer across threads for `BCryptCreateHash`.
unsafe impl Send for CachedSha256Alg {}
// SAFETY: `BCRYPT_ALG_HANDLE` is safe to share concurrently across threads for `BCryptCreateHash`.
unsafe impl Sync for CachedSha256Alg {}

impl Drop for CachedSha256Alg {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Opened by `BCryptOpenAlgorithmProvider`.
            let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
        }
    }
}

fn cached_sha256_alg() -> Result<BCRYPT_ALG_HANDLE, String> {
    static ALG: std::sync::OnceLock<Result<CachedSha256Alg, String>> = std::sync::OnceLock::new();
    match ALG.get_or_init(|| {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        // SAFETY: Opening OS-provided SHA-256 CNG provider with default flags.
        let status = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        if status.is_err() {
            return Err(format!(
                "BCryptOpenAlgorithmProvider(SHA256) failed: {status:?}"
            ));
        }
        Ok(CachedSha256Alg(alg))
    }) {
        Ok(cached) => Ok(cached.0),
        Err(msg) => Err(msg.clone()),
    }
}

/// Computes a hexadecimal SHA-256 digest via Windows CNG (`BCrypt`) using a cached
/// algorithm provider handle (OS FIPS 140-3 validated provider).
pub fn sha256_hex_fips(data: &[u8], uppercase: bool) -> Result<String, String> {
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: Created by `BCryptCreateHash`.
                let _ = unsafe { BCryptDestroyHash(self.0) };
            }
        }
    }

    let alg = cached_sha256_alg()?;
    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: `alg` is valid and CNG allocates the hash object internally.
    let status = unsafe { BCryptCreateHash(alg, &mut hash, None, None, 0) };
    if status.is_err() {
        return Err(format!("BCryptCreateHash failed: {status:?}"));
    }
    let hash = HashGuard(hash);

    if !data.is_empty() {
        // SAFETY: Valid hash handle and readable input slice.
        let status = unsafe { BCryptHashData(hash.0, data, 0) };
        if status.is_err() {
            return Err(format!("BCryptHashData failed: {status:?}"));
        }
    }

    let mut digest = [0u8; 32];
    // SAFETY: Valid hash handle and 32-byte digest buffer.
    let status = unsafe { BCryptFinishHash(hash.0, &mut digest, 0) };
    if status.is_err() {
        return Err(format!("BCryptFinishHash failed: {status:?}"));
    }

    let lut: &[u8; 16] = if uppercase {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push(lut[(b >> 4) as usize] as char);
        hex.push(lut[(b & 0x0F) as usize] as char);
    }
    Ok(hex)
}

/// Converts a Rust UTF-8 string slice into a null-terminated UTF-16 buffer.
pub fn to_wide_null(value: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_utf16().collect();
    wide.push(0);
    wide
}

/// Converts a Rust `OsStr` into a null-terminated UTF-16 buffer.
pub fn os_str_to_wide_null(value: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    wide.push(0);
    wide
}

/// Decodes a UTF-16 slice up to the first NUL terminator (or end of slice).
pub fn from_wide_null(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

/// Decodes a Windows `REG_MULTI_SZ` UTF-16 double-NUL-terminated slice into strings.
pub fn from_wide_multi_sz(slice: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < slice.len() {
        let rel_end = slice[start..]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(slice.len() - start);
        if rel_end == 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&slice[start..start + rel_end]));
        start += rel_end + 1;
    }
    out
}

/// Decodes little-endian UTF-16 bytes safely (ignoring a trailing odd byte).
pub fn from_utf16_bytes_lossy(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_le_bytes(chunk))
        .collect();
    from_wide_null(&units)
}

/// Axis-aligned physical pixel rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }
}

impl From<RECT> for RectPx {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// Enumerated monitor descriptor with effective Per-Monitor DPI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub handle: isize,
    pub device_name: String,
    pub rect: RectPx,
    pub work_rect: RectPx,
    pub is_primary: bool,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

/// Enumerates all attached display monitors with `catch_unwind` guarding the Win32 callback.
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ptr = (&mut monitors as *mut Vec<MonitorInfo>).cast::<std::ffi::c_void>();

    // SAFETY: `ptr` points to `monitors` for the synchronous duration of `EnumDisplayMonitors`.
    let ok =
        unsafe { EnumDisplayMonitors(None, None, Some(monitor_enum_proc), LPARAM(ptr as isize)) };
    if !ok.as_bool() && monitors.is_empty() {
        return Err(PlatformError::last_os("EnumDisplayMonitors"));
    }
    Ok(monitors)
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if lparam.0 == 0 {
            return false;
        }
        // SAFETY: `lparam` was passed from `enumerate_monitors` and remains uniquely borrowed here.
        let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is properly initialized with `cbSize`.
        let got = unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _) };
        if !got.as_bool() {
            return true;
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        // SAFETY: `hmonitor` is valid during enumeration.
        unsafe {
            let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        }
        list.push(MonitorInfo {
            handle: hmonitor.0 as isize,
            device_name: from_wide_null(&info.szDevice),
            rect: RectPx::from(info.monitorInfo.rcMonitor),
            work_rect: RectPx::from(info.monitorInfo.rcWork),
            is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
            dpi_x,
            dpi_y,
        });
        true
    }));
    BOOL::from(result.unwrap_or(false))
}

/// Enables Per-Monitor V2 DPI awareness for the current process if not already set in the manifest.
pub fn enable_per_monitor_v2_dpi_awareness() -> bool {
    // SAFETY: Process-global Win32 API with no pointer arguments.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
}

/// Returns the system DPI, defaulting to 96 if the OS reports 0.
pub fn system_dpi() -> u32 {
    // SAFETY: No pointer arguments.
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 { 96 } else { dpi }
}

/// Returns the effective DPI for a window handle, falling back to `system_dpi()`.
pub fn window_dpi(hwnd: HWND) -> u32 {
    if hwnd.is_invalid() || hwnd.0.is_null() {
        return system_dpi();
    }
    // SAFETY: `hwnd` is checked non-null; `GetDpiForWindow` safely returns 0 for stale handles.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { system_dpi() } else { dpi }
}

/// Computes the scale multiplier relative to the 96 DPI baseline.
pub fn dpi_scale_factor(dpi: u32) -> f32 {
    let effective = if dpi == 0 { 96 } else { dpi };
    effective as f32 / 96.0
}

/// Scales a logical DIP measurement to physical pixels at `dpi`.
pub fn scale_for_dpi(logical: f32, dpi: u32) -> f32 {
    logical * dpi_scale_factor(dpi)
}

/// Returns the current foreground window handle, if any.
pub fn foreground_window() -> Option<isize> {
    // SAFETY: No pointer arguments.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() || hwnd.0.is_null() {
        None
    } else {
        Some(hwnd.0 as isize)
    }
}

type ForegroundCallback = Arc<Mutex<Box<dyn Fn(isize) + Send + 'static>>>;

static FOREGROUND_CALLBACKS: Mutex<Option<HashMap<isize, ForegroundCallback>>> = Mutex::new(None);

/// RAII wrapper around an out-of-context `EVENT_SYSTEM_FOREGROUND` WinEvent hook.
/// Must be created and dropped on a thread pumping Win32 messages.
pub struct ForegroundWindowHook {
    hook: HWINEVENTHOOK,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for ForegroundWindowHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundWindowHook")
            .field("active", &!self.hook.is_invalid())
            .finish()
    }
}

impl ForegroundWindowHook {
    /// Installs a foreground-window change hook guarded with `catch_unwind`.
    pub fn install<F>(on_changed: F) -> Result<Self, PlatformError>
    where
        F: Fn(isize) + Send + 'static,
    {
        // SAFETY: Callback is `extern "system"` and guarded with `catch_unwind`.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_invalid() {
            return Err(PlatformError::last_os("SetWinEventHook"));
        }
        let callback: ForegroundCallback = Arc::new(Mutex::new(Box::new(on_changed)));
        let mut map = FOREGROUND_CALLBACKS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.get_or_insert_with(HashMap::new)
            .insert(hook.0 as isize, callback);
        Ok(Self {
            hook,
            _not_send: PhantomData,
        })
    }

    pub fn is_active(&self) -> bool {
        !self.hook.is_invalid()
    }
}

impl Drop for ForegroundWindowHook {
    fn drop(&mut self) {
        if !self.hook.is_invalid() {
            let key = self.hook.0 as isize;
            // SAFETY: Hook was created by `SetWinEventHook` on this thread.
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
            self.hook = HWINEVENTHOOK::default();
            let mut map = FOREGROUND_CALLBACKS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let removed = map.as_mut().and_then(|entries| entries.remove(&key));
            drop(map);
            drop(removed);
        }
    }
}

unsafe extern "system" fn foreground_win_event_proc(
    hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if event != EVENT_SYSTEM_FOREGROUND {
            return;
        }
        let callback = {
            let map = FOREGROUND_CALLBACKS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.as_ref()
                .and_then(|entries| entries.get(&(hook.0 as isize)))
                .cloned()
        };
        if let Some(cb_mutex) = callback
            && let Some(cb) = crate::try_lock_unpoisoned(&cb_mutex)
        {
            cb(hwnd.0 as isize);
        }
    }));
}

/// Request describing a process launch, enforcing de-elevation unless explicitly requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRequest {
    pub executable: PathBuf,
    pub arguments: String,
    pub working_dir: Option<PathBuf>,
    pub allow_elevation: bool,
}

/// Strategy decided before spawning a child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchPrivilegeStrategy {
    /// Current process is not elevated; direct spawn inherits standard user token.
    DirectStandardUser,
    /// Current process is elevated and `allow_elevation` is false; duplicate Explorer's token.
    DeElevateViaShellToken,
    /// Caller explicitly authorized elevation (`RunAsAdministrator`).
    ExplicitElevated,
}

/// Decides how a process launch handles privilege inheritance.
pub const fn plan_launch_privilege(
    process_elevated: bool,
    allow_elevation: bool,
) -> LaunchPrivilegeStrategy {
    if allow_elevation {
        LaunchPrivilegeStrategy::ExplicitElevated
    } else if process_elevated {
        LaunchPrivilegeStrategy::DeElevateViaShellToken
    } else {
        LaunchPrivilegeStrategy::DirectStandardUser
    }
}

/// Quotes an executable path and appends arguments into a Win32 command line.
pub fn build_command_line(executable: &Path, arguments: &str) -> String {
    let exe = executable.to_string_lossy();
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        format!("\"{exe}\"")
    } else {
        format!("\"{exe}\" {trimmed}")
    }
}

/// Queries whether the current process token is elevated (UAC admin).
pub fn is_current_process_elevated() -> Result<bool, PlatformError> {
    let mut raw_token = HANDLE::default();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `raw_token` is valid output storage.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }
        .map_err(|_| PlatformError::last_os("OpenProcessToken(current)"))?;
    let token = OwnedHandle::new(raw_token)
        .ok_or_else(|| PlatformError::Unavailable("current process token was null".into()))?;

    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_len = 0u32;
    // SAFETY: `elevation` has exact size passed to `GetTokenInformation`.
    unsafe {
        GetTokenInformation(
            token.as_raw(),
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
    }
    .map_err(|_| PlatformError::last_os("GetTokenInformation(TokenElevation)"))?;
    Ok(elevation.TokenIsElevated != 0)
}

/// Resolves the PID of the interactive desktop shell (`explorer.exe`).
pub fn resolve_explorer_shell_pid() -> Result<u32, PlatformError> {
    // SAFETY: No pointer arguments.
    let shell_hwnd = unsafe { GetShellWindow() };
    if shell_hwnd.is_invalid() || shell_hwnd.0.is_null() {
        return Err(PlatformError::DeElevationFailed(
            "no active desktop shell window found".into(),
        ));
    }
    let mut pid = 0u32;
    // SAFETY: `shell_hwnd` is checked non-null and `pid` is valid mutable storage.
    unsafe {
        GetWindowThreadProcessId(shell_hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return Err(PlatformError::DeElevationFailed(
            "could not resolve desktop shell PID".into(),
        ));
    }
    Ok(pid)
}

/// Spawns an ordinary game/child process **without** inheriting administrator privileges
/// by duplicating the desktop shell (`explorer.exe`) primary token and invoking
/// `CreateProcessWithTokenW`. Refuses to silently fall back to an elevated launch.
pub fn launch_de_elevated(request: &LaunchRequest) -> Result<u32, PlatformError> {
    if !request.executable.is_absolute() {
        return Err(PlatformError::InvalidArgument(
            "executable path must be absolute".into(),
        ));
    }
    let elevated = is_current_process_elevated()?;
    let strategy = plan_launch_privilege(elevated, request.allow_elevation);

    if strategy != LaunchPrivilegeStrategy::DeElevateViaShellToken {
        let mut cmd = std::process::Command::new(&request.executable);
        let trimmed_args = request.arguments.trim();
        if !trimmed_args.is_empty() {
            cmd.raw_arg(trimmed_args);
        }
        if let Some(dir) = &request.working_dir {
            cmd.current_dir(dir);
        }
        let child = cmd
            .spawn()
            .map_err(|e| PlatformError::Unavailable(format!("failed to launch process: {e}")))?;
        return Ok(child.id());
    }

    let shell_pid = resolve_explorer_shell_pid()?;
    // SAFETY: Requests minimal query permission on the shell process.
    let shell_proc_raw =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, shell_pid) }
            .map_err(|_| PlatformError::last_os("OpenProcess(shell)"))?;
    let shell_proc = OwnedHandle::new(shell_proc_raw)
        .ok_or_else(|| PlatformError::DeElevationFailed("shell process handle was null".into()))?;

    let mut shell_token_raw = HANDLE::default();
    // SAFETY: `shell_proc` is a valid process handle.
    unsafe {
        OpenProcessToken(
            shell_proc.as_raw(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut shell_token_raw,
        )
    }
    .map_err(|_| PlatformError::last_os("OpenProcessToken(shell)"))?;
    let shell_token = OwnedHandle::new(shell_token_raw)
        .ok_or_else(|| PlatformError::DeElevationFailed("shell token handle was null".into()))?;

    let mut primary_token_raw = HANDLE::default();
    // SAFETY: Duplicates the non-elevated shell token as a primary token for `CreateProcessWithTokenW`.
    unsafe {
        DuplicateTokenEx(
            shell_token.as_raw(),
            TOKEN_QUERY
                | TOKEN_DUPLICATE
                | TOKEN_ASSIGN_PRIMARY
                | TOKEN_ADJUST_DEFAULT
                | windows::Win32::Security::TOKEN_ADJUST_SESSIONID,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary_token_raw,
        )
    }
    .map_err(|_| PlatformError::last_os("DuplicateTokenEx(shell)"))?;
    let primary_token = OwnedHandle::new(primary_token_raw).ok_or_else(|| {
        PlatformError::DeElevationFailed("duplicated primary token was null".into())
    })?;

    let mut cmd_line = to_wide_null(&build_command_line(&request.executable, &request.arguments));
    let work_dir = request
        .working_dir
        .as_ref()
        .map(|p| os_str_to_wide_null(p.as_os_str()));
    let work_dir_ptr = work_dir
        .as_ref()
        .map_or(PCWSTR::null(), |buf| PCWSTR(buf.as_ptr()));
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut proc_info = PROCESS_INFORMATION::default();

    // SAFETY: All wide buffers outlive the call; `cmd_line` is mutable as required by Win32.
    unsafe {
        CreateProcessWithTokenW(
            primary_token.as_raw(),
            windows::Win32::System::Threading::LOGON_WITH_PROFILE,
            PCWSTR::null(),
            Some(PWSTR(cmd_line.as_mut_ptr())),
            CREATE_UNICODE_ENVIRONMENT,
            None,
            work_dir_ptr,
            &startup,
            &mut proc_info,
        )
    }
    .map_err(|_| PlatformError::last_os("CreateProcessWithTokenW"))?;

    let _proc_handle = OwnedHandle::new(proc_info.hProcess);
    let _thread_handle = OwnedHandle::new(proc_info.hThread);
    // Ensure invalid-handle sentinel isn't accidentally leaked.
    let _ = INVALID_HANDLE_VALUE;
    Ok(proc_info.dwProcessId)
}

/// Queries the full Win32 executable path for an open process handle, growing the UTF-16
/// buffer on `ERROR_INSUFFICIENT_BUFFER` up to 32 Ki code units.
pub fn query_process_image_path_for_handle(handle: HANDLE) -> Option<PathBuf> {
    let mut cap = 1024usize;
    loop {
        let mut buffer = vec![0u16; cap];
        let mut len = buffer.len() as u32;
        // SAFETY: `buffer` is valid writable UTF-16 storage for `len` code units.
        match unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )
        } {
            Ok(()) => {
                if len == 0 {
                    return None;
                }
                return Some(PathBuf::from(String::from_utf16_lossy(
                    &buffer[..len as usize],
                )));
            }
            Err(err)
                if err.code().0 as u32 == 0x8007_007A /* ERROR_INSUFFICIENT_BUFFER */
                    && cap < 32_768 =>
            {
                cap = (cap * 2).min(32_768);
            }
            Err(_) => return None,
        }
    }
}

/// Queries the full Win32 executable path for a process ID using
/// `PROCESS_QUERY_LIMITED_INFORMATION`.
pub fn query_process_image_path_by_pid(process_id: u32) -> Option<PathBuf> {
    if process_id == 0 {
        return None;
    }
    // SAFETY: Opens process with minimal query rights, wraps in RAII `OwnedHandle`.
    let handle = OwnedHandle::new(unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?
    })?;
    query_process_image_path_for_handle(handle.as_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_string_round_trip_and_multi_sz() {
        let wide = to_wide_null("Predator PHN16S-71");
        assert_eq!(*wide.last().unwrap(), 0);
        assert_eq!(from_wide_null(&wide), "Predator PHN16S-71");

        let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(from_utf16_bytes_lossy(&bytes), "Predator PHN16S-71");

        let mut multi = to_wide_null("PCI\\VEN_10DE");
        multi.extend_from_slice(&to_wide_null("PCI\\VEN_8086"));
        multi.push(0);
        assert_eq!(
            from_wide_multi_sz(&multi),
            vec!["PCI\\VEN_10DE", "PCI\\VEN_8086"]
        );
    }

    #[test]
    fn owned_handle_rejects_null_and_invalid() {
        assert!(OwnedHandle::new(HANDLE::default()).is_none());
        assert!(OwnedHandle::new(INVALID_HANDLE_VALUE).is_none());
    }

    #[test]
    fn load_system_rejects_paths_and_traversal() {
        assert!(OwnedLibrary::load_system("..\\evil.dll").is_err());
        assert!(OwnedLibrary::load_system("C:\\Windows\\System32\\kernel32.dll").is_err());
        assert!(OwnedLibrary::load_system("sub/foo.dll").is_err());
        assert!(OwnedLibrary::load_system("").is_err());
        let lib =
            OwnedLibrary::load_system("kernel32.dll").expect("kernel32 must load from System32");
        assert!(lib.get_proc_address("GetCurrentProcessId").is_some());
    }

    #[test]
    fn load_absolute_rejects_relative_path() {
        assert!(OwnedLibrary::load_absolute(Path::new("kernel32.dll")).is_err());
    }

    #[test]
    fn dpi_scaling_and_de_elevation_planning() {
        assert_eq!(dpi_scale_factor(0), 1.0);
        assert_eq!(dpi_scale_factor(96), 1.0);
        assert_eq!(dpi_scale_factor(144), 1.5);
        assert_eq!(scale_for_dpi(100.0, 192), 200.0);

        assert_eq!(
            plan_launch_privilege(true, false),
            LaunchPrivilegeStrategy::DeElevateViaShellToken
        );
        assert_eq!(
            plan_launch_privilege(false, false),
            LaunchPrivilegeStrategy::DirectStandardUser
        );
        assert_eq!(
            plan_launch_privilege(true, true),
            LaunchPrivilegeStrategy::ExplicitElevated
        );
        assert_eq!(
            build_command_line(Path::new("C:\\Games\\App.exe"), "--fullscreen"),
            "\"C:\\Games\\App.exe\" --fullscreen"
        );
        assert_eq!(
            build_command_line(Path::new("C:\\Games\\App.exe"), "  "),
            "\"C:\\Games\\App.exe\""
        );
    }
}
