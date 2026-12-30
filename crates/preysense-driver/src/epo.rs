//! Intel DTT/EPO `.config` container codec (16-byte `<HHHHII>` header, FNV-1a seed-0,
//! self-contained LZMA-Alone codec, order-preserving JSON AST) and `DTTEXTCOMPONENT`
//! UMDF PnP device restart contract.
//!
//! Ported from `PreySense.Core/Mode/IntelDttConfigCodec.cs`, `LzmaAloneCodec.cs`,
//! and `IntelEpoOverrideService.cs`. Zero external JSON/LZMA dependencies.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use preysense_platform::win32::{expand_env_strings, query_service_image_path, to_wide_null};
use preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DISABLE_UI_NOT_OK, CM_Disable_DevNode, CM_Enable_DevNode, CM_GETIDLIST_FILTER_PRESENT,
    CM_GETIDLIST_FILTER_SERVICE, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use preysense_platform::windows::Win32::Foundation::{CloseHandle, HMODULE};
use preysense_platform::windows::Win32::System::ProcessStatus::{
    K32EnumProcessModules, K32EnumProcesses, K32GetModuleBaseNameW,
};
use preysense_platform::windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED, StartServiceW,
};
use preysense_platform::windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    QueryFullProcessImageNameW,
};
use preysense_platform::windows_core::{PCWSTR, PWSTR};

use crate::scm::{hex_digest_eq, sha256_hex_fips};

pub const DTT_MAGIC: u16 = 0xD07F;
pub const DTT_HEADER_VERSION: u16 = 0;
pub const DTT_FLAGS_LZMA_ALONE: u16 = 1;
pub const DTT_HEADER_SIZE: usize = 16;
const FNV1A_PRIME: u32 = 0x0100_0193;
const EPO_POLICY_GUID: &str = "64ba264e-aede-e244-8796-95e7d0584890";

pub const CONFLICTING_EPO_PROCESSOR_SETTINGS: &[&str] = &["FrequencyCapAtom", "FrequencyCapCore"];

pub const DEFAULT_DRIVER_DATA_PATH: &str =
    r"C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration\epo.config";
pub const DEFAULT_DRIVER_STORE_ROOT: &str = r"C:\Windows\System32\DriverStore\FileRepository";

/// Computes 32-bit FNV-1a with seed 0 (used by Intel DTT `.config` segment headers).
pub fn fnv1a32_seed0(data: &[u8]) -> u32 {
    let mut hash = 0u32;
    for &b in data {
        hash ^= b as u32;
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

/// Self-contained LZMA-Alone (`FORMAT_ALONE`: 13-byte header + range-coded stream) codec.
pub mod lzma_alone {
    const NUM_BIT_MODEL_TOTAL_BITS: u32 = 11;
    const BIT_MODEL_TOTAL: u32 = 1 << NUM_BIT_MODEL_TOTAL_BITS;
    const NUM_MOVE_BITS: u32 = 5;
    const TOP_VALUE: u32 = 1 << 24;
    const PROB_INIT: u16 = (BIT_MODEL_TOTAL >> 1) as u16;

    const NUM_STATES: usize = 12;
    const NUM_POS_STATES_MAX: usize = 16;
    const LEN_TO_POS_STATES: usize = 4;
    const MATCH_MIN_LEN: usize = 2;
    const ALIGN_BITS: usize = 4;
    const END_POS_MODEL_INDEX: usize = 14;
    const NUM_FULL_DISTANCES: usize = 1 << (END_POS_MODEL_INDEX >> 1);
    const MAX_OUTPUT_SIZE: usize = 16 * 1024 * 1024;

    struct RangeDecoder<'a> {
        data: &'a [u8],
        require_input: bool,
        pos: usize,
        range: u32,
        code: u32,
    }

    impl<'a> RangeDecoder<'a> {
        fn new(data: &'a [u8], require_input: bool) -> Result<Self, String> {
            let mut dec = Self {
                data,
                require_input,
                pos: 0,
                range: 0xFFFF_FFFF,
                code: 0,
            };
            for _ in 0..5 {
                dec.code = (dec.code << 8) | dec.read_byte()? as u32;
            }
            Ok(dec)
        }

        fn read_byte(&mut self) -> Result<u8, String> {
            if self.pos < self.data.len() {
                let b = self.data[self.pos];
                self.pos += 1;
                Ok(b)
            } else if self.require_input {
                Err("Truncated LZMA-Alone stream before end marker.".to_string())
            } else {
                Ok(0)
            }
        }

        fn decode_bit(&mut self, prob: &mut u16) -> Result<u32, String> {
            let bound = (self.range >> NUM_BIT_MODEL_TOTAL_BITS) * (*prob as u32);
            let bit = if self.code < bound {
                self.range = bound;
                *prob =
                    prob.wrapping_add(((BIT_MODEL_TOTAL - *prob as u32) >> NUM_MOVE_BITS) as u16);
                0
            } else {
                self.range -= bound;
                self.code -= bound;
                *prob = prob.wrapping_sub(*prob >> NUM_MOVE_BITS);
                1
            };
            if self.range < TOP_VALUE {
                self.range <<= 8;
                self.code = (self.code << 8) | self.read_byte()? as u32;
            }
            Ok(bit)
        }

        fn decode_direct_bits(&mut self, num_bits: usize) -> Result<u32, String> {
            let mut result = 0u32;
            for _ in 0..num_bits {
                self.range >>= 1;
                let t = (self.code.wrapping_sub(self.range)) >> 31;
                self.code = self.code.wrapping_sub(self.range & t.wrapping_sub(1));
                result = (result << 1) | (1 - t);
                if self.range < TOP_VALUE {
                    self.range <<= 8;
                    self.code = (self.code << 8) | self.read_byte()? as u32;
                }
            }
            Ok(result)
        }
    }

    struct RangeEncoder {
        out: Vec<u8>,
        low: u64,
        range: u32,
        cache_size: u32,
        cache: u8,
    }

    impl RangeEncoder {
        fn with_capacity(cap: usize) -> Self {
            Self {
                out: Vec::with_capacity(cap),
                low: 0,
                range: 0xFFFF_FFFF,
                cache_size: 1,
                cache: 0,
            }
        }

        fn encode_bit(&mut self, prob: &mut u16, bit: u32) {
            let new_bound = (self.range >> NUM_BIT_MODEL_TOTAL_BITS) * (*prob as u32);
            if bit == 0 {
                self.range = new_bound;
                *prob =
                    prob.wrapping_add(((BIT_MODEL_TOTAL - *prob as u32) >> NUM_MOVE_BITS) as u16);
            } else {
                self.low += new_bound as u64;
                self.range -= new_bound;
                *prob = prob.wrapping_sub(*prob >> NUM_MOVE_BITS);
            }
            if self.range < TOP_VALUE {
                self.range <<= 8;
                self.shift_low();
            }
        }

        fn flush(&mut self) {
            for _ in 0..5 {
                self.shift_low();
            }
        }

        fn shift_low(&mut self) {
            let low_hi = (self.low >> 32) as u32;
            if low_hi != 0 || self.low < 0xFF00_0000 {
                let mut temp = self.cache;
                loop {
                    self.out.push(temp.wrapping_add(low_hi as u8));
                    temp = 0xFF;
                    self.cache_size -= 1;
                    if self.cache_size == 0 {
                        break;
                    }
                }
                self.cache = ((self.low as u32) >> 24) as u8;
            }
            self.cache_size += 1;
            self.low = ((self.low as u32) << 8) as u64;
        }
    }

    struct BitTreeDecoder {
        num_bits: usize,
        probs: Vec<u16>,
    }

    impl BitTreeDecoder {
        fn new(num_bits: usize) -> Self {
            Self {
                num_bits,
                probs: vec![PROB_INIT; 1 << num_bits],
            }
        }

        fn decode(&mut self, rc: &mut RangeDecoder<'_>) -> Result<usize, String> {
            let mut m = 1usize;
            for _ in 0..self.num_bits {
                m = (m << 1) + rc.decode_bit(&mut self.probs[m])? as usize;
            }
            Ok(m - (1 << self.num_bits))
        }

        fn reverse_decode(&mut self, rc: &mut RangeDecoder<'_>) -> Result<u32, String> {
            reverse_decode_signed(&mut self.probs, 0, rc, self.num_bits)
        }
    }

    fn reverse_decode_signed(
        probs: &mut [u16],
        start: isize,
        rc: &mut RangeDecoder<'_>,
        num_bits: usize,
    ) -> Result<u32, String> {
        let mut m = 1isize;
        let mut symbol = 0u32;
        for bit_idx in 0..num_bits {
            let idx = start
                .checked_add(m)
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| "LZMA-Alone distance decoder index out of range.".to_string())?;
            let prob = probs
                .get_mut(idx)
                .ok_or_else(|| "LZMA-Alone distance decoder index out of bounds.".to_string())?;
            let bit = rc.decode_bit(prob)?;
            m = (m << 1) + bit as isize;
            symbol |= bit << bit_idx;
        }
        Ok(symbol)
    }

    struct LenDecoder {
        choice: u16,
        choice2: u16,
        low: Vec<BitTreeDecoder>,
        mid: Vec<BitTreeDecoder>,
        high: BitTreeDecoder,
    }

    impl LenDecoder {
        fn new() -> Self {
            Self {
                choice: PROB_INIT,
                choice2: PROB_INIT,
                low: (0..NUM_POS_STATES_MAX)
                    .map(|_| BitTreeDecoder::new(3))
                    .collect(),
                mid: (0..NUM_POS_STATES_MAX)
                    .map(|_| BitTreeDecoder::new(3))
                    .collect(),
                high: BitTreeDecoder::new(8),
            }
        }

        fn decode(&mut self, rc: &mut RangeDecoder<'_>, pos_state: usize) -> Result<usize, String> {
            if rc.decode_bit(&mut self.choice)? == 0 {
                return self.low[pos_state].decode(rc);
            }
            if rc.decode_bit(&mut self.choice2)? == 0 {
                Ok(8 + self.mid[pos_state].decode(rc)?)
            } else {
                Ok(16 + self.high.decode(rc)?)
            }
        }
    }

    fn decode_literal_normal(
        rc: &mut RangeDecoder<'_>,
        probs: &mut [u16],
        offset: usize,
    ) -> Result<u8, String> {
        let mut symbol = 1usize;
        while symbol < 0x100 {
            symbol = (symbol << 1) | rc.decode_bit(&mut probs[offset + symbol])? as usize;
        }
        Ok(symbol as u8)
    }

    fn decode_literal_matched(
        rc: &mut RangeDecoder<'_>,
        probs: &mut [u16],
        offset: usize,
        match_byte: u8,
    ) -> Result<u8, String> {
        let mut symbol = 1usize;
        let mut m = match_byte as usize;
        while symbol < 0x100 {
            let match_bit = (m >> 7) & 1;
            m <<= 1;
            let bit = rc.decode_bit(&mut probs[offset + ((1 + match_bit) << 8) + symbol])? as usize;
            symbol = (symbol << 1) | bit;
            if match_bit != bit {
                while symbol < 0x100 {
                    symbol = (symbol << 1) | rc.decode_bit(&mut probs[offset + symbol])? as usize;
                }
                break;
            }
        }
        Ok(symbol as u8)
    }

    /// Decompresses an LZMA-Alone stream with strict bounds checking and end-marker enforcement.
    pub fn decompress(compressed: &[u8]) -> Result<Vec<u8>, String> {
        if compressed.len() < 13 {
            return Err("LZMA-Alone payload is shorter than the 13-byte header.".to_string());
        }
        let props = compressed[0];
        if props >= 9 * 5 * 5 {
            return Err(format!("Invalid LZMA properties byte: 0x{props:02X}."));
        }
        let lc = (props % 9) as usize;
        let rem = (props / 9) as usize;
        let lp = rem % 5;
        let pb = rem / 5;

        let dict_size = u32::from_le_bytes(compressed[1..5].try_into().unwrap()).max(4096);
        let out_size = i64::from_le_bytes(compressed[5..13].try_into().unwrap());
        let unknown_size = out_size == -1;
        if out_size < -1 || out_size > MAX_OUTPUT_SIZE as i64 {
            return Err(format!(
                "Unsupported LZMA-Alone uncompressed size: {out_size}."
            ));
        }
        if out_size == 0 {
            return Ok(Vec::new());
        }

        let target_len = if unknown_size {
            usize::MAX
        } else {
            out_size as usize
        };
        let mut output = if unknown_size {
            Vec::with_capacity(4096)
        } else {
            Vec::with_capacity(target_len)
        };
        let mut rc = RangeDecoder::new(&compressed[13..], unknown_size)?;

        let mut is_match = vec![PROB_INIT; NUM_STATES * NUM_POS_STATES_MAX];
        let mut is_rep = [PROB_INIT; NUM_STATES];
        let mut is_rep_g0 = [PROB_INIT; NUM_STATES];
        let mut is_rep_g1 = [PROB_INIT; NUM_STATES];
        let mut is_rep_g2 = [PROB_INIT; NUM_STATES];
        let mut is_rep0_long = vec![PROB_INIT; NUM_STATES * NUM_POS_STATES_MAX];

        let mut pos_slot_decoders: Vec<BitTreeDecoder> = (0..LEN_TO_POS_STATES)
            .map(|_| BitTreeDecoder::new(6))
            .collect();
        let mut pos_decoders = vec![PROB_INIT; NUM_FULL_DISTANCES - END_POS_MODEL_INDEX + 1];
        let mut align_decoder = BitTreeDecoder::new(ALIGN_BITS);
        let mut len_decoder = LenDecoder::new();
        let mut rep_len_decoder = LenDecoder::new();

        let literal_sub_coders = 1usize << (lc + lp);
        let mut literal_probs = vec![PROB_INIT; literal_sub_coders * 0x300];
        let lp_mask = (1usize << lp) - 1;
        let pos_mask = (1usize << pb) - 1;

        let (mut rep0, mut rep1, mut rep2, mut rep3) = (0u32, 0u32, 0u32, 0u32);
        let mut state = 0usize;
        let mut prev_byte = 0u8;

        while unknown_size || output.len() < target_len {
            let pos = output.len();
            let pos_state = pos & pos_mask;
            if rc.decode_bit(&mut is_match[(state << 4) + pos_state])? == 0 {
                let lit_offset =
                    (((pos & lp_mask) << lc) + (prev_byte as usize >> (8 - lc))) * 0x300;
                if unknown_size && output.len() + 1 > MAX_OUTPUT_SIZE {
                    return Err(
                        "LZMA-Alone uncompressed data exceeds the configured size limit."
                            .to_string(),
                    );
                }
                if state >= 7 && rep0 as usize >= pos {
                    return Err("LZMA-Alone literal back-reference out of range.".to_string());
                }
                let b = if state < 7 {
                    decode_literal_normal(&mut rc, &mut literal_probs, lit_offset)?
                } else {
                    let match_byte = output[pos - rep0 as usize - 1];
                    decode_literal_matched(&mut rc, &mut literal_probs, lit_offset, match_byte)?
                };
                output.push(b);
                prev_byte = b;
                state = if state < 4 {
                    0
                } else if state < 10 {
                    state - 3
                } else {
                    state - 6
                };
            } else {
                let len;
                if rc.decode_bit(&mut is_rep[state])? == 1 {
                    let mut rep_len = 0usize;
                    if rc.decode_bit(&mut is_rep_g0[state])? == 0 {
                        if rc.decode_bit(&mut is_rep0_long[(state << 4) + pos_state])? == 0 {
                            state = if state < 7 { 9 } else { 11 };
                            rep_len = 1;
                        }
                    } else {
                        let dist = if rc.decode_bit(&mut is_rep_g1[state])? == 0 {
                            rep1
                        } else {
                            let d = if rc.decode_bit(&mut is_rep_g2[state])? == 0 {
                                rep2
                            } else {
                                let d3 = rep3;
                                rep3 = rep2;
                                d3
                            };
                            rep2 = rep1;
                            d
                        };
                        rep1 = rep0;
                        rep0 = dist;
                    }

                    if rep_len == 0 {
                        len = rep_len_decoder.decode(&mut rc, pos_state)? + MATCH_MIN_LEN;
                        state = if state < 7 { 8 } else { 11 };
                    } else {
                        len = rep_len;
                    }
                } else {
                    rep3 = rep2;
                    rep2 = rep1;
                    rep1 = rep0;
                    len = MATCH_MIN_LEN + len_decoder.decode(&mut rc, pos_state)?;
                    state = if state < 7 { 7 } else { 10 };

                    let len_slot = (len - MATCH_MIN_LEN).min(LEN_TO_POS_STATES - 1);
                    let pos_slot = pos_slot_decoders[len_slot].decode(&mut rc)?;
                    if pos_slot >= 4 {
                        let num_direct = (pos_slot >> 1) - 1;
                        rep0 = ((2 | (pos_slot & 1)) << num_direct) as u32;
                        if pos_slot < END_POS_MODEL_INDEX {
                            // pos_slot=4 yields rep0=4, so start = 4 - 4 - 1 = -1 (m starts at 1 -> index 0).
                            let start = rep0 as isize - pos_slot as isize - 1;
                            let extra = reverse_decode_signed(
                                &mut pos_decoders,
                                start,
                                &mut rc,
                                num_direct,
                            )?;
                            rep0 = rep0
                                .checked_add(extra)
                                .ok_or_else(|| "LZMA-Alone distance overflow.".to_string())?;
                        } else {
                            let direct =
                                rc.decode_direct_bits(num_direct - ALIGN_BITS)? << ALIGN_BITS;
                            let aligned = align_decoder.reverse_decode(&mut rc)?;
                            rep0 = rep0
                                .checked_add(direct)
                                .and_then(|v| v.checked_add(aligned))
                                .ok_or_else(|| "LZMA-Alone distance overflow.".to_string())?;
                        }
                    } else {
                        rep0 = pos_slot as u32;
                    }
                }

                if rep0 == u32::MAX && unknown_size && len == MATCH_MIN_LEN {
                    return Ok(output);
                }
                if rep0 as usize >= output.len() || rep0 >= dict_size {
                    return Err(format!(
                        "LZMA-Alone back-reference out of range: rep0={rep0}, pos={}.",
                        output.len()
                    ));
                }
                if unknown_size && output.len() + len > MAX_OUTPUT_SIZE {
                    return Err(
                        "LZMA-Alone uncompressed data exceeds the configured size limit."
                            .to_string(),
                    );
                }

                for _ in 0..len {
                    if !unknown_size && output.len() >= target_len {
                        break;
                    }
                    let b = output[output.len() - rep0 as usize - 1];
                    output.push(b);
                    prev_byte = b;
                }
            }
        }
        Ok(output)
    }

    /// Compresses bytes into standard LZMA-Alone format (`lc=3, lp=0, pb=2`, `props=0x5D`, 8 MiB dict).
    pub fn compress(uncompressed: &[u8]) -> Vec<u8> {
        const LC: usize = 3;
        const PB: usize = 2;
        const PROPS: u8 = ((PB * 5) * 9 + LC) as u8; // 0x5D
        const DICT_SIZE: u32 = 8 * 1024 * 1024;

        let mut out = Vec::with_capacity(uncompressed.len() + 64);
        out.push(PROPS);
        out.extend_from_slice(&DICT_SIZE.to_le_bytes());
        out.extend_from_slice(&(uncompressed.len() as i64).to_le_bytes());

        let mut rc = RangeEncoder::with_capacity(uncompressed.len() + 32);
        let mut is_match = vec![PROB_INIT; NUM_STATES * NUM_POS_STATES_MAX];
        let mut literal_probs = vec![PROB_INIT; (1 << LC) * 0x300];
        let mut state = 0usize;
        let mut prev_byte = 0u8;

        for (pos, &b) in uncompressed.iter().enumerate() {
            let pos_state = pos & 3;
            rc.encode_bit(&mut is_match[(state << 4) + pos_state], 0);
            let lit_offset = (prev_byte as usize >> (8 - LC)) * 0x300;
            let mut symbol = 1usize;
            for i in (0..8).rev() {
                let bit = ((b >> i) & 1) as u32;
                rc.encode_bit(&mut literal_probs[lit_offset + symbol], bit);
                symbol = (symbol << 1) | bit as usize;
            }
            prev_byte = b;
            state = if state < 4 {
                0
            } else if state < 10 {
                state - 3
            } else {
                state - 6
            };
        }

        rc.flush();
        out.extend_from_slice(&rc.out);
        out
    }
}

/// Minimal order-preserving RFC 8259 JSON AST (zero external crates).
pub mod json {
    use std::fmt::Write as _;

    #[derive(Debug, Clone, PartialEq)]
    pub enum JsonValue {
        Null,
        Bool(bool),
        Number(String),
        String(String),
        Array(Vec<JsonValue>),
        Object(Vec<(String, JsonValue)>),
    }

    impl JsonValue {
        pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
            match self {
                Self::Object(o) => Some(o),
                _ => None,
            }
        }

        pub fn as_object_mut(&mut self) -> Option<&mut Vec<(String, JsonValue)>> {
            match self {
                Self::Object(o) => Some(o),
                _ => None,
            }
        }

        pub fn as_array(&self) -> Option<&[JsonValue]> {
            match self {
                Self::Array(a) => Some(a),
                _ => None,
            }
        }

        pub fn as_array_mut(&mut self) -> Option<&mut Vec<JsonValue>> {
            match self {
                Self::Array(a) => Some(a),
                _ => None,
            }
        }

        pub fn as_str(&self) -> Option<&str> {
            match self {
                Self::String(s) => Some(s),
                _ => None,
            }
        }

        pub fn as_i64(&self) -> Option<i64> {
            match self {
                Self::Number(raw) => raw.parse::<i64>().ok(),
                _ => None,
            }
        }

        pub fn get(&self, key: &str) -> Option<&JsonValue> {
            self.as_object()?
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        }

        pub fn get_mut(&mut self, key: &str) -> Option<&mut JsonValue> {
            self.as_object_mut()?
                .iter_mut()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        }

        pub fn remove_key(&mut self, key: &str) -> bool {
            let Some(entries) = self.as_object_mut() else {
                return false;
            };
            if let Some(pos) = entries.iter().position(|(k, _)| k == key) {
                entries.remove(pos);
                true
            } else {
                false
            }
        }

        pub fn to_pretty_string(&self) -> String {
            let mut out = String::new();
            self.write_pretty(&mut out, 0);
            out
        }

        fn write_pretty(&self, out: &mut String, indent: usize) {
            match self {
                Self::Null => out.push_str("null"),
                Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                Self::Number(n) => out.push_str(n),
                Self::String(s) => write_escaped_string(out, s),
                Self::Array(items) => {
                    if items.is_empty() {
                        out.push_str("[]");
                        return;
                    }
                    out.push_str("[\n");
                    for (i, item) in items.iter().enumerate() {
                        push_indent(out, indent + 2);
                        item.write_pretty(out, indent + 2);
                        if i + 1 < items.len() {
                            out.push(',');
                        }
                        out.push('\n');
                    }
                    push_indent(out, indent);
                    out.push(']');
                }
                Self::Object(entries) => {
                    if entries.is_empty() {
                        out.push_str("{}");
                        return;
                    }
                    out.push_str("{\n");
                    for (i, (k, v)) in entries.iter().enumerate() {
                        push_indent(out, indent + 2);
                        write_escaped_string(out, k);
                        out.push_str(": ");
                        v.write_pretty(out, indent + 2);
                        if i + 1 < entries.len() {
                            out.push(',');
                        }
                        out.push('\n');
                    }
                    push_indent(out, indent);
                    out.push('}');
                }
            }
        }
    }

    fn push_indent(out: &mut String, count: usize) {
        for _ in 0..count {
            out.push(' ');
        }
    }

    fn write_escaped_string(out: &mut String, s: &str) {
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\x08' => out.push_str("\\b"),
                '\x0C' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }

    pub fn parse(input: &str) -> Result<JsonValue, String> {
        let mut p = Parser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        p.skip_ws();
        let val = p.parse_value()?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(format!(
                "Unexpected trailing JSON data at offset {}.",
                p.pos
            ));
        }
        Ok(val)
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }

        fn skip_ws(&mut self) {
            // Skip optional UTF-8 BOM at offset 0.
            if self.pos == 0 && self.bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                self.pos = 3;
            }
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
                self.pos += 1;
            }
        }

        fn expect(&mut self, expected: u8) -> Result<(), String> {
            match self.peek() {
                Some(b) if b == expected => {
                    self.pos += 1;
                    Ok(())
                }
                other => Err(format!(
                    "Expected '{}' at offset {}, got {other:?}.",
                    expected as char, self.pos
                )),
            }
        }

        fn parse_value(&mut self) -> Result<JsonValue, String> {
            self.skip_ws();
            match self.peek() {
                Some(b'{') => self.parse_object(),
                Some(b'[') => self.parse_array(),
                Some(b'"') => self.parse_string().map(JsonValue::String),
                Some(b't') => self.expect_bytes(b"true").map(|()| JsonValue::Bool(true)),
                Some(b'f') => self.expect_bytes(b"false").map(|()| JsonValue::Bool(false)),
                Some(b'n') => self.expect_bytes(b"null").map(|()| JsonValue::Null),
                Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonValue::Number),
                other => Err(format!(
                    "Invalid JSON value start at offset {}: {other:?}.",
                    self.pos
                )),
            }
        }

        fn expect_bytes(&mut self, lit: &[u8]) -> Result<(), String> {
            if self.bytes[self.pos..].starts_with(lit) {
                self.pos += lit.len();
                Ok(())
            } else {
                Err(format!("Invalid JSON literal at offset {}.", self.pos))
            }
        }

        fn parse_object(&mut self) -> Result<JsonValue, String> {
            self.expect(b'{')?;
            self.skip_ws();
            let mut entries = Vec::new();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(JsonValue::Object(entries));
            }
            loop {
                self.skip_ws();
                let key = self.parse_string()?;
                self.skip_ws();
                self.expect(b':')?;
                let val = self.parse_value()?;
                entries.push((key, val));
                self.skip_ws();
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b'}') => {
                        self.pos += 1;
                        return Ok(JsonValue::Object(entries));
                    }
                    other => {
                        return Err(format!(
                            "Expected ',' or '}}' in JSON object at offset {}, got {other:?}.",
                            self.pos
                        ));
                    }
                }
            }
        }

        fn parse_array(&mut self) -> Result<JsonValue, String> {
            self.expect(b'[')?;
            self.skip_ws();
            let mut items = Vec::new();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(JsonValue::Array(items));
            }
            loop {
                let item = self.parse_value()?;
                items.push(item);
                self.skip_ws();
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b']') => {
                        self.pos += 1;
                        return Ok(JsonValue::Array(items));
                    }
                    other => {
                        return Err(format!(
                            "Expected ',' or ']' in JSON array at offset {}, got {other:?}.",
                            self.pos
                        ));
                    }
                }
            }
        }

        fn parse_string(&mut self) -> Result<String, String> {
            self.expect(b'"')?;
            let start = self.pos;
            let mut buf = String::new();
            let mut slice_start = start;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if b == b'"' {
                    let tail = std::str::from_utf8(&self.bytes[slice_start..self.pos])
                        .map_err(|e| format!("Invalid UTF-8 in JSON string: {e}"))?;
                    buf.push_str(tail);
                    self.pos += 1;
                    return Ok(buf);
                }
                if b == b'\\' {
                    let tail = std::str::from_utf8(&self.bytes[slice_start..self.pos])
                        .map_err(|e| format!("Invalid UTF-8 in JSON string: {e}"))?;
                    buf.push_str(tail);
                    self.pos += 1;
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| "Unterminated escape sequence.".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => buf.push('"'),
                        b'\\' => buf.push('\\'),
                        b'/' => buf.push('/'),
                        b'b' => buf.push('\x08'),
                        b'f' => buf.push('\x0C'),
                        b'n' => buf.push('\n'),
                        b'r' => buf.push('\r'),
                        b't' => buf.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code) {
                                if !self.bytes[self.pos..].starts_with(b"\\u") {
                                    return Err("Missing low surrogate.".to_string());
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err("Invalid low surrogate.".to_string());
                                }
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                char::from_u32(cp)
                                    .ok_or_else(|| "Invalid surrogate codepoint.".to_string())?
                            } else {
                                char::from_u32(code as u32)
                                    .ok_or_else(|| "Invalid \\u escape codepoint.".to_string())?
                            };
                            buf.push(ch);
                        }
                        other => return Err(format!("Invalid JSON escape '\\{}'.", other as char)),
                    }
                    slice_start = self.pos;
                } else if b < 0x20 {
                    return Err("Unescaped control character in JSON string.".to_string());
                } else {
                    self.pos += 1;
                }
            }
            Err("Unterminated JSON string.".to_string())
        }

        fn parse_hex4(&mut self) -> Result<u16, String> {
            let slice = self
                .bytes
                .get(self.pos..self.pos + 4)
                .ok_or_else(|| "Truncated \\u escape.".to_string())?;
            let s = std::str::from_utf8(slice).map_err(|_| "Invalid \\u escape.".to_string())?;
            self.pos += 4;
            u16::from_str_radix(s, 16).map_err(|_| "Invalid hex digits in \\u escape.".to_string())
        }

        fn parse_number(&mut self) -> Result<String, String> {
            let start = self.pos;
            if self.peek() == Some(b'-') {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.peek() == Some(b'.') {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            let s = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "Invalid number encoding.".to_string())?;
            if s.is_empty() || s == "-" {
                return Err("Invalid JSON number.".to_string());
            }
            Ok(s.to_string())
        }
    }
}

use json::JsonValue;

/// Extracted reference metadata for an OEM EPO processor setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntelEpoControlReference {
    pub setting_name: String,
    pub is_dynamic: bool,
    pub ac_value: Option<i32>,
    pub dc_value: Option<i32>,
    pub ac_min: Option<i32>,
    pub ac_max: Option<i32>,
    pub dc_min: Option<i32>,
    pub dc_max: Option<i32>,
    pub ac_distinct_values: Vec<i32>,
    pub dc_distinct_values: Vec<i32>,
    pub contains_unlimited: bool,
}

/// Codec for Intel DTT/EPO `.config` container files.
#[derive(Debug, Default)]
pub struct IntelDttConfigCodec;

impl IntelDttConfigCodec {
    pub fn decode_segments(raw: &[u8]) -> Result<Vec<String>, String> {
        let mut segments = Vec::new();
        let mut pos = 0usize;
        while pos < raw.len() {
            if pos + DTT_HEADER_SIZE > raw.len() {
                return Err(format!("Truncated DTT segment header at offset 0x{pos:X}."));
            }
            let magic = u16::from_le_bytes(raw[pos..pos + 2].try_into().unwrap());
            let version = u16::from_le_bytes(raw[pos + 2..pos + 4].try_into().unwrap());
            let flags = u16::from_le_bytes(raw[pos + 4..pos + 6].try_into().unwrap());
            let header_len = u16::from_le_bytes(raw[pos + 6..pos + 8].try_into().unwrap()) as usize;
            let expected_crc = u32::from_le_bytes(raw[pos + 8..pos + 12].try_into().unwrap());
            let payload_len =
                u32::from_le_bytes(raw[pos + 12..pos + 16].try_into().unwrap()) as usize;

            if magic != DTT_MAGIC || header_len < DTT_HEADER_SIZE {
                return Err(format!(
                    "Invalid DTT segment header at 0x{pos:X}: magic=0x{magic:04X}, hdrLen={header_len}."
                ));
            }
            if version != DTT_HEADER_VERSION {
                return Err(format!(
                    "Unsupported DTT segment version {version} at 0x{pos:X}."
                ));
            }
            let payload_start = pos
                .checked_add(header_len)
                .ok_or_else(|| "DTT header offset overflow.".to_string())?;
            if payload_len > raw.len().saturating_sub(payload_start) {
                return Err(format!(
                    "Truncated DTT payload at 0x{pos:X}: expected {payload_len} bytes."
                ));
            }
            let payload_end = payload_start + payload_len;
            let payload = &raw[payload_start..payload_end];
            let actual_crc = fnv1a32_seed0(payload);
            if actual_crc != expected_crc {
                return Err(format!(
                    "FNV-1a checksum mismatch at 0x{pos:X}: expected 0x{expected_crc:08X}, got 0x{actual_crc:08X}."
                ));
            }
            let utf8 = if (flags & DTT_FLAGS_LZMA_ALONE) != 0 {
                lzma_alone::decompress(payload)?
            } else {
                payload.to_vec()
            };
            let text = String::from_utf8(utf8)
                .map_err(|e| format!("Invalid UTF-8 in DTT segment at 0x{pos:X}: {e}"))?;
            segments.push(text);
            pos = payload_end;
        }
        Ok(segments)
    }

    pub fn encode_segments(segments: &[String]) -> Vec<u8> {
        let mut out = Vec::new();
        for seg in segments {
            let compressed = lzma_alone::compress(seg.as_bytes());
            let crc = fnv1a32_seed0(&compressed);
            out.extend_from_slice(&DTT_MAGIC.to_le_bytes());
            out.extend_from_slice(&DTT_HEADER_VERSION.to_le_bytes());
            out.extend_from_slice(&DTT_FLAGS_LZMA_ALONE.to_le_bytes());
            out.extend_from_slice(&(DTT_HEADER_SIZE as u16).to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&compressed);
        }
        out
    }

    /// Removes **only** `FrequencyCapAtom` and `FrequencyCapCore` from AC/DC `ProcPower`
    /// packages while preserving all other DTT policies, `EnergyPerfPreference*`,
    /// `WindowsOsSettings.Settings`, core parking, CLMT, and unrelated segments.
    pub fn strip_conflicting_epo_processor_settings(
        segments: &[String],
        target_cpu_ids: Option<&HashSet<String>>,
    ) -> Result<(Vec<String>, usize), String> {
        let mut updated = Vec::with_capacity(segments.len());
        let mut stripped_count = 0usize;

        for seg_text in segments {
            let mut root = json::parse(seg_text)?;
            let mut modified = false;
            for source_key in ["AC", "DC"] {
                let count = strip_in_root(&mut root, source_key, target_cpu_ids);
                if count > 0 {
                    stripped_count += count;
                    modified = true;
                }
            }
            if modified {
                updated.push(root.to_pretty_string());
            } else {
                updated.push(seg_text.clone());
            }
        }
        Ok((updated, stripped_count))
    }

    pub fn validate_modified_epo_config(
        encoded_bytes: &[u8],
        expected_segment_count: usize,
        target_cpu_ids: Option<&HashSet<String>>,
    ) -> Result<(), String> {
        let decoded = Self::decode_segments(encoded_bytes)?;
        if decoded.len() != expected_segment_count || decoded.is_empty() {
            return Err(format!(
                "Expected {expected_segment_count} segments, got {}.",
                decoded.len()
            ));
        }

        let mut nodes = Vec::with_capacity(decoded.len());
        let mut has_legacy = false;
        let mut requires_modern_map = false;
        for (i, seg) in decoded.iter().enumerate() {
            let node = json::parse(seg).map_err(|e| format!("Segment {i}: {e}"))?;
            has_legacy |= is_legacy_processor_config(&node);
            requires_modern_map |= node
                .get("Configuration")
                .and_then(|c| c.get("PPMSettings"))
                .and_then(JsonValue::as_object)
                .is_some();
            nodes.push(node);
        }

        requires_modern_map |= !has_legacy
            || nodes[0]
                .get("CommonConfiguration")
                .and_then(JsonValue::as_object)
                .is_some();

        for (i, node) in nodes.iter().enumerate() {
            if i == 0 && requires_modern_map {
                let has_os_settings = node
                    .get("CommonConfiguration")
                    .and_then(|c| c.get("WindowsOsSettings"))
                    .and_then(|w| w.get("Settings"))
                    .and_then(JsonValue::as_array)
                    .is_some_and(|a| !a.is_empty());
                if !has_os_settings {
                    return Err(
                        "Segment 0 WindowsOsSettings.Settings was not preserved.".to_string()
                    );
                }
            }
            for source_key in ["AC", "DC"] {
                for (_, body) in collect_processor_packages(node, source_key, target_cpu_ids) {
                    for (k, _) in body {
                        if CONFLICTING_EPO_PROCESSOR_SETTINGS.contains(&k.as_str()) {
                            return Err(format!(
                                "Segment {i} still contains conflicting key '{k}'."
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn read_epo_default_policy(segments: &[String], cpu_id: Option<&str>) -> Option<bool> {
        let target: Option<HashSet<String>> = cpu_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| std::iter::once(s.to_string()).collect());
        let mut found = false;
        for seg in segments {
            let Ok(root) = json::parse(seg) else {
                continue;
            };
            if root.as_object().is_none() {
                continue;
            }
            if root
                .get("ApplicableEnvironment")
                .and_then(|e| e.get("PlatformCpuIds"))
                .and_then(JsonValue::as_array)
                .is_some()
                && !target
                    .as_ref()
                    .is_some_and(|t| matches_target_cpu_ids(&root, Some(t)))
            {
                continue;
            }

            let mut scopes: Vec<&JsonValue> = vec![&root];
            if let Some(cfg) = root.get("Configuration") {
                scopes.push(cfg);
            }
            if let Some(platforms) = root.get("Platform").and_then(JsonValue::as_object) {
                for (_, variant) in platforms {
                    if variant.as_object().is_none() {
                        continue;
                    }
                    if let Some(v_ids) = variant.get(".cpuid").and_then(JsonValue::as_array)
                        && !target
                            .as_ref()
                            .is_some_and(|t| matches_cpu_id_array(v_ids, t).is_some())
                    {
                        continue;
                    }
                    scopes.push(variant);
                }
            }

            for scope in scopes {
                let Some(policies) = scope.get("DefaultPolicies").and_then(JsonValue::as_array)
                else {
                    continue;
                };
                found = true;
                if policies.iter().any(contains_epo_policy) {
                    return Some(true);
                }
            }
        }
        found.then_some(false)
    }

    pub fn try_read_oem_epo_references(
        raw_epo_bytes: &[u8],
        target_cpu_id: &str,
    ) -> Option<(Option<String>, HashMap<String, IntelEpoControlReference>)> {
        let trimmed = target_cpu_id.trim();
        if raw_epo_bytes.is_empty() || trimmed.is_empty() {
            return None;
        }
        let segments = Self::decode_segments(raw_epo_bytes).ok()?;
        let filter: HashSet<String> = std::iter::once(trimmed.to_string()).collect();

        for seg_text in &segments {
            let Ok(root) = json::parse(seg_text) else {
                continue;
            };
            let ac_pkgs = collect_processor_packages(&root, "AC", Some(&filter));
            let dc_pkgs = collect_processor_packages(&root, "DC", Some(&filter));
            if ac_pkgs.is_empty() && dc_pkgs.is_empty() {
                continue;
            }

            let (matched_cpu_id, matched_legacy) = find_matching_cpu_id(&root, &filter);
            let policy_root = matched_legacy.or_else(|| root.get("Configuration"));
            let ac_pkg = policy_root.and_then(|p| resolve_balanced_default_pkg(p, "AC"));
            let dc_pkg = policy_root.and_then(|p| resolve_balanced_default_pkg(p, "DC"));

            let mut result = HashMap::new();
            for &key in CONFLICTING_EPO_PROCESSOR_SETTINGS {
                let ac = summarize_source(&ac_pkgs, ac_pkg.as_deref(), key);
                let dc = summarize_source(&dc_pkgs, dc_pkg.as_deref(), key);
                if ac.distinct.is_empty() && dc.distinct.is_empty() {
                    continue;
                }
                let is_dynamic = ac.distinct.len() > 1 || dc.distinct.len() > 1;
                result.insert(
                    key.to_string(),
                    IntelEpoControlReference {
                        setting_name: key.to_string(),
                        is_dynamic,
                        ac_value: ac.representative,
                        dc_value: dc.representative,
                        ac_min: ac.min,
                        ac_max: ac.max,
                        dc_min: dc.min,
                        dc_max: dc.max,
                        ac_distinct_values: ac.distinct,
                        dc_distinct_values: dc.distinct,
                        contains_unlimited: ac.contains_zero || dc.contains_zero,
                    },
                );
            }
            if !result.is_empty() {
                return Some((matched_cpu_id, result));
            }
        }
        None
    }

    pub fn get_current_platform_cpu_id() -> Option<String> {
        #[cfg(target_arch = "x86_64")]
        {
            let eax = core::arch::x86_64::__cpuid(1).eax;
            let model_id = (eax >> 4) & 0x0FFF_FFFF;
            (model_id != 0).then(|| format!("0x{model_id:X}"))
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            None
        }
    }
}

fn is_legacy_processor_config(root: &JsonValue) -> bool {
    root.get("Platform")
        .and_then(JsonValue::as_object)
        .is_some_and(|platforms| {
            platforms.iter().any(|(_, v)| {
                v.get("PPMSettings")
                    .and_then(JsonValue::as_object)
                    .is_some()
            })
        })
}

fn strip_in_root(
    root: &mut JsonValue,
    source_key: &str,
    target_cpu_ids: Option<&HashSet<String>>,
) -> usize {
    let mut removed = 0usize;
    let modern_matches = matches_target_cpu_ids(root, target_cpu_ids);
    if modern_matches
        && let Some(arr) = root
            .get_mut("Configuration")
            .and_then(|c| c.get_mut("PPMSettings"))
            .and_then(|p| p.get_mut(source_key))
            .and_then(JsonValue::as_array_mut)
    {
        for pkg_entry in arr {
            if let Some(entries) = pkg_entry.as_object_mut() {
                for (_, body) in entries {
                    for &key in CONFLICTING_EPO_PROCESSOR_SETTINGS {
                        if body.remove_key(key) {
                            removed += 1;
                        }
                    }
                }
            }
        }
    }

    let has_applicable = root
        .get("ApplicableEnvironment")
        .and_then(|e| e.get("PlatformCpuIds"))
        .and_then(JsonValue::as_array)
        .is_some();
    if has_applicable && !modern_matches {
        return removed;
    }

    if let Some(platforms) = root.get_mut("Platform").and_then(JsonValue::as_object_mut) {
        for (_, variant) in platforms {
            if let Some(v_ids) = variant.get(".cpuid").and_then(JsonValue::as_array)
                && let Some(targets) = target_cpu_ids
                && !targets.is_empty()
                && matches_cpu_id_array(v_ids, targets).is_none()
            {
                continue;
            }
            if let Some(src) = variant
                .get_mut("PPMSettings")
                .and_then(|p| p.get_mut(source_key))
            {
                match src {
                    JsonValue::Object(packages) => {
                        for (_, pkg_val) in packages {
                            let body = if pkg_val
                                .get("ProcPower")
                                .and_then(JsonValue::as_object)
                                .is_some()
                            {
                                pkg_val.get_mut("ProcPower").unwrap()
                            } else {
                                pkg_val
                            };
                            for &key in CONFLICTING_EPO_PROCESSOR_SETTINGS {
                                if body.remove_key(key) {
                                    removed += 1;
                                }
                            }
                        }
                    }
                    JsonValue::Array(arr) => {
                        for pkg_entry in arr {
                            if let Some(entries) = pkg_entry.as_object_mut() {
                                for (_, body) in entries {
                                    for &key in CONFLICTING_EPO_PROCESSOR_SETTINGS {
                                        if body.remove_key(key) {
                                            removed += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    removed
}

fn collect_processor_packages<'a>(
    root: &'a JsonValue,
    source_key: &str,
    target_cpu_ids: Option<&HashSet<String>>,
) -> Vec<(&'a str, &'a [(String, JsonValue)])> {
    let mut out = Vec::new();
    let modern_matches = matches_target_cpu_ids(root, target_cpu_ids);
    if modern_matches
        && let Some(arr) = root
            .get("Configuration")
            .and_then(|c| c.get("PPMSettings"))
            .and_then(|p| p.get(source_key))
            .and_then(JsonValue::as_array)
    {
        for pkg_entry in arr {
            if let Some(entries) = pkg_entry.as_object() {
                for (name, body) in entries {
                    if let Some(obj) = body.as_object() {
                        out.push((name.as_str(), obj));
                    }
                }
            }
        }
    }

    let has_applicable = root
        .get("ApplicableEnvironment")
        .and_then(|e| e.get("PlatformCpuIds"))
        .and_then(JsonValue::as_array)
        .is_some();
    if has_applicable && !modern_matches {
        return out;
    }

    if let Some(platforms) = root.get("Platform").and_then(JsonValue::as_object) {
        for (_, variant) in platforms {
            if let Some(v_ids) = variant.get(".cpuid").and_then(JsonValue::as_array)
                && let Some(targets) = target_cpu_ids
                && !targets.is_empty()
                && matches_cpu_id_array(v_ids, targets).is_none()
            {
                continue;
            }
            if let Some(src) = variant.get("PPMSettings").and_then(|p| p.get(source_key)) {
                match src {
                    JsonValue::Object(packages) => {
                        for (pkg_name, pkg_val) in packages {
                            if let Some(proc_power) =
                                pkg_val.get("ProcPower").and_then(JsonValue::as_object)
                            {
                                out.push((pkg_name.as_str(), proc_power));
                            } else if let Some(obj) = pkg_val.as_object() {
                                out.push((pkg_name.as_str(), obj));
                            }
                        }
                    }
                    JsonValue::Array(arr) => {
                        for pkg_entry in arr {
                            if let Some(entries) = pkg_entry.as_object() {
                                for (name, body) in entries {
                                    if let Some(obj) = body.as_object() {
                                        out.push((name.as_str(), obj));
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

fn contains_epo_policy(node: &JsonValue) -> bool {
    match node {
        JsonValue::String(s) => {
            s.eq_ignore_ascii_case("EPO") || s.eq_ignore_ascii_case(EPO_POLICY_GUID)
        }
        JsonValue::Object(entries) => entries
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("EPO") || contains_epo_policy(v)),
        JsonValue::Array(items) => items.iter().any(contains_epo_policy),
        _ => false,
    }
}

fn matches_target_cpu_ids(root: &JsonValue, target_cpu_ids: Option<&HashSet<String>>) -> bool {
    let Some(targets) = target_cpu_ids.filter(|s| !s.is_empty()) else {
        return true;
    };
    root.get("ApplicableEnvironment")
        .and_then(|e| e.get("PlatformCpuIds"))
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| matches_cpu_id_array(arr, targets).is_some())
}

fn find_matching_cpu_id<'a>(
    root: &'a JsonValue,
    targets: &HashSet<String>,
) -> (Option<String>, Option<&'a JsonValue>) {
    if let Some(arr) = root
        .get("ApplicableEnvironment")
        .and_then(|e| e.get("PlatformCpuIds"))
        .and_then(JsonValue::as_array)
        && let Some(m) = matches_cpu_id_array(arr, targets)
    {
        return (Some(m), None);
    }
    if let Some(platforms) = root.get("Platform").and_then(JsonValue::as_object) {
        for (_, variant) in platforms {
            if let Some(arr) = variant.get(".cpuid").and_then(JsonValue::as_array)
                && let Some(m) = matches_cpu_id_array(arr, targets)
            {
                return (Some(m), Some(variant));
            }
        }
    }
    (None, None)
}

fn matches_cpu_id_array(arr: &[JsonValue], targets: &HashSet<String>) -> Option<String> {
    for item in arr {
        let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if targets.iter().any(|t| t.eq_ignore_ascii_case(raw)) {
            return Some(raw.to_string());
        }
        if let Some(cid) = parse_hex_cpu_id(raw)
            && targets.iter().any(|t| parse_hex_cpu_id(t) == Some(cid))
        {
            return Some(raw.to_string());
        }
    }
    None
}

fn parse_hex_cpu_id(raw: &str) -> Option<u32> {
    let t = raw.trim();
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u32::from_str_radix(hex, 16).ok()
}

fn resolve_balanced_default_pkg(config: &JsonValue, power_source: &str) -> Option<String> {
    let mut default_gear: Option<i64> = None;
    if let Some(tables) = config.get("Tables").and_then(JsonValue::as_array) {
        for table in tables {
            if !table
                .get("Name")
                .and_then(JsonValue::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case("EPOT"))
            {
                continue;
            }
            if let Some(rows) = table.get("Rows").and_then(JsonValue::as_array) {
                for row in rows {
                    let src = row
                        .get("PowerSource")
                        .and_then(|v| v.get("Value"))
                        .and_then(JsonValue::as_str);
                    let mode = row
                        .get("Mode")
                        .and_then(|v| v.get("Value"))
                        .and_then(JsonValue::as_str);
                    if src.is_some_and(|s| s.eq_ignore_ascii_case(power_source))
                        && mode.is_some_and(|m| m.eq_ignore_ascii_case("Balanced"))
                    {
                        default_gear = row
                            .get("DefaultGear")
                            .and_then(|v| v.get("Value"))
                            .and_then(JsonValue::as_i64);
                        break;
                    }
                }
            }
        }
    }
    let gear = default_gear.filter(|&g| g > 0)?;
    let gear_node = config
        .get("Gears")
        .and_then(|g| g.get(power_source))
        .and_then(|b| b.get("Balanced"))
        .and_then(|n| n.get(&gear.to_string()))?;
    gear_node
        .get("BurPPM")
        .or_else(|| gear_node.get("SusPPM"))
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

struct SourceSummary {
    representative: Option<i32>,
    min: Option<i32>,
    max: Option<i32>,
    distinct: Vec<i32>,
    contains_zero: bool,
}

fn summarize_source(
    packages: &[(&str, &[(String, JsonValue)])],
    representative_pkg: Option<&str>,
    setting_key: &str,
) -> SourceSummary {
    let mut distinct = BTreeSet::new();
    let mut representative = None;
    let mut first = None;

    for &(pkg_name, body) in packages {
        let Some((_, raw_val)) = body.iter().find(|(k, _)| k == setting_key) else {
            continue;
        };
        let setting = if raw_val.as_object().is_some() {
            raw_val.get("value")
        } else {
            Some(raw_val)
        };
        let Some(num) = setting
            .and_then(JsonValue::as_i64)
            .and_then(|v| i32::try_from(v).ok())
        else {
            continue;
        };
        if first.is_none() {
            first = Some(num);
        }
        if representative_pkg.is_some_and(|rp| rp.eq_ignore_ascii_case(pkg_name)) {
            representative = Some(num);
        }
        distinct.insert(num);
    }

    let representative = representative.or(first);
    if distinct.is_empty() {
        return SourceSummary {
            representative: None,
            min: None,
            max: None,
            distinct: Vec::new(),
            contains_zero: false,
        };
    }
    let contains_zero = distinct.contains(&0);
    let ordered: Vec<i32> = distinct.into_iter().collect();
    let non_zero: Vec<i32> = ordered.iter().copied().filter(|&v| v > 0).collect();
    let min = non_zero.first().copied().unwrap_or(0);
    let max = non_zero.last().copied().unwrap_or(0);
    SourceSummary {
        representative,
        min: Some(min),
        max: Some(max),
        distinct: ordered,
        contains_zero,
    }
}

/// Lifecycle status of the granular Intel EPO override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntelEpoOverrideStatus {
    NotAvailable,
    Inactive,
    ActiveUpToDate,
    StaleDriverUpdated,
    ModifiedExternally,
}

/// Result of an EPO override apply or restore operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntelEpoOverrideOperationResult {
    pub success: bool,
    pub changed: bool,
    pub services_restarted: bool,
    pub status: IntelEpoOverrideStatus,
    pub message: String,
}

/// Persisted journal state enabling crash recovery and exact restoration of pre-existing overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntelEpoOverrideState {
    pub source_driver_store_path: String,
    pub source_oem_sha256: String,
    pub generated_override_sha256: String,
    pub pre_existing_external_override: Option<Vec<u8>>,
    pub pending_apply: bool,
}

/// Persistence hook for [`IntelEpoOverrideState`].
pub trait EpoStateStore: Send + Sync + fmt::Debug {
    fn load(&self) -> Option<IntelEpoOverrideState>;
    fn save(&self, state: Option<IntelEpoOverrideState>);
}

/// Abstraction for restarting Intel DTT `DTTEXTCOMPONENT` UMDF PnP devices or services.
pub trait IntelDttServiceController: Send + Sync + fmt::Debug {
    fn is_any_service_installed(&self) -> bool;
    fn is_any_service_running(&self) -> bool {
        false
    }
    fn is_epo_policy_loaded(&self) -> Option<bool> {
        None
    }
    fn find_dtt_umdf_device_ids(&self) -> Vec<String> {
        Vec::new()
    }
    fn restart_running_services(&self) -> Result<(), String>;
}

/// Extracts `DTTEXTCOMPONENT` device IDs from a `CM_Get_Device_ID_ListW` UTF-16 multi-SZ buffer.
pub fn parse_dtt_ext_component_multi_sz(buffer: &[u16]) -> Vec<String> {
    let mut matches = Vec::new();
    let mut start = 0usize;
    for (i, &ch) in buffer.iter().enumerate() {
        if ch != 0 {
            continue;
        }
        if i == start {
            break;
        }
        let id = String::from_utf16_lossy(&buffer[start..i]);
        if id.to_ascii_uppercase().contains("DTTEXTCOMPONENT") {
            matches.push(id);
        }
        start = i + 1;
    }
    matches
}

/// Production Windows `cfgmgr32` + SCM controller for Intel DTT `DTTEXTCOMPONENT` restarts.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsIntelDttServiceController;

impl WindowsIntelDttServiceController {
    const SERVICE_NAMES: &[&str] = &["dptftcs", "ipfsvc"];
    const START_ORDER: &[&str] = &["ipfsvc", "dptftcs"];

    fn restart_pnp_device(device_id: &str) -> Result<(), String> {
        let wide_id = to_wide_null(device_id);
        let mut dev_inst = 0u32;
        // SAFETY: Valid NUL-terminated PnP device ID and writable dev_inst out pointer.
        let cr = unsafe {
            CM_Locate_DevNodeW(
                &mut dev_inst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if cr != CR_SUCCESS {
            return Err(format!(
                "CM_Locate_DevNodeW failed with code 0x{:X} for '{device_id}'.",
                cr.0
            ));
        }
        // SAFETY: `dev_inst` was returned by CM_Locate_DevNodeW.
        let cr = unsafe { CM_Disable_DevNode(dev_inst, CM_DISABLE_UI_NOT_OK) };
        if cr != CR_SUCCESS {
            return Err(format!(
                "CM_Disable_DevNode failed with code 0x{:X} for '{device_id}'.",
                cr.0
            ));
        }
        // SAFETY: Re-enabling the exact device node disabled above.
        let cr = unsafe { CM_Enable_DevNode(dev_inst, 0) };
        if cr != CR_SUCCESS {
            return Err(format!(
                "CM_Enable_DevNode failed with code 0x{:X} for '{device_id}'.",
                cr.0
            ));
        }
        Ok(())
    }

    fn query_service_running(name: &str) -> Option<bool> {
        // SAFETY: Connecting to local SCM database with read-only connect access.
        let scm =
            unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }.ok()?;
        let wide_name = to_wide_null(name);
        // SAFETY: `scm` is valid and `wide_name` is NUL-terminated.
        let svc = unsafe { OpenServiceW(scm, PCWSTR(wide_name.as_ptr()), SERVICE_QUERY_STATUS) };
        let running = if let Ok(h) = svc {
            let mut status = SERVICE_STATUS::default();
            // SAFETY: `h` is a valid service handle and `status` is writable stack storage.
            let ok = unsafe { QueryServiceStatus(h, &mut status) }.is_ok();
            // SAFETY: Closing valid service handle.
            let _ = unsafe { CloseServiceHandle(h) };
            ok.then_some(status.dwCurrentState == SERVICE_RUNNING)
        } else {
            None
        };
        // SAFETY: Closing valid SCM handle.
        let _ = unsafe { CloseServiceHandle(scm) };
        running
    }
}

impl IntelDttServiceController for WindowsIntelDttServiceController {
    fn is_any_service_installed(&self) -> bool {
        if !self.find_dtt_umdf_device_ids().is_empty() {
            return true;
        }
        Self::SERVICE_NAMES
            .iter()
            .any(|name| Self::query_service_running(name).is_some())
    }

    fn is_any_service_running(&self) -> bool {
        Self::SERVICE_NAMES
            .iter()
            .any(|name| Self::query_service_running(name) == Some(true))
    }

    /// Mirrors `WindowsIntelDttServiceController.IsEpoPolicyLoaded()` in C#: inspects
    /// `WUDFHost.exe` loaded modules for `dptf.dll` and
    /// `DptfPolicyEnergyPerformanceOptimizer.dll`.
    fn is_epo_policy_loaded(&self) -> Option<bool> {
        let mut pids = vec![0u32; 1024];
        let mut bytes_returned = 0u32;
        loop {
            let cap_bytes = (pids.len() * std::mem::size_of::<u32>()) as u32;
            // SAFETY: `pids` is valid writable storage of `cap_bytes` bytes.
            let ok =
                unsafe { K32EnumProcesses(pids.as_mut_ptr(), cap_bytes, &mut bytes_returned) }
                    .as_bool();
            if !ok {
                return None;
            }
            if bytes_returned < cap_bytes || pids.len() >= 16_384 {
                break;
            }
            pids.resize(pids.len() * 2, 0);
        }
        let count = (bytes_returned as usize) / std::mem::size_of::<u32>();
        let mut saw_dptf_host = false;
        let mut name_buf = [0u16; 260];
        let mut image_buf = [0u16; 512];
        let mut modules = vec![HMODULE::default(); 256];

        for &pid in &pids[..count.min(pids.len())] {
            if pid == 0 {
                continue;
            }
            // SAFETY: Read-only inspection of process modules; handle is always closed below.
            let Ok(proc_handle) =
                (unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) })
            else {
                continue;
            };
            let result = inspect_wudfhost_for_epo(
                proc_handle,
                &mut name_buf,
                &mut image_buf,
                &mut modules,
            );
            // SAFETY: Closing valid process handle returned by OpenProcess.
            let _ = unsafe { CloseHandle(proc_handle) };
            match result {
                Some(true) => return Some(true),
                Some(false) => saw_dptf_host = true,
                None => {}
            }
        }
        saw_dptf_host.then_some(false)
    }

    fn find_dtt_umdf_device_ids(&self) -> Vec<String> {
        let filter = to_wide_null("WUDFRd");
        let flags = CM_GETIDLIST_FILTER_SERVICE | CM_GETIDLIST_FILTER_PRESENT;
        let mut len = 0u32;
        // SAFETY: Querying required multi-SZ character count for WUDFRd present devices.
        let cr = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR(filter.as_ptr()), flags) };
        if cr != CR_SUCCESS || len <= 1 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` is allocated with exactly `len` UTF-16 code units.
        let cr = unsafe { CM_Get_Device_ID_ListW(PCWSTR(filter.as_ptr()), &mut buf, flags) };
        if cr != CR_SUCCESS {
            return Vec::new();
        }
        parse_dtt_ext_component_multi_sz(&buf)
    }

    fn restart_running_services(&self) -> Result<(), String> {
        let umdf = self.find_dtt_umdf_device_ids();
        if !umdf.is_empty() {
            for id in &umdf {
                Self::restart_pnp_device(id)?;
            }
            wait_for_epo_policy_loaded(self);
            return Ok(());
        }

        // Fallback when UMDF DTTEXTCOMPONENT node is absent.
        // SAFETY: Connecting to local SCM database.
        let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(|e| format!("Failed to open SCM for Intel DTT restart: {e}"))?;
        let mut stopped = Vec::new();
        for &name in Self::SERVICE_NAMES {
            let wide = to_wide_null(name);
            // SAFETY: Valid SCM handle and NUL-terminated service name.
            if let Ok(svc) = unsafe {
                OpenServiceW(
                    scm,
                    PCWSTR(wide.as_ptr()),
                    SERVICE_QUERY_STATUS | SERVICE_STOP,
                )
            } {
                let mut status = SERVICE_STATUS::default();
                // SAFETY: Valid service handle and writable status struct.
                let query_ok = unsafe { QueryServiceStatus(svc, &mut status) }.is_ok();
                if query_ok && status.dwCurrentState == SERVICE_RUNNING {
                    // SAFETY: Valid service handle with SERVICE_STOP permission and writable status struct.
                    let stopped_ok =
                        unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut status) }.is_ok();
                    if stopped_ok {
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(5);
                        while status.dwCurrentState != SERVICE_STOPPED
                            && std::time::Instant::now() < deadline
                        {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            // SAFETY: Valid service handle and writable status struct.
                            if unsafe { QueryServiceStatus(svc, &mut status) }.is_err() {
                                break;
                            }
                        }
                        if status.dwCurrentState == SERVICE_STOPPED {
                            stopped.push(name);
                        }
                    }
                }
                // SAFETY: Closing valid service handle.
                let _ = unsafe { CloseServiceHandle(svc) };
            }
        }
        let mut start_err = None;
        for &name in Self::START_ORDER {
            if !stopped.contains(&name) {
                continue;
            }
            let wide = to_wide_null(name);
            // SAFETY: Valid SCM handle and NUL-terminated service name.
            if let Ok(svc) = unsafe { OpenServiceW(scm, PCWSTR(wide.as_ptr()), SERVICE_START) } {
                // SAFETY: Valid service handle, no arguments.
                if let Err(e) = unsafe { StartServiceW(svc, None) } {
                    start_err = Some(format!("Failed to start {name}: {e}"));
                }
                // SAFETY: Closing valid service handle.
                let _ = unsafe { CloseServiceHandle(svc) };
            }
        }
        // SAFETY: Closing valid SCM handle.
        let _ = unsafe { CloseServiceHandle(scm) };
        match start_err {
            Some(e) => Err(e),
            None => {
                wait_for_epo_policy_loaded(self);
                Ok(())
            }
        }
    }
}

/// Manages reversible, idempotent, checksum-validated granular `epo.config` overrides.
pub struct IntelEpoOverrideService {
    driver_data_path: PathBuf,
    driver_store_root: PathBuf,
    state_store: Box<dyn EpoStateStore>,
    service_controller: Box<dyn IntelDttServiceController>,
}

impl fmt::Debug for IntelEpoOverrideService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntelEpoOverrideService")
            .field("driver_data_path", &self.driver_data_path)
            .field("driver_store_root", &self.driver_store_root)
            .finish()
    }
}

impl IntelEpoOverrideService {
    pub fn new(
        driver_data_path: PathBuf,
        driver_store_root: PathBuf,
        state_store: Box<dyn EpoStateStore>,
        service_controller: Box<dyn IntelDttServiceController>,
    ) -> Self {
        Self {
            driver_data_path,
            driver_store_root,
            state_store,
            service_controller,
        }
    }

    pub fn find_installed_driver_store_epo_config(&self) -> Option<PathBuf> {
        if self
            .driver_store_root
            .to_string_lossy()
            .eq_ignore_ascii_case(DEFAULT_DRIVER_STORE_ROOT)
            && let Some(active_path) = try_find_active_service_epo_config()
        {
            return Some(active_path);
        }
        let entries = fs::read_dir(&self.driver_store_root).ok()?;
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if !name.to_ascii_lowercase().starts_with("dtt_sw.inf_") {
                continue;
            }
            let candidate = entry.path().join("configuration").join("epo.config");
            if !candidate.is_file() {
                continue;
            }
            let mtime = fs::metadata(&candidate)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
                best = Some((mtime, candidate));
            }
        }
        best.map(|(_, p)| p)
    }

    fn oem_epo_has_platform_rules(oem_epo_path: &Path, cpu_id: Option<&str>) -> bool {
        let Some(cpu_id) = cpu_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let Ok(bytes) = fs::read(oem_epo_path) else {
            return false;
        };
        IntelDttConfigCodec::try_read_oem_epo_references(&bytes, cpu_id).is_some()
    }

    pub fn read_configured_epo_policy(&self, known_oem_path: Option<&Path>) -> Option<bool> {
        let data_dtt = self.driver_data_path.parent()?.join("dtt.config");
        let (source, oem_epo) = if data_dtt.is_file() {
            (data_dtt, None)
        } else {
            let oem = match known_oem_path {
                Some(p) => p.to_path_buf(),
                None => self.find_installed_driver_store_epo_config()?,
            };
            let dtt = oem.parent()?.join("dtt.config");
            (dtt, Some(oem))
        };
        let cpu_id = IntelDttConfigCodec::get_current_platform_cpu_id();
        let configured = if source.is_file() {
            let bytes = fs::read(source).ok()?;
            let segments = IntelDttConfigCodec::decode_segments(&bytes).ok()?;
            IntelDttConfigCodec::read_epo_default_policy(&segments, cpu_id.as_deref())
        } else {
            None
        };
        if configured == Some(true) || oem_epo.is_none() {
            return configured;
        }
        // DriverStore dtt.config DefaultPolicies may omit EPO on platforms (e.g. ARL S/HX)
        // where firmware/ACPI loads DptfPolicyEnergyPerformanceOptimizer.dll anyway.
        // When epo.config defines active processor rules for this CPU and WUDFHost could
        // not be inspected (non-elevated), avoid claiming EPO is disabled.
        if let Some(oem_path) = oem_epo.as_deref()
            && Self::oem_epo_has_platform_rules(oem_path, cpu_id.as_deref())
        {
            return None;
        }
        configured
    }

    fn is_epo_policy_effective(&self, known_oem_path: Option<&Path>) -> Option<bool> {
        self.service_controller
            .is_epo_policy_loaded()
            .or_else(|| self.read_configured_epo_policy(known_oem_path))
    }

    pub fn is_epo_stack_running(&self) -> bool {
        self.service_controller.is_any_service_running()
            && self.is_epo_policy_effective(None) != Some(false)
    }

    fn status_with_oem_snapshot(
        &self,
    ) -> (IntelEpoOverrideStatus, Option<(PathBuf, Vec<u8>, String)>) {
        let Some(driver_store_path) = self.find_installed_driver_store_epo_config() else {
            return (IntelEpoOverrideStatus::NotAvailable, None);
        };
        let state = self.state_store.load();
        let Some(state) = state.filter(|s| !s.generated_override_sha256.is_empty()) else {
            let status = if self.service_controller.is_any_service_installed()
                && self.is_epo_policy_effective(Some(&driver_store_path)) != Some(false)
            {
                IntelEpoOverrideStatus::Inactive
            } else {
                IntelEpoOverrideStatus::NotAvailable
            };
            return (status, None);
        };

        if !self.driver_data_path.is_file() {
            return (IntelEpoOverrideStatus::ModifiedExternally, None);
        }
        let Ok(current_data_sha) = file_sha256_hex(&self.driver_data_path) else {
            return (IntelEpoOverrideStatus::ModifiedExternally, None);
        };
        if !hex_digest_eq(&current_data_sha, &state.generated_override_sha256) {
            return (IntelEpoOverrideStatus::ModifiedExternally, None);
        }
        let Ok(oem_bytes) = fs::read(&driver_store_path) else {
            return (IntelEpoOverrideStatus::StaleDriverUpdated, None);
        };
        let Ok(current_oem_sha) = sha256_hex_fips(&oem_bytes) else {
            return (IntelEpoOverrideStatus::StaleDriverUpdated, None);
        };
        let status = if hex_digest_eq(&current_oem_sha, &state.source_oem_sha256) {
            IntelEpoOverrideStatus::ActiveUpToDate
        } else {
            IntelEpoOverrideStatus::StaleDriverUpdated
        };
        (status, Some((driver_store_path, oem_bytes, current_oem_sha)))
    }

    pub fn get_status(&self) -> IntelEpoOverrideStatus {
        self.status_with_oem_snapshot().0
    }

    pub fn apply(
        &self,
        target_cpu_ids: Option<&HashSet<String>>,
    ) -> IntelEpoOverrideOperationResult {
        let (current_status, cached_oem) = self.status_with_oem_snapshot();
        if current_status == IntelEpoOverrideStatus::NotAvailable {
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: current_status,
                message: "Intel EPO override is unavailable: no installed EPO policy or OEM epo.config was found.".to_string(),
            };
        }
        if current_status == IntelEpoOverrideStatus::ActiveUpToDate {
            if let Some(mut pending) = self.state_store.load().filter(|s| s.pending_apply) {
                pending.pending_apply = false;
                self.state_store.save(Some(pending));
            }
            return IntelEpoOverrideOperationResult {
                success: true,
                changed: false,
                services_restarted: false,
                status: current_status,
                message: "Granular Intel EPO override is already active and up to date."
                    .to_string(),
            };
        }

        let (driver_store_path, driver_store_bytes, driver_store_sha) = match cached_oem {
            Some(oem) => oem,
            None => {
                let Some(path) = self.find_installed_driver_store_epo_config() else {
                    return IntelEpoOverrideOperationResult {
                        success: false,
                        changed: false,
                        services_restarted: false,
                        status: IntelEpoOverrideStatus::NotAvailable,
                        message: "OEM epo.config disappeared before it could be read.".to_string(),
                    };
                };
                let bytes = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        return IntelEpoOverrideOperationResult {
                            success: false,
                            changed: false,
                            services_restarted: false,
                            status: current_status,
                            message: format!("Failed to read OEM epo.config: {e}"),
                        };
                    }
                };
                let sha = match sha256_hex_fips(&bytes) {
                    Ok(h) => h,
                    Err(e) => {
                        return IntelEpoOverrideOperationResult {
                            success: false,
                            changed: false,
                            services_restarted: false,
                            status: current_status,
                            message: e,
                        };
                    }
                };
                (path, bytes, sha)
            }
        };

        let existing_state = self.state_store.load();
        let existing_data_bytes = fs::read(&self.driver_data_path).ok();
        let mut pre_existing = existing_state
            .as_ref()
            .and_then(|s| s.pre_existing_external_override.clone());

        let matches_pending_pre = existing_state.as_ref().is_some_and(|s| {
            s.pending_apply && matches_pre_apply_backup(existing_data_bytes.as_deref(), s)
        });

        let mut source_bytes = if matches_pending_pre {
            pre_existing
                .clone()
                .unwrap_or_else(|| driver_store_bytes.clone())
        } else if let Some(ref disk_bytes) = existing_data_bytes
            && existing_state.as_ref().is_none_or(|s| {
                sha256_hex_fips(disk_bytes)
                    .map(|h| !hex_digest_eq(&h, &s.generated_override_sha256))
                    .unwrap_or(true)
            })
        {
            pre_existing = Some(disk_bytes.clone());
            disk_bytes.clone()
        } else if let Some(ref backup) = pre_existing
            && current_status != IntelEpoOverrideStatus::StaleDriverUpdated
        {
            backup.clone()
        } else {
            driver_store_bytes.clone()
        };

        let mut segments = match IntelDttConfigCodec::decode_segments(&source_bytes) {
            Ok(s) => s,
            Err(e) => {
                return IntelEpoOverrideOperationResult {
                    success: false,
                    changed: false,
                    services_restarted: false,
                    status: current_status,
                    message: e,
                };
            }
        };
        let (mut modified_segments, mut stripped_count) =
            match IntelDttConfigCodec::strip_conflicting_epo_processor_settings(
                &segments,
                target_cpu_ids,
            ) {
                Ok(v) => v,
                Err(e) => {
                    return IntelEpoOverrideOperationResult {
                        success: false,
                        changed: false,
                        services_restarted: false,
                        status: current_status,
                        message: e,
                    };
                }
            };

        if stripped_count == 0 && source_bytes != driver_store_bytes {
            source_bytes = driver_store_bytes;
            segments = match IntelDttConfigCodec::decode_segments(&source_bytes) {
                Ok(s) => s,
                Err(e) => {
                    return IntelEpoOverrideOperationResult {
                        success: false,
                        changed: false,
                        services_restarted: false,
                        status: current_status,
                        message: e,
                    };
                }
            };
            (modified_segments, stripped_count) =
                match IntelDttConfigCodec::strip_conflicting_epo_processor_settings(
                    &segments,
                    target_cpu_ids,
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        return IntelEpoOverrideOperationResult {
                            success: false,
                            changed: false,
                            services_restarted: false,
                            status: current_status,
                            message: e,
                        };
                    }
                };
        }

        if stripped_count == 0 {
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: current_status,
                message: "No conflicting FrequencyCap* entries were found in OEM epo.config."
                    .to_string(),
            };
        }

        let encoded = IntelDttConfigCodec::encode_segments(&modified_segments);
        if let Err(err) = IntelDttConfigCodec::validate_modified_epo_config(
            &encoded,
            segments.len(),
            target_cpu_ids,
        ) {
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: current_status,
                message: format!("Generated epo.config failed validation: {err}"),
            };
        }

        let encoded_sha = match sha256_hex_fips(&encoded) {
            Ok(h) => h,
            Err(e) => {
                return IntelEpoOverrideOperationResult {
                    success: false,
                    changed: false,
                    services_restarted: false,
                    status: current_status,
                    message: e,
                };
            }
        };

        let pending_state = IntelEpoOverrideState {
            source_driver_store_path: driver_store_path.to_string_lossy().to_string(),
            source_oem_sha256: driver_store_sha,
            generated_override_sha256: encoded_sha,
            pre_existing_external_override: pre_existing,
            pending_apply: true,
        };
        self.state_store.save(Some(pending_state.clone()));

        if let Err(e) = write_file_atomic(&self.driver_data_path, &encoded) {
            self.state_store.save(existing_state);
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: format!("Failed to write epo.config: {e}"),
            };
        }

        if let Err(svc_err) = self.service_controller.restart_running_services() {
            let msg = self.rollback_after_restart_failure(existing_data_bytes.as_deref(), &svc_err);
            self.state_store.save(existing_state);
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: msg,
            };
        }

        let mut committed = pending_state;
        committed.pending_apply = false;
        self.state_store.save(Some(committed));

        IntelEpoOverrideOperationResult {
            success: true,
            changed: true,
            services_restarted: true,
            status: IntelEpoOverrideStatus::ActiveUpToDate,
            message: format!(
                "Applied granular Intel EPO override ({stripped_count} conflicting PPM entries removed; WindowsOsSettings and remaining EPO features preserved)."
            ),
        }
    }

    pub fn restore(&self) -> IntelEpoOverrideOperationResult {
        let Some(state) = self.state_store.load() else {
            return IntelEpoOverrideOperationResult {
                success: true,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: "No PreySense Intel EPO override is active.".to_string(),
            };
        };

        let current_bytes = fs::read(&self.driver_data_path).ok();
        if state.pending_apply && matches_pre_apply_backup(current_bytes.as_deref(), &state) {
            self.state_store.save(None);
            return IntelEpoOverrideOperationResult {
                success: true,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: "No PreySense Intel EPO override is active.".to_string(),
            };
        }

        if let Some(ref cur) = current_bytes
            && sha256_hex_fips(cur)
                .map(|h| !hex_digest_eq(&h, &state.generated_override_sha256))
                .unwrap_or(true)
        {
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: IntelEpoOverrideStatus::ModifiedExternally,
                message: "Intel EPO configuration changed outside PreySense. The current file and saved backup were preserved.".to_string(),
            };
        }

        let had_external = state.pre_existing_external_override.is_some();
        if let Err(e) = restore_file_state(
            &self.driver_data_path,
            state.pre_existing_external_override.as_deref(),
        ) {
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: format!("Failed to restore epo.config: {e}"),
            };
        }

        if let Err(svc_err) = self.service_controller.restart_running_services() {
            let msg = self.rollback_after_restart_failure(current_bytes.as_deref(), &svc_err);
            return IntelEpoOverrideOperationResult {
                success: false,
                changed: false,
                services_restarted: false,
                status: self.get_status(),
                message: msg,
            };
        }

        self.state_store.save(None);
        IntelEpoOverrideOperationResult {
            success: true,
            changed: true,
            services_restarted: true,
            status: self.get_status(),
            message: if had_external {
                "Restored pre-existing external Intel EPO configuration override.".to_string()
            } else {
                "Removed PreySense Intel EPO override and restored OEM configuration.".to_string()
            },
        }
    }

    fn rollback_after_restart_failure(&self, previous_bytes: Option<&[u8]>, error: &str) -> String {
        if let Err(e) = restore_file_state(&self.driver_data_path, previous_bytes) {
            return format!("{error} Could not restore the previous EPO file: {e}");
        }
        match self.service_controller.restart_running_services() {
            Ok(()) => format!("{error} Restored and reloaded the previous EPO configuration."),
            Err(rb_err) => {
                format!("{error} Restored the previous EPO file, but reload failed: {rb_err}")
            }
        }
    }
}

fn wait_for_epo_policy_loaded(ctrl: &WindowsIntelDttServiceController) {
    // After a UMDF/service restart, `WUDFHost.exe` loads `dptf.dll` before
    // `DptfPolicyEnergyPerformanceOptimizer.dll`. Wait briefly on the worker thread
    // so immediate status probes do not report a false transient `NotAvailable`.
    const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(150);
    let deadline = std::time::Instant::now() + MAX_WAIT;
    loop {
        if ctrl.is_epo_policy_loaded() == Some(true) || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn utf16_eq_ignore_ascii_case(slice: &[u16], ascii: &[u8]) -> bool {
    slice.len() == ascii.len()
        && slice
            .iter()
            .zip(ascii.iter())
            .all(|(&u, &a)| u <= 0x7F && (u as u8).eq_ignore_ascii_case(&a))
}

fn inspect_wudfhost_for_epo(
    proc_handle: preysense_platform::windows::Win32::Foundation::HANDLE,
    name_buf: &mut [u16; 260],
    image_buf: &mut [u16; 512],
    modules: &mut Vec<HMODULE>,
) -> Option<bool> {
    // Filter to WUDFHost.exe via QueryFullProcessImageNameW before enumerating all modules.
    let mut image_len = image_buf.len() as u32;
    // SAFETY: `proc_handle` is valid and `image_buf` holds `image_len` UTF-16 code units.
    if unsafe {
        QueryFullProcessImageNameW(
            proc_handle,
            PROCESS_NAME_WIN32,
            PWSTR(image_buf.as_mut_ptr()),
            &mut image_len,
        )
    }
    .is_err()
    {
        return None;
    }
    let image = &image_buf[..(image_len as usize).min(image_buf.len())];
    let file_name = match image.iter().rposition(|&c| c == b'\\' as u16) {
        Some(pos) => &image[pos + 1..],
        None => image,
    };
    if !utf16_eq_ignore_ascii_case(file_name, b"WUDFHost.exe") {
        return None;
    }

    let mut needed = 0u32;
    // SAFETY: Queries loaded module handles for a live process handle.
    if !unsafe {
        K32EnumProcessModules(
            proc_handle,
            modules.as_mut_ptr(),
            (modules.len() * std::mem::size_of::<HMODULE>()) as u32,
            &mut needed,
        )
    }
    .as_bool()
    {
        return None;
    }
    let total_needed = (needed as usize) / std::mem::size_of::<HMODULE>();
    if total_needed == 0 {
        return None;
    }
    if total_needed > modules.len() {
        modules.resize(total_needed.min(4096), HMODULE::default());
        // SAFETY: Retries module enumeration with resized buffer.
        if !unsafe {
            K32EnumProcessModules(
                proc_handle,
                modules.as_mut_ptr(),
                (modules.len() * std::mem::size_of::<HMODULE>()) as u32,
                &mut needed,
            )
        }
        .as_bool()
        {
            return None;
        }
    }
    let mod_count = ((needed as usize) / std::mem::size_of::<HMODULE>()).min(modules.len());
    if mod_count == 0 {
        return None;
    }

    let mut has_dptf = false;
    let mut has_epo = false;
    for &module in &modules[..mod_count] {
        // SAFETY: `module` is a valid HMODULE returned above.
        let len = unsafe { K32GetModuleBaseNameW(proc_handle, Some(module), name_buf) } as usize;
        if len == 0 {
            continue;
        }
        let mod_name = &name_buf[..len.min(name_buf.len())];
        if utf16_eq_ignore_ascii_case(mod_name, b"dptf.dll") {
            has_dptf = true;
        } else if utf16_eq_ignore_ascii_case(mod_name, b"DptfPolicyEnergyPerformanceOptimizer.dll") {
            has_epo = true;
        }
        if has_dptf && has_epo {
            return Some(true);
        }
    }
    has_dptf.then_some(false)
}

fn epo_config_path_from_service_image_path(image_path: &str) -> Option<PathBuf> {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_env_strings(trimmed).unwrap_or_else(|| trimmed.into());
    let cleaned = expanded.trim().trim_matches('"');
    let dir = Path::new(cleaned).parent()?;
    if dir.as_os_str().is_empty() {
        return None;
    }
    Some(dir.join("configuration").join("epo.config"))
}

fn try_find_active_service_epo_config() -> Option<PathBuf> {
    let image_path = query_service_image_path("dptftcs")?;
    let candidate = epo_config_path_from_service_image_path(&image_path)?;
    candidate.is_file().then_some(candidate)
}

fn matches_pre_apply_backup(current: Option<&[u8]>, state: &IntelEpoOverrideState) -> bool {
    match (&state.pre_existing_external_override, current) {
        (None, None) => true,
        (Some(expected), Some(actual)) => expected.as_slice() == actual,
        _ => false,
    }
}

fn restore_file_state(path: &Path, previous: Option<&[u8]>) -> Result<(), String> {
    if let Some(bytes) = previous {
        write_file_atomic(path, bytes)
    } else if path.exists() {
        fs::remove_file(path).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("config.preysense.tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

fn file_sha256_hex(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    sha256_hex_fips(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default)]
    struct MemStateStore(Arc<Mutex<Option<IntelEpoOverrideState>>>);

    impl EpoStateStore for MemStateStore {
        fn load(&self) -> Option<IntelEpoOverrideState> {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, state: Option<IntelEpoOverrideState>) {
            *self.0.lock().unwrap() = state;
        }
    }

    #[derive(Debug)]
    struct FakeDttCtrl {
        installed: bool,
        epo_loaded: Option<bool>,
        fail_next: Arc<Mutex<bool>>,
        restarts: Arc<Mutex<usize>>,
    }

    impl IntelDttServiceController for FakeDttCtrl {
        fn is_any_service_installed(&self) -> bool {
            self.installed
        }
        fn is_any_service_running(&self) -> bool {
            self.installed
        }
        fn is_epo_policy_loaded(&self) -> Option<bool> {
            self.epo_loaded
        }
        fn restart_running_services(&self) -> Result<(), String> {
            let mut f = self.fail_next.lock().unwrap();
            if *f {
                *f = false;
                return Err("Simulated DTT restart failure.".to_string());
            }
            *self.restarts.lock().unwrap() += 1;
            Ok(())
        }
    }

    fn build_synthetic_epo(freq_cap: i32, epp: i32) -> Vec<u8> {
        let seg0 = r#"{
          "CommonConfiguration": {
            "WindowsOsSettings": {
              "Settings": [
                { "Name": "FrequencyCapAtom", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e100" },
                { "Name": "FrequencyCapCore", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e101" },
                { "Name": "EnergyPerfPreferenceAtom", "Guid": "36687f9e-e3a5-4dbf-b1dc-15eb381c6863" },
                { "Name": "CPMinCoresAtom", "Guid": "0cc5b647-c1df-4637-891a-dec35c318583" }
              ]
            }
          }
        }"#
        .to_string();

        let seg1 = format!(
            r#"{{
          "ApplicableEnvironment": {{ "PlatformCpuIds": ["0xC066"] }},
          "Configuration": {{
            "PPMSettings": {{
              "AC": [{{
                "P1": {{
                  "FrequencyCapAtom": {freq_cap},
                  "FrequencyCapCore": {freq_cap},
                  "EnergyPerfPreferenceAtom": {epp},
                  "EnergyPerfPreferenceCore": {epp},
                  "CPMinCoresAtom": 32
                }}
              }}],
              "DC": [{{
                "P1": {{
                  "FrequencyCapAtom": {freq_cap},
                  "EnergyPerfPreferenceAtom": {epp},
                  "CPMinCoresAtom": 21
                }}
              }}]
            }},
            "CLMT": {{ "Enabled": true }}
          }}
        }}"#
        );

        IntelDttConfigCodec::encode_segments(&[seg0, seg1])
    }

    fn base64_decode(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut val = 0u32;
        let mut bits = 0i32;
        for b in s.bytes() {
            let d = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => break,
                _ => continue,
            };
            val = (val << 6) | d as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((val >> bits) as u8);
            }
        }
        out
    }

    #[test]
    fn lzma_alone_decodes_python_liblzma_vectors_and_rejects_truncation() {
        let bytes = base64_decode(
            "XQAAgAD//////////wAoHIiny98x/C9gkF4XV1d4DqYUshZXHGyrwm4e5jaUYQv2tfptk2InRckJaWLNwcYI1GVHIprxSL5xeN3EGB30TzG+goR5GJUiiExrDxUoND///eNwAA==",
        );
        let expected = "PreySense EPO legacy config\n".repeat(500);
        assert_eq!(lzma_alone::decompress(&bytes).unwrap(), expected.as_bytes());

        let multi_kb = base64_decode(
            "OAAQAAD//////////wAg7/u//qOxXuLXlyzGI7pbjOLqDzkYzOmFLMSwcK/x73PuGP//RogAAA==",
        );
        let mut expected_kb = vec![b'A'; 5000];
        expected_kb.extend_from_slice(b"BCDEF");
        assert_eq!(lzma_alone::decompress(&multi_kb).unwrap(), expected_kb);

        assert!(
            lzma_alone::decompress(&base64_decode("XQAAgAD//////////wCD//v//8AAAAA="))
                .unwrap()
                .is_empty()
        );
        assert!(lzma_alone::decompress(&bytes[..bytes.len() - 1]).is_err());
        assert!(lzma_alone::decompress(&multi_kb[..multi_kb.len() - 1]).is_err());
    }

    #[test]
    fn lzma_alone_decodes_pos_slot_4_distance_back_reference_without_underflow() {
        // Real liblzma FORMAT_ALONE streams encoding b"ABCDE" * 8 (distance=5, rep0=4) and
        // b"ABCDEF" * 8 (distance=6, rep0=5); both use pos_slot=4 -> start = 4 - 4 - 1 = -1.
        let dist5 = base64_decode("XQAAgAD//////////wAgkIR2upTTgiRXe///cwgAAA==");
        let dist6 = base64_decode("XQAAgAD//////////wAgkIR2uop+kjtT26///4gEAAA=");
        assert_eq!(lzma_alone::decompress(&dist5).unwrap(), b"ABCDE".repeat(8));
        assert_eq!(lzma_alone::decompress(&dist6).unwrap(), b"ABCDEF".repeat(8));
    }

    #[test]
    fn strips_only_frequency_caps_in_modern_and_legacy_packages() {
        let raw = r#"{
          "Version": 5,
          "Platform": {
            "Desktop": { "PPMSettings": {
              "AC": { "P1": { "ProcPower": {
                "FrequencyCapAtom": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "value": 0 },
                "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 3500 },
                "EnergyPerfPreferenceAtom": { "GUID": "preserve-me", "value": 40 }
              }, "OtherSettings": { "FrequencyCapAtom": 123 } } },
              "DC": { "P6": { "ProcPower": { "FrequencyCapCore": { "GUID": "preserve-format", "value": 2600 } } } }
            } },
            "Mobile": { "PPMSettings": {
              "AC": { "P2": { "ProcPower": { "FrequencyCapAtom": { "GUID": "preserve-format", "value": 2000 } } } }
            } }
          }
        }"#;
        let unrelated = r#"{"Unrelated":true}"#;
        let target: HashSet<String> = ["0xB067".to_string()].into_iter().collect();
        let original = vec![raw.to_string(), unrelated.to_string()];
        let encoded = IntelDttConfigCodec::encode_segments(&original);
        assert!(
            IntelDttConfigCodec::validate_modified_epo_config(&encoded, 2, Some(&target)).is_err()
        );

        let (stripped, count) =
            IntelDttConfigCodec::strip_conflicting_epo_processor_settings(&original, Some(&target))
                .unwrap();
        assert_eq!(count, 4);
        assert_eq!(stripped[1], unrelated);
        let parsed = json::parse(&stripped[0]).unwrap();
        let desktop_ac = parsed
            .get("Platform")
            .unwrap()
            .get("Desktop")
            .unwrap()
            .get("PPMSettings")
            .unwrap()
            .get("AC")
            .unwrap()
            .get("P1")
            .unwrap();
        assert!(
            desktop_ac
                .get("ProcPower")
                .unwrap()
                .get("FrequencyCapAtom")
                .is_none()
        );
        assert!(
            desktop_ac
                .get("ProcPower")
                .unwrap()
                .get("FrequencyCapCore")
                .is_none()
        );
        assert_eq!(
            desktop_ac
                .get("ProcPower")
                .unwrap()
                .get("EnergyPerfPreferenceAtom")
                .unwrap()
                .get("value")
                .unwrap()
                .as_i64(),
            Some(40)
        );
        assert_eq!(
            desktop_ac
                .get("OtherSettings")
                .unwrap()
                .get("FrequencyCapAtom")
                .unwrap()
                .as_i64(),
            Some(123)
        );

        let reencoded = IntelDttConfigCodec::encode_segments(&stripped);
        IntelDttConfigCodec::validate_modified_epo_config(&reencoded, 2, Some(&target)).unwrap();
    }

    #[test]
    fn parse_dtt_ext_component_multi_sz_filters_correctly() {
        let mut buf: Vec<u16> = Vec::new();
        for s in [
            r"PCI\VEN_8086&DEV_1234\0",
            r"SWC\VID8086_DTTEXTCOMPONENT_01\4&1234&0",
            r"ROOT\OTHER\0",
        ] {
            buf.extend(s.encode_utf16());
            buf.push(0);
        }
        buf.push(0);
        assert_eq!(
            parse_dtt_ext_component_multi_sz(&buf),
            vec![r"SWC\VID8086_DTTEXTCOMPONENT_01\4&1234&0".to_string()]
        );
    }

    #[test]
    fn epo_override_lifecycle_apply_idempotent_stale_rollback_and_restore() {
        let root = std::env::temp_dir().join(format!(
            "preysense_epo_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let store_dir = root
            .join("DriverStore")
            .join("dtt_sw.inf_amd64_test")
            .join("configuration");
        let data_epo = root
            .join("DriverData")
            .join("Intel")
            .join("DTT")
            .join("configuration")
            .join("epo.config");
        fs::create_dir_all(&store_dir).unwrap();
        fs::create_dir_all(data_epo.parent().unwrap()).unwrap();

        let oem_path = store_dir.join("epo.config");
        fs::write(&oem_path, build_synthetic_epo(4500, 50)).unwrap();
        let external_bytes = build_synthetic_epo(4800, 30);
        fs::write(&data_epo, &external_bytes).unwrap();

        let state_arc = Arc::new(Mutex::new(None));
        let fail_next = Arc::new(Mutex::new(false));
        let restarts = Arc::new(Mutex::new(0usize));
        let svc = IntelEpoOverrideService::new(
            data_epo.clone(),
            root.join("DriverStore"),
            Box::new(MemStateStore(state_arc.clone())),
            Box::new(FakeDttCtrl {
                installed: true,
                epo_loaded: Some(true),
                fail_next: fail_next.clone(),
                restarts: restarts.clone(),
            }),
        );

        assert_eq!(svc.get_status(), IntelEpoOverrideStatus::Inactive);
        let apply1 = svc.apply(None);
        assert!(apply1.success, "{}", apply1.message);
        assert!(apply1.changed);
        assert!(apply1.services_restarted);
        assert_eq!(*restarts.lock().unwrap(), 1);
        assert_eq!(svc.get_status(), IntelEpoOverrideStatus::ActiveUpToDate);

        // Idempotent second apply.
        let apply2 = svc.apply(None);
        assert!(apply2.success);
        assert!(!apply2.changed);
        assert_eq!(*restarts.lock().unwrap(), 1);

        // Stale detection on DriverStore update.
        fs::write(&oem_path, build_synthetic_epo(5000, 40)).unwrap();
        assert_eq!(svc.get_status(), IntelEpoOverrideStatus::StaleDriverUpdated);

        // Restart failure rolls back file.
        let before = fs::read(&data_epo).unwrap();
        *fail_next.lock().unwrap() = true;
        let failed = svc.apply(None);
        assert!(!failed.success);
        assert_eq!(fs::read(&data_epo).unwrap(), before);

        // Restore brings back exact pre-existing external override bytes.
        let restored = svc.restore();
        assert!(restored.success, "{}", restored.message);
        assert_eq!(fs::read(&data_epo).unwrap(), external_bytes);
        assert!(state_arc.lock().unwrap().is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn service_image_path_resolves_configuration_epo_config() {
        assert_eq!(epo_config_path_from_service_image_path("   "), None);
        let parsed = epo_config_path_from_service_image_path(
            r#""%SystemRoot%\System32\DriverStore\FileRepository\dtt_custom.inf_amd64_1\ipf_uf.exe""#,
        )
        .expect("resolved epo.config path");
        assert!(
            parsed.ends_with(r"System32\DriverStore\FileRepository\dtt_custom.inf_amd64_1\configuration\epo.config"),
            "unexpected path: {}",
            parsed.display()
        );
        assert!(
            !parsed.to_string_lossy().contains('%'),
            "expected environment variable expansion: {}",
            parsed.display()
        );
    }

    #[test]
    fn non_elevated_arl_hx_with_apo_only_dtt_config_keeps_epo_available() {
        let Some(cpu_id) = IntelDttConfigCodec::get_current_platform_cpu_id() else {
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "preysense_epo_dtt_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let store_dir = root
            .join("DriverStore")
            .join("dtt_sw.inf_amd64_test")
            .join("configuration");
        let data_dir = root
            .join("DriverData")
            .join("Intel")
            .join("DTT")
            .join("configuration");
        fs::create_dir_all(&store_dir).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let epo_seg0 = r#"{"CommonConfiguration":{"WindowsOsSettings":{"Settings":[{"Name":"FrequencyCapCore","Guid":"75b0ae3f-bce0-45a7-8c89-c9611c25e101"}]}}}"#;
        let epo_seg1 = format!(
            r#"{{"ApplicableEnvironment":{{"PlatformCpuIds":["{cpu_id}"]}},"Configuration":{{"PPMSettings":{{"AC":[{{"P1":{{"FrequencyCapCore":5300}}}}]}}}}}}"#
        );
        fs::write(
            store_dir.join("epo.config"),
            IntelDttConfigCodec::encode_segments(&[epo_seg0.to_string(), epo_seg1]),
        )
        .unwrap();

        let dtt_apo_only = IntelDttConfigCodec::encode_segments(&[format!(
            r#"{{"ApplicableEnvironment":{{"PlatformCpuIds":["{cpu_id}"]}},"Configuration":{{"DefaultPolicies":[{{"APO":"3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD"}}]}}}}"#
        )]);
        fs::write(store_dir.join("dtt.config"), &dtt_apo_only).unwrap();

        let non_elevated_svc = IntelEpoOverrideService::new(
            data_dir.join("epo.config"),
            root.join("DriverStore"),
            Box::new(MemStateStore(Arc::new(Mutex::new(None)))),
            Box::new(FakeDttCtrl {
                installed: true,
                epo_loaded: None,
                fail_next: Arc::new(Mutex::new(false)),
                restarts: Arc::new(Mutex::new(0usize)),
            }),
        );
        assert_eq!(non_elevated_svc.get_status(), IntelEpoOverrideStatus::Inactive);
        assert!(non_elevated_svc.is_epo_stack_running());

        // When elevated inspection explicitly confirms WUDFHost did not load EPO, remain NotAvailable.
        let elevated_not_loaded = IntelEpoOverrideService::new(
            data_dir.join("epo.config"),
            root.join("DriverStore"),
            Box::new(MemStateStore(Arc::new(Mutex::new(None)))),
            Box::new(FakeDttCtrl {
                installed: true,
                epo_loaded: Some(false),
                fail_next: Arc::new(Mutex::new(false)),
                restarts: Arc::new(Mutex::new(0usize)),
            }),
        );
        assert_eq!(
            elevated_not_loaded.get_status(),
            IntelEpoOverrideStatus::NotAvailable
        );

        // Explicit DriverData dtt.config override omitting EPO disables EPO detection.
        fs::write(data_dir.join("dtt.config"), &dtt_apo_only).unwrap();
        assert_eq!(non_elevated_svc.get_status(), IntelEpoOverrideStatus::NotAvailable);

        let _ = fs::remove_dir_all(root);
    }
}
