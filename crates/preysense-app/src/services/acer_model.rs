//! Read-only Acer SMBIOS / WMI / BIOS registry system identity and model-matching
//! helpers matching `PreySense.Core/Hardware/AcerModel.cs`.
//!
//! Safety and privacy invariants:
//! - Strictly read-only (never writes hardware, firmware, or registry state).
//! - Extracts only non-identifying platform strings (`manufacturer`, `product_name`,
//!   `bios_version`, `ec_version`, `board_product`). Serial numbers, UUIDs, SKU,
//!   and asset tags are never read, stored, or logged.

use std::sync::OnceLock;

use preysense_defs::platforms;
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW,
};
use preysense_platform::windows::Win32::System::SystemInformation::{
    FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR};
use preysense_platform::wmi::{NativeWmiClient, WmiSession};

/// `'RSMB'` firmware table provider signature (`0x5253_4D42`).
const RSMB_FIRMWARE_TABLE_PROVIDER: u32 = u32::from_be_bytes(*b"RSMB");
/// Upper bound guarding against bogus firmware-reported table sizes.
const MAX_RAW_SMBIOS_BYTES: u32 = 4 * 1024 * 1024;
/// `RawSMBIOSData` header size (`Used20CallingMethod` + versions + `DmiRevision` + `u32` length).
const RAW_SMBIOS_HEADER_LEN: usize = 8;

const SMBIOS_TYPE_BIOS: u8 = 0;
const SMBIOS_TYPE_SYSTEM: u8 = 1;
const SMBIOS_TYPE_BASEBOARD: u8 = 2;
const SMBIOS_TYPE_MEMORY_DEVICE: u8 = 17;
const SMBIOS_TYPE_END_OF_TABLE: u8 = 127;

const BIOS_REGISTRY_PATH: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const PREDATOR_PREFIX: &str = "Predator ";

/// Non-identifying SMBIOS / WMI system identity used for model-gated features.
///
/// Explicitly excludes serial numbers, UUIDs, asset tags, and other personal identifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcerSystemIdentity {
    pub manufacturer: String,
    pub product_name: String,
    pub bios_version: String,
    pub ec_version: String,
    pub board_product: String,
}

impl AcerSystemIdentity {
    /// True when all five identity fields are empty.
    pub fn is_empty(&self) -> bool {
        self.manufacturer.is_empty()
            && self.product_name.is_empty()
            && self.bios_version.is_empty()
            && self.ec_version.is_empty()
            && self.board_product.is_empty()
    }

    /// Returns whether `product_name` identifies an Acer Predator Helios Neo model.
    pub fn is_neo_model(&self) -> bool {
        is_neo_model(&self.product_name)
    }

    /// Returns whether `product_name` identifies a Predator Helios model with the
    /// continuous mirrored rear Dynamic Bar (`PH16-72` / `PH18-72`).
    pub fn is_continuous_helios_light_bar_model(&self) -> bool {
        is_continuous_helios_light_bar_model(&self.product_name)
    }

    /// Recognizes a platform from SMBIOS identity independently of hardware capability checks.
    pub fn recognize_platform(&self) -> Option<&'static str> {
        recognize_platform(&self.product_name, &self.board_product)
    }

    /// Fills any empty fields in `self` from `fallback` without overwriting populated fields.
    pub fn merge_missing_from(&mut self, fallback: &Self) {
        if self.manufacturer.is_empty() && !fallback.manufacturer.is_empty() {
            self.manufacturer.clone_from(&fallback.manufacturer);
        }
        if self.product_name.is_empty() && !fallback.product_name.is_empty() {
            self.product_name.clone_from(&fallback.product_name);
        }
        if self.bios_version.is_empty() && !fallback.bios_version.is_empty() {
            self.bios_version.clone_from(&fallback.bios_version);
        }
        if self.ec_version.is_empty() && !fallback.ec_version.is_empty() {
            self.ec_version.clone_from(&fallback.ec_version);
        }
        if self.board_product.is_empty() && !fallback.board_product.is_empty() {
            self.board_product.clone_from(&fallback.board_product);
        }
    }
}

/// Trims whitespace and strips a single leading ASCII case-insensitive `"Predator "` prefix.
pub fn strip_predator_prefix(model: &str) -> &str {
    let trimmed = model.trim();
    if trimmed.len() >= PREDATOR_PREFIX.len()
        && trimmed.is_char_boundary(PREDATOR_PREFIX.len())
        && trimmed[..PREDATOR_PREFIX.len()].eq_ignore_ascii_case(PREDATOR_PREFIX)
    {
        trimmed[PREDATOR_PREFIX.len()..].trim_start()
    } else {
        trimmed
    }
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack.len() >= needle.len()
        && haystack.is_char_boundary(needle.len())
        && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hay = haystack.as_bytes();
    let ndl = needle.as_bytes();
    hay.windows(ndl.len())
        .any(|window| window.eq_ignore_ascii_case(ndl))
}

/// Returns whether the SMBIOS product name identifies an Acer Predator Helios Neo model.
pub fn is_neo_model(model: &str) -> bool {
    let trimmed = strip_predator_prefix(model);
    if trimmed.is_empty() {
        return false;
    }
    starts_with_ignore_ascii_case(trimmed, "PHN")
        || contains_ignore_ascii_case(trimmed, "Helios Neo")
}

/// Returns whether the SMBIOS product name identifies a Predator Helios model with the
/// continuous mirrored rear Dynamic Bar (`PH16-72` / `PH18-72`), preserving `PH16-71`
/// and Helios Neo previews.
pub fn is_continuous_helios_light_bar_model(model: &str) -> bool {
    let trimmed = strip_predator_prefix(model);
    if trimmed.is_empty() {
        return false;
    }
    starts_with_ignore_ascii_case(trimmed, "PH16-72")
        || starts_with_ignore_ascii_case(trimmed, "PH18-72")
}

/// Recognizes a platform from SMBIOS identity independently of hardware capability checks.
pub fn recognize_platform(model: &str, board_product: &str) -> Option<&'static str> {
    let model_id = strip_predator_prefix(model);
    if model_id.eq_ignore_ascii_case(platforms::PHN16S_I51_MODEL_ID)
        && board_product
            .trim()
            .eq_ignore_ascii_case(platforms::PHN16S_I51_BOARD_PRODUCT)
    {
        Some(platforms::PHN16S_I51_BOARD_PRODUCT)
    } else {
        None
    }
}

/// Formats SMBIOS / `Win32_BIOS` EC major/minor bytes matching `WmiController.Fans.cs`.
/// Returns `None` when either byte is `0xFF` (not populated by firmware).
pub fn format_ec_version(major: u8, minor: u8) -> Option<String> {
    if major == 0xFF || minor == 0xFF {
        None
    } else {
        Some(format!("{major}.{minor:02}"))
    }
}

/// Parses populated SMBIOS Type 17 (`Memory Device`) speed in MT/s (MHz label parity).
/// Prefers `ConfiguredMemoryClockSpeed` (offset `0x20`) and falls back to `Speed` (offset `0x15`).
pub fn parse_raw_smbios_ram_speed_mhz(raw: &[u8]) -> Option<i32> {
    if raw.len() < RAW_SMBIOS_HEADER_LEN {
        return None;
    }
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let table_end = RAW_SMBIOS_HEADER_LEN.checked_add(table_len)?;
    if table_end > raw.len() {
        return None;
    }
    let tables = &raw[RAW_SMBIOS_HEADER_LEN..table_end];
    let mut pos = 0usize;
    let mut best: Option<i32> = None;

    while pos + 4 <= tables.len() {
        let entry_type = tables[pos];
        let length = tables[pos + 1] as usize;
        if length < 4 {
            break;
        }
        let Some(strings_start) = pos.checked_add(length) else {
            break;
        };
        if strings_start > tables.len() {
            break;
        }
        let Some(strings_end) = find_smbios_strings_end(tables, strings_start) else {
            break;
        };
        if entry_type == SMBIOS_TYPE_END_OF_TABLE {
            break;
        }
        if entry_type == SMBIOS_TYPE_MEMORY_DEVICE {
            let formatted = &tables[pos..strings_start];
            let populated = formatted.len() >= 0x0E
                && u16::from_le_bytes([formatted[0x0C], formatted[0x0D]]) != 0;
            if populated {
                let configured = (formatted.len() >= 0x22)
                    .then(|| u16::from_le_bytes([formatted[0x20], formatted[0x21]]))
                    .filter(|&v| (1..=20_000).contains(&v));
                let rated = (formatted.len() >= 0x17)
                    .then(|| u16::from_le_bytes([formatted[0x15], formatted[0x16]]))
                    .filter(|&v| (1..=20_000).contains(&v));
                if let Some(speed) = configured.or(rated).map(i32::from) {
                    best = Some(best.map_or(speed, |prev| prev.max(speed)));
                }
            }
        }
        let Some(next_pos) = strings_end.checked_add(2) else {
            break;
        };
        pos = next_pos;
    }
    best
}

struct CachedSmbiosSnapshot {
    identity: AcerSystemIdentity,
    ram_speed_mhz: Option<i32>,
}

fn cached_smbios() -> &'static CachedSmbiosSnapshot {
    static CACHED: OnceLock<CachedSmbiosSnapshot> = OnceLock::new();
    CACHED.get_or_init(|| {
        let raw = read_raw_smbios_bytes();
        let ram_speed_mhz = raw.as_deref().and_then(parse_raw_smbios_ram_speed_mhz);
        let mut identity = raw
            .as_deref()
            .and_then(parse_raw_smbios_data)
            .unwrap_or_default();
        let needs_fallback = identity.manufacturer.is_empty()
            || identity.product_name.is_empty()
            || identity.bios_version.is_empty()
            || identity.board_product.is_empty();
        if needs_fallback {
            let reg = read_bios_registry_identity();
            identity.merge_missing_from(&reg);
        }
        CachedSmbiosSnapshot {
            identity,
            ram_speed_mhz,
        }
    })
}

/// Returns the RAM speed cached once per process from raw SMBIOS Type 17 tables.
/// Shares the single `GetSystemFirmwareTable('RSMB')` read with [`cached_identity`].
/// Zero WMI calls, zero retained raw SMBIOS buffer, zero background polling.
pub fn cached_ram_speed_mhz() -> Option<i32> {
    cached_smbios().ram_speed_mhz
}

/// Parses a Win32 `RawSMBIOSData` envelope returned by `GetSystemFirmwareTable('RSMB', 0, ...)`.
/// Returns `None` if the 8-byte header is missing or declares a length past `raw.len()`.
pub fn parse_raw_smbios_data(raw: &[u8]) -> Option<AcerSystemIdentity> {
    if raw.len() < RAW_SMBIOS_HEADER_LEN {
        return None;
    }
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let table_end = RAW_SMBIOS_HEADER_LEN.checked_add(table_len)?;
    if table_end > raw.len() {
        return None;
    }
    Some(parse_smbios_tables(&raw[RAW_SMBIOS_HEADER_LEN..table_end]))
}

/// Parses a bare SMBIOS structure stream (without the 8-byte `RawSMBIOSData` header).
///
/// Only reads Type 0 (`bios_version`, `ec_version`), Type 1 (`manufacturer`, `product_name`),
/// and Type 2 (`board_product`). Serial numbers, UUIDs, and asset tags are deliberately ignored.
pub fn parse_smbios_tables(tables: &[u8]) -> AcerSystemIdentity {
    let mut identity = AcerSystemIdentity::default();
    let mut pos = 0usize;

    while pos + 4 <= tables.len() {
        let entry_type = tables[pos];
        let length = tables[pos + 1] as usize;
        if length < 4 {
            break;
        }
        let Some(strings_start) = pos.checked_add(length) else {
            break;
        };
        if strings_start > tables.len() {
            break;
        }

        let Some(strings_end) = find_smbios_strings_end(tables, strings_start) else {
            break;
        };
        let formatted = &tables[pos..strings_start];
        let strings = &tables[strings_start..strings_end];

        match entry_type {
            SMBIOS_TYPE_BIOS => {
                if identity.bios_version.is_empty()
                    && formatted.len() > 0x05
                    && let Some(version) = smbios_string(strings, formatted[0x05])
                {
                    identity.bios_version = version;
                }
                if identity.ec_version.is_empty()
                    && formatted.len() > 0x17
                    && let Some(ec) = format_ec_version(formatted[0x16], formatted[0x17])
                {
                    identity.ec_version = ec;
                }
            }
            SMBIOS_TYPE_SYSTEM => {
                if identity.manufacturer.is_empty()
                    && formatted.len() > 0x04
                    && let Some(mfg) = smbios_string(strings, formatted[0x04])
                {
                    identity.manufacturer = mfg;
                }
                if identity.product_name.is_empty()
                    && formatted.len() > 0x05
                    && let Some(product) = smbios_string(strings, formatted[0x05])
                {
                    identity.product_name = product;
                }
            }
            SMBIOS_TYPE_BASEBOARD => {
                if identity.board_product.is_empty()
                    && formatted.len() > 0x05
                    && let Some(board) = smbios_string(strings, formatted[0x05])
                {
                    identity.board_product = board;
                }
            }
            SMBIOS_TYPE_END_OF_TABLE => break,
            _ => {}
        }

        let Some(next_pos) = strings_end.checked_add(2) else {
            break;
        };
        pos = next_pos;
    }

    identity
}

/// Returns the byte offset of the double-NUL terminator starting at `strings_start`.
fn find_smbios_strings_end(tables: &[u8], strings_start: usize) -> Option<usize> {
    if strings_start + 2 > tables.len() {
        return None;
    }
    if tables[strings_start] == 0 && tables[strings_start + 1] == 0 {
        return Some(strings_start);
    }
    let mut cursor = strings_start;
    while cursor + 1 < tables.len() {
        if tables[cursor] == 0 && tables[cursor + 1] == 0 {
            return Some(cursor);
        }
        cursor += 1;
    }
    None
}

/// Looks up a 1-based SMBIOS string from the unformatted string table section.
fn smbios_string(strings: &[u8], index: u8) -> Option<String> {
    if index == 0 || strings.is_empty() {
        return None;
    }
    let raw = strings.split(|&b| b == 0).nth((index - 1) as usize)?;
    if raw.is_empty() {
        return None;
    }
    let text: String = String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Reads non-identifying system identity through a mockable `WmiSession` (`root\cimv2`).
///
/// Queries only non-PII properties; never requests `SerialNumber`, `UUID`, or `IdentifyingNumber`.
pub fn parse_wmi_identity(session: &mut dyn WmiSession) -> AcerSystemIdentity {
    let mut identity = AcerSystemIdentity::default();

    if let Ok(rows) = session.exec_query("SELECT Manufacturer, Model FROM Win32_ComputerSystem")
        && let Some(row) = rows.first()
    {
        if let Some(mfg) = row.get_str("Manufacturer") {
            let trimmed = mfg.trim();
            if !trimmed.is_empty() {
                identity.manufacturer = trimmed.to_owned();
            }
        }
        if let Some(model) = row.get_str("Model") {
            let trimmed = model.trim();
            if !trimmed.is_empty() {
                identity.product_name = trimmed.to_owned();
            }
        }
    }

    if let Ok(rows) = session.exec_query(
        "SELECT SMBIOSBIOSVersion, EmbeddedControllerMajorVersion, EmbeddedControllerMinorVersion FROM Win32_BIOS",
    ) && let Some(row) = rows.first()
    {
        if let Some(bios) = row.get_str("SMBIOSBIOSVersion") {
            let trimmed = bios.trim();
            if !trimmed.is_empty() {
                identity.bios_version = trimmed.to_owned();
            }
        }
        if let (Some(major), Some(minor)) = (
            row.get_u64("EmbeddedControllerMajorVersion"),
            row.get_u64("EmbeddedControllerMinorVersion"),
        ) && let (Ok(maj), Ok(min)) = (u8::try_from(major), u8::try_from(minor))
            && let Some(ec) = format_ec_version(maj, min)
        {
            identity.ec_version = ec;
        }
    }

    if let Ok(rows) = session.exec_query("SELECT Product FROM Win32_BaseBoard")
        && let Some(row) = rows.first()
        && let Some(board) = row.get_str("Product")
    {
        let trimmed = board.trim();
        if !trimmed.is_empty() {
            identity.board_product = trimmed.to_owned();
        }
    }

    identity
}

/// Read-only Win32 `GetSystemFirmwareTable('RSMB', 0, ...)` call.
pub fn read_raw_smbios_bytes() -> Option<Vec<u8>> {
    // SAFETY: Queries the required raw SMBIOS buffer size with no output buffer.
    let size = unsafe {
        GetSystemFirmwareTable(
            FIRMWARE_TABLE_PROVIDER(RSMB_FIRMWARE_TABLE_PROVIDER),
            0,
            None,
        )
    };
    if size < RAW_SMBIOS_HEADER_LEN as u32 || size > MAX_RAW_SMBIOS_BYTES {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: `buffer` is uniquely owned and sized exactly to `size` bytes.
    let written = unsafe {
        GetSystemFirmwareTable(
            FIRMWARE_TABLE_PROVIDER(RSMB_FIRMWARE_TABLE_PROVIDER),
            0,
            Some(&mut buffer),
        )
    };
    if written < RAW_SMBIOS_HEADER_LEN as u32 || written > size {
        return None;
    }
    buffer.truncate(written as usize);
    Some(buffer)
}

/// Reads non-identifying BIOS strings from `HKLM\HARDWARE\DESCRIPTION\System\BIOS`
/// (matching `AcerModel.cs`'s registry source as a read-only fallback).
pub fn read_bios_registry_identity() -> AcerSystemIdentity {
    AcerSystemIdentity {
        manufacturer: read_bios_registry_string("SystemManufacturer").unwrap_or_default(),
        product_name: read_bios_registry_string("SystemProductName").unwrap_or_default(),
        bios_version: read_bios_registry_string("BIOSVersion").unwrap_or_default(),
        ec_version: String::new(),
        board_product: read_bios_registry_string("BaseBoardProduct").unwrap_or_default(),
    }
}

fn read_bios_registry_string(value_name: &str) -> Option<String> {
    let subkey = HSTRING::from(BIOS_REGISTRY_PATH);
    let mut hkey = HKEY::default();
    // SAFETY: Opens the BIOS description subkey strictly read-only (`KEY_READ`).
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey, Some(0), KEY_READ, &mut hkey) };
    if status.is_err() || hkey.is_invalid() {
        return None;
    }

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            // SAFETY: Exclusively owns `self.0` returned by `RegOpenKeyExW`.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
    let _guard = RegKeyGuard(hkey);

    let name = HSTRING::from(value_name);
    let mut value_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    // SAFETY: First call queries required value size and type without reading data.
    let size_status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut byte_len),
        )
    };
    if size_status.is_err()
        || byte_len == 0
        || byte_len > 4096
        || (value_type != REG_SZ && value_type != REG_MULTI_SZ)
    {
        return None;
    }

    let mut buffer = vec![0u8; byte_len as usize];
    // SAFETY: `buffer` holds `byte_len` writable bytes for the registry value read.
    let read_status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buffer.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    if read_status.is_err() || byte_len < 2 {
        return None;
    }
    buffer.truncate((byte_len as usize) & !1);
    let utf16: Vec<u16> = buffer
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let first_len = utf16.iter().position(|&c| c == 0).unwrap_or(utf16.len());
    let text = String::from_utf16_lossy(&utf16[..first_len]);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Reads live system identity through native COM WMI (`root\cimv2`).
/// Prefer `cached_identity` on UI threads to avoid unnecessary COM initialization.
pub fn read_wmi_identity() -> Result<AcerSystemIdentity, String> {
    let mut client = NativeWmiClient::connect(r"root\cimv2").map_err(|e| e.to_string())?;
    Ok(parse_wmi_identity(&mut client))
}

/// Process-wide lazily cached read-only identity mirroring `AcerModel`'s `Lazy<string>` fields.
/// Shares the single `GetSystemFirmwareTable('RSMB')` read with [`cached_ram_speed_mhz`].
pub fn cached_identity() -> &'static AcerSystemIdentity {
    &cached_smbios().identity
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_platform::wmi::{MockWmiSession, WmiObject, WmiValue};

    fn build_smbios_entry(entry_type: u8, formatted: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut out = Vec::with_capacity(formatted.len() + 32);
        out.push(entry_type);
        out.push(formatted.len() as u8);
        out.push(0); // handle low
        out.push(0); // handle high
        out.extend_from_slice(&formatted[4..]);
        if strings.is_empty() {
            out.extend_from_slice(&[0, 0]);
        } else {
            for s in strings {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    fn wrap_raw_smbios(table_data: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(RAW_SMBIOS_HEADER_LEN + table_data.len());
        raw.extend_from_slice(&[0, 3, 4, 0]); // Used20, SMBIOS 3.4, DmiRevision
        raw.extend_from_slice(&(table_data.len() as u32).to_le_bytes());
        raw.extend_from_slice(table_data);
        raw
    }

    #[test]
    fn model_matching_helpers_match_acer_model_cs() {
        assert!(!is_neo_model(""));
        assert!(!is_neo_model("   "));
        assert!(is_neo_model("Predator PHN16S-71"));
        assert!(is_neo_model("  predator   phn16-73 "));
        assert!(is_neo_model("PHN16-71"));
        assert!(is_neo_model("Acer Helios Neo 16"));
        assert!(!is_neo_model("Predator PH16-72"));
        assert!(!is_neo_model("Nitro ANV15-51"));

        assert!(!is_continuous_helios_light_bar_model(""));
        assert!(is_continuous_helios_light_bar_model("Predator PH16-72"));
        assert!(is_continuous_helios_light_bar_model("PH18-72"));
        assert!(is_continuous_helios_light_bar_model(
            "predator ph16-72-99ab"
        ));
        assert!(!is_continuous_helios_light_bar_model("Predator PH16-71"));
        assert!(!is_continuous_helios_light_bar_model("Predator PHN16-72"));

        assert_eq!(
            recognize_platform("Predator PHN16S-I51", "FPACE_PTB"),
            Some("FPACE_PTB")
        );
        assert_eq!(
            recognize_platform("  predator  phn16s-i51 ", " fpace_ptb "),
            Some("FPACE_PTB")
        );
        assert_eq!(recognize_platform("Predator PHN16S-I51", "WRONG"), None);
        assert_eq!(recognize_platform("Predator PHN16S-71", "FPACE_PTB"), None);
        assert_eq!(strip_predator_prefix("Predator PHN16-73"), "PHN16-73");
        assert_eq!(strip_predator_prefix("PHN16-73"), "PHN16-73");
        assert_eq!(strip_predator_prefix("  Nitro 5  "), "Nitro 5");
    }

    #[test]
    fn parses_raw_smbios_fixture_and_ignores_serial_and_uuid() {
        let mut type0 = vec![0u8; 0x18];
        type0[0x05] = 1; // BIOS Version string #1
        type0[0x16] = 1; // EC major = 1
        type0[0x17] = 8; // EC minor = 8 -> "1.08"

        let mut type1 = vec![0u8; 0x19];
        type1[0x04] = 1; // Manufacturer string #1
        type1[0x05] = 2; // Product Name string #2
        type1[0x07] = 3; // Synthetic serial (MUST BE IGNORED)
        type1[0x08..0x18].fill(0xAA); // Synthetic UUID bytes (MUST BE IGNORED)

        let mut type2 = vec![0u8; 0x08];
        type2[0x05] = 1; // BaseBoard Product string #1
        type2[0x07] = 2; // Synthetic board serial (MUST BE IGNORED)

        let mut type127 = vec![0u8; 4];
        type127[0] = SMBIOS_TYPE_END_OF_TABLE;

        let mut tables = Vec::new();
        tables.extend_from_slice(&build_smbios_entry(SMBIOS_TYPE_BIOS, &type0, &["V1.26"]));
        tables.extend_from_slice(&build_smbios_entry(
            SMBIOS_TYPE_SYSTEM,
            &type1,
            &["Acer", "Predator PHN16S-I51", "DO_NOT_EXPOSE_SERIAL"],
        ));
        tables.extend_from_slice(&build_smbios_entry(
            SMBIOS_TYPE_BASEBOARD,
            &type2,
            &["FPACE_PTB", "DO_NOT_EXPOSE_BOARD_SERIAL"],
        ));
        tables.extend_from_slice(&build_smbios_entry(SMBIOS_TYPE_END_OF_TABLE, &type127, &[]));

        let raw = wrap_raw_smbios(&tables);
        let id = parse_raw_smbios_data(&raw).expect("valid raw SMBIOS");
        assert_eq!(id.manufacturer, "Acer");
        assert_eq!(id.product_name, "Predator PHN16S-I51");
        assert_eq!(id.bios_version, "V1.26");
        assert_eq!(id.ec_version, "1.08");
        assert_eq!(id.board_product, "FPACE_PTB");
        assert!(id.is_neo_model());
        assert!(!id.is_continuous_helios_light_bar_model());
        assert_eq!(id.recognize_platform(), Some("FPACE_PTB"));

        let dbg = format!("{id:?}");
        assert!(!dbg.contains("DO_NOT_EXPOSE"));
    }

    #[test]
    fn smbios_parser_handles_truncated_and_ff_ec_version_safely() {
        assert!(parse_raw_smbios_data(&[]).is_none());
        assert!(parse_raw_smbios_data(&[0, 3, 4, 0, 100, 0, 0, 0, 1, 2]).is_none());
        assert_eq!(format_ec_version(0xFF, 0x08), None);
        assert_eq!(format_ec_version(0x01, 0xFF), None);
        assert_eq!(format_ec_version(1, 5), Some("1.05".into()));

        // Type 0 with EC = 0xFF.0xFF should leave ec_version empty.
        let mut type0 = vec![0u8; 0x18];
        type0[0x05] = 1;
        type0[0x16] = 0xFF;
        type0[0x17] = 0xFF;
        let tables = build_smbios_entry(SMBIOS_TYPE_BIOS, &type0, &["V1.00"]);
        let id = parse_smbios_tables(&tables);
        assert_eq!(id.bios_version, "V1.00");
        assert_eq!(id.ec_version, "");

        // Truncated structure length below 4 stops cleanly.
        let broken = [SMBIOS_TYPE_SYSTEM, 2, 0, 0, 0, 0];
        assert!(parse_smbios_tables(&broken).is_empty());

        // Missing double-NUL terminator stops cleanly.
        let unterminated = [SMBIOS_TYPE_SYSTEM, 4, 0, 0, b'A', b'B'];
        assert!(parse_smbios_tables(&unterminated).is_empty());
    }

    #[test]
    fn wmi_parser_reads_only_non_identifying_columns() {
        let mut session = MockWmiSession::new(r"root\cimv2");

        let mut cs = WmiObject::default();
        cs.properties
            .insert("Manufacturer".into(), WmiValue::String(" Acer ".into()));
        cs.properties.insert(
            "Model".into(),
            WmiValue::String("Predator PHN16S-71".into()),
        );
        session.query_results.insert(
            "SELECT Manufacturer, Model FROM Win32_ComputerSystem".into(),
            vec![cs],
        );

        let mut bios = WmiObject::default();
        bios.properties
            .insert("SMBIOSBIOSVersion".into(), WmiValue::String("V1.26".into()));
        bios.properties
            .insert("EmbeddedControllerMajorVersion".into(), WmiValue::U8(1));
        bios.properties
            .insert("EmbeddedControllerMinorVersion".into(), WmiValue::U8(8));
        session.query_results.insert(
            "SELECT SMBIOSBIOSVersion, EmbeddedControllerMajorVersion, EmbeddedControllerMinorVersion FROM Win32_BIOS".into(),
            vec![bios],
        );

        let mut board = WmiObject::default();
        board
            .properties
            .insert("Product".into(), WmiValue::String("ZBJ-KQ".into()));
        session
            .query_results
            .insert("SELECT Product FROM Win32_BaseBoard".into(), vec![board]);

        let id = parse_wmi_identity(&mut session);
        assert_eq!(id.manufacturer, "Acer");
        assert_eq!(id.product_name, "Predator PHN16S-71");
        assert_eq!(id.bios_version, "V1.26");
        assert_eq!(id.ec_version, "1.08");
        assert_eq!(id.board_product, "ZBJ-KQ");
    }

    #[test]
    fn parse_raw_smbios_ram_speed_skips_empty_and_prefers_configured() {
        let mut t17_empty = [0u8; 0x22];
        t17_empty[0x15..0x17].copy_from_slice(&4800u16.to_le_bytes());
        t17_empty[0x20..0x22].copy_from_slice(&5600u16.to_le_bytes());

        let mut t17_rated_only = [0u8; 0x22];
        t17_rated_only[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
        t17_rated_only[0x15..0x17].copy_from_slice(&5600u16.to_le_bytes());

        let mut t17_configured = [0u8; 0x22];
        t17_configured[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
        t17_configured[0x15..0x17].copy_from_slice(&5600u16.to_le_bytes());
        t17_configured[0x20..0x22].copy_from_slice(&6400u16.to_le_bytes());

        let mut tables = Vec::new();
        tables.extend_from_slice(&build_smbios_entry(
            SMBIOS_TYPE_MEMORY_DEVICE,
            &t17_empty,
            &[],
        ));
        tables.extend_from_slice(&build_smbios_entry(
            SMBIOS_TYPE_MEMORY_DEVICE,
            &t17_rated_only,
            &[],
        ));
        tables.extend_from_slice(&build_smbios_entry(
            SMBIOS_TYPE_MEMORY_DEVICE,
            &t17_configured,
            &[],
        ));
        let mut raw = vec![0u8; RAW_SMBIOS_HEADER_LEN];
        raw[4..8].copy_from_slice(&(tables.len() as u32).to_le_bytes());
        raw.extend_from_slice(&tables);
        assert_eq!(parse_raw_smbios_ram_speed_mhz(&raw), Some(6400));

        // Empty-only table returns None.
        let empty_only = build_smbios_entry(SMBIOS_TYPE_MEMORY_DEVICE, &t17_empty, &[]);
        let mut raw_empty = vec![0u8; RAW_SMBIOS_HEADER_LEN];
        raw_empty[4..8].copy_from_slice(&(empty_only.len() as u32).to_le_bytes());
        raw_empty.extend_from_slice(&empty_only);
        assert_eq!(parse_raw_smbios_ram_speed_mhz(&raw_empty), None);
    }
}
