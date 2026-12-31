//! Strictly read-only Intel DTT Adaptive Performance Actions Table (`APAT`) reader.
//!
//! Resolves the effective OEM factory CPU policy limits from Intel DTT's active
//! ESIF DataVault backup (`DriverData\Intel\DTT\Backup\apat.backup`) when both
//! `ipfsvc` and `dptftcs` are confirmed running. Falls back to `None` (leaving raw
//! `ERM4` values intact) whenever DTT is inactive, absent, unparseable, or ambiguous.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use preysense_config::schema::{
    FACTORY_POWER_LIMIT_MAX_WATTS, FACTORY_POWER_LIMIT_MIN_WATTS, MAX_TAU_SECONDS,
};
use preysense_core::diagnostics::DttApatDiagnostics;
use preysense_platform::win32::{expand_env_strings, to_wide_null};
use preysense_platform::windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW,
    QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_STATUS,
};
use preysense_platform::windows_core::PCWSTR;

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(lptstr_filename: PCWSTR, lpdw_handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
        lptstr_filename: PCWSTR,
        dw_handle: u32,
        dw_len: u32,
        lp_data: *mut c_void,
    ) -> i32;
    fn VerQueryValueW(
        p_block: *const c_void,
        lp_sub_block: PCWSTR,
        lplp_buffer: *mut *mut c_void,
        pu_len: *mut u32,
    ) -> i32;
}

/// Lightweight cache key detecting Intel DTT service or `apat.backup` changes
/// independently of BIOS/EC firmware versions (no file content read, no driver IO).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DttApatCacheKey {
    pub ipfsvc_running: bool,
    pub dptftcs_running: bool,
    pub file_bytes: Option<u64>,
    pub mtime_unix_secs: Option<u64>,
}

/// Result of resolving an Intel DTT `APAT` stream together with sanitized diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DttApatResolution {
    pub table: Option<DttApatTable>,
    pub diagnostics: DttApatDiagnostics,
}

/// Active Intel DTT `APAT` backup written by `dptftcs` / `ipfsvc`.
pub const DEFAULT_APAT_BACKUP_PATH: &str =
    r"C:\Windows\System32\drivers\DriverData\Intel\DTT\Backup\apat.backup";

const MAX_APAT_FILE_BYTES: u64 = 1024 * 1024;
const MAX_DV_STRING_BYTES: u64 = 256;
const DV_TYPE_INT64: u32 = 4;
const DV_TYPE_STRING: u32 = 8;
const SUPPORTED_DV_REVISIONS: &[u64] = &[1, 2];

/// Resolves the active Intel DTT `APAT` backup path via `%SystemRoot%`.
pub fn default_apat_backup_path() -> std::path::PathBuf {
    let expanded = expand_env_strings(
        r"%SystemRoot%\System32\drivers\DriverData\Intel\DTT\Backup\apat.backup",
    );
    if let Some(path) = expanded
        && !path.trim().is_empty()
        && !path.contains('%')
    {
        return std::path::PathBuf::from(path);
    }
    std::path::PathBuf::from(DEFAULT_APAT_BACKUP_PATH)
}

/// Parsed `TCPU` power policy ceilings for one Intel DTT `APAT` profile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DttApatProfile {
    pub profile_name: String,
    pub pl1_min_watts: Option<i32>,
    pub pl1_max_watts: Option<i32>,
    pub pl2_watts: Option<i32>,
    pub tau_seconds: Option<i32>,
    pub tcc_offset_celsius: Option<i32>,
}

/// Platform-matched set of Intel DTT `APAT` profiles (zero hardcoded board/model names).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DttApatTable {
    pub prefix: String,
    pub mode_profiles: BTreeMap<String, DttApatProfile>,
    pub default_profile: Option<DttApatProfile>,
}

impl DttApatTable {
    /// Returns the dedicated mode-specific APAT profile, if one exists.
    /// Does NOT substitute the generic `Default` profile for modes like `Eco`
    /// that lack a dedicated APAT entry (so raw `ERM4` remains authoritative).
    pub fn profile_for_mode(&self, mode_name: &str) -> Option<&DttApatProfile> {
        self.mode_profiles
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(mode_name))
            .map(|(_, v)| v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DvToken {
    Int(u64),
    Str(String),
}

fn read_dv_tokens(bytes: &[u8]) -> Option<Vec<DvToken>> {
    let mut pos = 0usize;
    let mut tokens = Vec::new();
    while pos < bytes.len() {
        let end_ty = pos.checked_add(4)?;
        let ty = u32::from_le_bytes(bytes.get(pos..end_ty)?.try_into().ok()?);
        pos = end_ty;
        match ty {
            DV_TYPE_INT64 => {
                let end = pos.checked_add(8)?;
                let val = u64::from_le_bytes(bytes.get(pos..end)?.try_into().ok()?);
                pos = end;
                tokens.push(DvToken::Int(val));
            }
            DV_TYPE_STRING => {
                let end_len = pos.checked_add(8)?;
                let len = u64::from_le_bytes(bytes.get(pos..end_len)?.try_into().ok()?);
                if len > MAX_DV_STRING_BYTES {
                    return None;
                }
                let len_usize = usize::try_from(len).ok()?;
                pos = end_len;
                let end = pos.checked_add(len_usize)?;
                let slice = bytes.get(pos..end)?;
                let s = std::str::from_utf8(slice).ok()?.trim_end_matches('\0');
                pos = end;
                tokens.push(DvToken::Str(s.trim().to_owned()));
            }
            _ => return None,
        }
    }
    Some(tokens)
}

fn mw_str_to_watts(raw: &str) -> Option<i32> {
    let mw: f64 = raw.trim().parse().ok()?;
    if !mw.is_finite() || mw <= 0.0 {
        return None;
    }
    let watts = (mw / 1000.0).round() as i32;
    let range = FACTORY_POWER_LIMIT_MIN_WATTS as i32..=FACTORY_POWER_LIMIT_MAX_WATTS as i32;
    range.contains(&watts).then_some(watts)
}

fn ms_str_to_seconds(raw: &str) -> Option<i32> {
    let ms: f64 = raw.trim().parse().ok()?;
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    let secs = (ms / 1000.0).round() as i32;
    (0..=MAX_TAU_SECONDS as i32).contains(&secs).then_some(secs)
}

fn classify_mode_suffix(suffix: &str) -> Option<&'static str> {
    match suffix.trim().to_ascii_uppercase().as_str() {
        "QIT" | "QUI" | "QUIET" => Some("Quiet"),
        "BLC" | "BAL" | "BALANCED" => Some("Balanced"),
        "PFM" | "PRF" | "PERFORMANCE" => Some("Performance"),
        "TUB" | "TRB" | "TURBO" => Some("Turbo"),
        "ECO" => Some("Eco"),
        "DEFAULT" => Some("Default"),
        _ => None,
    }
}

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Parses an Intel DTT `APAT` ESIF DataVault token stream and returns both the
/// resolved table (if unambiguous) and sanitized diagnostic metadata.
pub fn resolve_apat_with_diagnostics(
    bytes: &[u8],
    board_product: Option<&str>,
) -> DttApatResolution {
    let mut diag = DttApatDiagnostics {
        file_bytes: Some(bytes.len() as u64),
        file_fingerprint: Some(fnv1a_64_hex(bytes)),
        fallback_reason: "ok".to_owned(),
        ..Default::default()
    };
    let Some(board) = board_product.map(str::trim).filter(|s| !s.is_empty()) else {
        diag.fallback_reason = "board_product_missing".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    };
    let Some(tokens) = read_dv_tokens(bytes) else {
        diag.fallback_reason = "invalid_datavault_stream".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    };
    let Some(DvToken::Int(revision)) = tokens.first() else {
        diag.fallback_reason = "invalid_datavault_stream".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    };
    diag.datavault_revision = Some(*revision);
    if !SUPPORTED_DV_REVISIONS.contains(revision) {
        diag.fallback_reason = "unsupported_datavault_revision".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    }

    let mut profiles_by_name: BTreeMap<String, (u64, DttApatProfile)> = BTreeMap::new();
    let mut conflicting_profile_names: BTreeSet<String> = BTreeSet::new();
    let mut i = 1usize;
    while i < tokens.len() {
        if i + 5 >= tokens.len() {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        }
        let DvToken::Int(profile_id) = tokens[i] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        let DvToken::Str(ref profile_name) = tokens[i + 1] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        let DvToken::Str(ref participant) = tokens[i + 2] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        let DvToken::Int(_domain) = tokens[i + 3] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        let DvToken::Str(ref action) = tokens[i + 4] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        let DvToken::Str(ref value) = tokens[i + 5] else {
            diag.fallback_reason = "invalid_datavault_stream".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        };
        i += 6;

        if !participant.eq_ignore_ascii_case("TCPU") {
            continue;
        }
        let (_, entry) = profiles_by_name
            .entry(profile_name.clone())
            .and_modify(|(seen_id, _)| {
                if *seen_id != profile_id {
                    conflicting_profile_names.insert(profile_name.clone());
                }
            })
            .or_insert_with(|| {
                (
                    profile_id,
                    DttApatProfile {
                        profile_name: profile_name.clone(),
                        ..Default::default()
                    },
                )
            });
        match action.trim().to_ascii_uppercase().as_str() {
            "PL1MIN" => entry.pl1_min_watts = mw_str_to_watts(value),
            "PL1MAX" => entry.pl1_max_watts = mw_str_to_watts(value),
            "PL2POWERLIMIT" => entry.pl2_watts = mw_str_to_watts(value),
            "PL1TIMEWINDOW" => entry.tau_seconds = ms_str_to_seconds(value),
            "TCCOFFSET" => {
                entry.tcc_offset_celsius = value
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|v| (0..=100).contains(v));
            }
            _ => {}
        }
    }

    let board_upper = board.to_ascii_uppercase();
    let board_prefix = format!("{board_upper}_");
    let mut matching_prefixes: BTreeSet<String> = BTreeSet::new();
    let mut matched: Vec<(String, String, DttApatProfile)> = Vec::new();
    for (name, (_, profile)) in profiles_by_name {
        let upper = name.to_ascii_uppercase();
        if !upper.starts_with(&board_prefix) {
            continue;
        }
        let Some((prefix, suffix)) = name.rsplit_once('_') else {
            continue;
        };
        let Some(mode_key) = classify_mode_suffix(suffix) else {
            continue;
        };
        if conflicting_profile_names.contains(&name) {
            diag.fallback_reason = "conflicting_profile_ids".to_owned();
            return DttApatResolution {
                table: None,
                diagnostics: diag,
            };
        }
        matching_prefixes.insert(prefix.to_ascii_uppercase());
        matched.push((prefix.to_owned(), mode_key.to_owned(), profile));
    }

    if matching_prefixes.is_empty() {
        diag.fallback_reason = "board_unmatched".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    }
    if matching_prefixes.len() > 1 {
        diag.fallback_reason = "ambiguous_board_prefix".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    }

    let Some(prefix) = matched.first().map(|(p, _, _)| p.clone()) else {
        diag.fallback_reason = "board_unmatched".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    };
    diag.matched_prefix = Some(prefix.clone());
    let mut mode_profiles: BTreeMap<String, DttApatProfile> = BTreeMap::new();
    let mut ambiguous_modes: BTreeSet<String> = BTreeSet::new();
    let mut default_profile = None;
    let mut default_ambiguous = false;
    for (_, mode_key, profile) in matched {
        if profile.pl1_max_watts.is_none()
            && profile.pl2_watts.is_none()
            && profile.tau_seconds.is_none()
            && profile.tcc_offset_celsius.is_none()
        {
            continue;
        }
        if mode_key == "Default" {
            if default_profile.is_some() {
                default_profile = None;
                default_ambiguous = true;
            } else if !default_ambiguous {
                default_profile = Some(profile);
            }
        } else if !ambiguous_modes.contains(&mode_key) {
            match mode_profiles.entry(mode_key) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(profile);
                }
                std::collections::btree_map::Entry::Occupied(slot) => {
                    let key = slot.remove_entry().0;
                    ambiguous_modes.insert(key);
                }
            }
        }
    }
    if mode_profiles.is_empty() && default_profile.is_none() {
        diag.fallback_reason = "no_usable_tcpu_profiles".to_owned();
        return DttApatResolution {
            table: None,
            diagnostics: diag,
        };
    }
    diag.matched_modes = mode_profiles.keys().cloned().collect();
    DttApatResolution {
        table: Some(DttApatTable {
            prefix,
            mode_profiles,
            default_profile,
        }),
        diagnostics: diag,
    }
}

/// Parses an Intel DTT `APAT` ESIF DataVault token stream and selects the single
/// unambiguous profile prefix matching `board_product`.
pub fn resolve_apat_for_board(bytes: &[u8], board_product: Option<&str>) -> Option<DttApatTable> {
    resolve_apat_with_diagnostics(bytes, board_product).table
}

fn extract_binary_path(command_line: &str) -> Option<String> {
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"').map(|(p, _)| p).unwrap_or(rest)
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split_whitespace().next()?
    };
    let expanded = expand_env_strings(raw).unwrap_or_else(|| raw.to_owned());
    let cleaned = expanded.trim();
    (!cleaned.is_empty() && !cleaned.contains('%')).then(|| cleaned.to_owned())
}

fn read_pe_numeric_version(path: &str) -> Option<String> {
    let path_w = to_wide_null(path);
    let mut handle: u32 = 0;
    // SAFETY: `path_w` is NUL-terminated UTF-16 and `handle` is a valid out pointer.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_w.as_ptr()), &mut handle) };
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    // SAFETY: `block` has length `size` matching `GetFileVersionInfoSizeW`.
    let ok = unsafe {
        GetFileVersionInfoW(
            PCWSTR(path_w.as_ptr()),
            handle,
            size,
            block.as_mut_ptr().cast(),
        )
    };
    if ok == 0 {
        return None;
    }
    let root = to_wide_null("\\");
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len: u32 = 0;
    // SAFETY: `block` holds the version resource returned by `GetFileVersionInfoW`.
    let ok = unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            PCWSTR(root.as_ptr()),
            &mut ptr,
            &mut len,
        )
    };
    if ok == 0 || ptr.is_null() || len < 16 {
        return None;
    }
    let addr = ptr as usize;
    let base = block.as_ptr() as usize;
    if addr < base || 16 > block.len().saturating_sub(addr - base) {
        return None;
    }
    // VS_FIXEDFILEINFO layout: dwSignature (0..4), dwStrucVersion (4..8),
    // dwFileVersionMS (8..12), dwFileVersionLS (12..16).
    let raw = &block[addr - base..addr - base + 16];
    let sig = u32::from_le_bytes(raw[0..4].try_into().ok()?);
    if sig != 0xFEEF_04BD {
        return None;
    }
    let ms = u32::from_le_bytes(raw[8..12].try_into().ok()?);
    let ls = u32::from_le_bytes(raw[12..16].try_into().ok()?);
    Some(format!(
        "{}.{}.{}.{}",
        ms >> 16,
        ms & 0xFFFF,
        ls >> 16,
        ls & 0xFFFF
    ))
}

fn query_service_info(name: &str, include_version: bool) -> (bool, Option<String>) {
    let wide = to_wide_null(name);
    // SAFETY: Strictly read-only SCM status/config query; handles are closed on every path.
    let Ok(scm) = (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return (false, None);
    };
    let access = if include_version {
        SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG
    } else {
        SERVICE_QUERY_STATUS
    };
    // SAFETY: `scm` is valid and `wide` is NUL-terminated.
    let result = match unsafe { OpenServiceW(scm, PCWSTR(wide.as_ptr()), access) } {
        Ok(svc) => {
            let mut status = SERVICE_STATUS::default();
            // SAFETY: `svc` was opened with `SERVICE_QUERY_STATUS`.
            let running = unsafe { QueryServiceStatus(svc, &mut status) }.is_ok()
                && status.dwCurrentState == SERVICE_RUNNING;
            let version = if include_version {
                let mut needed: u32 = 0;
                // SAFETY: Size probe with null buffer writes required byte length into `needed`.
                let _ = unsafe { QueryServiceConfigW(svc, None, 0, &mut needed) };
                if needed > 0 && needed <= 16 * 1024 {
                    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
                    let cfg_ptr = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
                    // SAFETY: `buf` is 8-byte aligned and holds at least `needed` bytes.
                    if unsafe { QueryServiceConfigW(svc, Some(cfg_ptr), needed, &mut needed) }
                        .is_ok()
                    {
                        // SAFETY: `QueryServiceConfigW` succeeded and populated `lpBinaryPathName`.
                        let cmd = unsafe { (*cfg_ptr).lpBinaryPathName.to_string().ok() };
                        cmd.and_then(|c| extract_binary_path(&c))
                            .and_then(|p| read_pe_numeric_version(&p))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            // SAFETY: Balances the successful `OpenServiceW` call above.
            unsafe {
                let _ = CloseServiceHandle(svc);
            }
            (running, version)
        }
        Err(_) => (false, None),
    };
    // SAFETY: Balances the successful `OpenSCManagerW` call above.
    unsafe {
        let _ = CloseServiceHandle(scm);
    }
    result
}

fn is_service_running(name: &str) -> bool {
    query_service_info(name, false).0
}

/// Returns `true` only when both Intel Innovation Platform Framework (`ipfsvc`) and
/// Intel Dynamic Tuning Telemetry (`dptftcs`) services are actively running.
pub fn is_dtt_active() -> bool {
    is_service_running("ipfsvc") && is_service_running("dptftcs")
}

/// Returns a cheap cache key for invalidating in-memory `ERM4 + DTT APAT` results
/// when DTT services stop/start or `apat.backup` changes independently of BIOS/EC.
pub fn current_cache_key() -> DttApatCacheKey {
    let ipfsvc_running = is_service_running("ipfsvc");
    let dptftcs_running = is_service_running("dptftcs");
    let path = default_apat_backup_path();
    let (file_bytes, mtime_unix_secs) = match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            (Some(meta.len()), mtime)
        }
        _ => (None, None),
    };
    DttApatCacheKey {
        ipfsvc_running,
        dptftcs_running,
        file_bytes,
        mtime_unix_secs,
    }
}

/// Reads and resolves the active Intel DTT `APAT` table from `path` for `board_product`.
pub fn read_apat_file_with_diagnostics(
    path: &Path,
    board_product: Option<&str>,
) -> DttApatResolution {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => {
            return DttApatResolution {
                table: None,
                diagnostics: DttApatDiagnostics {
                    fallback_reason: "file_missing".to_owned(),
                    ..Default::default()
                },
            };
        }
    };
    if meta.file_type().is_symlink() {
        return DttApatResolution {
            table: None,
            diagnostics: DttApatDiagnostics {
                fallback_reason: "file_symlink_rejected".to_owned(),
                ..Default::default()
            },
        };
    }
    if !meta.is_file() || meta.len() == 0 {
        return DttApatResolution {
            table: None,
            diagnostics: DttApatDiagnostics {
                file_bytes: Some(meta.len()),
                fallback_reason: "file_missing".to_owned(),
                ..Default::default()
            },
        };
    }
    if meta.len() > MAX_APAT_FILE_BYTES {
        return DttApatResolution {
            table: None,
            diagnostics: DttApatDiagnostics {
                file_bytes: Some(meta.len()),
                fallback_reason: "file_too_large".to_owned(),
                ..Default::default()
            },
        };
    }
    let Ok(bytes) = fs::read(path) else {
        return DttApatResolution {
            table: None,
            diagnostics: DttApatDiagnostics {
                file_bytes: Some(meta.len()),
                fallback_reason: "file_read_error".to_owned(),
                ..Default::default()
            },
        };
    };
    resolve_apat_with_diagnostics(&bytes, board_product)
}

/// Reads and resolves the active Intel DTT `APAT` table from `path` for `board_product`.
pub fn read_apat_file_for_board(path: &Path, board_product: Option<&str>) -> Option<DttApatTable> {
    read_apat_file_with_diagnostics(path, board_product).table
}

/// Reads the live system's active Intel DTT `APAT` table and sanitized diagnostics
/// (never exposes filesystem paths, usernames, serials, or device IDs).
pub fn read_active_apat_resolution(board_product: Option<&str>) -> DttApatResolution {
    let (ipfsvc_running, ipfsvc_version) = query_service_info("ipfsvc", true);
    let (dptftcs_running, dptftcs_version) = query_service_info("dptftcs", true);
    if !ipfsvc_running || !dptftcs_running {
        let reason = match (ipfsvc_running, dptftcs_running) {
            (false, false) => "dtt_services_inactive",
            (false, true) => "ipfsvc_inactive",
            (true, false) => "dptftcs_inactive",
            (true, true) => unreachable!(),
        };
        return DttApatResolution {
            table: None,
            diagnostics: DttApatDiagnostics {
                ipfsvc_running,
                dptftcs_running,
                ipfsvc_version,
                dptftcs_version,
                fallback_reason: reason.to_owned(),
                ..Default::default()
            },
        };
    }
    let mut res = read_apat_file_with_diagnostics(&default_apat_backup_path(), board_product);
    res.diagnostics.ipfsvc_running = ipfsvc_running;
    res.diagnostics.dptftcs_running = dptftcs_running;
    res.diagnostics.ipfsvc_version = ipfsvc_version;
    res.diagnostics.dptftcs_version = dptftcs_version;
    res
}

/// Reads only sanitized diagnostics metadata for the live system's Intel DTT `APAT` state.
pub fn read_active_apat_diagnostics(board_product: Option<&str>) -> DttApatDiagnostics {
    read_active_apat_resolution(board_product).diagnostics
}

/// Reads the live system's active Intel DTT `APAT` table when DTT is confirmed running.
pub fn read_active_apat_for_board(board_product: Option<&str>) -> Option<DttApatTable> {
    read_active_apat_resolution(board_product).table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_int(buf: &mut Vec<u8>, v: u64) {
        buf.extend_from_slice(&DV_TYPE_INT64.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&DV_TYPE_STRING.to_le_bytes());
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn push_row(
        buf: &mut Vec<u8>,
        profile_id: u64,
        profile: &str,
        participant: &str,
        action: &str,
        value: &str,
    ) {
        push_int(buf, profile_id);
        push_str(buf, profile);
        push_str(buf, participant);
        push_int(buf, 9);
        push_str(buf, action);
        push_str(buf, value);
    }

    fn sample_apat_bytes(prefix: &str) -> Vec<u8> {
        let mut buf = Vec::new();
        push_int(&mut buf, 2);
        for (profile_id, suffix, pl1_min, pl1_max, pl2, tau, tcc) in [
            (5, "TUB", "35000", "85000", "140000", "56000", "0"),
            (12, "PFM", "35000", "75000", "140000", "56000", "0"),
            (13, "BLC", "35000", "65000", "140000", "56000", "8"),
            (14, "QIT", "25000", "55000", "140000", "56000", "8"),
            (16, "Default", "35000", "65000", "140000", "56000", "8"),
        ] {
            let p = format!("{prefix}_{suffix}");
            push_row(&mut buf, profile_id, &p, "TCPU", "PL1MIN", pl1_min);
            push_row(&mut buf, profile_id, &p, "TCPU", "PL1MAX", pl1_max);
            push_row(&mut buf, profile_id, &p, "TCPU", "PL2PowerLimit", pl2);
            push_row(&mut buf, profile_id, &p, "TCPU", "TCCOffset", tcc);
            push_row(&mut buf, profile_id, &p, "TCPU", "PL1TimeWindow", tau);
            push_row(&mut buf, profile_id, &p, "IETM", "PSVT", "PSVT_TEST");
        }
        buf
    }

    #[test]
    fn parses_apat_resolves_modes_and_eco_default_fallback() {
        let bytes = sample_apat_bytes("FTYPE_ARX_B1");
        let table = resolve_apat_for_board(&bytes, Some("ftype_arx")).unwrap();
        assert_eq!(table.prefix, "FTYPE_ARX_B1");
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().pl1_max_watts,
            Some(55)
        );
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().pl1_min_watts,
            Some(25)
        );
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().pl2_watts,
            Some(140)
        );
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().tau_seconds,
            Some(56)
        );
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().tcc_offset_celsius,
            Some(8)
        );
        assert_eq!(
            table.profile_for_mode("Balanced").unwrap().pl1_max_watts,
            Some(65)
        );
        assert_eq!(
            table.profile_for_mode("Performance").unwrap().pl1_max_watts,
            Some(75)
        );
        assert_eq!(
            table.profile_for_mode("Turbo").unwrap().pl1_max_watts,
            Some(85)
        );
        // Eco has no dedicated APAT entry; generic Default must NOT override mode-specific ERM4.
        assert!(table.profile_for_mode("Eco").is_none());
        let default_profile = table.default_profile.as_ref().unwrap();
        assert_eq!(default_profile.profile_name, "FTYPE_ARX_B1_Default");
        assert_eq!(default_profile.pl1_max_watts, Some(65));
    }

    #[test]
    fn rejects_non_matching_ambiguous_truncated_and_oversized_inputs() {
        let bytes = sample_apat_bytes("FTYPE_ARX_B1");
        assert!(resolve_apat_for_board(&bytes, None).is_none());
        assert!(resolve_apat_for_board(&bytes, Some("OTHER_BOARD")).is_none());
        assert!(resolve_apat_for_board(&bytes[..bytes.len() - 5], Some("FTYPE_ARX")).is_none());

        // Ambiguous multiple revisions under the same board prefix must fall back safely.
        let mut both = sample_apat_bytes("FTYPE_ARX_B1");
        push_row(&mut both, 20, "FTYPE_ARX_B2_QIT", "TCPU", "PL1MAX", "50000");
        assert!(resolve_apat_for_board(&both, Some("FTYPE_ARX")).is_none());

        // Malformed oversized string token rejected.
        let mut bad = Vec::new();
        push_int(&mut bad, 2);
        bad.extend_from_slice(&DV_TYPE_STRING.to_le_bytes());
        bad.extend_from_slice(&(MAX_DV_STRING_BYTES + 1).to_le_bytes());
        assert!(resolve_apat_for_board(&bad, Some("FTYPE_ARX")).is_none());
    }

    #[test]
    fn supports_synthetic_cross_model_variants_partial_fields_and_rejects_bad_revisions() {
        // Unsupported DataVault revision (e.g., hypothetical v99) rejected safely.
        let mut future_rev = Vec::new();
        push_int(&mut future_rev, 99);
        push_row(
            &mut future_rev,
            1,
            "SYN_BOARD_R1_QIT",
            "TCPU",
            "PL1MAX",
            "45000",
        );
        assert!(resolve_apat_for_board(&future_rev, Some("SYN_BOARD")).is_none());

        // Alternate motherboard ID, naming aliases, reversed order, extra mode, partial mode,
        // and duplicate conflicting aliases for one mode.
        let mut buf = Vec::new();
        push_int(&mut buf, 1);
        push_row(
            &mut buf,
            40,
            "SYN_BOARD_R2_TURBO",
            "TCPU",
            "PL1MAX",
            "110000",
        );
        push_row(&mut buf, 41, "SYN_BOARD_R2_QUI", "TCPU", "PL1MAX", "45000");
        push_row(&mut buf, 42, "SYN_BOARD_R2_BAL", "TCPU", "PL1MAX", "65000");
        push_row(
            &mut buf,
            43,
            "SYN_BOARD_R2_BALANCED",
            "TCPU",
            "PL1MAX",
            "70000",
        );
        push_row(
            &mut buf,
            44,
            "SYN_BOARD_R2_PRF",
            "TCPU",
            "PL1TimeWindow",
            "28000",
        );
        push_row(
            &mut buf,
            45,
            "SYN_BOARD_R2_CUSTOM",
            "TCPU",
            "PL1MAX",
            "99000",
        );
        let table = resolve_apat_for_board(&buf, Some("syn_board")).unwrap();
        assert_eq!(table.prefix, "SYN_BOARD_R2");
        assert_eq!(
            table.profile_for_mode("Turbo").unwrap().pl1_max_watts,
            Some(110)
        );
        assert_eq!(
            table.profile_for_mode("Quiet").unwrap().pl1_max_watts,
            Some(45)
        );
        // Duplicate conflicting Balanced aliases dropped safely instead of silently overwriting.
        assert!(table.profile_for_mode("Balanced").is_none());
        // Partial Performance policy (Tau only) preserved cleanly.
        assert_eq!(
            table.profile_for_mode("Performance").unwrap().tau_seconds,
            Some(28)
        );
        assert_eq!(
            table.profile_for_mode("Performance").unwrap().pl1_max_watts,
            None
        );
        // Unknown extra mode ignored.
        assert!(table.profile_for_mode("Custom").is_none());

        // Prefix collision between two distinct boards sharing a stem rejected safely.
        let mut collision = Vec::new();
        push_int(&mut collision, 2);
        push_row(
            &mut collision,
            1,
            "FOO_BAR_B1_QIT",
            "TCPU",
            "PL1MAX",
            "45000",
        );
        push_row(
            &mut collision,
            2,
            "FOO_BAR_REV2_B1_QIT",
            "TCPU",
            "PL1MAX",
            "55000",
        );
        assert!(resolve_apat_for_board(&collision, Some("FOO_BAR")).is_none());

        // Conflicting profile IDs sharing one profile name rejected safely.
        let mut id_conflict = Vec::new();
        push_int(&mut id_conflict, 2);
        push_row(
            &mut id_conflict,
            1,
            "SYN_X_B1_QIT",
            "TCPU",
            "PL1MAX",
            "45000",
        );
        push_row(
            &mut id_conflict,
            2,
            "SYN_X_B1_QIT",
            "TCPU",
            "PL1MAX",
            "50000",
        );
        assert!(resolve_apat_for_board(&id_conflict, Some("SYN_X")).is_none());

        // Default-only table does not populate any dedicated mode.
        let mut def_only = Vec::new();
        push_int(&mut def_only, 2);
        push_row(
            &mut def_only,
            16,
            "SYN_D_B1_Default",
            "TCPU",
            "PL1MAX",
            "60000",
        );
        let dt = resolve_apat_for_board(&def_only, Some("SYN_D")).unwrap();
        assert!(dt.mode_profiles.is_empty());
        assert_eq!(dt.default_profile.unwrap().pl1_max_watts, Some(60));

        // Diagnostics metadata captures revision, prefix, matched modes, fingerprint, and fallback reasons.
        let ok_res = resolve_apat_with_diagnostics(&buf, Some("syn_board"));
        assert_eq!(ok_res.diagnostics.fallback_reason, "ok");
        assert_eq!(ok_res.diagnostics.datavault_revision, Some(1));
        assert_eq!(
            ok_res.diagnostics.matched_prefix.as_deref(),
            Some("SYN_BOARD_R2")
        );
        assert_eq!(
            ok_res.diagnostics.matched_modes,
            vec!["Performance", "Quiet", "Turbo"]
        );
        assert_eq!(ok_res.diagnostics.file_bytes, Some(buf.len() as u64));
        assert_eq!(
            ok_res.diagnostics.file_fingerprint.as_deref().map(str::len),
            Some(16)
        );
        assert_eq!(
            resolve_apat_with_diagnostics(&future_rev, Some("SYN_BOARD"))
                .diagnostics
                .fallback_reason,
            "unsupported_datavault_revision"
        );
        assert_eq!(
            resolve_apat_with_diagnostics(&collision, Some("FOO_BAR"))
                .diagnostics
                .fallback_reason,
            "ambiguous_board_prefix"
        );
        assert_eq!(
            resolve_apat_with_diagnostics(&id_conflict, Some("SYN_X"))
                .diagnostics
                .fallback_reason,
            "conflicting_profile_ids"
        );
        assert_eq!(
            resolve_apat_with_diagnostics(&buf, Some("OTHER"))
                .diagnostics
                .fallback_reason,
            "board_unmatched"
        );
        assert_eq!(
            resolve_apat_with_diagnostics(&buf, None)
                .diagnostics
                .fallback_reason,
            "board_product_missing"
        );
    }
}
