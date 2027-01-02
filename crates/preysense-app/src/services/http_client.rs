//! Native WinHTTP HTTPS-only client implementing `preysense_core::updater::UpdateTransport`
//! and bounded HTTPS downloads for Steam / SteamGridDB artwork without pulling in
//! `reqwest`, `hyper`, `tokio`, or OpenSSL.
//!
//! Security invariants:
//! - HTTPS only (`WINHTTP_FLAG_SECURE`), rejecting plain HTTP, credentials in URLs,
//!   and unexpected ports.
//! - Automatic redirects disabled (`WINHTTP_OPTION_REDIRECT_POLICY_NEVER`); each
//!   redirect hop (max 5) is explicitly validated against the allowed host policy.
//! - Strict response size cap and timeouts.
//! - Reuses `preysense_driver::scm::sha256_hex_fips` for package verification.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use preysense_core::updater::UpdateTransport;
use preysense_platform::windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR};

use crate::update_policy::{LATEST_RELEASE_API, is_trusted_github_url};

fn user_agent() -> String {
    format!("PreySense/{}", preysense_defs::APP_VERSION)
}
const MAX_REDIRECT_HOPS: u32 = 5;
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_BINARY_BYTES: usize = 128 * 1024 * 1024;
const CONNECT_TIMEOUT_MS: i32 = 10_000;
const SEND_RECV_TIMEOUT_MS: i32 = 20_000;

/// Enables TLS 1.2 + TLS 1.3 on a WinHTTP session, falling back to TLS 1.2 on older builds.
fn configure_winhttp_tls(session: *mut c_void) {
    let tls12_13 = (WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3)
        .to_ne_bytes();
    // SAFETY: `session` is an open WinHTTP session handle and `tls12_13` holds a `u32`.
    let res = unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&tls12_13),
        )
    };
    if res.is_err() {
        let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2.to_ne_bytes();
        // SAFETY: `session` is an open WinHTTP session handle and `tls12` holds a `u32`.
        let _ = unsafe {
            WinHttpSetOption(Some(session), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&tls12))
        };
    }
}

/// Returns `true` for WinHTTP timeout, connect, DNS, or auto-proxy/WPAD failures that may
/// succeed over a direct (`WINHTTP_ACCESS_TYPE_NO_PROXY`) connection. Never matches TLS errors.
fn should_retry_direct(detail: &str) -> bool {
    const RETRYABLE_HRESULTS: &[&str] = &[
        "0x80072EE2", // ERROR_WINHTTP_TIMEOUT
        "0x80072EFD", // ERROR_WINHTTP_CANNOT_CONNECT
        "0x80072EE7", // ERROR_WINHTTP_NAME_NOT_RESOLVED
        "0x80072F86", // ERROR_WINHTTP_AUTO_PROXY_SERVICE_ERROR
        "0x80072F88", // ERROR_WINHTTP_AUTODETECTION_FAILED
        "0x80072F8A", // ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT
    ];
    let upper = detail.to_ascii_uppercase();
    RETRYABLE_HRESULTS
        .iter()
        .any(|code| upper.contains(&code.to_ascii_uppercase()))
}

fn open_winhttp_session(
    access_type: WINHTTP_ACCESS_TYPE,
    resolve_connect_ms: i32,
    send_recv_ms: i32,
) -> Option<WinHttpHandle> {
    let ua = HSTRING::from(user_agent());
    // SAFETY: `ua` is valid null-terminated UTF-16; no proxy strings are supplied.
    let session_raw = unsafe {
        WinHttpOpen(
            &ua,
            access_type,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session_raw.is_null() {
        return None;
    }
    let session = WinHttpHandle(session_raw);
    configure_winhttp_tls(session.0);
    // SAFETY: `session.0` is an open WinHTTP session handle.
    let _ = unsafe {
        WinHttpSetTimeouts(
            session.0,
            resolve_connect_ms,
            resolve_connect_ms,
            send_recv_ms,
            send_recv_ms,
        )
    };
    Some(session)
}

/// Parsed HTTPS URL components without adding a `url` crate dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHttpsUrl {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl ParsedHttpsUrl {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.len() <= 8
            || !trimmed
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        {
            return Err("Only HTTPS URLs are permitted.".to_owned());
        }
        let rest = &trimmed[8..];
        let path_idx = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..path_idx];
        if authority.is_empty()
            || authority.contains('@')
            || authority.contains('\\')
            || authority
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("URL authority is empty or contains invalid characters.".to_owned());
        }
        let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
            let parsed_port = p
                .parse::<u16>()
                .map_err(|_| "URL contains an invalid port.".to_owned())?;
            if parsed_port != 443 {
                return Err("Only standard HTTPS port 443 is permitted.".to_owned());
            }
            (h, parsed_port)
        } else {
            (authority, 443)
        };
        if host.is_empty() || host.contains([' ', '\r', '\n', '\t']) {
            return Err("URL host is invalid.".to_owned());
        }
        let mut path_and_query = if path_idx < rest.len() {
            let tail = &rest[path_idx..];
            let frag_end = tail.find('#').unwrap_or(tail.len());
            tail[..frag_end].to_owned()
        } else {
            "/".to_owned()
        };
        if path_and_query.is_empty() {
            path_and_query.push('/');
        } else if path_and_query.starts_with('?') {
            path_and_query.insert(0, '/');
        }
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
            path_and_query,
        })
    }
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was obtained from a successful `WinHttp*` open/connect call.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn query_status_code(request: *mut c_void) -> Result<u32, String> {
    let mut code: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    // SAFETY: `code` is a valid mutable `u32` buffer matching `size`.
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .map_err(|e| format!("WinHttpQueryHeaders(status) failed: {e}"))?;
    Ok(code)
}

fn resolve_redirect_url(base_url: &str, location: &str) -> String {
    let loc = location.trim();
    if loc
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        || loc
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
    {
        return loc.to_owned();
    }
    let Ok(base) = ParsedHttpsUrl::parse(base_url) else {
        return loc.to_owned();
    };
    let origin = if base.port == 443 {
        format!("https://{}", base.host)
    } else {
        format!("https://{}:{}", base.host, base.port)
    };
    if loc.starts_with("//") {
        format!("https:{loc}")
    } else if loc.starts_with('/') {
        format!("{origin}{loc}")
    } else {
        let base_path = base.path_and_query.split('?').next().unwrap_or("/");
        let dir = base_path
            .rsplit_once('/')
            .map_or("/", |(prefix, _)| prefix);
        let prefix = if dir.ends_with('/') { dir } else { &format!("{dir}/") };
        format!("{origin}{prefix}{loc}")
    }
}

fn query_location_header(request: *mut c_void) -> Option<String> {
    let mut size: u32 = 0;
    // SAFETY: Probes required byte length with null buffer.
    let _ = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            None,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    if size == 0 || size > 16 * 1024 {
        return None;
    }
    let units = (size as usize).div_ceil(2);
    let mut buf = vec![0u16; units];
    let mut byte_len = (units * 2) as u32;
    // SAFETY: `buf` provides `byte_len` writable bytes for the UTF-16 header value.
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut byte_len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let char_count = (byte_len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..char_count]);
    let trimmed = text.trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Performs a bounded HTTPS GET with manual redirect validation and explicit headers.
/// `authorization_bearer` is sent ONLY on the initial request and is NEVER forwarded
/// across redirects; callers querying authenticated APIs should pass `max_redirects = 0`.
pub fn https_get_bytes_with_options(
    initial_url: &str,
    max_bytes: usize,
    max_redirects: u32,
    accept_header: &str,
    authorization_bearer: Option<&str>,
    allow_url: impl Fn(&str) -> bool,
) -> Result<Vec<u8>, String> {
    if !allow_url(initial_url) {
        return Err("URL rejected by HTTPS host allowlist.".to_owned());
    }
    let mut last_err = None;
    let mut current_url = initial_url.to_owned();
    for access_type in [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY] {
        let Some(session) = open_winhttp_session(access_type, CONNECT_TIMEOUT_MS, SEND_RECV_TIMEOUT_MS) else {
            last_err = Some("WinHttpOpen failed.".to_owned());
            continue;
        };
        match https_get_bytes_on_session(
            &session,
            &mut current_url,
            max_bytes,
            max_redirects,
            accept_header,
            authorization_bearer,
            &allow_url,
        ) {
            Ok(bytes) => return Ok(bytes),
            Err(err) => {
                if access_type == WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY && should_retry_direct(&err) {
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| "WinHttpOpen failed.".to_owned()))
}

fn https_get_bytes_on_session(
    session: &WinHttpHandle,
    current_url: &mut String,
    max_bytes: usize,
    max_redirects: u32,
    accept_header: &str,
    authorization_bearer: Option<&str>,
    allow_url: &impl Fn(&str) -> bool,
) -> Result<Vec<u8>, String> {
    for hop in 0..=max_redirects {
        let parsed = ParsedHttpsUrl::parse(current_url)?;
        let host_w = HSTRING::from(parsed.host.as_str());
        // SAFETY: `session.0` is valid and `host_w` is null-terminated UTF-16.
        let conn_raw = unsafe { WinHttpConnect(session.0, &host_w, parsed.port, 0) };
        if conn_raw.is_null() {
            return Err("WinHttpConnect failed.".to_owned());
        }
        let conn = WinHttpHandle(conn_raw);

        let verb_w = HSTRING::from("GET");
        let path_w = HSTRING::from(parsed.path_and_query.as_str());
        // SAFETY: `conn.0` is valid; `WINHTTP_FLAG_SECURE` enforces TLS.
        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn.0,
                &verb_w,
                &path_w,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if req_raw.is_null() {
            return Err("WinHttpOpenRequest failed.".to_owned());
        }
        let req = WinHttpHandle(req_raw);

        let policy_bytes = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        // SAFETY: `policy_bytes` holds the native-endian `u32` option value for `WINHTTP_OPTION_REDIRECT_POLICY`.
        // Fail closed if WinHTTP cannot disable automatic redirects so allowlists and Bearer headers hold.
        unsafe {
            WinHttpSetOption(
                Some(req.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy_bytes),
            )
        }
        .map_err(|e| format!("WinHttpSetOption(REDIRECT_POLICY_NEVER) failed: {e}"))?;

        let mut header_text = format!("Accept: {accept_header}\r\n");
        if hop == 0
            && let Some(token) = authorization_bearer
            && !token.trim().is_empty()
            && !token.contains(['\r', '\n'])
        {
            header_text.push_str("Authorization: Bearer ");
            header_text.push_str(token.trim());
            header_text.push_str("\r\n");
        }
        let headers = HSTRING::from(header_text.as_str());
        // SAFETY: `req.0` is valid and `headers` is valid UTF-16.
        unsafe { WinHttpSendRequest(req.0, Some(&headers), None, 0, 0, 0) }
            .map_err(|e| format!("WinHttpSendRequest failed: {e}"))?;
        // SAFETY: `WinHttpSendRequest` completed successfully on `req.0`.
        unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) }
            .map_err(|e| format!("WinHttpReceiveResponse failed: {e}"))?;

        let status = query_status_code(req.0)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop >= max_redirects {
                return Err("Redirect refused or exceeded maximum HTTPS redirect hops.".to_owned());
            }
            let raw_next = query_location_header(req.0)
                .ok_or_else(|| "Redirect response missing Location header.".to_owned())?;
            let next = resolve_redirect_url(current_url, &raw_next);
            if !allow_url(&next) {
                return Err("Redirect URL rejected by HTTPS host allowlist.".to_owned());
            }
            *current_url = next;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTPS request returned status {status}."));
        }

        let content_length = query_content_length(req.0);
        if content_length.is_some_and(|len| len > max_bytes as u64) {
            return Err("HTTPS response exceeded maximum allowed size.".to_owned());
        }
        let mut body = Vec::with_capacity(content_length.unwrap_or(0) as usize);
        loop {
            let mut avail: u32 = 0;
            // SAFETY: `req.0` has received response headers and `avail` is a valid out pointer.
            unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) }
                .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
            if avail == 0 {
                break;
            }
            let next_len = body.len().saturating_add(avail as usize);
            if next_len > max_bytes {
                return Err("HTTPS response exceeded maximum allowed size.".to_owned());
            }
            let old_len = body.len();
            body.resize(next_len, 0);
            let mut read: u32 = 0;
            // SAFETY: `body[old_len..]` holds `avail` writable bytes and `read` is a valid out pointer.
            let res = unsafe {
                WinHttpReadData(
                    req.0,
                    body[old_len..].as_mut_ptr() as *mut c_void,
                    avail,
                    &mut read,
                )
            };
            if let Err(e) = res {
                body.truncate(old_len);
                return Err(format!("WinHttpReadData failed: {e}"));
            }
            let read_len = (read as usize).min(avail as usize);
            body.truncate(old_len + read_len);
            if read_len == 0 {
                break;
            }
        }
        return Ok(body);
    }

    Err("Exceeded maximum HTTPS redirect hops.".to_owned())
}

/// Performs a bounded HTTPS GET with manual redirect validation.
pub fn https_get_bytes(
    initial_url: &str,
    max_bytes: usize,
    allow_url: impl Fn(&str) -> bool,
) -> Result<Vec<u8>, String> {
    https_get_bytes_with_options(
        initial_url,
        max_bytes,
        MAX_REDIRECT_HOPS,
        "application/vnd.github+json, */*",
        None,
        allow_url,
    )
}

/// Native WinHTTP implementation of `UpdateTransport` restricted to trusted GitHub HTTPS hosts.
#[derive(Debug, Default)]
pub struct WinHttpUpdateTransport;

impl UpdateTransport for WinHttpUpdateTransport {
    fn fetch_latest_release_json(&mut self) -> Result<String, String> {
        let bytes = https_get_bytes(LATEST_RELEASE_API, MAX_JSON_BYTES, is_trusted_github_url)?;
        String::from_utf8(bytes).map_err(|_| "Release metadata was not valid UTF-8.".to_owned())
    }

    fn download_to_path(&mut self, url: &str, dest_part_path: &Path) -> Result<u64, String> {
        let bytes = https_get_bytes(url, MAX_BINARY_BYTES, is_trusted_github_url)?;
        let mut file = File::create(dest_part_path)
            .map_err(|e| format!("Failed to create download file: {e}"))?;
        file.write_all(&bytes)
            .map_err(|e| format!("Failed to write download file: {e}"))?;
        file.flush()
            .map_err(|e| format!("Failed to flush download file: {e}"))?;
        Ok(bytes.len() as u64)
    }

    fn sha256_hex_file(&mut self, path: &Path) -> Result<String, String> {
        preysense_core::updater::sha256_hex_file(path)
    }
}

const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_DOWNLOAD_IDLE_TIMEOUT_MS: i32 = 30_000;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const BINARY_ACCEPT: &str = "application/octet-stream, */*";

/// Cooperative cancellation for one update operation.
#[derive(Debug, Default)]
pub struct UpdateCancellation {
    cancelled: AtomicBool,
}

impl UpdateCancellation {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

struct CancellableRequest<'a> {
    inner: WinHttpHandle,
    cancel: &'a UpdateCancellation,
}

impl<'a> CancellableRequest<'a> {
    fn new(raw: *mut c_void, cancel: &'a UpdateCancellation) -> Self {
        Self {
            inner: WinHttpHandle(raw),
            cancel,
        }
    }

    fn handle(&self) -> Result<*mut c_void, UpdateHttpError> {
        if self.cancel.is_cancelled() {
            Err(UpdateHttpError::Cancelled)
        } else {
            Ok(self.inner.0)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateHttpError {
    Cancelled,
    UntrustedUrl,
    Status(u32),
    Network(String),
    TooLarge,
    Io(String),
}

impl std::fmt::Display for UpdateHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Update request was cancelled."),
            Self::UntrustedUrl => f.write_str("Update URL rejected by the GitHub allowlist."),
            Self::Status(code) => write!(f, "HTTPS request returned status {code}."),
            Self::Network(msg) | Self::Io(msg) => f.write_str(msg),
            Self::TooLarge => f.write_str("HTTPS response exceeded maximum allowed size."),
        }
    }
}

fn query_content_length(request: *mut c_void) -> Option<u64> {
    let mut len: u64 = 0;
    let mut size: u32 = std::mem::size_of::<u64>() as u32;
    // SAFETY: `len` is a valid `u64` buffer matching `size`.
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            PCWSTR::null(),
            Some(&mut len as *mut u64 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    (len > 0).then_some(len)
}

/// Streams a trusted GitHub HTTPS response into `sink`.
/// Retries once over `WINHTTP_ACCESS_TYPE_NO_PROXY` if `AUTOMATIC_PROXY` fails before
/// any bytes are delivered with a timeout, connect, DNS, or auto-proxy/WPAD error.
#[allow(clippy::too_many_arguments)]
fn stream_update_get(
    initial_url: &str,
    max_bytes: u64,
    accept_header: &str,
    timeout_ms: i32,
    per_attempt_deadline: Option<Duration>,
    cancel: &UpdateCancellation,
    on_headers: &mut dyn FnMut(Option<u64>) -> Result<(), UpdateHttpError>,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateHttpError>,
) -> Result<u64, UpdateHttpError> {
    if !is_trusted_github_url(initial_url) {
        return Err(UpdateHttpError::UntrustedUrl);
    }
    if cancel.is_cancelled() {
        return Err(UpdateHttpError::Cancelled);
    }
    let mut current_url = initial_url.to_owned();
    let mut last_err = None;
    for access_type in [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY] {
        if cancel.is_cancelled() {
            return Err(UpdateHttpError::Cancelled);
        }
        let connect_ms = CONNECT_TIMEOUT_MS.min(timeout_ms);
        let Some(session) = open_winhttp_session(access_type, connect_ms, timeout_ms) else {
            last_err = Some(UpdateHttpError::Network("WinHttpOpen failed.".to_owned()));
            continue;
        };
        let deadline = per_attempt_deadline.map(|d| Instant::now() + d);
        let mut wrote_any = false;
        let res = stream_update_get_on_session(
            &session,
            &mut current_url,
            max_bytes,
            accept_header,
            timeout_ms,
            deadline,
            cancel,
            on_headers,
            &mut |chunk| {
                wrote_any = true;
                sink(chunk)
            },
        );
        match res {
            Ok(total) => return Ok(total),
            Err(err) => {
                let retry_direct = access_type == WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
                    && !wrote_any
                    && !cancel.is_cancelled()
                    && matches!(&err, UpdateHttpError::Network(msg) if should_retry_direct(msg));
                if retry_direct {
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| UpdateHttpError::Network("WinHttpOpen failed.".to_owned())))
}

#[allow(clippy::too_many_arguments)]
fn stream_update_get_on_session(
    session: &WinHttpHandle,
    current_url: &mut String,
    max_bytes: u64,
    accept_header: &str,
    timeout_ms: i32,
    deadline: Option<Instant>,
    cancel: &UpdateCancellation,
    on_headers: &mut dyn FnMut(Option<u64>) -> Result<(), UpdateHttpError>,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateHttpError>,
) -> Result<u64, UpdateHttpError> {
    let net = |what: &str, e: &dyn std::fmt::Display| {
        if cancel.is_cancelled() {
            UpdateHttpError::Cancelled
        } else {
            UpdateHttpError::Network(format!("{what} failed: {e}"))
        }
    };
    let check_deadline = || match deadline {
        Some(d) if Instant::now() >= d => Err(UpdateHttpError::Network(
            "Update request timed out.".to_owned(),
        )),
        _ => Ok(()),
    };
    for hop in 0..=MAX_REDIRECT_HOPS {
        check_deadline()?;
        if let Some(d) = deadline {
            let rem_ms = d
                .saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, i32::MAX as u128) as i32;
            let hop_timeout = timeout_ms.min(rem_ms);
            // SAFETY: `session.0` is an open WinHTTP session handle.
            let _ = unsafe {
                WinHttpSetTimeouts(
                    session.0,
                    CONNECT_TIMEOUT_MS.min(hop_timeout),
                    CONNECT_TIMEOUT_MS.min(hop_timeout),
                    hop_timeout,
                    hop_timeout,
                )
            };
        }
        let parsed =
            ParsedHttpsUrl::parse(current_url).map_err(|_| UpdateHttpError::UntrustedUrl)?;
        let host_w = HSTRING::from(parsed.host.as_str());
        // SAFETY: `session.0` is valid and `host_w` is null-terminated UTF-16.
        let conn_raw = unsafe { WinHttpConnect(session.0, &host_w, parsed.port, 0) };
        if conn_raw.is_null() {
            return Err(UpdateHttpError::Network(
                "WinHttpConnect failed.".to_owned(),
            ));
        }
        let conn = WinHttpHandle(conn_raw);
        let verb_w = HSTRING::from("GET");
        let path_w = HSTRING::from(parsed.path_and_query.as_str());
        // SAFETY: `conn.0` is valid; `WINHTTP_FLAG_SECURE` enforces TLS.
        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn.0,
                &verb_w,
                &path_w,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if req_raw.is_null() {
            return Err(UpdateHttpError::Network(
                "WinHttpOpenRequest failed.".to_owned(),
            ));
        }
        let req = CancellableRequest::new(req_raw, cancel);

        let policy_bytes = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        let h = req.handle()?;
        // SAFETY: `h` is an open request handle and `policy_bytes` holds a `u32`.
        unsafe { WinHttpSetOption(Some(h), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy_bytes)) }
            .map_err(|e| net("WinHttpSetOption(REDIRECT_POLICY_NEVER)", &e))?;

        let headers = HSTRING::from(format!("Accept: {accept_header}\r\n"));
        let h = req.handle()?;
        // SAFETY: `h` is an open request handle and `headers` is valid UTF-16.
        unsafe { WinHttpSendRequest(h, Some(&headers), None, 0, 0, 0) }
            .map_err(|e| net("WinHttpSendRequest", &e))?;
        let h = req.handle()?;
        // SAFETY: `WinHttpSendRequest` completed successfully on `h`.
        unsafe { WinHttpReceiveResponse(h, std::ptr::null_mut()) }
            .map_err(|e| net("WinHttpReceiveResponse", &e))?;

        let h = req.handle()?;
        let status = query_status_code(h).map_err(|e| net("WinHttpQueryHeaders", &e))?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop >= MAX_REDIRECT_HOPS {
                break;
            }
            let raw_next = query_location_header(req.handle()?)
                .ok_or_else(|| net("Redirect", &"missing Location header"))?;
            let next = resolve_redirect_url(current_url, &raw_next);
            if !is_trusted_github_url(&next) {
                return Err(UpdateHttpError::UntrustedUrl);
            }
            *current_url = next;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(UpdateHttpError::Status(status));
        }
        let content_length = query_content_length(req.handle()?);
        if content_length.is_some_and(|len| len > max_bytes) {
            return Err(UpdateHttpError::TooLarge);
        }
        on_headers(content_length)?;

        let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
        let mut total: u64 = 0;
        loop {
            check_deadline()?;
            let mut avail: u32 = 0;
            let h = req.handle()?;
            // SAFETY: `h` has received response headers and `avail` is a valid out pointer.
            unsafe { WinHttpQueryDataAvailable(h, &mut avail) }
                .map_err(|e| net("WinHttpQueryDataAvailable", &e))?;
            if avail == 0 {
                break;
            }
            let want = avail.min(DOWNLOAD_CHUNK_BYTES as u32);
            let mut read: u32 = 0;
            let h = req.handle()?;
            // SAFETY: `buf` holds at least `want` writable bytes and `read` is a valid out pointer.
            unsafe { WinHttpReadData(h, buf.as_mut_ptr() as *mut c_void, want, &mut read) }
                .map_err(|e| net("WinHttpReadData", &e))?;
            if read == 0 {
                break;
            }
            total += u64::from(read);
            if total > max_bytes {
                return Err(UpdateHttpError::TooLarge);
            }
            sink(&buf[..read as usize])?;
        }
        if cancel.is_cancelled() {
            return Err(UpdateHttpError::Cancelled);
        }
        if content_length.is_some_and(|len| len != total) {
            return Err(UpdateHttpError::Network(
                "HTTPS response ended before Content-Length.".to_owned(),
            ));
        }
        return Ok(total);
    }
    Err(UpdateHttpError::Network(
        "Exceeded maximum HTTPS redirect hops.".to_owned(),
    ))
}

/// Live progress reported by [`StreamingUpdateTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateTransportEvent {
    ContentLength(u64),
    Received(u64),
    Verifying,
}

/// Cancellable, streaming GitHub transport for the in-app updater.
pub struct StreamingUpdateTransport {
    cancel: Arc<UpdateCancellation>,
    expected_size: Option<u64>,
    observer: Box<dyn FnMut(UpdateTransportEvent) + Send>,
    last_error: Option<UpdateHttpError>,
}

impl std::fmt::Debug for StreamingUpdateTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingUpdateTransport")
            .field("cancel", &self.cancel)
            .field("expected_size", &self.expected_size)
            .field("last_error", &self.last_error)
            .finish_non_exhaustive()
    }
}

impl StreamingUpdateTransport {
    pub fn new(
        cancel: Arc<UpdateCancellation>,
        expected_size: Option<u64>,
        observer: impl FnMut(UpdateTransportEvent) + Send + 'static,
    ) -> Self {
        Self {
            cancel,
            expected_size,
            observer: Box::new(observer),
            last_error: None,
        }
    }

    pub fn last_error(&self) -> Option<&UpdateHttpError> {
        self.last_error.as_ref()
    }

    fn record<T>(&mut self, result: Result<T, UpdateHttpError>) -> Result<T, String> {
        result.map_err(|err| {
            let msg = err.to_string();
            self.last_error = Some(err);
            msg
        })
    }

    fn fetch(&self) -> Result<String, UpdateHttpError> {
        let mut body = Vec::new();
        stream_update_get(
            LATEST_RELEASE_API,
            MAX_JSON_BYTES as u64,
            GITHUB_ACCEPT,
            UPDATE_CHECK_TIMEOUT.as_millis() as i32,
            Some(UPDATE_CHECK_TIMEOUT),
            &self.cancel,
            &mut |_| Ok(()),
            &mut |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            },
        )?;
        String::from_utf8(body)
            .map_err(|_| UpdateHttpError::Io("Release metadata was not valid UTF-8.".to_owned()))
    }

    fn download(&mut self, url: &str, dest: &Path) -> Result<u64, UpdateHttpError> {
        let io = |e: std::io::Error| UpdateHttpError::Io(format!("Download file error: {e}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(dest)
            .map_err(io)?;
        let limit = self
            .expected_size
            .map_or(MAX_BINARY_BYTES as u64, |s| s.min(MAX_BINARY_BYTES as u64));
        let observer = std::cell::RefCell::new(&mut self.observer);
        let mut received = 0u64;
        let total = stream_update_get(
            url,
            limit,
            BINARY_ACCEPT,
            UPDATE_DOWNLOAD_IDLE_TIMEOUT_MS,
            None,
            &self.cancel,
            &mut |len| {
                if let Some(len) = len {
                    (observer.borrow_mut())(UpdateTransportEvent::ContentLength(len));
                }
                Ok(())
            },
            &mut |chunk| {
                file.write_all(chunk).map_err(io)?;
                received += chunk.len() as u64;
                (observer.borrow_mut())(UpdateTransportEvent::Received(received));
                Ok(())
            },
        )?;
        file.sync_all().map_err(io)?;
        Ok(total)
    }
}

impl UpdateTransport for StreamingUpdateTransport {
    fn fetch_latest_release_json(&mut self) -> Result<String, String> {
        self.last_error = None;
        let result = self.fetch();
        self.record(result)
    }

    fn download_to_path(&mut self, url: &str, dest_part_path: &Path) -> Result<u64, String> {
        self.last_error = None;
        let result = self.download(url, dest_part_path);
        self.record(result)
    }

    fn sha256_hex_file(&mut self, path: &Path) -> Result<String, String> {
        preysense_core::updater::sha256_hex_file(path)
    }

    fn on_verifying(&mut self) {
        (self.observer)(UpdateTransportEvent::Verifying);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_strict_https_urls_and_rejects_http_or_userinfo() {
        let parsed = ParsedHttpsUrl::parse("https://api.github.com/repos/a/b?x=1#frag")
            .expect("parse valid https url");
        assert_eq!(parsed.host, "api.github.com");
        assert_eq!(parsed.port, 443);
        assert_eq!(parsed.path_and_query, "/repos/a/b?x=1");

        assert!(ParsedHttpsUrl::parse("http://api.github.com/foo").is_err());
        assert!(ParsedHttpsUrl::parse("https://user@api.github.com/foo").is_err());
        assert!(ParsedHttpsUrl::parse("https://api.github.com:notaport/foo").is_err());
        assert!(ParsedHttpsUrl::parse("https://api.github.com:8443/foo").is_err());
        assert!(ParsedHttpsUrl::parse("https://api.github.com:0/foo").is_err());
        assert!(ParsedHttpsUrl::parse(r"https://evil.example\@api.github.com/foo").is_err());
        let with_frag = ParsedHttpsUrl::parse("https://api.github.com#frag")
            .expect("parse valid https url with root fragment");
        assert_eq!(with_frag.host, "api.github.com");
        assert_eq!(with_frag.path_and_query, "/");
        let explicit_443 = ParsedHttpsUrl::parse("https://api.github.com:443/ok")
            .expect("parse valid https url on port 443");
        assert_eq!(explicit_443.port, 443);
    }

    #[test]
    fn rejects_untrusted_host_before_opening_winhttp() {
        let err = https_get_bytes(
            "https://evil.example/payload.exe",
            1024,
            is_trusted_github_url,
        )
        .unwrap_err();
        assert!(err.contains("allowlist"));
    }

    #[test]
    fn streaming_update_transport_rejects_untrusted_and_cancelled_requests_offline() {
        assert!(ParsedHttpsUrl::parse("ééééé").is_err());
        let cancel = Arc::new(UpdateCancellation::default());
        let dir =
            std::env::temp_dir().join(format!("preysense_stream_transport_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let part = dir.join("pkg.exe.part");
        let mut transport = StreamingUpdateTransport::new(Arc::clone(&cancel), None, |_| {});
        assert!(
            transport
                .download_to_path("https://evil.example/PreySense.exe", &part)
                .is_err()
        );
        assert_eq!(transport.last_error(), Some(&UpdateHttpError::UntrustedUrl));

        cancel.cancel();
        assert!(transport.fetch_latest_release_json().is_err());
        assert_eq!(transport.last_error(), Some(&UpdateHttpError::Cancelled));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_redirect_urls_across_forms() {
        let base = "https://github.com/hammadzaigham/PreySense/releases/latest/download";
        assert_eq!(
            resolve_redirect_url(base, "PreySense.exe"),
            "https://github.com/hammadzaigham/PreySense/releases/latest/PreySense.exe"
        );
        assert_eq!(
            resolve_redirect_url(
                "https://github.com/hammadzaigham/PreySense/releases/latest/",
                "PreySense.exe"
            ),
            "https://github.com/hammadzaigham/PreySense/releases/latest/PreySense.exe"
        );
        assert_eq!(
            resolve_redirect_url("https://github.com/item", "other"),
            "https://github.com/other"
        );
        assert_eq!(
            resolve_redirect_url(base, "/other/path?k=v"),
            "https://github.com/other/path?k=v"
        );
        assert_eq!(
            resolve_redirect_url(base, "//objects.githubusercontent.com/pkg.exe"),
            "https://objects.githubusercontent.com/pkg.exe"
        );
        assert_eq!(
            resolve_redirect_url(base, "https://release-assets.githubusercontent.com/pkg.exe"),
            "https://release-assets.githubusercontent.com/pkg.exe"
        );
        assert_eq!(
            resolve_redirect_url(base, "http://insecure.example/pkg.exe"),
            "http://insecure.example/pkg.exe"
        );
        assert_eq!(
            resolve_redirect_url(base, "HTTPS://api.github.com/repos/a/b"),
            "HTTPS://api.github.com/repos/a/b"
        );
    }

    #[test]
    fn direct_fallback_matches_only_retryable_winhttp_transport_errors() {
        for err in [
            "WinHttpSendRequest failed: 0x80072EE2",
            "WinHttpSendRequest failed: 0x80072efd",
            "WinHttpSendRequest failed: 0x80072EE7",
            "WinHttpSendRequest failed: 0x80072F86",
            "WinHttpSendRequest failed: 0x80072F88",
            "WinHttpSendRequest failed: 0x80072F8A",
        ] {
            assert!(should_retry_direct(err), "expected retry for {err}");
        }
        for err in [
            "WinHttpSendRequest failed: 0x80072F8F", // TLS certificate error
            "WinHttpSendRequest failed: 0x80072F0D", // invalid CA
            "HTTPS request returned status 404.",
            "Update request was cancelled.",
        ] {
            assert!(!should_retry_direct(err), "must not retry {err}");
        }
    }
}
