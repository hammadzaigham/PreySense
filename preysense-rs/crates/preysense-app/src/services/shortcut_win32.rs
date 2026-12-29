//! Native COM `IShellLinkW` / `IPersistFile` shortcut resolver implementing
//! `preysense_core::games::metadata::ShortcutResolver` with zero extra crate deps.

use preysense_core::games::metadata::{ShortcutResolver, ShortcutTargetInfo};
use preysense_platform::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile, STGM_READ,
};
use preysense_platform::windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use preysense_platform::windows_core::{HSTRING, Interface, PCWSTR};

struct ComScope(bool);

impl ComScope {
    fn enter() -> Self {
        // SAFETY: Matches `CoUninitialize` only when `CoInitializeEx` returned `S_OK`/`S_FALSE`.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the successful `CoInitializeEx` call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn utf16_z_nonempty(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Real Windows `.lnk` shortcut resolver using `ShellLink` / `IShellLinkW`.
#[derive(Debug, Default)]
pub struct Win32ShortcutResolver;

impl ShortcutResolver for Win32ShortcutResolver {
    fn resolve_shortcut(&self, shortcut_path: &str) -> Option<ShortcutTargetInfo> {
        if shortcut_path.trim().is_empty() {
            return None;
        }
        let _com = ComScope::enter();
        // SAFETY: Standard in-proc COM creation for CLSID_ShellLink.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let path_w = HSTRING::from(shortcut_path);
        // SAFETY: `path_w` is valid null-terminated UTF-16; read-only load.
        unsafe { persist.Load(PCWSTR(path_w.as_ptr()), STGM_READ) }.ok()?;

        let mut target_buf = [0u16; 1024];
        // SAFETY: `target_buf` is writable UTF-16 storage.
        let target_path =
            unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }
                .ok()
                .and_then(|()| utf16_z_nonempty(&target_buf))?;

        let mut dir_buf = [0u16; 1024];
        // SAFETY: `dir_buf` is writable UTF-16 storage.
        let working_directory = unsafe { link.GetWorkingDirectory(&mut dir_buf) }
            .ok()
            .and_then(|()| utf16_z_nonempty(&dir_buf));

        let mut args_buf = [0u16; 2048];
        // SAFETY: `args_buf` is writable UTF-16 storage.
        let arguments = unsafe { link.GetArguments(&mut args_buf) }
            .ok()
            .and_then(|()| utf16_z_nonempty(&args_buf));

        let mut desc_buf = [0u16; 1024];
        // SAFETY: `desc_buf` is writable UTF-16 storage.
        let description = unsafe { link.GetDescription(&mut desc_buf) }
            .ok()
            .and_then(|()| utf16_z_nonempty(&desc_buf));

        let mut icon_buf = [0u16; 1024];
        let mut icon_index: i32 = 0;
        // SAFETY: `icon_buf` and `icon_index` are valid writable outputs.
        let icon_location = unsafe { link.GetIconLocation(&mut icon_buf, &mut icon_index) }
            .ok()
            .and_then(|()| utf16_z_nonempty(&icon_buf));

        Some(ShortcutTargetInfo {
            target_path,
            working_directory,
            arguments,
            description,
            icon_location,
            icon_index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_none_for_empty_or_missing_shortcut() {
        let resolver = Win32ShortcutResolver;
        assert!(resolver.resolve_shortcut("").is_none());
        assert!(
            resolver
                .resolve_shortcut(r"C:\NonExistent\preysense_test_missing.lnk")
                .is_none()
        );
    }
}
