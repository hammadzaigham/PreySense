//! Shared Quanta ITE IT5570 EC fan-table registers, slot mappings, binary
//! codec (10/11-byte records), coherent double-read snapshot verification, and
//! Compal 8051 identity/address helpers (port of `QuantaFanLayoutSupport.cs`).

use preysense_defs::registers::xram;

use crate::fans::types::{DISABLED_TRIP_CELSIUS, FactoryFanStage};

pub const QUANTA_TABLE_BASE: u16 = xram::FAN_TABLE_BASE;
pub const VARIANT_SELECTOR_ADDR: u16 = xram::VARIANT_SELECTOR;
pub const GPU_STAGE_ADDR: u16 = 0x054F;
pub const FANM_ADDR: u16 = xram::FANM;
pub const STAGE_ADDR: u16 = xram::STAGE;
pub const LOADED_SLOT_ADDR: u16 = xram::LOADED_SLOT;
pub const EXPECTED_ITE_CHIP_ID: u16 = 0x5570;
pub const SNAPSHOT_SIZE_BYTES: usize = 132;

pub const fn format_wmi_mode_name(wmi_mode: u8) -> &'static str {
    match wmi_mode {
        0x00 => "Quiet",
        0x01 => "Balanced",
        0x04 => "Performance",
        0x05 => "Turbo",
        0x06 => "Eco",
        _ => "Unknown",
    }
}

/// Parameterized mapping between WMI performance modes and firmware `FANM`/ROM slot indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuantaFanSlotMapping {
    wmi_by_slot: [u8; 5],
    quiet_slot: u8,
    balanced_slot: u8,
    performance_slot: u8,
    turbo_slot: u8,
    eco_slot: u8,
}

impl QuantaFanSlotMapping {
    /// Turbo(5)=0, Performance(4)=1, Balanced(1)=2, Quiet(0)=3, Eco(6)=4 (Neo16S, Macan, ZPD).
    pub const fn standard() -> Self {
        Self {
            wmi_by_slot: [0x05, 0x04, 0x01, 0x00, 0x06],
            turbo_slot: 0,
            performance_slot: 1,
            balanced_slot: 2,
            quiet_slot: 3,
            eco_slot: 4,
        }
    }

    /// Balanced(1)=0, Quiet(0)=1, Performance(4)=2, Turbo(5)=3, Eco(6)=4 (Compass, Discovery, Etron).
    pub const fn balanced_first() -> Self {
        Self {
            wmi_by_slot: [0x01, 0x00, 0x04, 0x05, 0x06],
            balanced_slot: 0,
            quiet_slot: 1,
            performance_slot: 2,
            turbo_slot: 3,
            eco_slot: 4,
        }
    }

    pub const fn slot_for_mode(&self, wmi_mode: u8) -> Option<u8> {
        match wmi_mode {
            0x00 => Some(self.quiet_slot),
            0x01 => Some(self.balanced_slot),
            0x04 => Some(self.performance_slot),
            0x05 => Some(self.turbo_slot),
            0x06 => Some(self.eco_slot),
            _ => None,
        }
    }

    pub const fn wmi_mode_for_slot(&self, slot: u8) -> Option<u8> {
        if (slot as usize) < self.wmi_by_slot.len() {
            Some(self.wmi_by_slot[slot as usize])
        } else {
            None
        }
    }
}

/// Binary encoder/decoder for 10-byte and 11-byte packed Quanta native EC fan tables.
#[derive(Debug, Default)]
pub struct NativeFanTableBinaryCodec;

impl NativeFanTableBinaryCodec {
    pub fn decode_stages(
        raw: &[u8],
        stage_count: usize,
        record_size: usize,
        has_filter_flag: bool,
        include_raw_hex: bool,
    ) -> Vec<FactoryFanStage> {
        let mut stages = Vec::with_capacity(stage_count);
        for i in 0..stage_count {
            let start = i * record_size;
            let row = &raw[start..start + record_size];
            let filter_flag = if has_filter_flag && record_size >= 11 {
                row[10] as i32
            } else {
                0
            };
            stages.push(FactoryFanStage {
                index: i,
                transition_counter_raw: row[1] as i32,
                cpu_rise_c: row[2] as i32,
                cpu_fall_c: row[3] as i32,
                gpu_rise_c: row[4] as i32,
                gpu_fall_c: row[5] as i32,
                cpu_target_rpm: u16::from_be_bytes([row[6], row[7]]) as i32,
                gpu_target_rpm: u16::from_be_bytes([row[8], row[9]]) as i32,
                filter_flag_raw: filter_flag,
                raw_hex: if include_raw_hex {
                    hex_encode_lower(row)
                } else {
                    String::new()
                },
            });
        }
        stages
    }

    pub fn encode_stages(
        stages: &[FactoryFanStage],
        stage_count: usize,
        record_size: usize,
        output_len: usize,
        write_filter_flag: bool,
    ) -> Vec<u8> {
        let mut bytes = vec![0u8; output_len];
        for (i, s) in stages.iter().enumerate().take(stage_count) {
            let start = i * record_size;
            let row = &mut bytes[start..start + record_size];
            row[0] = i as u8;
            row[1] = s.transition_counter_raw as u8;
            row[2] = s.cpu_rise_c.clamp(0, DISABLED_TRIP_CELSIUS) as u8;
            row[3] = s.cpu_fall_c.clamp(0, DISABLED_TRIP_CELSIUS) as u8;
            row[4] = s.gpu_rise_c.clamp(0, DISABLED_TRIP_CELSIUS) as u8;
            row[5] = s.gpu_fall_c.clamp(0, DISABLED_TRIP_CELSIUS) as u8;
            row[6..8].copy_from_slice(
                &(s.cpu_target_rpm.clamp(0, u16::MAX as i32) as u16).to_be_bytes(),
            );
            row[8..10].copy_from_slice(
                &(s.gpu_target_rpm.clamp(0, u16::MAX as i32) as u16).to_be_bytes(),
            );
            if write_filter_flag && record_size >= 11 {
                row[10] = s.filter_flag_raw as u8;
            }
        }
        bytes
    }

    pub fn build_rising_curve(stages: &[FactoryFanStage], gpu: bool) -> (Vec<i32>, Vec<i32>, i32) {
        let mut temps = Vec::with_capacity(stages.len().saturating_sub(1));
        let mut targets = Vec::with_capacity(stages.len().saturating_sub(1));
        for i in 0..stages.len().saturating_sub(1) {
            let threshold = if gpu {
                stages[i].gpu_rise_c
            } else {
                stages[i].cpu_rise_c
            };
            if threshold >= DISABLED_TRIP_CELSIUS {
                break;
            }
            temps.push(threshold);
            targets.push(if gpu {
                stages[i + 1].gpu_target_rpm
            } else {
                stages[i + 1].cpu_target_rpm
            });
        }
        let lead_in = stages.first().map_or(0, |s| {
            if gpu {
                s.gpu_target_rpm
            } else {
                s.cpu_target_rpm
            }
        });
        (temps, targets, lead_in)
    }
}

/// Coherent EC XRAM double-read + before/after selector verification helper.
#[derive(Debug, Default)]
pub struct QuantaEcSnapshotReader;

impl QuantaEcSnapshotReader {
    pub fn try_read_coherent_snapshot<S, RSel, RBytes>(
        mut read_selectors: RSel,
        mut read_bytes: RBytes,
        snapshot_len: usize,
    ) -> Result<(S, Vec<u8>), String>
    where
        S: PartialEq,
        RSel: FnMut() -> Result<S, String>,
        RBytes: FnMut(usize) -> Result<Vec<u8>, String>,
    {
        let before = read_selectors()?;
        let first = read_bytes(snapshot_len)?;
        let second = read_bytes(snapshot_len)?;
        let after = read_selectors()?;

        if first.len() != snapshot_len || second.len() != snapshot_len {
            return Err(format!(
                "EC fan table read returned unexpected length ({}, {}, expected {snapshot_len}).",
                first.len(),
                second.len()
            ));
        }
        if before != after || first != second {
            return Err("EC fan table or selectors changed during coherent capture.".into());
        }
        Ok((before, first))
    }
}

/// Shared identity & PECM/XRAM offset translation for Compal/ENE 8051 EC families.
#[derive(Debug, Default)]
pub struct Compal8051ReferenceHelper;

impl Compal8051ReferenceHelper {
    pub fn is_model(value: Option<&str>, full_model: &str, short_model: &str) -> bool {
        let Some(model) = value.map(str::trim) else {
            return false;
        };
        model.eq_ignore_ascii_case(full_model) || model.eq_ignore_ascii_case(short_model)
    }

    pub fn matches_board(board_product: Option<&str>, valid_aliases: &[&str]) -> bool {
        let Some(trimmed) = board_product.map(str::trim).filter(|s| !s.is_empty()) else {
            return true;
        };
        valid_aliases
            .iter()
            .any(|alias| trimmed.eq_ignore_ascii_case(alias))
    }

    pub const fn mmio_to_xram(xram_mapped_base: u16, mmio_offset: u16) -> u16 {
        xram_mapped_base.wrapping_add(mmio_offset)
    }

    pub const fn xram_to_mmio(pecm_mmio_base: u64, mmio_offset: u16) -> u64 {
        pecm_mmio_base + mmio_offset as u64
    }
}

/// Decodes a lowercase/uppercase hex string into bytes without external dependencies.
pub fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err("hex string must have even length".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex digit 0x{b:02X}")),
    }
}

/// Encodes bytes as lowercase hexadecimal.
pub fn hex_encode_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0F) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_mappings_and_hex_round_trip() {
        let std_map = QuantaFanSlotMapping::standard();
        assert_eq!(std_map.slot_for_mode(0x05), Some(0));
        assert_eq!(std_map.slot_for_mode(0x04), Some(1));
        assert_eq!(std_map.slot_for_mode(0x01), Some(2));
        assert_eq!(std_map.slot_for_mode(0x00), Some(3));
        assert_eq!(std_map.slot_for_mode(0x06), Some(4));
        assert_eq!(std_map.wmi_mode_for_slot(0), Some(0x05));

        let bf_map = QuantaFanSlotMapping::balanced_first();
        assert_eq!(bf_map.slot_for_mode(0x01), Some(0));
        assert_eq!(bf_map.slot_for_mode(0x00), Some(1));
        assert_eq!(bf_map.slot_for_mode(0x04), Some(2));
        assert_eq!(bf_map.slot_for_mode(0x05), Some(3));
        assert_eq!(bf_map.slot_for_mode(0x06), Some(4));

        let raw = hex_decode("00ff370034000000000001").unwrap();
        assert_eq!(hex_encode_lower(&raw), "00ff370034000000000001");
    }

    #[test]
    fn coherent_snapshot_reader_rejects_torn_reads_and_selector_drift() {
        let good = vec![0xABu8; 132];
        let res = QuantaEcSnapshotReader::try_read_coherent_snapshot(
            || Ok((1u8, 2u8)),
            |_| Ok(good.clone()),
            132,
        );
        assert!(res.is_ok());

        let mut call = 0;
        let torn = QuantaEcSnapshotReader::try_read_coherent_snapshot(
            || Ok(1u8),
            |_| {
                call += 1;
                Ok(vec![if call == 1 { 0xAA } else { 0xBB }; 132])
            },
            132,
        );
        assert!(torn.is_err());

        let mut sel_call = 0;
        let drift = QuantaEcSnapshotReader::try_read_coherent_snapshot(
            || {
                sel_call += 1;
                Ok(sel_call)
            },
            |_| Ok(good.clone()),
            132,
        );
        assert!(drift.is_err());
    }
}
