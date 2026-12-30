//! Canonical hardware definitions generated at build time from
//! `preysense-rs/resources/HardwareDefinitions.json`, plus byte-for-byte
//! embedded `PreySenseDriver.sys` and decompressed OEM USB keyboard layouts.

include!(concat!(env!("OUT_DIR"), "/generated_hardware_defs.rs"));

/// Current native Rust application version.
pub const APP_VERSION: &str = "4.0.3.4";
/// 4-part numeric Win32 `FileVersion` / manifest `assemblyIdentity` matching [`APP_VERSION`].
pub const APP_FILE_VERSION: &str = "4.0.3.4";
/// Release version metadata matching the PreySense v3.4.8.5 C# baseline.
pub const BASELINE_VERSION: &str = "3.4.8.5";
pub const BASELINE_COMMIT: &str = "f6ddc88be338c9af3998cd7cb30c0b65926d4cbd";
pub const PRODUCT_NAME: &str = "PreySense";

/// Canonical sparse config schema version introduced with the Rust rewrite.
pub const CONFIG_SCHEMA_VERSION: u32 = 5;

/// Legacy C# v3.3.3–v3.4.8.5 schema version supported for import & rollback export.
pub const LEGACY_CONFIG_SCHEMA_VERSION: u32 = 4;

/// Configurable user PL1/PL2 bounds in watts (measured/factory values are never clamped).
pub const USER_POWER_LIMIT_MIN_WATTS: u32 = 5;
pub const USER_POWER_LIMIT_MAX_WATTS: u32 = 250;

/// Single bounded log file parameters.
pub const LOG_MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const LOG_TRIM_TARGET_BYTES: u64 = 10 * 1024 * 1024;

/// Zero-allocation ASCII case-insensitive substring check.
#[inline]
pub fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(n.len())
        .any(|w| w.eq_ignore_ascii_case(n))
}

/// Parses a `#RRGGBB` or `RRGGBB` hex color string into `(r, g, b)`.
#[inline]
pub fn parse_hex_color(raw: &str) -> Option<(u8, u8, u8)> {
    let s = raw.trim();
    let hex = s.strip_prefix('#').unwrap_or(s);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Returns a lazily initialized sRGB-to-linear lookup table for all 256 byte intensities.
pub fn srgb_linear_lut() -> &'static [f64; 256] {
    static LUT: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// WCAG relative luminance for an 8-bit sRGB triplet.
pub fn relative_luminance_rgb(r: u8, g: u8, b: u8) -> f64 {
    let lut = srgb_linear_lut();
    0.2126 * lut[r as usize] + 0.7152 * lut[g as usize] + 0.0722 * lut[b as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_defs_match_canonical_constants() {
        assert_eq!(HARDWARE_DEFINITIONS_SCHEMA_VERSION, 1);
        assert_eq!(pci::INTEL_VENDOR_ID, 0x8086);
        assert_eq!(pci::PANTHER_LAKE_HOST_BRIDGE_ID, 0xB002);
        assert_eq!(ec::EC_FAMILIES.len(), 5);
        assert_eq!(wmi::MODE_QUIET, 0);
        assert_eq!(wmi::MODE_BALANCED, 1);
        assert_eq!(wmi::MODE_PERFORMANCE, 4);
        assert_eq!(wmi::MODE_TURBO, 5);
        assert_eq!(wmi::MODE_ECO, 6);
        assert_eq!(registers::eram::ACTP_OFFSET, 0x6D);
        assert_eq!(registers::xram::FAN_TABLE_BASE, 0x0800);
        assert_eq!(smbios_and_lighting::CHICONY_MODE_KEY_PRODUCT_IDS.len(), 3);
    }

    #[test]
    fn embedded_driver_is_non_empty_and_has_sha256() {
        assert_eq!(assets::PREYSENSE_DRIVER_SYS.len(), assets::DRIVER_BYTES_LEN);
        assert_eq!(assets::DRIVER_BYTES_LEN, 50_216);
        assert_eq!(assets::DRIVER_SHA256_HEX.len(), 64);
        assert_eq!(
            assets::DRIVER_SHA256_HEX,
            "16f83f056177c4ec24c7e99d01ca9d9d6713bd0497eeedb777a3ffefa99c97f0"
        );
        assert!(!oem_layouts::KEY_NAMES.is_empty());
        assert!(oem_layouts::KEY_TABLES.len() <= 16);
        assert_eq!(oem_layouts::SUNREX_PIDS.len(), 29);
        assert_eq!(oem_layouts::ACER_MODES.len(), 14);
        assert_eq!(oem_layouts::DARFON_MODES.len(), 14);
        assert_eq!(oem_layouts::SUNREX_MODES.len(), 21);
    }
}
