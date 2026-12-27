//! Verified Acer custom boot logo/animation (`AcerLogo.{gif,jpg}`) validation,
//! SMBIOS Type 172 (`0x0D == 1`) + ESP `\EFI\OEM` capability probing, and atomic
//! transactional apply/restore with SHA-256 readback verification and rollback.
//!
//! Protocol evidence (read-only inspection of `PredatorSense 5.2.109` —
//! `AcerAgentService.exe` `1.2.2111.3`, `AcerHardwareService.exe` `1.2.2111.4`,
//! and `app.asar` `main.cb15e3fa9bfd098f.js`):
//! - SMBIOS Type 172 (`0xAC`): header >= 6 bytes followed by packed `(u8 id, u16_le value)`
//!   records; `id == 0x0D && value == 1` enables `Customize_POST_Support`.
//! - ESP volume discovery: `SELECT DeviceID FROM Win32_Volume WHERE Label='ESP'` (must be
//!   unique and contain `\EFI\OEM`).
//! - Prerequisite: firmware Boot Animation & Startup Sound (`0x06`) must be ON.
//! - Validation: `.jpg` / `.jpeg` / `.gif`, `1..=35_000_000` bytes, dimensions
//!   `<= floor(0.4 * screen.{width,height})`, JPEG `BitsPerSample` sum `< 32`.
//! - Target filenames: `AcerLogo.gif` (GIF) or `AcerLogo.jpg` (JPEG) inside `\EFI\OEM`,
//!   with optional mirror sync to existing Acer staging dirs
//!   `C:\ProgramData\oem\AcerAgentService\BIOSLogo` and `C:\Recovery\OEM\BiosAnimation`.
//! - Safety hardening beyond Acer's service: strict bounds-checked Type 172 parsing,
//!   4 MiB ESP free-space headroom check, in-memory pre-image backup, `.tmp` write +
//!   `sync_all` + SHA-256 readback verification before deleting the alternate extension,
//!   full rollback on failure, and never triggering an automatic reboot.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use preysense_contracts::RuntimeCapabilityState;
use preysense_core::updater::sha256::sha256_bytes;
use preysense_platform::windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
};
use preysense_platform::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use preysense_platform::windows::Win32::System::SystemInformation::{
    FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR};
use preysense_platform::wmi::{NativeWmiClient, WmiSession};

const RSMB_PROVIDER: u32 = u32::from_be_bytes(*b"RSMB");
const MAX_RAW_SMBIOS_BYTES: u32 = 4 * 1024 * 1024;
const RAW_SMBIOS_HEADER_LEN: usize = 8;
const SMBIOS_TYPE_ACER_FEATURE: u8 = 172;
const SMBIOS_TYPE_END_OF_TABLE: u8 = 127;
const SMBIOS_FUNC_CUSTOMIZE_POST: u8 = 0x0D;
const SMBIOS_CUSTOMIZE_POST_SUPPORTED: u16 = 1;

/// Maximum accepted image size matching PredatorSense 5.2.109 (`s > 35e6`).
pub const MAX_BOOT_LOGO_BYTES: usize = 35_000_000;
/// Safety reserve required on the EFI System Partition after writing the logo.
pub const ESP_FREE_SPACE_HEADROOM_BYTES: u64 = 4 * 1024 * 1024;

pub const ACER_LOGO_GIF: &str = "AcerLogo.gif";
pub const ACER_LOGO_JPG: &str = "AcerLogo.jpg";
const OEM_STAGING_DIR: &str = r"C:\ProgramData\oem\AcerAgentService\BIOSLogo";
const OEM_RECOVERY_DIR: &str = r"C:\Recovery\OEM\BiosAnimation";

/// Supported firmware custom boot logo image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootLogoFormat {
    Gif,
    Jpeg,
}

impl BootLogoFormat {
    pub const fn target_file_name(self) -> &'static str {
        match self {
            Self::Gif => ACER_LOGO_GIF,
            Self::Jpeg => ACER_LOGO_JPG,
        }
    }

    pub const fn other_file_name(self) -> &'static str {
        match self {
            Self::Gif => ACER_LOGO_JPG,
            Self::Jpeg => ACER_LOGO_GIF,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gif => "GIF",
            Self::Jpeg => "JPG",
        }
    }
}

/// Metadata parsed and validated from a candidate custom boot logo image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedBootLogoInfo {
    pub format: BootLogoFormat,
    pub width: u32,
    pub height: u32,
    pub byte_len: usize,
    pub sha256: [u8; 32],
}

/// Detected capability and active state for custom boot logo customization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootLogoProbeResult {
    pub capability: RuntimeCapabilityState,
    pub active_format: Option<BootLogoFormat>,
    pub max_width: u32,
    pub max_height: u32,
    pub esp_oem_dir: Option<PathBuf>,
    pub reason: Option<String>,
}

impl Default for BootLogoProbeResult {
    fn default() -> Self {
        Self {
            capability: RuntimeCapabilityState::Unavailable,
            active_format: None,
            max_width: 0,
            max_height: 0,
            esp_oem_dir: None,
            reason: None,
        }
    }
}

/// Parses raw SMBIOS (`RSMB`) bytes to check Acer Type 172 function `0x0D == 1`.
/// Bounds-checked against malformed/truncated tables (avoids the off-by-one in
/// `AcerHardwareService.exe`).
pub fn parse_smbios_type172_customize_post(raw_rsmb: &[u8]) -> bool {
    if raw_rsmb.len() < RAW_SMBIOS_HEADER_LEN {
        return false;
    }
    let table_len =
        u32::from_le_bytes([raw_rsmb[4], raw_rsmb[5], raw_rsmb[6], raw_rsmb[7]]) as usize;
    let table_end = RAW_SMBIOS_HEADER_LEN
        .saturating_add(table_len)
        .min(raw_rsmb.len());
    let data = &raw_rsmb[RAW_SMBIOS_HEADER_LEN..table_end];
    let mut offset = 0usize;

    while offset + 4 <= data.len() {
        let struct_type = data[offset];
        let struct_len = data[offset + 1] as usize;
        if struct_len < 4 || offset + struct_len > data.len() {
            break;
        }
        if struct_type == SMBIOS_TYPE_ACER_FEATURE && struct_len >= 6 {
            let record_bytes = &data[offset + 6..offset + struct_len];
            for chunk in record_bytes.as_chunks::<3>().0 {
                let func_id = chunk[0];
                let func_value = u16::from_le_bytes([chunk[1], chunk[2]]);
                if func_id == SMBIOS_FUNC_CUSTOMIZE_POST {
                    return func_value == SMBIOS_CUSTOMIZE_POST_SUPPORTED;
                }
            }
        }
        if struct_type == SMBIOS_TYPE_END_OF_TABLE {
            break;
        }
        // Advance past the double-NUL-terminated string area.
        let mut next = offset + struct_len;
        if next + 2 > data.len() {
            break;
        }
        while next + 1 < data.len() {
            if data[next] == 0 && data[next + 1] == 0 {
                next += 2;
                break;
            }
            next += 1;
        }
        if next <= offset {
            break;
        }
        offset = next;
    }
    false
}

/// Computes maximum allowed dimensions (`0.4 * screen.{width,height}`).
pub const fn max_dimensions_for_screen(screen_width: u32, screen_height: u32) -> (u32, u32) {
    ((screen_width * 4) / 10, (screen_height * 4) / 10)
}

/// Validates file extension, byte length, image header/dimensions, and JPEG bit depth.
pub fn validate_boot_logo_bytes(
    extension_hint: &str,
    bytes: &[u8],
    max_width: u32,
    max_height: u32,
) -> Result<ValidatedBootLogoInfo, String> {
    let ext = extension_hint
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let expected = match ext.as_str() {
        "gif" => BootLogoFormat::Gif,
        "jpg" | "jpeg" => BootLogoFormat::Jpeg,
        _ => return Err("Supported formats: JPG, JPEG, GIF.".to_string()),
    };

    if bytes.is_empty() {
        return Err("Image file is empty.".to_string());
    }
    if bytes.len() > MAX_BOOT_LOGO_BYTES {
        return Err("Image exceeds 35 MB limit.".to_string());
    }
    if max_width == 0 || max_height == 0 {
        return Err("Display dimensions unavailable.".to_string());
    }

    let (width, height) = match expected {
        BootLogoFormat::Gif => parse_gif_dimensions(bytes)?,
        BootLogoFormat::Jpeg => parse_jpeg_dimensions_and_depth(bytes)?,
    };
    if width == 0 || height == 0 || width > max_width || height > max_height {
        return Err(format!(
            "Dimensions {width}x{height} exceed max {max_width}x{max_height}."
        ));
    }

    Ok(ValidatedBootLogoInfo {
        format: expected,
        width,
        height,
        byte_len: bytes.len(),
        sha256: sha256_bytes(bytes),
    })
}

fn parse_gif_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 10 || (&bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a") {
        return Err("Invalid GIF header.".to_string());
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    Ok((width, height))
}

fn parse_jpeg_dimensions_and_depth(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err("Invalid JPEG header.".to_string());
    }
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            return Err("Malformed JPEG marker stream.".to_string());
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            // EOI or SOS before SOF.
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            return Err("Truncated JPEG segment.".to_string());
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            return Err("Invalid JPEG segment length.".to_string());
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 8 {
                return Err("Truncated JPEG frame header.".to_string());
            }
            let precision = u32::from(bytes[i + 2]);
            let height = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            let components = u32::from(bytes[i + 7]);
            let total_bits = precision.saturating_mul(components);
            if total_bits == 0 || total_bits >= 32 {
                return Err(format!(
                    "Unsupported JPEG color depth ({total_bits}-bit; must be < 32-bit)."
                ));
            }
            return Ok((width, height));
        }
        i += seg_len;
    }
    Err("JPEG missing frame header.".to_string())
}

/// Abstract directory storage enabling deterministic unit tests without touching the ESP.
pub trait BootLogoDirStorage {
    fn free_bytes(&self) -> Result<u64, String>;
    fn read_file(&self, name: &str) -> Result<Option<Vec<u8>>, String>;
    fn write_atomic_and_verify(
        &self,
        name: &str,
        bytes: &[u8],
        expected_sha: &[u8; 32],
    ) -> Result<(), String>;
    fn remove_if_exists(&self, name: &str) -> Result<(), String>;
}

/// OS filesystem storage backed by a verified directory (such as `\\?\Volume{...}\EFI\OEM`).
#[derive(Debug)]
pub struct FsBootLogoStorage {
    dir: PathBuf,
}

impl FsBootLogoStorage {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl BootLogoDirStorage for FsBootLogoStorage {
    fn free_bytes(&self) -> Result<u64, String> {
        let dir_h = HSTRING::from(self.dir.as_os_str());
        let mut free_avail = 0u64;
        // SAFETY: `dir_h` is a valid NUL-terminated UTF-16 path; output pointer is valid.
        let res = unsafe {
            GetDiskFreeSpaceExW(PCWSTR(dir_h.as_ptr()), Some(&mut free_avail), None, None)
        };
        res.map_err(|e| format!("Could not query ESP free space: {e}"))?;
        Ok(free_avail)
    }

    fn read_file(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let path = self.dir.join(name);
        if !path.is_file() {
            return Ok(None);
        }
        let meta = fs::metadata(&path).map_err(|e| format!("Could not stat '{}': {e}", name))?;
        if meta.len() > MAX_BOOT_LOGO_BYTES as u64 {
            return Err(format!("Existing '{name}' exceeds 35 MB safety bound."));
        }
        fs::read(&path)
            .map(Some)
            .map_err(|e| format!("Could not read '{}': {e}", name))
    }

    fn write_atomic_and_verify(
        &self,
        name: &str,
        bytes: &[u8],
        expected_sha: &[u8; 32],
    ) -> Result<(), String> {
        let tmp_name = format!("{name}.tmp");
        let tmp_path = self.dir.join(&tmp_name);
        let dst_path = self.dir.join(name);
        let write_res = (|| -> Result<(), String> {
            let mut file = File::create(&tmp_path)
                .map_err(|e| format!("Could not create '{tmp_name}': {e}"))?;
            file.write_all(bytes)
                .map_err(|e| format!("Could not write '{tmp_name}': {e}"))?;
            file.sync_all()
                .map_err(|e| format!("Could not flush '{tmp_name}': {e}"))?;
            drop(file);

            let tmp_read =
                fs::read(&tmp_path).map_err(|e| format!("Could not verify '{tmp_name}': {e}"))?;
            if &sha256_bytes(&tmp_read) != expected_sha {
                return Err(format!("SHA-256 verification failed for '{tmp_name}'."));
            }
            fs::rename(&tmp_path, &dst_path)
                .map_err(|e| format!("Could not commit '{name}': {e}"))?;
            let dst_read =
                fs::read(&dst_path).map_err(|e| format!("Could not read back '{name}': {e}"))?;
            if &sha256_bytes(&dst_read) != expected_sha {
                return Err(format!("SHA-256 readback mismatch for '{name}'."));
            }
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    fn remove_if_exists(&self, name: &str) -> Result<(), String> {
        let path = self.dir.join(name);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("Could not remove '{name}': {e}"))?;
        }
        Ok(())
    }
}

/// Applies a validated boot logo transactionally with pre-image backup, ESP free-space
/// check, SHA-256 readback verification, and full rollback on failure.
pub fn apply_boot_logo_transactional(
    storage: &dyn BootLogoDirStorage,
    info: &ValidatedBootLogoInfo,
    bytes: &[u8],
) -> Result<(), String> {
    let required = (bytes.len() as u64).saturating_add(ESP_FREE_SPACE_HEADROOM_BYTES);
    let free = storage.free_bytes()?;
    if free < required {
        return Err(format!(
            "Insufficient ESP free space ({} MB free; need {} MB).",
            free / (1024 * 1024),
            required.div_ceil(1024 * 1024)
        ));
    }

    let prev_gif = storage.read_file(ACER_LOGO_GIF)?;
    let prev_jpg = storage.read_file(ACER_LOGO_JPG)?;
    let target = info.format.target_file_name();
    let other = info.format.other_file_name();

    if let Err(err) = storage.write_atomic_and_verify(target, bytes, &info.sha256) {
        let _ = restore_backup(storage, prev_gif.as_deref(), prev_jpg.as_deref());
        return Err(err);
    }
    if let Err(err) = storage.remove_if_exists(other) {
        let _ = restore_backup(storage, prev_gif.as_deref(), prev_jpg.as_deref());
        return Err(err);
    }
    Ok(())
}

/// Removes both `AcerLogo.gif` and `AcerLogo.jpg` from `storage`.
pub fn restore_boot_logo_in(storage: &dyn BootLogoDirStorage) -> Result<(), String> {
    let gif_res = storage.remove_if_exists(ACER_LOGO_GIF);
    let jpg_res = storage.remove_if_exists(ACER_LOGO_JPG);
    match (gif_res, jpg_res) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e1), Err(e2)) => Err(format!("{e1}; {e2}")),
        (Err(e), Ok(())) | (Ok(()), Err(e)) => Err(e),
    }
}

fn restore_backup(
    storage: &dyn BootLogoDirStorage,
    prev_gif: Option<&[u8]>,
    prev_jpg: Option<&[u8]>,
) -> Result<(), String> {
    let mut errs = Vec::new();
    match prev_gif {
        Some(data) => {
            if let Err(e) =
                storage.write_atomic_and_verify(ACER_LOGO_GIF, data, &sha256_bytes(data))
            {
                errs.push(e);
            }
        }
        None => {
            if let Err(e) = storage.remove_if_exists(ACER_LOGO_GIF) {
                errs.push(e);
            }
        }
    }
    match prev_jpg {
        Some(data) => {
            if let Err(e) =
                storage.write_atomic_and_verify(ACER_LOGO_JPG, data, &sha256_bytes(data))
            {
                errs.push(e);
            }
        }
        None => {
            if let Err(e) = storage.remove_if_exists(ACER_LOGO_JPG) {
                errs.push(e);
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// Read-only probe checking SMBIOS Type 172 (`0x0D == 1`), unique ESP volume (`Label='ESP'`),
/// existing `\EFI\OEM` directory, and current `AcerLogo.{gif,jpg}` presence.
pub fn probe_boot_logo_capability() -> BootLogoProbeResult {
    let (screen_w, screen_h) = current_screen_dimensions();
    let (max_width, max_height) = max_dimensions_for_screen(screen_w, screen_h);

    let Some(raw_rsmb) = read_raw_smbios_table() else {
        return BootLogoProbeResult {
            max_width,
            max_height,
            reason: Some("SMBIOS table unavailable.".to_string()),
            ..BootLogoProbeResult::default()
        };
    };
    if !parse_smbios_type172_customize_post(&raw_rsmb) {
        return BootLogoProbeResult {
            max_width,
            max_height,
            reason: Some("Firmware does not advertise custom boot logo support.".to_string()),
            ..BootLogoProbeResult::default()
        };
    }

    let esp_root = match find_unique_esp_volume_root() {
        Ok(root) => root,
        Err(reason) => {
            return BootLogoProbeResult {
                capability: RuntimeCapabilityState::TemporarilyInaccessible,
                max_width,
                max_height,
                reason: Some(reason),
                ..BootLogoProbeResult::default()
            };
        }
    };
    let oem_dir = PathBuf::from(format!("{}\\EFI\\OEM", esp_root.trim_end_matches('\\')));
    if !oem_dir.is_dir() {
        return BootLogoProbeResult {
            max_width,
            max_height,
            reason: Some(r"ESP \EFI\OEM directory not present.".to_string()),
            ..BootLogoProbeResult::default()
        };
    }
    let active_format = if oem_dir.join(ACER_LOGO_GIF).is_file() {
        Some(BootLogoFormat::Gif)
    } else if oem_dir.join(ACER_LOGO_JPG).is_file() {
        Some(BootLogoFormat::Jpeg)
    } else {
        None
    };

    BootLogoProbeResult {
        capability: RuntimeCapabilityState::Available,
        active_format,
        max_width,
        max_height,
        esp_oem_dir: Some(oem_dir),
        reason: None,
    }
}

/// Validates and applies a user-selected image path onto the verified ESP `\EFI\OEM`
/// directory, then best-effort syncs existing Acer OEM staging/recovery directories.
pub fn apply_custom_boot_logo_file(
    source_path: &Path,
    boot_animation_enabled: Option<bool>,
) -> Result<ValidatedBootLogoInfo, String> {
    if boot_animation_enabled != Some(true) {
        return Err("Enable Boot Animation & Startup Sound first.".to_string());
    }
    let probe = probe_boot_logo_capability();
    if probe.capability != RuntimeCapabilityState::Available {
        return Err(probe
            .reason
            .unwrap_or_else(|| "Custom boot logo is unavailable.".to_string()));
    }
    let Some(oem_dir) = probe.esp_oem_dir else {
        return Err(r"ESP \EFI\OEM directory unavailable.".to_string());
    };
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let meta = fs::metadata(source_path).map_err(|e| format!("Could not read file info: {e}"))?;
    if meta.len() == 0 {
        return Err("Image file is empty.".to_string());
    }
    if meta.len() > MAX_BOOT_LOGO_BYTES as u64 {
        return Err("Image exceeds 35 MB limit.".to_string());
    }
    let bytes = fs::read(source_path).map_err(|e| format!("Could not read image: {e}"))?;
    let info = validate_boot_logo_bytes(ext, &bytes, probe.max_width, probe.max_height)?;

    let storage = FsBootLogoStorage::new(oem_dir);
    apply_boot_logo_transactional(&storage, &info, &bytes)?;

    // Keep Acer's own staging/recovery mirrors consistent when already present.
    for mirror in [OEM_STAGING_DIR, OEM_RECOVERY_DIR] {
        let dir = Path::new(mirror);
        if dir.is_dir() {
            let mirror_store = FsBootLogoStorage::new(dir.to_path_buf());
            let _ = mirror_store.write_atomic_and_verify(
                info.format.target_file_name(),
                &bytes,
                &info.sha256,
            );
            let _ = mirror_store.remove_if_exists(info.format.other_file_name());
        }
    }
    Ok(info)
}

/// Removes custom boot logos from the verified ESP `\EFI\OEM` directory and any
/// existing Acer OEM staging/recovery directories.
pub fn restore_default_boot_logo() -> Result<(), String> {
    let probe = probe_boot_logo_capability();
    if probe.capability != RuntimeCapabilityState::Available {
        return Err(probe
            .reason
            .unwrap_or_else(|| "Custom boot logo is unavailable.".to_string()));
    }
    let Some(oem_dir) = probe.esp_oem_dir else {
        return Err(r"ESP \EFI\OEM directory unavailable.".to_string());
    };
    let storage = FsBootLogoStorage::new(oem_dir);
    restore_boot_logo_in(&storage)?;

    for mirror in [OEM_STAGING_DIR, OEM_RECOVERY_DIR] {
        let dir = Path::new(mirror);
        if dir.is_dir() {
            let mirror_store = FsBootLogoStorage::new(dir.to_path_buf());
            let _ = restore_boot_logo_in(&mirror_store);
        }
    }
    Ok(())
}

/// Displays the native Win32 file picker filtered to `*.jpg;*.jpeg;*.gif`.
pub fn pick_boot_logo_file() -> Option<PathBuf> {
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_HIDEREADONLY: u32 = 0x0000_0004;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut std::ffi::c_void,
        h_instance: *mut std::ffi::c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_custom_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: Option<unsafe extern "system" fn()>,
        lp_template_name: *const u16,
        pv_reserved: *mut std::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    let filter: Vec<u16> = "Images (*.jpg;*.jpeg;*.gif)\0*.jpg;*.jpeg;*.gif\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Custom Boot Logo\0".encode_utf16().collect();
    let mut file_buf = vec![0u16; 1024];

    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_custom_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: None,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };

    // SAFETY: All pointers reference live pinned local buffers for the duration of the modal call;
    // `l_struct_size` matches the exact Win64 `OPENFILENAMEW` ABI.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let nul = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    if nul == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..nul])))
}

/// Parses raw SMBIOS (`RSMB`) bytes to determine whether Acer Type 172 header version
/// supports independent Boot Sound Mute (`version >= 2.96`, i.e. `major > 2 || (major == 2 && minor >= 0x60)`),
/// matching `AcerHardwareService.exe` `0x1400113b0`.
pub fn parse_smbios_type172_boot_sound_switch(raw_rsmb: &[u8]) -> bool {
    if raw_rsmb.len() < RAW_SMBIOS_HEADER_LEN {
        return false;
    }
    let table_len =
        u32::from_le_bytes([raw_rsmb[4], raw_rsmb[5], raw_rsmb[6], raw_rsmb[7]]) as usize;
    let table_end = RAW_SMBIOS_HEADER_LEN
        .saturating_add(table_len)
        .min(raw_rsmb.len());
    let data = &raw_rsmb[RAW_SMBIOS_HEADER_LEN..table_end];
    let mut offset = 0usize;

    while offset + 4 <= data.len() {
        let struct_type = data[offset];
        let struct_len = data[offset + 1] as usize;
        if struct_len < 4 || offset + struct_len > data.len() {
            break;
        }
        if struct_type == SMBIOS_TYPE_ACER_FEATURE && struct_len >= 6 {
            let major = data[offset + 4];
            let minor = data[offset + 5];
            return major > 2 || (major == 2 && minor >= 0x60);
        }
        if struct_type == SMBIOS_TYPE_END_OF_TABLE {
            break;
        }
        let mut next = offset + struct_len;
        if next + 2 > data.len() {
            break;
        }
        while next + 1 < data.len() {
            if data[next] == 0 && data[next + 1] == 0 {
                next += 2;
                break;
            }
            next += 1;
        }
        if next <= offset {
            break;
        }
        offset = next;
    }
    false
}

fn current_screen_dimensions() -> (u32, u32) {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `dmSize` matches `DEVMODEW` and `EnumDisplaySettingsW(None, ...)` queries
    // the primary display's native physical resolution without DPI virtualization.
    if unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool()
        && dm.dmPelsWidth > 0
        && dm.dmPelsHeight > 0
    {
        return (dm.dmPelsWidth, dm.dmPelsHeight);
    }
    // SAFETY: `GetSystemMetrics` is a pure read-only Win32 fallback query.
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    // SAFETY: `GetSystemMetrics` is a pure read-only Win32 fallback query.
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    (w.max(0) as u32, h.max(0) as u32)
}

fn read_raw_smbios_table() -> Option<Vec<u8>> {
    // SAFETY: Passing `None` queries the required buffer size with zero side effects.
    let required =
        unsafe { GetSystemFirmwareTable(FIRMWARE_TABLE_PROVIDER(RSMB_PROVIDER), 0, None) };
    if required == 0 || required > MAX_RAW_SMBIOS_BYTES {
        return None;
    }
    let mut buf = vec![0u8; required as usize];
    // SAFETY: `buf` is freshly allocated to `required` bytes.
    let written = unsafe {
        GetSystemFirmwareTable(
            FIRMWARE_TABLE_PROVIDER(RSMB_PROVIDER),
            0,
            Some(buf.as_mut_slice()),
        )
    };
    if written == 0 || written > required {
        return None;
    }
    buf.truncate(written as usize);
    Some(buf)
}

fn find_unique_esp_volume_root() -> Result<String, String> {
    let mut wmi = NativeWmiClient::connect(r"root\cimv2")
        .map_err(|e| format!("Could not connect to WMI for ESP lookup: {e}"))?;
    let rows = wmi
        .exec_query("SELECT DeviceID FROM Win32_Volume WHERE Label='ESP'")
        .map_err(|e| format!("Could not query ESP volume: {e}"))?;
    let mut matches: Vec<String> = Vec::new();
    for obj in rows {
        if let Some(id) = obj.get_str("DeviceID") {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                matches.push(trimmed.to_string());
            }
        }
    }
    match matches.len() {
        0 => Err("ESP volume not found.".to_string()),
        1 => Ok(matches.remove(0)),
        _ => Err("Ambiguous ESP volumes detected; refusing write.".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    fn make_raw_smbios(structures: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(RAW_SMBIOS_HEADER_LEN + structures.len());
        out.extend_from_slice(&[0, 3, 2, 0]);
        out.extend_from_slice(&(structures.len() as u32).to_le_bytes());
        out.extend_from_slice(structures);
        out
    }

    fn make_type172(entries: &[(u8, u16)]) -> Vec<u8> {
        let len = 6 + entries.len() * 3;
        let mut s = Vec::with_capacity(len + 2);
        s.push(SMBIOS_TYPE_ACER_FEATURE);
        s.push(len as u8);
        s.extend_from_slice(&0x0010u16.to_le_bytes());
        s.push(0);
        s.push(0);
        for &(id, val) in entries {
            s.push(id);
            s.extend_from_slice(&val.to_le_bytes());
        }
        s.extend_from_slice(&[0, 0]);
        s
    }

    fn sample_gif(w: u16, h: u16) -> Vec<u8> {
        let mut b = Vec::from(*b"GIF89a");
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b.extend_from_slice(&[0xF0, 0, 0, 0x3B]);
        b
    }

    fn sample_jpeg(w: u16, h: u16, precision: u8, components: u8) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, precision];
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&w.to_be_bytes());
        b.push(components);
        b.extend_from_slice(&[1, 0x11, 0, 0xFF, 0xD9]);
        b
    }

    struct MemStorage {
        free: u64,
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        fail_write_on: RefCell<Option<String>>,
        fail_remove_on: RefCell<Option<String>>,
    }

    impl MemStorage {
        fn new(free: u64) -> Self {
            Self {
                free,
                files: RefCell::new(BTreeMap::new()),
                fail_write_on: RefCell::new(None),
                fail_remove_on: RefCell::new(None),
            }
        }
    }

    impl BootLogoDirStorage for MemStorage {
        fn free_bytes(&self) -> Result<u64, String> {
            Ok(self.free)
        }
        fn read_file(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.files.borrow().get(name).cloned())
        }
        fn write_atomic_and_verify(
            &self,
            name: &str,
            bytes: &[u8],
            expected_sha: &[u8; 32],
        ) -> Result<(), String> {
            if self.fail_write_on.borrow().as_deref() == Some(name) {
                return Err("injected write failure".to_string());
            }
            if &sha256_bytes(bytes) != expected_sha {
                return Err("sha mismatch".to_string());
            }
            self.files
                .borrow_mut()
                .insert(name.to_string(), bytes.to_vec());
            Ok(())
        }
        fn remove_if_exists(&self, name: &str) -> Result<(), String> {
            if self.fail_remove_on.borrow().as_deref() == Some(name) {
                return Err("injected remove failure".to_string());
            }
            self.files.borrow_mut().remove(name);
            Ok(())
        }
    }

    #[test]
    fn parses_smbios_type172_customize_post_safely() {
        let ok = make_raw_smbios(&make_type172(&[(0x01, 0), (0x0D, 1)]));
        assert!(parse_smbios_type172_customize_post(&ok));

        let disabled = make_raw_smbios(&make_type172(&[(0x0D, 0)]));
        assert!(!parse_smbios_type172_customize_post(&disabled));

        let missing = make_raw_smbios(&make_type172(&[(0x02, 1)]));
        assert!(!parse_smbios_type172_customize_post(&missing));

        // Truncated record must return false without panicking.
        let trunc = vec![0, 3, 2, 0, 5, 0, 0, 0, 172, 20, 0, 0, 0];
        assert!(!parse_smbios_type172_customize_post(&trunc));
    }

    #[test]
    fn validates_formats_dimensions_size_and_jpeg_color_depth() {
        let (mw, mh) = max_dimensions_for_screen(1920, 1080);
        assert_eq!((mw, mh), (768, 432));

        let gif = sample_gif(768, 432);
        let gif_info = validate_boot_logo_bytes("gif", &gif, mw, mh).expect("valid gif");
        assert_eq!(gif_info.format, BootLogoFormat::Gif);
        assert_eq!(gif_info.width, 768);
        assert_eq!(gif_info.height, 432);

        let too_big_gif = sample_gif(769, 432);
        assert!(validate_boot_logo_bytes("gif", &too_big_gif, mw, mh).is_err());

        let jpg24 = sample_jpeg(640, 360, 8, 3);
        let jpg_info = validate_boot_logo_bytes(".JPEG", &jpg24, mw, mh).expect("valid jpg");
        assert_eq!(jpg_info.format, BootLogoFormat::Jpeg);

        let cmyk32 = sample_jpeg(640, 360, 8, 4);
        assert!(validate_boot_logo_bytes("jpg", &cmyk32, mw, mh).is_err());

        assert!(validate_boot_logo_bytes("png", &gif, mw, mh).is_err());
        assert!(validate_boot_logo_bytes("gif", &[], mw, mh).is_err());
    }

    #[test]
    fn transactional_apply_verifies_free_space_replaces_other_ext_and_rolls_back() {
        let gif = sample_gif(320, 180);
        let gif_info = validate_boot_logo_bytes("gif", &gif, 768, 432).unwrap();
        let jpg = sample_jpeg(320, 180, 8, 3);
        let jpg_info = validate_boot_logo_bytes("jpg", &jpg, 768, 432).unwrap();

        // Low free space rejected without mutating existing file.
        let low = MemStorage::new(1024);
        low.files
            .borrow_mut()
            .insert(ACER_LOGO_JPG.to_string(), jpg.clone());
        assert!(apply_boot_logo_transactional(&low, &gif_info, &gif).is_err());
        assert_eq!(low.read_file(ACER_LOGO_JPG).unwrap(), Some(jpg.clone()));

        // Apply GIF over existing JPG replaces JPG cleanly.
        let store = MemStorage::new(64 * 1024 * 1024);
        store
            .files
            .borrow_mut()
            .insert(ACER_LOGO_JPG.to_string(), jpg.clone());
        apply_boot_logo_transactional(&store, &gif_info, &gif).expect("apply gif");
        assert_eq!(store.read_file(ACER_LOGO_GIF).unwrap(), Some(gif.clone()));
        assert_eq!(store.read_file(ACER_LOGO_JPG).unwrap(), None);

        // Failure while removing old extension rolls back to the exact previous file.
        *store.fail_remove_on.borrow_mut() = Some(ACER_LOGO_GIF.to_string());
        assert!(apply_boot_logo_transactional(&store, &jpg_info, &jpg).is_err());
        *store.fail_remove_on.borrow_mut() = None;
        assert_eq!(store.read_file(ACER_LOGO_GIF).unwrap(), Some(gif));
        assert_eq!(store.read_file(ACER_LOGO_JPG).unwrap(), None);

        // Restore removes both filenames cleanly.
        restore_boot_logo_in(&store).expect("restore");
        assert_eq!(store.read_file(ACER_LOGO_GIF).unwrap(), None);
        assert_eq!(store.read_file(ACER_LOGO_JPG).unwrap(), None);
    }

    #[test]
    fn parses_smbios_type172_boot_sound_switch_version_threshold() {
        let build = |major: u8, minor: u8| {
            let mut tbl = vec![0u8; 8];
            let rec = [172u8, 6, 0, 0, major, minor, 0, 0];
            tbl[4..8].copy_from_slice(&(rec.len() as u32).to_le_bytes());
            tbl.extend_from_slice(&rec);
            tbl
        };
        assert!(!parse_smbios_type172_boot_sound_switch(&build(2, 0x5F)));
        assert!(parse_smbios_type172_boot_sound_switch(&build(2, 0x60)));
        assert!(parse_smbios_type172_boot_sound_switch(&build(3, 0x00)));
        assert!(!parse_smbios_type172_boot_sound_switch(&[]));
    }
}
