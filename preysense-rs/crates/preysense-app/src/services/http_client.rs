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
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use preysense_core::updater::UpdateTransport;
use preysense_driver::scm::sha256_hex_fips;
use preysense_platform::windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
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
        if trimmed.len() <= 8 || !trimmed[..8].eq_ignore_ascii_case("https://") {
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
    let ua = HSTRING::from(user_agent());
    // SAFETY: `ua` is valid null-terminated UTF-16; default proxy needs no extra pointers.
    let session_raw = unsafe {
        WinHttpOpen(
            &ua,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session_raw.is_null() {
        return Err("WinHttpOpen failed.".to_owned());
    }
    let session = WinHttpHandle(session_raw);
    // SAFETY: `session.0` is an open WinHTTP session handle.
    let _ = unsafe {
        WinHttpSetTimeouts(
            session.0,
            CONNECT_TIMEOUT_MS,
            CONNECT_TIMEOUT_MS,
            SEND_RECV_TIMEOUT_MS,
            SEND_RECV_TIMEOUT_MS,
        )
    };

    let mut current_url = initial_url.to_owned();
    for hop in 0..=max_redirects {
        let parsed = ParsedHttpsUrl::parse(&current_url)?;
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
            let next = query_location_header(req.0)
                .ok_or_else(|| "Redirect response missing Location header.".to_owned())?;
            if !allow_url(&next) {
                return Err("Redirect URL rejected by HTTPS host allowlist.".to_owned());
            }
            current_url = next;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTPS request returned status {status}."));
        }

        let mut body = Vec::new();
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
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            // SAFETY: `chunk` holds `avail` writable bytes and `read` is a valid out pointer.
            unsafe { WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut c_void, avail, &mut read) }
                .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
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
        let bytes = fs::read(path).map_err(|e| format!("Failed to read file for SHA-256: {e}"))?;
        sha256_hex_fips(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
