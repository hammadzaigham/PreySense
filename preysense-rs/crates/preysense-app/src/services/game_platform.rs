//! Concrete Windows platform adapters for `preysense_core::games`:
//! - `Win32GogRegistryReader` reading `HKLM\SOFTWARE\{WOW6432Node\,}GOG.com\Games\*`.
//! - `Win32GameProcessLauncher` using `ShellExecuteW` and checking token elevation.

use std::path::PathBuf;

use preysense_core::games::importers::{GogRegistryReader, GogRegistryRecord};
use preysense_core::games::launcher::{
    GameLaunchRequest, GameLaunchResult, GameProcessLauncher, LaunchPrivilegeStrategy,
};
use preysense_platform::win32::{
    LaunchRequest as PlatformLaunchRequest, is_current_process_elevated, launch_de_elevated,
};
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SAM_FLAGS,
    REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use preysense_platform::windows::Win32::UI::Shell::ShellExecuteW;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use preysense_platform::windows_core::{HSTRING, PCWSTR, PWSTR};

struct HkeyGuard(HKEY);

impl Drop for HkeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

fn reg_query_string(hkey: HKEY, name: &str) -> Option<String> {
    let name_w = HSTRING::from(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;
    // SAFETY: Probes required value byte length with null output buffer.
    if unsafe {
        RegQueryValueExW(
            hkey,
            &name_w,
            None,
            Some(&mut ty),
            None,
            Some(&mut byte_len),
        )
    }
    .is_err()
        || byte_len == 0
        || byte_len > 64 * 1024
    {
        return None;
    }
    let mut buf = vec![0u8; byte_len as usize];
    // SAFETY: `buf` holds `byte_len` writable bytes.
    if unsafe {
        RegQueryValueExW(
            hkey,
            &name_w,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    }
    .is_err()
        || (byte_len as usize) > buf.len()
    {
        return None;
    }
    let units: Vec<u16> = buf[..byte_len as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    let text = String::from_utf16_lossy(&units);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_gog_hive(view_flag: REG_SAM_FLAGS, out: &mut Vec<GogRegistryRecord>) {
    let subkey = HSTRING::from(r"SOFTWARE\GOG.com\Games");
    let mut root_key = HKEY::default();
    // SAFETY: Read-only registry key query against `HKEY_LOCAL_MACHINE`.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &subkey,
            Some(0),
            KEY_READ | view_flag,
            &mut root_key,
        )
    }
    .is_err()
    {
        return;
    }
    let _root_guard = HkeyGuard(root_key);

    for idx in 0..4096u32 {
        let mut name_buf = [0u16; 260];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: `name_buf` is valid writable UTF-16 storage matching `name_len`.
        if unsafe {
            RegEnumKeyExW(
                root_key,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        let child_len = (name_len as usize).min(name_buf.len());
        let child_name = String::from_utf16_lossy(&name_buf[..child_len]);
        let child_w = HSTRING::from(child_name.as_str());
        let mut child_key = HKEY::default();
        // SAFETY: Read-only subkey query under `root_key`.
        if unsafe {
            RegOpenKeyExW(
                root_key,
                &child_w,
                Some(0),
                KEY_READ | view_flag,
                &mut child_key,
            )
        }
        .is_err()
        {
            continue;
        }
        let _child_guard = HkeyGuard(child_key);
        out.push(GogRegistryRecord {
            subkey_name: child_name.clone(),
            game_id: reg_query_string(child_key, "gameID").or(Some(child_name)),
            game_name: reg_query_string(child_key, "gameName"),
            install_path: reg_query_string(child_key, "path"),
            exe_path: reg_query_string(child_key, "exe"),
            launch_param: reg_query_string(child_key, "launchParam"),
            working_dir: reg_query_string(child_key, "workingDir"),
        });
    }
}

/// Real Windows registry reader for installed GOG games (64-bit & WOW6432Node).
#[derive(Debug, Default)]
pub struct Win32GogRegistryReader;

impl GogRegistryReader for Win32GogRegistryReader {
    fn read_games(&self) -> Vec<GogRegistryRecord> {
        let mut records = Vec::new();
        read_gog_hive(KEY_WOW64_64KEY, &mut records);
        read_gog_hive(KEY_WOW64_32KEY, &mut records);
        records
    }
}

/// Real Win32 launcher delegating elevation decisions to `preysense_platform::win32`.
#[derive(Debug, Default)]
pub struct Win32GameProcessLauncher;

impl GameProcessLauncher for Win32GameProcessLauncher {
    fn is_current_process_elevated(&self) -> bool {
        is_current_process_elevated().unwrap_or(false)
    }

    fn execute_strategy(
        &mut self,
        strategy: LaunchPrivilegeStrategy,
        request: &GameLaunchRequest,
        _apps_folder_aumid: Option<&str>,
    ) -> GameLaunchResult {
        // When dropping elevation on direct executables, delegate to Explorer's duplicated
        // medium-integrity primary token via `preysense_platform::win32::launch_de_elevated`.
        if matches!(
            strategy,
            LaunchPrivilegeStrategy::ExplorerShellToken | LaunchPrivilegeStrategy::ExplorerShellCom
        ) && !request.is_uri_or_shortcut
            && !request.run_as_administrator
        {
            let platform_req = PlatformLaunchRequest {
                executable: PathBuf::from(&request.target),
                arguments: request.arguments.clone(),
                working_dir: request.working_directory.as_ref().map(PathBuf::from),
                allow_elevation: false,
            };
            match launch_de_elevated(&platform_req) {
                Ok(pid) => {
                    return GameLaunchResult {
                        success: true,
                        was_cancelled: false,
                        error_message: None,
                        process_id: Some(pid),
                    };
                }
                Err(err) => {
                    return GameLaunchResult {
                        success: false,
                        was_cancelled: false,
                        error_message: Some(err.to_string()),
                        process_id: None,
                    };
                }
            }
        }

        let verb = match strategy {
            LaunchPrivilegeStrategy::ElevatedRunAs => HSTRING::from("runas"),
            _ => HSTRING::from("open"),
        };
        let target = HSTRING::from(request.target.as_str());
        let args = if request.arguments.is_empty() {
            None
        } else {
            Some(HSTRING::from(request.arguments.as_str()))
        };
        let dir = request
            .working_directory
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(HSTRING::from);

        // SAFETY: All `HSTRING` buffers remain alive for the `ShellExecuteW` call.
        let result = unsafe {
            ShellExecuteW(
                None,
                &verb,
                &target,
                args.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())),
                dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                SW_SHOWNORMAL,
            )
        };
        let code = result.0 as isize;
        if code > 32 {
            GameLaunchResult {
                success: true,
                was_cancelled: false,
                error_message: None,
                process_id: None,
            }
        } else {
            GameLaunchResult {
                success: false,
                was_cancelled: code == 1223,
                error_message: Some(format!("ShellExecuteW failed with code {code}.")),
                process_id: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_elevation_query_runs_safely() {
        let launcher = Win32GameProcessLauncher;
        let _ = launcher.is_current_process_elevated();
    }
}
