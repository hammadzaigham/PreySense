//! Native `version.dll` executable metadata reader implementing
//! `preysense_core::games::metadata::ExecutableMetadataReader` (`ProductName`,
//! `FileDescription`, `CompanyName`) with zero extra crate dependencies.

use std::ffi::c_void;

use preysense_core::games::metadata::ExecutableMetadataReader;
use preysense_platform::windows_core::{HSTRING, PCWSTR};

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

fn query_string(block: &[u8], sub_block: &str) -> Option<String> {
    let sub_w = HSTRING::from(sub_block);
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len: u32 = 0;
    // SAFETY: `block` holds the buffer returned by `GetFileVersionInfoW`; `VerQueryValueW`
    // returns a pointer strictly inside `block` valid for `len` UTF-16 code units.
    let ok = unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            PCWSTR(sub_w.as_ptr()),
            &mut ptr,
            &mut len,
        )
    };
    if ok == 0 || ptr.is_null() || len == 0 {
        return None;
    }
    let slice_addr = ptr as usize;
    let base = block.as_ptr() as usize;
    let byte_len = (len as usize).saturating_mul(2);
    if slice_addr < base {
        return None;
    }
    let offset = slice_addr - base;
    if byte_len > block.len().saturating_sub(offset) {
        return None;
    }
    // Decode UTF-16LE bytes directly from `block` to avoid creating an unaligned `&[u16]`
    // if a malformed PE version resource returns an odd offset.
    let utf16: Vec<u16> = block[offset..offset + byte_len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&c| c != 0)
        .collect();
    let text = String::from_utf16_lossy(&utf16);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn first_translation_tag(block: &[u8]) -> Option<(u16, u16)> {
    let sub_w = HSTRING::from(r"\VarFileInfo\Translation");
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut byte_len: u32 = 0;
    // SAFETY: `block` holds a valid version info buffer; verifies pointer bounds below.
    let ok = unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            PCWSTR(sub_w.as_ptr()),
            &mut ptr,
            &mut byte_len,
        )
    };
    if ok == 0 || ptr.is_null() || byte_len < 4 {
        return None;
    }
    let addr = ptr as usize;
    let base = block.as_ptr() as usize;
    if addr < base {
        return None;
    }
    let offset = addr - base;
    if 4 > block.len().saturating_sub(offset) {
        return None;
    }
    let bytes = &block[offset..offset + 4];
    let lang = u16::from_le_bytes([bytes[0], bytes[1]]);
    let code_page = u16::from_le_bytes([bytes[2], bytes[3]]);
    Some((lang, code_page))
}

/// Real Windows `FileVersionInfo` reader for game discovery and library naming.
#[derive(Debug, Default)]
pub struct Win32ExecutableMetadataReader;

impl ExecutableMetadataReader for Win32ExecutableMetadataReader {
    fn read_version_strings(
        &self,
        executable_path: &str,
    ) -> Option<(Option<String>, Option<String>, Option<String>)> {
        let path_w = HSTRING::from(executable_path);
        let mut handle: u32 = 0;
        // SAFETY: `path_w` is valid null-terminated UTF-16 and `handle` is a valid out pointer.
        let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_w.as_ptr()), &mut handle) };
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        // SAFETY: `block` has capacity `size` matching `GetFileVersionInfoSizeW`.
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
        let (lang, cp) = first_translation_tag(&block).unwrap_or((0x0409, 0x04B0));
        let prefix = format!(r"\StringFileInfo\{lang:04X}{cp:04X}");
        let product = query_string(&block, &format!(r"{prefix}\ProductName"));
        let description = query_string(&block, &format!(r"{prefix}\FileDescription"));
        let company = query_string(&block, &format!(r"{prefix}\CompanyName"));
        if product.is_none() && description.is_none() && company.is_none() {
            // Fallback to US-English Unicode table when advertised translation has empty fields.
            let en = r"\StringFileInfo\040904B0";
            return Some((
                query_string(&block, &format!(r"{en}\ProductName")),
                query_string(&block, &format!(r"{en}\FileDescription")),
                query_string(&block, &format!(r"{en}\CompanyName")),
            ));
        }
        Some((product, description, company))
    }

    fn extract_icon_bytes(&self, _executable_path: &str, _desired_size: u32) -> Option<Vec<u8>> {
        // Icon rasterization integrates with `views_hw::artwork_cache` WIC pipeline.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_strings_from_system_executable_safely() {
        let reader = Win32ExecutableMetadataReader;
        let path = r"C:\Windows\System32\notepad.exe";
        if std::path::Path::new(path).exists() {
            let (product, description, company) = reader
                .read_version_strings(path)
                .expect("notepad.exe has version info");
            assert!(product.is_some() || description.is_some() || company.is_some());
        }
    }
}
