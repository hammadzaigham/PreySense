//! Confirmed ZBJ-KQ EC 1.08 PECI `WrPkgConfig` mailbox field layout (read-only research).
//!
//! Ported from `PreySense.Core/Hardware/PeciMailboxLayout.cs`. Distinguishes verified
//! client-address staging (`0x075B` -> `0x0763`), long-path routing bytes (`0x0757` / `0x08B2`),
//! and still-open OpenBMC PCS hypotheses.

/// Staging base address in XRAM.
pub const STAGING_BASE: u16 = 0x0756;
/// Live mailbox base address in XRAM.
pub const MAILBOX_BASE: u16 = 0x0761;
/// Mailbox client address (short path) or routing/index byte (long path).
pub const MAILBOX_CLIENT_OR_INDEX: u16 = 0x0763;
/// Staging client address copied to `0x0763` on short path (or `0x0767` on long path).
pub const STAGING_CLIENT_ADDRESS: u16 = 0x075B;
/// Staging index/routing byte copied to `0x0763` on long `WrPkgConfig` path.
pub const STAGING_INDEX_CANDIDATE: u16 = 0x0757;
/// Staging command byte.
pub const STAGING_COMMAND: u16 = 0x0754;
/// Staging descriptor index.
pub const STAGING_DESCRIPTOR_INDEX: u16 = 0x0755;
/// Scratch XRAM byte substituted when `0x0757 == LONG_PATH_REDIRECT_SENTINEL`.
pub const REDIRECT_INDEX_SCRATCH: u16 = 0x08B2;
/// `WrPkgConfig` PECI command opcode.
pub const WR_PKG_CONFIG_COMMAND: u8 = 0xA5;
/// Descriptor route code targeting MSR `0x65C` (`PLATFORM_POWER_LIMIT`).
pub const LONG_PATH_IAMSR_ROUTE_CODE: u8 = 0x01;
/// Redirect sentinel replaced by `XRAM[0x08B2]` before dispatch.
pub const LONG_PATH_REDIRECT_SENTINEL: u8 = 0x9E;
/// Host `PLATFORM_POWER_LIMIT` MSR targeted by route `0x01`.
pub const PLATFORM_POWER_LIMIT_MSR: u16 = 0x65C;

/// Code-space descriptor table used by MOVC loaders that populate `0x0756`/`0x0757` (banked).
pub const DESCRIPTOR_TABLE_BASE: u16 = 0x8300;
/// Stride in bytes of each descriptor entry at `0x8300`.
pub const DESCRIPTOR_TABLE_STRIDE: u8 = 15;
/// Offset of the `0x0757` routing field within the descriptor table layout.
pub const DESCRIPTOR_FIELD_0757_OFFSET: u8 = 0x14;

/// Returns `true` for PECI client addresses written as immediates into `XRAM[0x075B]` on ZBJ-KQ EC 1.08.
pub const fn is_confirmed_peci_client_address(value: u8) -> bool {
    matches!(value, 0xA0 | 0xA1 | 0xA2 | 0xB0 | 0xB1 | 0xB2)
}

/// Returns `true` when `XRAM[0x0754]` selects the long `WrPkgConfig` mailbox copy path (`0xA5`).
pub const fn is_long_wr_pkg_config_command(staging_0754: u8) -> bool {
    staging_0754 == WR_PKG_CONFIG_COMMAND
}

/// Returns `true` for OpenBMC `peci-ioctl` platform/PSYS service indices (57–60),
/// which remain hypothesis-only on this firmware image.
pub const fn is_open_bmc_platform_psys_hypothesis_index(value: u8) -> bool {
    matches!(value, 57..=60)
}

/// Explains a short-path mailbox byte at `0x0763` (copy of `XRAM[0x075B]`).
/// Returns `(is_confirmed, explanation)`.
pub fn explain_short_path_mailbox_byte(mailbox_0763: u8) -> (bool, String) {
    if is_confirmed_peci_client_address(mailbox_0763) {
        (
            true,
            format!("PECI client address 0x{mailbox_0763:02X} (short path copy of XRAM[0x075B])"),
        )
    } else {
        (
            false,
            "Unknown / not a confirmed PECI client address on this image".to_string(),
        )
    }
}

/// Explains a long-path staging byte at `XRAM[0x0757]` (copied to mailbox `0x0763` on `WrPkgConfig`).
/// Returns `(is_confirmed, explanation)`.
pub fn explain_long_path_staging_byte(staging_0757: u8) -> (bool, String) {
    match staging_0757 {
        LONG_PATH_IAMSR_ROUTE_CODE => (
            true,
            "Descriptor route 0x01 -> IAMSR-style path targeting MSR 0x65C (PLATFORM_POWER_LIMIT); table entries embed 00 5C beside this code".to_string(),
        ),
        LONG_PATH_REDIRECT_SENTINEL => (
            true,
            "Redirect sentinel 0x9E -> replace with XRAM[0x08B2] before use".to_string(),
        ),
        other if is_open_bmc_platform_psys_hypothesis_index(other) => (
            false,
            format!(
                "Value 0x{other:02X} matches OpenBMC PSYS index hypothesis only — not observed in primary ZBJ-KQ descriptor field at 0x8300+0x14"
            ),
        ),
        other => (
            false,
            format!(
                "Long-path routing/service byte 0x{other:02X} (copied to mailbox 0x0763 on WrPkgConfig); not a confirmed OpenBMC PSYS index on this image"
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_client_addresses_match_firmware_immediates_into_075b() {
        for addr in [0xA0u8, 0xA1, 0xA2, 0xB0, 0xB1, 0xB2] {
            assert!(is_confirmed_peci_client_address(addr), "0x{addr:02X}");
            let (ok, meaning) = explain_short_path_mailbox_byte(addr);
            assert!(ok);
            assert!(meaning.contains("PECI client address"));
        }

        assert!(!is_confirmed_peci_client_address(0x30));
        assert!(!explain_short_path_mailbox_byte(0x3A).0);
    }

    #[test]
    fn long_path_route_code_01_targets_msr_65c() {
        assert!(is_long_wr_pkg_config_command(0xA5));
        assert!(!is_long_wr_pkg_config_command(0x01));
        assert!(!is_long_wr_pkg_config_command(0xA4));

        let (ok, meaning) = explain_long_path_staging_byte(0x01);
        assert!(ok);
        assert!(meaning.contains("0x65C"));
        assert!(meaning.contains("IAMSR"));
    }

    #[test]
    fn long_path_redirect_sentinel_9e_points_at_08b2() {
        let (ok, meaning) = explain_long_path_staging_byte(0x9E);
        assert!(ok);
        assert!(meaning.contains("0x08B2"));
    }

    #[test]
    fn open_bmc_platform_indices_remain_hypothesis_only() {
        assert!(is_open_bmc_platform_psys_hypothesis_index(58));
        assert!(is_open_bmc_platform_psys_hypothesis_index(59));
        assert!(!is_open_bmc_platform_psys_hypothesis_index(0xA0));
        assert!(!is_open_bmc_platform_psys_hypothesis_index(0x01));

        let (ok16, meaning16) = explain_long_path_staging_byte(0x16);
        assert!(!ok16);
        assert!(meaning16.contains("not a confirmed OpenBMC PSYS index"));

        let (ok58, meaning58) = explain_long_path_staging_byte(58);
        assert!(!ok58);
        assert!(meaning58.contains("hypothesis only"));
    }

    #[test]
    fn mailbox_constants_match_disassembly_anchors() {
        assert_eq!(WR_PKG_CONFIG_COMMAND, 0xA5);
        assert_eq!(MAILBOX_CLIENT_OR_INDEX, 0x0763);
        assert_eq!(STAGING_CLIENT_ADDRESS, 0x075B);
        assert_eq!(STAGING_INDEX_CANDIDATE, 0x0757);
        assert_eq!(STAGING_COMMAND, 0x0754);
        assert_eq!(REDIRECT_INDEX_SCRATCH, 0x08B2);
        assert_eq!(PLATFORM_POWER_LIMIT_MSR, 0x65C);
        assert_eq!(DESCRIPTOR_TABLE_BASE, 0x8300);
        assert_eq!(DESCRIPTOR_TABLE_STRIDE, 15);
        assert_eq!(DESCRIPTOR_FIELD_0757_OFFSET, 0x14);
    }
}
