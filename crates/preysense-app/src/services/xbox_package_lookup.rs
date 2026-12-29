//! Native Win32 registry reader implementing
//! `preysense_core::games::importers::XboxPackageLookup` matching
//! `PreySense.Core/Games/LocalStoreImporters.cs:BuildInstalledPackageFamilyLookup`.

use std::collections::HashMap;

use preysense_core::games::importers::XboxPackageLookup;
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW,
};
use preysense_platform::windows_core::{HSTRING, PWSTR};

const PACKAGES_SUBKEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

struct HkeyGuard(HKEY);

impl Drop for HkeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Extracts `<Name>_<PublisherId>` from `<Name>_<Version>_<Arch>_<ResourceId>_<PublisherId>`.
pub fn extract_package_family_name(package_full_name: &str) -> Option<String> {
    let trimmed = package_full_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('_').collect();
    if parts.len() < 5 {
        return None;
    }
    Some(format!("{}_{}", parts[0], parts[parts.len() - 1]))
}

fn normalize_dir(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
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

/// Real Windows HKCU AppModel package family name lookup.
#[derive(Debug, Default)]
pub struct Win32XboxPackageLookup;

impl XboxPackageLookup for Win32XboxPackageLookup {
    fn package_family_names_by_dir(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let subkey_w = HSTRING::from(PACKAGES_SUBKEY);
        let mut root_key = HKEY::default();
        // SAFETY: Read-only HKCU registry lookup for installed Xbox/AppModel packages.
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                &subkey_w,
                Some(0),
                KEY_READ,
                &mut root_key,
            )
        }
        .is_err()
        {
            return map;
        }
        let _root_guard = HkeyGuard(root_key);

        for idx in 0..8192u32 {
            let mut name_buf = [0u16; 512];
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
            let full_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let Some(family) = extract_package_family_name(&full_name) else {
                continue;
            };
            let child_w = HSTRING::from(full_name.as_str());
            let mut child_key = HKEY::default();
            // SAFETY: Read-only child package key lookup.
            if unsafe { RegOpenKeyExW(root_key, &child_w, Some(0), KEY_READ, &mut child_key) }
                .is_err()
            {
                continue;
            }
            let _child_guard = HkeyGuard(child_key);
            if let Some(root_folder) = reg_query_string(child_key, "PackageRootFolder") {
                let norm = normalize_dir(&root_folder);
                if !norm.is_empty() {
                    map.entry(norm).or_insert(family);
                }
            }
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_family_name_matching_csharp_oracle() {
        assert_eq!(
            extract_package_family_name("Microsoft.ForzaHorizon5_1.2.3.4_x64__8wekyb3d8bbwe")
                .as_deref(),
            Some("Microsoft.ForzaHorizon5_8wekyb3d8bbwe")
        );
        assert_eq!(extract_package_family_name("Too_Few_Parts"), None);
        assert_eq!(extract_package_family_name(""), None);
    }

    #[test]
    fn registry_lookup_runs_safely_without_panicking() {
        let lookup = Win32XboxPackageLookup;
        let _ = lookup.package_family_names_by_dir();
    }
}
