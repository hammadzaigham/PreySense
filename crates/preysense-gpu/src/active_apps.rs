//! NVIDIA active-application query (`NvAPI_GPU_QueryActiveApps`) used to warn before
//! GPU mode changes, matching `MainViewModel.Gpu.cs` (`QueryNvidiaActiveApplications`).
//!
//! Layout matches NvAPIWrapper `PrivateActiveApplicationV2`: version (`u32`), process id
//! (`u32`), and a 256-byte ANSI process name, with at most 128 entries.

use std::ffi::c_void;

use crate::nvapi_thermal::{NVAPI_ID_ENUM_PHYSICAL_GPUS, NVAPI_ID_INITIALIZE};
use crate::power_gate::{guard_ffi_call, native_nvidia_awake};

pub const NVAPI_ID_GPU_QUERY_ACTIVE_APPS: u32 = 0x65B1_C5F5;
pub const ACTIVE_APP_ENTRY_LEN: usize = 264;
pub const ACTIVE_APP_VERSION: u32 = ACTIVE_APP_ENTRY_LEN as u32 | (2 << 16);
pub const MAX_ACTIVE_APPS: usize = 128;
const PROCESS_NAME_OFFSET: usize = 8;

/// Process reported by NVAPI as holding an NVIDIA GPU context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvidiaActiveApp {
    pub process_id: u32,
    pub process_name: String,
}

/// Prepares `MAX_ACTIVE_APPS` versioned entries for `NvAPI_GPU_QueryActiveApps`.
pub fn build_active_apps_request() -> Vec<u8> {
    let mut buf = vec![0u8; ACTIVE_APP_ENTRY_LEN * MAX_ACTIVE_APPS];
    for entry in buf.as_chunks_mut::<ACTIVE_APP_ENTRY_LEN>().0 {
        entry[..4].copy_from_slice(&ACTIVE_APP_VERSION.to_le_bytes());
    }
    buf
}

/// Decodes the first `count` entries of a completed reply.
pub fn decode_active_apps(buf: &[u8], count: u32) -> Vec<NvidiaActiveApp> {
    buf.as_chunks::<ACTIVE_APP_ENTRY_LEN>()
        .0
        .iter()
        .take((count as usize).min(MAX_ACTIVE_APPS))
        .filter_map(|entry| {
            let process_id = u32::from_le_bytes(entry[4..8].try_into().ok()?);
            let name = &entry[PROCESS_NAME_OFFSET..];
            let len = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            (process_id != 0).then(|| NvidiaActiveApp {
                process_id,
                process_name: String::from_utf8_lossy(&name[..len]).trim().to_owned(),
            })
        })
        .collect()
}

/// Queries every NVIDIA physical GPU for active applications.
/// Returns `None` when the dGPU is not in D0 or NVAPI is unavailable; never wakes the dGPU.
pub fn query_nvidia_active_apps() -> Option<Vec<NvidiaActiveApp>> {
    if !native_nvidia_awake() {
        return None;
    }
    let qi_ptr = crate::raw_rm::ensure_shared_nvapi_loaded().ok()?;
    // SAFETY: Shared, process-pinned System32 `nvapi_QueryInterface` export.
    let qi: unsafe extern "C" fn(u32) -> *const c_void = unsafe { std::mem::transmute(qi_ptr) };
    let query = |id| crate::raw_rm::safe_query_nvapi_interface(qi, id);
    let init_ptr = query(NVAPI_ID_INITIALIZE)?;
    let enum_ptr = query(NVAPI_ID_ENUM_PHYSICAL_GPUS)?;
    let apps_ptr = query(NVAPI_ID_GPU_QUERY_ACTIVE_APPS)?;
    // SAFETY: Documented NVAPI initialize, enumerate, and query-active-apps signatures.
    let (init_fn, enum_fn, apps_fn) = unsafe {
        (
            std::mem::transmute::<*const c_void, unsafe extern "C" fn() -> i32>(init_ptr),
            std::mem::transmute::<*const c_void, unsafe extern "C" fn(*mut usize, *mut i32) -> i32>(
                enum_ptr,
            ),
            std::mem::transmute::<
                *const c_void,
                unsafe extern "C" fn(usize, *mut u8, *mut u32) -> i32,
            >(apps_ptr),
        )
    };
    // SAFETY: Non-null NVAPI initialize entry point in pinned `nvapi64.dll`.
    if !native_nvidia_awake() || guard_ffi_call(-1, || unsafe { init_fn() }) != 0 {
        return None;
    }
    let mut handles = [0usize; 64];
    let mut count = 0i32;
    if !native_nvidia_awake() {
        return None;
    }
    // SAFETY: `handles` holds 64 slots and `count` is writable stack storage per NVAPI spec.
    let enum_ret = guard_ffi_call(-1, || unsafe { enum_fn(handles.as_mut_ptr(), &mut count) });
    if enum_ret != 0 || count <= 0 || count as usize > handles.len() {
        return None;
    }
    let mut apps = Vec::new();
    let mut any_ok = false;
    let mut buf = vec![0u8; MAX_ACTIVE_APPS * ACTIVE_APP_ENTRY_LEN];
    for &gpu in handles[..count as usize].iter().filter(|&&h| h != 0) {
        if !native_nvidia_awake() {
            break;
        }
        buf.fill(0);
        for entry in buf.as_chunks_mut::<ACTIVE_APP_ENTRY_LEN>().0 {
            entry[..4].copy_from_slice(&ACTIVE_APP_VERSION.to_le_bytes());
        }
        let mut n = MAX_ACTIVE_APPS as u32;
        // SAFETY: `buf` holds `MAX_ACTIVE_APPS` versioned entries and `n` matches its capacity.
        let ret = guard_ffi_call(-1, || unsafe { apps_fn(gpu, buf.as_mut_ptr(), &mut n) });
        if ret == 0 {
            any_ok = true;
            apps.extend(decode_active_apps(&buf, n));
        }
    }
    any_ok.then_some(apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_entries_are_versioned_and_replies_decode_bounded() {
        assert_eq!(ACTIVE_APP_VERSION, 0x0002_0108);
        let mut buf = build_active_apps_request();
        assert_eq!(buf.len(), 264 * 128);
        assert!(
            buf.as_chunks::<ACTIVE_APP_ENTRY_LEN>()
                .0
                .iter()
                .all(|e| e[..4] == ACTIVE_APP_VERSION.to_le_bytes())
        );
        buf[4..8].copy_from_slice(&1234u32.to_le_bytes());
        buf[8..20].copy_from_slice(b"Game.exe\0xyz");
        let second = ACTIVE_APP_ENTRY_LEN;
        buf[second + 4..second + 8].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            decode_active_apps(&buf, 2),
            vec![NvidiaActiveApp {
                process_id: 1234,
                process_name: "Game.exe".into()
            }]
        );
        assert_eq!(decode_active_apps(&buf, 9999).len(), 1);
        assert!(decode_active_apps(&buf, 0).is_empty());
    }
}
