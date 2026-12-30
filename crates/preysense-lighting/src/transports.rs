// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure lighting protocol encoders/decoders, capability parsing, transport gate,
//! `ModeKeyLighting`, `LightingDeviceInfo` target deduplication, and
//! `RecordingLightingSink` for hardware-free testing.
//!
//! Zero live hardware writes happen in this module.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use preysense_contracts::lighting::{LightingRgb, LightingSinkKind};
use preysense_contracts::traits::LightingTransportSink;

use crate::effects::{BuiltInEffect, LedCurve, rgb_format_hex, rgb_parse_hex};

// ── Shared Transport Gate ─────────────────────────────────────────────────────

/// Global mutex keeping `A2 -> A3` target selection atomic across ENEK and
/// descriptor-driven Acer KYD100 HID lighting controllers.
pub fn transport_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

// ── LightingSinkHelpers ───────────────────────────────────────────────────────

#[derive(Debug)]
pub struct LightingSinkHelpers;

impl LightingSinkHelpers {
    #[inline]
    pub const fn pack_bbggrr(c: LightingRgb) -> u32 {
        (c.r as u32) | ((c.g as u32) << 8) | ((c.b as u32) << 16)
    }

    #[inline]
    pub const fn pack_rrggbb(c: LightingRgb) -> u32 {
        ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)
    }

    pub const fn map_built_in_to_legacy_keyboard_mode(built_in: BuiltInEffect) -> u8 {
        match built_in {
            BuiltInEffect::Static => 0,
            BuiltInEffect::Breathing => 1,
            BuiltInEffect::Neon => 2,
            BuiltInEffect::Wave => 3,
            BuiltInEffect::Ripple => 4,
            BuiltInEffect::Spot => 5,
            BuiltInEffect::Snake => 6,
            BuiltInEffect::Star => 7,
            _ => 1,
        }
    }

    pub const fn map_built_in_to_acer_hid_mode(built_in: BuiltInEffect) -> u8 {
        match built_in {
            BuiltInEffect::Static => 2,
            BuiltInEffect::Breathing => 4,
            BuiltInEffect::Neon => 5,
            BuiltInEffect::Wave => 7,
            BuiltInEffect::Ripple => 8,
            BuiltInEffect::Spot => 9,
            BuiltInEffect::Snake => 10,
            BuiltInEffect::Star => 11,
            _ => 4,
        }
    }

    pub const fn map_built_in_to_cover_logo_mode(built_in: BuiltInEffect) -> u8 {
        match built_in {
            BuiltInEffect::Static => 1,
            BuiltInEffect::Breathing => 2,
            BuiltInEffect::Neon | BuiltInEffect::Wave => 3,
            _ => 1,
        }
    }

    pub fn to_hid_keyboard_speed(speed_percent: i32) -> u8 {
        ((speed_percent.max(1) as f64) / 10.0)
            .round()
            .clamp(1.0, 10.0) as u8
    }
}

// ── Acer EC Lighting Capabilities & Protocol ──────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcerEcLightingCapabilities {
    pub major: i32,
    pub minor: i32,
    pub keyboard: bool,
    pub lightbars: bool,
    pub keyboard_zone_count: usize,
}

impl AcerEcLightingCapabilities {
    /// Reads Acer SMBIOS type 172 formatted bytes from a raw SMBIOS table stream.
    pub fn from_smbios(tables: &[u8]) -> Option<Self> {
        let mut pos = 0usize;
        while pos + 4 <= tables.len() {
            let length = tables[pos + 1] as usize;
            if length < 4 || pos + length > tables.len() {
                return None;
            }
            if tables[pos] == preysense_defs::smbios_and_lighting::SMBIOS_TYPE {
                if length < 6 {
                    return None;
                }
                let entry = &tables[pos..pos + length];
                let (mut ec_kb, mut rgb_kb, mut bars) = (false, false, false);
                let mut zone_count = 0usize;
                let mut offset = 6usize;
                while offset + 3 <= entry.len() {
                    let value = u16::from_le_bytes([entry[offset + 1], entry[offset + 2]]) as usize;
                    match entry[offset] {
                        8 => {
                            ec_kb = matches!(value, 1 | 3 | 4);
                            zone_count = if ec_kb { value } else { 0 };
                        }
                        10 => rgb_kb = value == 2,
                        23 => bars = value == 1,
                        _ => {}
                    }
                    offset += 3;
                }
                let kb = ec_kb && rgb_kb;
                return Some(Self {
                    major: entry[4] as i32,
                    minor: entry[5] as i32,
                    keyboard: kb,
                    lightbars: bars,
                    keyboard_zone_count: if kb { zone_count } else { 0 },
                });
            }
            pos += length;
            while pos + 1 < tables.len() && (tables[pos] != 0 || tables[pos + 1] != 0) {
                pos += 1;
            }
            if pos + 1 >= tables.len() {
                return None;
            }
            pos += 2;
        }
        None
    }
}

/// Models explicitly excluded from RGB lighting controller discovery in
/// `AcerLightingService.exe` (`0x14000eca0`) even when SMBIOS Type 172 `0x0A == 2`.
pub const RGB_BLOCKLISTED_MODELS: &[&str] = &["ANV15-41", "ANV15-51"];

/// 2025/2026 models whose PredatorSense 5.2.109 UWP topology declares `DynamicLighting: true`,
/// requiring Windows 11 Dynamic Lighting (`AmbientLightingEnabled`) ownership checks.
pub const DYNAMIC_LIGHTING_MODELS: &[&str] =
    &["PH16-73", "PH18-73", "PH18-I71", "PH18-I72", "PT14-52T"];

fn contains_model_token(product_name: Option<&str>, tokens: &[&str]) -> bool {
    let Some(name) = product_name else {
        return false;
    };
    let upper = name.to_ascii_uppercase();
    tokens.iter().any(|token| {
        let mut search_from = 0usize;
        while let Some(rel) = upper[search_from..].find(token) {
            let start = search_from + rel;
            let end = start + token.len();
            let before_ok = start == 0 || !upper.as_bytes()[start - 1].is_ascii_alphanumeric();
            let after_ok = end == upper.len() || !upper.as_bytes()[end].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return true;
            }
            search_from = start + 1;
        }
        false
    })
}

/// Returns `true` when `product_name` matches a verified Windows 11 Dynamic Lighting model
/// (`PH16-73`, `PH18-73`, `PH18-I71`, `PH18-I72`, `PT14-52T`).
pub fn is_dynamic_lighting_model(product_name: Option<&str>) -> bool {
    contains_model_token(product_name, DYNAMIC_LIGHTING_MODELS)
}

/// Returns `true` when Windows 11 Dynamic Lighting owns lighting on `product_name`.
pub fn should_defer_to_windows_dynamic_lighting(
    product_name: Option<&str>,
    ambient_lighting_enabled: bool,
) -> bool {
    ambient_lighting_enabled && is_dynamic_lighting_model(product_name)
}

/// Pure packet builders recovered from Acer EC lighting controllers.
#[derive(Debug)]
pub struct AcerEcLightingProtocol;

impl AcerEcLightingProtocol {
    pub const LEGACY_LIGHTBAR_LED_COMMAND: u64 = 0xFFF5_0000_0000_0010;
    pub const LIGHTBAR_CAPABILITY_QUERY: u32 = 0x10;
    pub const CLUBMAN_PSEE_PHYSICAL_ADDRESS: u64 = 0xFE0B_0803;
    pub const CLUBMAN_PSEE_BIT_MASK: u8 = 0x10;
    pub const LIGHTBAR_COMMIT_ROUNDS: usize = 3;
    pub const LIGHTBAR_COMMIT_GAP_MS: u64 = 65;

    /// Returns `true` for Acer models blocklisted from RGB lighting controller discovery
    /// (`Nitro ANV15-41`, `Nitro ANV15-51`, matching `AcerLightingService.exe:0x14000eca0`).
    pub fn is_rgb_blocklisted_model(product_name: Option<&str>) -> bool {
        contains_model_token(product_name, RGB_BLOCKLISTED_MODELS)
    }

    pub fn requires_psee_ec_enable(
        product_name: Option<&str>,
        board_product: Option<&str>,
    ) -> bool {
        let mut model = product_name.unwrap_or("").trim();
        if model
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case("Predator "))
        {
            model = model[9..].trim_start();
        }
        let board = board_product.unwrap_or("").trim();
        if model.eq_ignore_ascii_case("PT314-51s") {
            return board.is_empty() || board.eq_ignore_ascii_case("Clubman_TLM");
        }
        model.is_empty() && board.eq_ignore_ascii_case("Clubman_TLM")
    }

    pub fn requires_logo_psee(product_name: Option<&str>, board_product: Option<&str>) -> bool {
        let model = product_name.unwrap_or("").to_ascii_uppercase();
        let board = board_product.unwrap_or("").trim();
        model.contains("PHN16-72") && board.eq_ignore_ascii_case("EQE_RTX")
    }

    pub fn uses_legacy_lightbar_state(product_name: Option<&str>) -> bool {
        let Some(name) = product_name else {
            return false;
        };
        let upper = name.to_ascii_uppercase();
        upper.contains("PH315-55") || upper.contains("PHN16-72")
    }

    pub fn is_base_logo_model(product_name: Option<&str>) -> bool {
        let Some(name) = product_name else {
            return false;
        };
        let upper = name.to_ascii_uppercase();
        upper.contains("PH16-72") || upper.contains("PH18-72")
    }

    pub fn create_logo_led_color_payload(
        red: u8,
        green: u8,
        blue: u8,
        brightness: u8,
        speed: u8,
        group: u8,
    ) -> u64 {
        let clamped_bri = brightness.min(100);
        (group as u64)
            | ((red as u64) << 8)
            | ((green as u64) << 16)
            | ((blue as u64) << 24)
            | ((clamped_bri as u64) << 32)
            | ((speed as u64) << 40)
    }

    pub fn create_logo_led_behavior_payload(behavior: u8, group: u8) -> u64 {
        (group as u64) | ((behavior as u64) << 16)
    }

    pub fn create_keyboard_mode(
        mode: u8,
        speed: u8,
        brightness: u8,
        direction: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> [u8; 16] {
        Self::create_mode(mode, speed, brightness, direction, red, green, blue, 1)
    }

    pub fn create_lightbar_mode(
        mode: u8,
        speed: u8,
        brightness: u8,
        direction: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> [u8; 16] {
        Self::create_mode(mode, speed, brightness, direction, red, green, blue, 2)
    }

    pub fn create_keyboard_brightness(brightness: u8) -> [u8; 16] {
        Self::create_keyboard_mode(0, 0, brightness, 0, 0, 0, 0)
    }

    pub fn create_lightbar_brightness(brightness: u8) -> [u8; 16] {
        Self::create_lightbar_mode(0, 0, brightness, 0, 0, 0, 0)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_mode(
        mode: u8,
        speed: u8,
        brightness: u8,
        direction: u8,
        red: u8,
        green: u8,
        blue: u8,
        target: u8,
    ) -> [u8; 16] {
        [
            mode, speed, brightness, 0, direction, red, green, blue, 3, target, 0, 0, 0, 0, 0, 0,
        ]
    }

    pub fn create_keyboard_zone_color(
        zero_based_zone: usize,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<u64, String> {
        if zero_based_zone > 3 {
            return Err(format!("zone index {zero_based_zone} out of range 0..=3"));
        }
        Ok((1u64 << zero_based_zone)
            | ((red as u64) << 8)
            | ((green as u64) << 16)
            | ((blue as u64) << 24))
    }

    pub fn create_lightbar_color(
        side_selector: i32,
        zero_based_led: usize,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<u64, String> {
        Self::side_index(side_selector)?;
        if zero_based_led > 7 {
            return Err(format!("LED index {zero_based_led} out of range 0..=7"));
        }
        Ok(((side_selector as u64) << 32)
            | (1u64 << (40 + zero_based_led))
            | ((red as u64) << 8)
            | ((green as u64) << 16)
            | ((blue as u64) << 24))
    }

    pub fn get_led_command_length(major: i32, minor: i32) -> Result<usize, String> {
        if major < 0 || minor < 0 {
            return Err("SMBIOS version must be non-negative".into());
        }
        Ok(if Self::is_291_or_later(major, minor) {
            16
        } else if major == 2 && minor >= 86 {
            12
        } else {
            8
        })
    }

    pub fn create_keyboard_led_mask(
        major: i32,
        minor: i32,
        rgb_colors: &[u32],
    ) -> Result<Vec<u8>, String> {
        if rgb_colors.len() > 4 {
            return Err("keyboard zone mask supports at most 4 zones".into());
        }
        let len = Self::get_led_command_length(major, minor)?;
        let mut packet = vec![0u8; len];
        packet[0] = 8;
        for (i, &c) in rgb_colors.iter().enumerate() {
            if c != 0 {
                packet[5] |= 1u8 << i;
            }
        }
        Ok(packet)
    }

    pub fn create_lightbar_led_mask(
        major: i32,
        minor: i32,
        side_selector: i32,
        rgb_colors: &[u32],
    ) -> Result<Vec<u8>, String> {
        let side = Self::side_index(side_selector)?;
        let len = Self::get_led_command_length(major, minor)?;
        let max_leds = if len == 16 { 8 } else { 4 };
        if rgb_colors.len() > max_leds {
            return Err(format!(
                "lightbar supports at most {max_leds} LEDs for packet len {len}"
            ));
        }
        let mut packet = vec![0u8; len];
        if len == 8 {
            packet.copy_from_slice(&Self::LEGACY_LIGHTBAR_LED_COMMAND.to_le_bytes());
            return Ok(packet);
        }
        packet[0] = 0x10;
        let fill_len = if len == 16 { 8 } else { 4 };
        packet[6..6 + fill_len].fill(0xFF);
        let mut mask = 0u16;
        for (i, &c) in rgb_colors.iter().enumerate() {
            if c != 0 {
                mask |= 1u16 << (2 * i);
            }
        }
        if len == 16 {
            let bytes = mask.to_le_bytes();
            packet[6 + side * 2] = bytes[0];
            packet[6 + side * 2 + 1] = bytes[1];
        } else {
            packet[6 + side] = mask as u8;
        }
        Ok(packet)
    }

    pub fn decode_lightbar_led_count(
        major: i32,
        minor: i32,
        side_selector: i32,
        gm_return: u8,
        gm_output: &[u8],
    ) -> Result<usize, String> {
        if major < 0 || minor < 0 {
            return Err("SMBIOS version must be non-negative".into());
        }
        let side = Self::side_index(side_selector)?;
        if gm_return != 0 {
            return Ok(0);
        }
        let extended = Self::is_291_or_later(major, minor);
        let width = if extended { 2 } else { 1 };
        let offset = 5 + side * width;
        if gm_output.len() < offset + width {
            return Err("Truncated GetGamingLED output".into());
        }
        let mask = if extended {
            u16::from_le_bytes([gm_output[offset], gm_output[offset + 1]]) as usize
        } else {
            gm_output[offset] as usize
        };
        let mut count = 0usize;
        for i in 0..(if extended { 8 } else { 4 }) {
            if ((mask >> (2 * i)) & 3) != 3 {
                count += 1;
            }
        }
        Ok(count)
    }

    const fn is_291_or_later(major: i32, minor: i32) -> bool {
        major > 2 || (major == 2 && minor >= 91)
    }

    fn side_index(selector: i32) -> Result<usize, String> {
        match selector {
            1 => Ok(0),
            2 => Ok(1),
            4 => Ok(2),
            8 => Ok(3),
            _ => Err("Use Front=1, Left=2, Right=4, or Rear=8".into()),
        }
    }
}

// ── Acer KYD100 HID Lighting Capabilities & Protocol ──────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcerHidLightingBaseInfo {
    pub target: u8,
    pub version: u8,
    pub maximum_speed: u8,
    pub led_count: usize,
    pub effect_mask: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcerHidLightingMode {
    pub value: u8,
    pub name: &'static str,
}

#[derive(Debug)]
pub struct AcerHidLightingCapabilities;

impl AcerHidLightingCapabilities {
    pub fn parse_attribute_report(report: &[u8]) -> BTreeSet<u8> {
        let mut targets = BTreeSet::new();
        if report.len() < 2 || report[0] != 0xA1 || (report[1] as usize) > report.len() - 2 {
            return targets;
        }
        for &target in &report[2..2 + report[1] as usize] {
            if matches!(
                target,
                0x20 | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x64 | 0x65 | 0x80 | 0x83 | 0x84
            ) {
                targets.insert(target);
            }
        }
        targets
    }
}

#[derive(Debug)]
pub struct AcerHidLightingProtocol;

impl AcerHidLightingProtocol {
    const REQUIRED_BASE_INFO_USAGES: &'static [u16] = &[0x34, 0x32, 0x35, 0x31];
    const ORDERED_BASE_INFO_USAGES: &'static [u16] = &[0x34, 0x32, 0x35, 0x33, 0x31];
    const ORDERED_UPDATE_USAGES: &'static [u16] = &[0x41, 0x43, 0x42, 0x44, 0x45, 0x46, 0x47, 0x48];
    const ALL_MODES: &'static [AcerHidLightingMode] = &[
        AcerHidLightingMode {
            value: 2,
            name: "Static",
        },
        AcerHidLightingMode {
            value: 4,
            name: "Breathing",
        },
        AcerHidLightingMode {
            value: 5,
            name: "Neon",
        },
        AcerHidLightingMode {
            value: 7,
            name: "Wave",
        },
        AcerHidLightingMode {
            value: 8,
            name: "Shifting",
        },
        AcerHidLightingMode {
            value: 9,
            name: "Zoom",
        },
        AcerHidLightingMode {
            value: 10,
            name: "Meteor",
        },
        AcerHidLightingMode {
            value: 11,
            name: "Twinkling",
        },
    ];

    pub const fn direction_flags(mode: u8, has_direction_field: bool) -> u32 {
        if !has_direction_field {
            return 0;
        }
        match mode {
            7 => 0x06,
            8 => 0x02,
            _ => 0,
        }
    }

    pub fn native_direction(value: i32) -> Result<u8, String> {
        match value {
            0 => Ok(2),
            1 => Ok(1),
            2 => Ok(3),
            3 => Ok(4),
            4 => Ok(5),
            5 => Ok(6),
            _ => Err(format!("invalid direction {value}")),
        }
    }

    pub const fn supports_animation_speed(
        target: u8,
        led_count: usize,
        maximum_speed: u8,
        mode: u8,
    ) -> bool {
        maximum_speed > 0
            && mode != 2
            && (led_count > 1 || matches!(target, 0x64 | 0x65) || !matches!(mode, 4 | 5))
    }

    pub fn get_modes(effect_mask: u32) -> Vec<AcerHidLightingMode> {
        Self::ALL_MODES
            .iter()
            .copied()
            .filter(|m| (effect_mask & (1u32 << (m.value - 1))) != 0)
            .collect()
    }

    /// Bakes brightness into RGB for Mode Key (`0x65`) / Turbo Key (`0x64`) Static mode.
    pub fn bake_static_brightness(
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> (u8, u8, u8, u8) {
        if brightness == 0 {
            return (0, 0, 0, 0);
        }
        let factor = (brightness as f32 / 100.0).clamp(0.0, 1.0);
        (
            (red as f32 * factor).round().clamp(0.0, 255.0) as u8,
            (green as f32 * factor).round().clamp(0.0, 255.0) as u8,
            (blue as f32 * factor).round().clamp(0.0, 255.0) as u8,
            100,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_update_report(
        report_length: usize,
        target: u8,
        mode: u8,
        speed: u8,
        direction: u8,
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
        zone: u16,
        field_widths: &HashMap<u16, usize>,
    ) -> Result<Vec<u8>, String> {
        if !(2..=4096).contains(&report_length) {
            return Err("report length out of range 2..=4096".into());
        }
        let mut report = vec![0u8; report_length];
        Self::write_update_report(
            &mut report,
            target,
            mode,
            speed,
            direction,
            brightness,
            red,
            green,
            blue,
            zone,
            field_widths,
        )?;
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_update_report(
        report: &mut [u8],
        target: u8,
        mode: u8,
        speed: u8,
        direction: u8,
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
        zone: u16,
        field_widths: &HashMap<u16, usize>,
    ) -> Result<(), String> {
        if !(2..=4096).contains(&report.len()) {
            return Err("report buffer length out of range 2..=4096".into());
        }
        report.fill(0);
        report[0] = 0xA4;
        report[1] = target;
        let mut offset = 2usize;
        for &usage in Self::ORDERED_UPDATE_USAGES {
            let Some(&width) = field_widths.get(&usage) else {
                continue;
            };
            if !(1..=4).contains(&width) || offset + width > report.len() {
                return Err("Invalid HID field widths or feature report length".into());
            }
            let value: u32 = match usage {
                0x41 => mode as u32,
                0x43 => brightness as u32,
                0x42 => speed as u32,
                0x44 => direction as u32,
                0x45 => red as u32,
                0x46 => green as u32,
                0x47 => blue as u32,
                _ => zone as u32,
            };
            if width < 4 && value >= (1u32 << (width * 8)) {
                return Err("Value exceeds HID descriptor field width".into());
            }
            for i in 0..width {
                report[offset] = (value >> (8 * i)) as u8;
                offset += 1;
            }
        }
        Ok(())
    }

    /// Returns `true` for KYD100 logo and hotkey targets (`0x64`, `0x65`, `0x80`, `0x83`, `0x84`)
    /// whose firmware may report `led_count == 0` and must be clamped to `max(1, reported)`
    /// (matching `AcerECLightbarController.dll`).
    pub const fn is_logo_or_hotkey_target(target: u8) -> bool {
        matches!(target, 0x64 | 0x65 | 0x80 | 0x83 | 0x84)
    }

    pub fn parse_base_info(
        report: &[u8],
        target: u8,
        field_widths: &HashMap<u16, usize>,
    ) -> Option<AcerHidLightingBaseInfo> {
        if report.len() < 2 || report[0] != 0xA3 || report[1] != target {
            return None;
        }
        for &req in Self::REQUIRED_BASE_INFO_USAGES {
            if !field_widths.contains_key(&req) {
                return None;
            }
        }
        let mut offset = 2usize;
        let (mut version, mut speed, mut count, mut effects) = (0u32, 0u32, 0u32, 0u32);
        for &usage in Self::ORDERED_BASE_INFO_USAGES {
            let Some(&width) = field_widths.get(&usage) else {
                continue;
            };
            if !(1..=4).contains(&width) || offset + width > report.len() {
                return None;
            }
            let mut value = 0u32;
            for i in 0..width {
                value |= (report[offset] as u32) << (8 * i);
                offset += 1;
            }
            match usage {
                0x34 => version = value,
                0x32 => speed = value,
                0x35 => count = value,
                0x31 => effects = value,
                _ => {}
            }
        }
        if version > 255 || speed > 255 || count > 16 {
            return None;
        }
        let led_count = if Self::is_logo_or_hotkey_target(target) {
            (count as usize).max(1)
        } else if count == 0 {
            return None;
        } else {
            count as usize
        };
        Some(AcerHidLightingBaseInfo {
            target,
            version: version as u8,
            maximum_speed: speed as u8,
            led_count,
            effect_mask: effects,
        })
    }
}

// ── Darfon USB Cover Logo, MilkyWay Lightbar & InfiniteRing Protocols ─────────

/// Auxiliary 2-LED Darfon USB lightbar variants on UsagePage `0xFF01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DarfonLightbarKind {
    /// MilkyWay Lightbar (`0D62:A00A, A01A, A54A, A56A`), addressed via target byte `0x05`.
    MilkyWay,
    /// InfiniteRing (`0D62:A20A, A21A, A55A`), addressed via target byte `0x00`.
    InfiniteRing,
}

impl DarfonLightbarKind {
    pub const fn target_byte(self) -> u8 {
        match self {
            Self::MilkyWay => DarfonCoverLogoProtocol::TARGET_MILKYWAY_LIGHTBAR,
            Self::InfiniteRing => DarfonCoverLogoProtocol::TARGET_INFINITE_RING,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MilkyWay => "MilkyWay Lightbar",
            Self::InfiniteRing => "InfiniteRing",
        }
    }

    pub const fn id_prefix(self) -> &'static str {
        match self {
            Self::MilkyWay => "usb-darfon-milkyway",
            Self::InfiniteRing => "usb-darfon-infinitering",
        }
    }

    pub const fn led_count(self) -> usize {
        2
    }
}

#[derive(Debug)]
pub struct DarfonCoverLogoProtocol;

impl DarfonCoverLogoProtocol {
    pub const VENDOR_ID: u16 = 0x0D62;
    pub const PRODUCT_ID: u16 = 0xBA51;
    pub const COVER_LOGO_PRODUCT_IDS: &'static [u16] = &[0xBA51, 0xA00A, 0xA01A, 0xA54A, 0xA56A];
    pub const MILKYWAY_PRODUCT_IDS: &'static [u16] = &[0xA00A, 0xA01A, 0xA54A, 0xA56A];
    pub const INFINITE_RING_PRODUCT_IDS: &'static [u16] = &[0xA20A, 0xA21A, 0xA55A];
    pub const USAGE_PAGE: u16 = 0xFF01;
    pub const FEATURE_REPORT_LENGTH: usize = 9;
    pub const SEGMENT_COUNT: usize = 3;

    pub const TARGET_LOGO: u8 = 0x00;
    pub const TARGET_MILKYWAY_LIGHTBAR: u8 = 0x05;
    pub const TARGET_INFINITE_RING: u8 = 0x00;

    pub const MODE_OFF: u8 = 0;
    pub const MODE_STATIC: u8 = 1;
    pub const MODE_BREATHING: u8 = 2;
    pub const MODE_WAVE: u8 = 3;
    pub const MODE_NEON: u8 = 5;

    pub const WIRE_MODE_OFF: u8 = 0x00;
    pub const WIRE_MODE_STATIC: u8 = 0x01;
    pub const WIRE_MODE_BREATHING: u8 = 0x02;
    pub const WIRE_MODE_WAVE: u8 = 0x03;
    pub const WIRE_MODE_SNAKE: u8 = 0x05;
    pub const WIRE_MODE_NEON: u8 = 0x08;
    pub const WIRE_MODE_SWIPING: u8 = 0x07;
    pub const WIRE_MODE_OPMODE: u8 = 0x22;
    pub const WIRE_MODE_LIGHTSHOW: u8 = 0xEE;
    pub const WIRE_MODE_DIRECT: u8 = 0xFF;

    pub const RANDOM_COLOR_FLAG: u8 = 0x08;
    pub const STATIC_REPORT_DELAY_MS: u64 = 50;
    pub const MODE_INTER_REPORT_DELAY_MS: u64 = 50;
    pub const OFF_INTER_REPORT_DELAY_MS: u64 = 15;

    pub const fn is_cover_logo_product(product_id: u16) -> bool {
        matches!(product_id, 0xBA51 | 0xA00A | 0xA01A | 0xA54A | 0xA56A)
    }

    pub const fn is_milkyway_product(product_id: u16) -> bool {
        matches!(product_id, 0xA00A | 0xA01A | 0xA54A | 0xA56A)
    }

    pub const fn is_infinite_ring_product(product_id: u16) -> bool {
        matches!(product_id, 0xA20A | 0xA21A | 0xA55A)
    }

    pub const fn lightbar_kind_for_product(product_id: u16) -> Option<DarfonLightbarKind> {
        if Self::is_milkyway_product(product_id) {
            Some(DarfonLightbarKind::MilkyWay)
        } else if Self::is_infinite_ring_product(product_id) {
            Some(DarfonLightbarKind::InfiniteRing)
        } else {
            None
        }
    }

    /// Maps logical Darfon cover logo mode ID to OEM `DarfonUSBController.dll` wire mode byte.
    /// Notably `MODE_NEON (5)` maps to wire byte `0x08` (not `0x05`, which is Snake).
    pub const fn wire_mode_id(mode: u8) -> Option<u8> {
        match mode {
            Self::MODE_OFF => Some(Self::WIRE_MODE_OFF),
            Self::MODE_STATIC => Some(Self::WIRE_MODE_STATIC),
            Self::MODE_BREATHING => Some(Self::WIRE_MODE_BREATHING),
            Self::MODE_WAVE => Some(Self::WIRE_MODE_WAVE),
            Self::MODE_NEON => Some(Self::WIRE_MODE_NEON),
            _ => None,
        }
    }

    /// Encodes speed `1..=5` into OEM Darfon wire byte `11 - 2 * speed` (`1 -> 9`, `3 -> 5`, `5 -> 1`).
    pub const fn encode_speed(speed: u8) -> u8 {
        let clamped = if speed < 1 {
            1
        } else if speed > 5 {
            5
        } else {
            speed
        };
        11 - 2 * clamped
    }

    /// Encodes zero-based direction into OEM Darfon wire byte `dir + 1`.
    pub const fn encode_direction(direction: u8) -> u8 {
        direction.saturating_add(1)
    }

    /// Encodes random-color flag (`0x08` when random colors enabled, else `0x00`).
    pub const fn encode_random_flag(random_colors: bool) -> u8 {
        if random_colors {
            Self::RANDOM_COLOR_FLAG
        } else {
            0x00
        }
    }

    /// OEM inter-report settle delay between `0x14` color report and `0x08` mode report
    /// (`15 ms` for `MODE_OFF`, `50 ms` for active hardware modes).
    pub const fn mode_inter_report_delay_ms(mode: u8) -> u64 {
        if mode == Self::MODE_OFF {
            Self::OFF_INTER_REPORT_DELAY_MS
        } else {
            Self::MODE_INTER_REPORT_DELAY_MS
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_checksummed_report(
        report: &mut [u8],
        b0: u8,
        b1: u8,
        b2: u8,
        b3: u8,
        b4: u8,
        b5: u8,
        b6: u8,
    ) -> Result<(), String> {
        if report.len() < Self::FEATURE_REPORT_LENGTH {
            return Err("Darfon feature report requires 9 bytes".into());
        }
        report[0] = 0x00;
        report[1] = b0;
        report[2] = b1;
        report[3] = b2;
        report[4] = b3;
        report[5] = b4;
        report[6] = b5;
        report[7] = b6;
        let sum = b0 as u32 + b1 as u32 + b2 as u32 + b3 as u32 + b4 as u32 + b5 as u32 + b6 as u32;
        report[8] = 0xFFu8.wrapping_sub((sum & 0xFF) as u8);
        Ok(())
    }

    pub fn write_brightness_report(report: &mut [u8], brightness: u8) -> Result<(), String> {
        Self::write_checksummed_report(
            report,
            0x08,
            0x01,
            0x01,
            0x05,
            brightness.min(100),
            0x01,
            0x00,
        )
    }

    pub fn write_segment_color_report(
        report: &mut [u8],
        one_based_segment: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<(), String> {
        if !(1..=Self::SEGMENT_COUNT as u8).contains(&one_based_segment) {
            return Err(format!("segment {one_based_segment} out of range 1..=3"));
        }
        Self::write_checksummed_report(
            report,
            0x14,
            0x01,
            one_based_segment,
            red,
            green,
            blue,
            0x03,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_mode_reports_with_params(
        mode: u8,
        brightness: u8,
        speed: u8,
        direction: u8,
        random_colors: bool,
        red: u8,
        green: u8,
        blue: u8,
        first: &mut [u8],
        second: &mut [u8],
    ) -> Result<(), String> {
        if mode == Self::MODE_STATIC {
            return Err("Darfon cover logo Static mode uses brightness + segment reports".into());
        }
        let wire_mode = Self::wire_mode_id(mode)
            .ok_or_else(|| format!("unsupported Darfon cover logo mode {mode}"))?;
        let clamped = if mode == Self::MODE_OFF {
            0
        } else {
            brightness.min(100)
        };
        let wire_speed = Self::encode_speed(speed);
        let wire_random = if mode == Self::MODE_OFF {
            0x00
        } else {
            Self::encode_random_flag(random_colors)
        };
        let wire_dir = Self::encode_direction(direction);
        let color_flag = if mode == Self::MODE_OFF { 0x00 } else { 0x02 };
        let (r, g, b) = if mode == Self::MODE_OFF || random_colors {
            (0, 0, 0)
        } else {
            (red, green, blue)
        };
        Self::write_checksummed_report(
            first,
            0x14,
            wire_mode,
            Self::TARGET_LOGO,
            r,
            g,
            b,
            color_flag,
        )?;
        Self::write_checksummed_report(
            second,
            0x08,
            Self::TARGET_LOGO,
            wire_mode,
            wire_speed,
            clamped,
            wire_random,
            wire_dir,
        )
    }

    pub fn write_mode_reports(
        mode: u8,
        brightness: u8,
        first: &mut [u8],
        second: &mut [u8],
    ) -> Result<(), String> {
        let clamped = brightness.min(100);
        match mode {
            Self::MODE_OFF => Self::write_mode_reports_with_params(
                Self::MODE_OFF,
                0,
                3,
                0,
                false,
                0,
                0,
                0,
                first,
                second,
            ),
            Self::MODE_WAVE => Self::write_mode_reports_with_params(
                Self::MODE_WAVE,
                clamped,
                3,
                3,
                true,
                0,
                0,
                0,
                first,
                second,
            ),
            Self::MODE_NEON => Self::write_mode_reports_with_params(
                Self::MODE_NEON,
                clamped,
                3,
                0,
                true,
                0,
                0,
                0,
                first,
                second,
            ),
            _ => Err(format!("unsupported Darfon cover logo mode {mode}")),
        }
    }
}

/// Pure packet builders for Darfon MilkyWay Lightbar (`target = 0x05`) and InfiniteRing (`target = 0x00`)
/// recovered from `DarfonUSBController.dll` (`1.0.2.4`).
#[derive(Debug)]
pub struct DarfonLightbarProtocol;

impl DarfonLightbarProtocol {
    pub const SEND_COLORS_STEP_DELAY_MS: u64 = 20;
    pub const SET_MODE_INTER_REPORT_DELAY_MS: u64 = 15;

    pub const MODE_OFF: u8 = 0x00;
    pub const MODE_STATIC: u8 = 0x01;
    pub const MODE_BREATHING: u8 = 0x02;
    pub const MODE_DAZZLING: u8 = 0x0A;
    pub const MODE_OPMODE: u8 = 0x22;
    pub const MODE_SNAKE: u8 = 0x57;
    pub const MODE_RIPPLE: u8 = 0x58;
    pub const MODE_RAINDROP: u8 = 0x59;
    pub const MODE_FIREBALL: u8 = 0x5B;
    pub const MODE_ROWWAVE: u8 = 0x5D;
    pub const MODE_RACING: u8 = 0x5E;
    pub const MODE_PINGPONG: u8 = 0x5F;
    pub const MODE_SWIPING: u8 = 0x61;
    pub const MODE_SPROUTING: u8 = 0x62;
    pub const MODE_DISCO: u8 = 0x63;
    pub const MODE_LIGHTSHOW: u8 = 0xEE;
    pub const MODE_DIRECT: u8 = 0xFF;

    pub const fn is_supported_mode(wire_mode: u8) -> bool {
        matches!(
            wire_mode,
            Self::MODE_OFF
                | Self::MODE_STATIC
                | Self::MODE_BREATHING
                | Self::MODE_DAZZLING
                | Self::MODE_OPMODE
                | Self::MODE_SNAKE
                | Self::MODE_RIPPLE
                | Self::MODE_RAINDROP
                | Self::MODE_FIREBALL
                | Self::MODE_ROWWAVE
                | Self::MODE_RACING
                | Self::MODE_PINGPONG
                | Self::MODE_SWIPING
                | Self::MODE_SPROUTING
                | Self::MODE_DISCO
                | Self::MODE_LIGHTSHOW
                | Self::MODE_DIRECT
        )
    }

    /// Builds the 4 checksummed feature reports for `AcerUSBLightBar::SendColors` / `AcerUSBInfiniteRing::SendColors`.
    /// Callers must sleep `20 ms` after report `[1]` and `20 ms` after report `[2]`.
    pub fn build_color_reports(
        kind: DarfonLightbarKind,
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> [[u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH]; 4] {
        let clamped = brightness.min(100);
        let (r, g, b) = if clamped == 0 {
            (0, 0, 0)
        } else {
            (red, green, blue)
        };
        let target = kind.target_byte();
        let mut reports = [[0u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH]; 4];
        let _ = DarfonCoverLogoProtocol::write_checksummed_report(
            &mut reports[0],
            0x08,
            0x02,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
        );
        let _ = DarfonCoverLogoProtocol::write_checksummed_report(
            &mut reports[1],
            0x08,
            0x00,
            0x01,
            0x05,
            clamped,
            0x01,
            0x00,
        );
        let _ = DarfonCoverLogoProtocol::write_checksummed_report(
            &mut reports[2],
            0x3A,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
        );
        let _ = DarfonCoverLogoProtocol::write_checksummed_report(
            &mut reports[3],
            0x14,
            0x00,
            target,
            r,
            g,
            b,
            0x00,
        );
        reports
    }

    /// Builds the 2 checksummed feature reports for `AcerUSBLightBar::SetMode` / `AcerUSBInfiniteRing::SetMode`.
    /// Callers must sleep `15 ms` between `first` and `second`.
    #[allow(clippy::too_many_arguments)]
    pub fn write_mode_reports(
        kind: DarfonLightbarKind,
        wire_mode: u8,
        brightness: u8,
        speed: u8,
        direction: u8,
        random_colors: bool,
        red: u8,
        green: u8,
        blue: u8,
        first: &mut [u8],
        second: &mut [u8],
    ) -> Result<(), String> {
        if !Self::is_supported_mode(wire_mode) {
            return Err(format!(
                "unsupported Darfon lightbar mode 0x{wire_mode:02X}"
            ));
        }
        let target = kind.target_byte();
        let clamped = if wire_mode == Self::MODE_OFF {
            0
        } else {
            brightness.min(100)
        };
        let wire_speed = DarfonCoverLogoProtocol::encode_speed(speed);
        let wire_random = if wire_mode == Self::MODE_OFF {
            0x00
        } else {
            DarfonCoverLogoProtocol::encode_random_flag(random_colors)
        };
        let wire_dir = DarfonCoverLogoProtocol::encode_direction(direction);
        let (r, g, b) = if wire_mode == Self::MODE_OFF || random_colors {
            (0, 0, 0)
        } else {
            (red, green, blue)
        };
        let flag = if wire_mode == Self::MODE_OFF {
            0x00
        } else {
            0x02
        };
        DarfonCoverLogoProtocol::write_checksummed_report(
            first, 0x14, wire_mode, target, r, g, b, flag,
        )?;
        DarfonCoverLogoProtocol::write_checksummed_report(
            second,
            0x08,
            target,
            wire_mode,
            wire_speed,
            clamped,
            wire_random,
            wire_dir,
        )
    }
}

// ── ENEK5130 Pure Protocol Encoder & Selection ────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnekCollectionCandidate {
    pub path: String,
    pub usage_page: u16,
    pub feature_report_byte_length: usize,
    pub has_report_a4: bool,
    pub advertised_targets: BTreeSet<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnekTargetSelection {
    pub keyboard: Option<EnekCollectionCandidate>,
    pub cover_logo: Option<EnekCollectionCandidate>,
}

#[derive(Debug)]
pub struct EnekRgbProtocol;

impl EnekRgbProtocol {
    pub const REPORT_ID: u8 = 0xA4;
    pub const ATTRIBUTE_REPORT_ID: u8 = 0xA1;
    pub const EXPECTED_USAGE_PAGE: u16 = 0xFF5A;
    pub const TARGET_KEYBOARD: u8 = 0x21;
    pub const TARGET_COVER_LOGO: u8 = 0x83;
    pub const REPORT_LENGTH: usize = 11;

    pub const EFFECT_STATIC: u8 = 0x02;
    pub const EFFECT_BREATHING: u8 = 0x04;
    pub const EFFECT_NEON: u8 = 0x05;
    pub const EFFECT_WAVE: u8 = 0x07;
    pub const EFFECT_SHIFTING: u8 = 0x08;
    pub const EFFECT_ZOOM: u8 = 0x09;
    pub const EFFECT_METEOR: u8 = 0x0A;
    pub const EFFECT_TWINKLING: u8 = 0x0B;

    pub const ZONE_MASKS: [u8; 4] = [0x01, 0x02, 0x04, 0x08];

    #[allow(clippy::too_many_arguments)]
    pub const fn encode_feature_report(
        target: u8,
        effect: u8,
        brightness: u8,
        speed: u8,
        direction: u8,
        r: u8,
        g: u8,
        b: u8,
        zone_mask: u8,
    ) -> [u8; Self::REPORT_LENGTH] {
        [
            Self::REPORT_ID,
            target,
            effect,
            brightness,
            speed,
            direction,
            r,
            g,
            b,
            zone_mask,
            0x00,
        ]
    }

    /// Encodes 4-zone static colors, collapsing uniform colors to a single `0x0F` report.
    pub fn encode_static_zones(colors: &[LightingRgb; 4], brightness: u8) -> Vec<[u8; 11]> {
        Self::static_zone_reports(colors, brightness).collect()
    }

    pub(crate) fn static_zone_reports(
        colors: &[LightingRgb; 4],
        brightness: u8,
    ) -> impl Iterator<Item = [u8; 11]> {
        let bri = brightness.min(100);
        let uniform = bri == 0 || colors.iter().all(|&c| c == colors[0]);
        colors
            .iter()
            .take(if uniform { 1 } else { 4 })
            .enumerate()
            .map(move |(i, &color)| {
                let c = if bri == 0 { LightingRgb::BLACK } else { color };
                Self::encode_feature_report(
                    Self::TARGET_KEYBOARD,
                    Self::EFFECT_STATIC,
                    bri,
                    0,
                    0,
                    c.r,
                    c.g,
                    c.b,
                    if uniform { 0x0F } else { Self::ZONE_MASKS[i] },
                )
            })
    }

    pub fn encode_dynamic_effect(
        mode: i32,
        color: LightingRgb,
        brightness: u8,
        speed: u8,
        direction: u8,
    ) -> Result<[u8; 11], String> {
        let bri = brightness.min(100);
        if bri == 0 {
            return Ok(Self::encode_feature_report(
                Self::TARGET_KEYBOARD,
                Self::EFFECT_STATIC,
                0,
                0,
                0,
                0,
                0,
                0,
                0x0F,
            ));
        }
        if mode == 0 {
            return Ok(Self::encode_feature_report(
                Self::TARGET_KEYBOARD,
                Self::EFFECT_STATIC,
                bri,
                0,
                0,
                color.r,
                color.g,
                color.b,
                0x0F,
            ));
        }
        if direction > 6 {
            return Err(format!("ENEK direction {direction} out of range 0..=6"));
        }
        let opcode = match mode {
            1 => Self::EFFECT_BREATHING,
            2 => Self::EFFECT_NEON,
            3 => Self::EFFECT_WAVE,
            4 => Self::EFFECT_SHIFTING,
            5 => Self::EFFECT_ZOOM,
            6 => Self::EFFECT_METEOR,
            7 => Self::EFFECT_TWINKLING,
            _ => Self::EFFECT_WAVE,
        };
        Ok(Self::encode_feature_report(
            Self::TARGET_KEYBOARD,
            opcode,
            bri,
            speed.clamp(1, 10),
            direction,
            color.r,
            color.g,
            color.b,
            0x0F,
        ))
    }

    pub fn encode_logo_lighting(
        mode: i32,
        color: LightingRgb,
        brightness: u8,
        speed: u8,
    ) -> [u8; 11] {
        let bri = brightness.min(100);
        if bri == 0 || mode == 0 {
            return Self::encode_feature_report(
                Self::TARGET_COVER_LOGO,
                0x01,
                0,
                0,
                0,
                0,
                0,
                0,
                0x01,
            );
        }
        let effect = match mode {
            2 => Self::EFFECT_BREATHING,
            3 => Self::EFFECT_NEON,
            _ => Self::EFFECT_STATIC,
        };
        Self::encode_feature_report(
            Self::TARGET_COVER_LOGO,
            effect,
            bri,
            speed.clamp(1, 5),
            0,
            color.r,
            color.g,
            color.b,
            0x01,
        )
    }

    pub fn is_target_supported(advertised_targets: &BTreeSet<u8>, target: u8) -> bool {
        advertised_targets.is_empty() || advertised_targets.contains(&target)
    }

    pub fn select_target_collections(
        candidates: &[EnekCollectionCandidate],
    ) -> EnekTargetSelection {
        let mut keyboard: Option<&EnekCollectionCandidate> = None;
        let mut logo: Option<&EnekCollectionCandidate> = None;
        let mut fallback_kb: Option<&EnekCollectionCandidate> = None;
        let mut fallback_logo: Option<&EnekCollectionCandidate> = None;

        for c in candidates {
            if c.usage_page != Self::EXPECTED_USAGE_PAGE
                || c.feature_report_byte_length != Self::REPORT_LENGTH
                || !c.has_report_a4
            {
                continue;
            }
            if c.advertised_targets.is_empty() {
                fallback_kb.get_or_insert(c);
                fallback_logo.get_or_insert(c);
                continue;
            }
            if keyboard.is_none() && c.advertised_targets.contains(&Self::TARGET_KEYBOARD) {
                keyboard = Some(c);
            }
            if logo.is_none() && c.advertised_targets.contains(&Self::TARGET_COVER_LOGO) {
                logo = Some(c);
            }
            if keyboard.is_some() && logo.is_some() {
                break;
            }
        }
        EnekTargetSelection {
            keyboard: keyboard.or(fallback_kb).cloned(),
            cover_logo: logo.or(fallback_logo).cloned(),
        }
    }

    pub fn detect_feature_reports(
        value_caps: &[u8],
        value_caps_count: usize,
        button_caps: &[u8],
        button_caps_count: usize,
    ) -> (bool, bool) {
        let (mut has_a1, mut has_a4) = (false, false);
        let scan = |bytes: &[u8], count: usize, a1: &mut bool, a4: &mut bool| {
            const CAP_SIZE: usize = 72;
            let max_entries = count.min(bytes.len() / CAP_SIZE);
            for i in 0..max_entries {
                let off = i * CAP_SIZE;
                if u16::from_le_bytes([bytes[off], bytes[off + 1]]) != Self::EXPECTED_USAGE_PAGE {
                    continue;
                }
                match bytes[off + 2] {
                    Self::ATTRIBUTE_REPORT_ID => *a1 = true,
                    Self::REPORT_ID => *a4 = true,
                    _ => {}
                }
            }
        };
        scan(value_caps, value_caps_count, &mut has_a1, &mut has_a4);
        scan(button_caps, button_caps_count, &mut has_a1, &mut has_a4);
        (has_a1, has_a4)
    }
}

// ── OEM USB Keyboard Protocol (Acer / Darfon / Sunrex) ────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OemUsbKeyboardFamily {
    Acer,
    Darfon,
    Sunrex,
}

impl OemUsbKeyboardFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Acer => "Acer",
            Self::Darfon => "Darfon",
            Self::Sunrex => "Sunrex",
        }
    }

    pub const fn payload_length(self) -> usize {
        match self {
            Self::Acer | Self::Darfon => 512,
            Self::Sunrex => 504,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OemUsbKey {
    pub index: i32,
    pub name: String,
    pub slot: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OemUsbHardwareMode {
    pub id: u8,
    pub name: String,
    pub flags: u32,
    pub speed_min: i32,
    pub speed_max: i32,
    pub brightness_min: i32,
    pub brightness_max: i32,
    pub default_speed: i32,
    pub default_brightness: i32,
    pub default_direction: i32,
    pub color_mode: i32,
}

impl OemUsbHardwareMode {
    pub const fn supports_speed(&self) -> bool {
        (self.flags & 1) != 0
    }
    pub const fn supports_direction(&self) -> bool {
        (self.flags & 0x0E) != 0
    }
    pub const fn supports_color(&self) -> bool {
        (self.flags & 0x40) != 0
    }
    pub const fn supports_random_colors(&self) -> bool {
        (self.flags & 0x80) != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OemUsbFeatureStep {
    pub report: Vec<u8>,
    pub delay_after_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OemUsbLightingTransfer {
    pub begin_feature_report: [u8; 9],
    pub body_write_reports: Vec<Vec<u8>>,
    pub commit_feature_report: [u8; 9],
    pub before_body_delay_ms: u32,
    pub between_writes_delay_ms: u32,
    pub before_commit_delay_ms: u32,
}

struct LayoutEntry {
    keys: Vec<OemUsbKey>,
    active_keys: Vec<OemUsbKey>,
    max_index: i32,
}

struct OemCatalog {
    layouts: HashMap<(OemUsbKeyboardFamily, u16), LayoutEntry>,
    modes: HashMap<OemUsbKeyboardFamily, Vec<OemUsbHardwareMode>>,
}

fn load_oem_catalog() -> &'static OemCatalog {
    static CATALOG: OnceLock<OemCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        use preysense_defs::oem_layouts;

        let read_keys = |table_idx: usize| -> Vec<OemUsbKey> {
            oem_layouts::KEY_TABLES[table_idx]
                .iter()
                .map(|k| OemUsbKey {
                    index: i32::from(k.index),
                    name: oem_layouts::KEY_NAMES[k.name_idx as usize].to_string(),
                    slot: i32::from(k.slot),
                })
                .collect()
        };
        let build_entry = |family: OemUsbKeyboardFamily, keys: Vec<OemUsbKey>| -> LayoutEntry {
            let length = family.payload_length() as i32;
            let max_index = keys.iter().map(|k| k.index).max().unwrap_or(-1);
            let active_keys = keys
                .iter()
                .filter(|k| {
                    k.slot >= 0
                        && k.slot * 4 + 3 < length
                        && !k.name.is_empty()
                        && k.name != "Unused"
                })
                .cloned()
                .collect();
            LayoutEntry {
                keys,
                active_keys,
                max_index,
            }
        };

        let mut layouts = HashMap::new();
        let acer_keys = read_keys(oem_layouts::ACER_TABLE_IDX);
        for pid in [0x0117, 0x011A, 0x0119] {
            layouts.insert(
                (OemUsbKeyboardFamily::Acer, pid),
                build_entry(OemUsbKeyboardFamily::Acer, acer_keys.clone()),
            );
        }
        let darfon_keys = read_keys(oem_layouts::DARFON_TABLE_IDX);
        layouts.insert(
            (OemUsbKeyboardFamily::Darfon, 0xBA51),
            build_entry(OemUsbKeyboardFamily::Darfon, darfon_keys),
        );
        for &(pid, table_idx) in oem_layouts::SUNREX_PIDS {
            layouts.insert(
                (OemUsbKeyboardFamily::Sunrex, pid),
                build_entry(OemUsbKeyboardFamily::Sunrex, read_keys(table_idx)),
            );
        }

        let map_modes = |items: &[oem_layouts::OemModeDef]| -> Vec<OemUsbHardwareMode> {
            items
                .iter()
                .map(|m| OemUsbHardwareMode {
                    id: m.id,
                    name: m.name.to_string(),
                    flags: m.flags,
                    speed_min: m.speed_min,
                    speed_max: m.speed_max,
                    brightness_min: m.brightness_min,
                    brightness_max: m.brightness_max,
                    default_speed: m.default_speed,
                    default_brightness: m.default_brightness,
                    default_direction: m.default_direction,
                    color_mode: m.color_mode,
                })
                .collect()
        };
        let mut modes = HashMap::new();
        modes.insert(OemUsbKeyboardFamily::Acer, map_modes(oem_layouts::ACER_MODES));
        modes.insert(
            OemUsbKeyboardFamily::Darfon,
            map_modes(oem_layouts::DARFON_MODES),
        );
        modes.insert(
            OemUsbKeyboardFamily::Sunrex,
            map_modes(oem_layouts::SUNREX_MODES),
        );

        OemCatalog { layouts, modes }
    })
}

#[derive(Debug)]
pub struct OemUsbLightingProtocol;

impl OemUsbLightingProtocol {
    pub const ORDINARY_WAVE_MODE_ID: u8 = 0x03;
    pub const ROW_WAVE_MODE_ID: u8 = 0x31;
    pub const PH1673_COLOR_CYCLE_MODE_ID: u8 = 0x08;
    pub const PH1673_SUNREX_PRODUCT_ID: u16 = 0x667B;
    const OEM_RANDOM_BREATHING_MODE_ID: u8 = 0x02;
    const PH1673_COLOR_CYCLE_RAW_SPEED: u8 = 9;
    pub const BEGIN_FEATURE_REPORT: [u8; 9] = [0, 0x12, 0, 0, 8, 0, 0, 0, 0xE5];

    pub fn apply_led_gamma(value: u8) -> u8 {
        LedCurve::apply_byte(value)
    }

    pub fn effect_key(name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "color cycle" => "neon".into(),
            "rain drop" => "raindrop".into(),
            _ => lower,
        }
    }

    pub fn is_known_product(family: OemUsbKeyboardFamily, product_id: u16) -> bool {
        load_oem_catalog()
            .layouts
            .contains_key(&(family, product_id))
    }

    fn layout_entry(
        family: OemUsbKeyboardFamily,
        product_id: u16,
    ) -> Result<&'static LayoutEntry, String> {
        load_oem_catalog()
            .layouts
            .get(&(family, product_id))
            .ok_or_else(|| {
                format!(
                    "No verified {} layout for product {product_id:04X}",
                    family.as_str()
                )
            })
    }

    pub fn get_keys(
        family: OemUsbKeyboardFamily,
        product_id: u16,
    ) -> Result<&'static [OemUsbKey], String> {
        Ok(&Self::layout_entry(family, product_id)?.active_keys)
    }

    pub fn get_supported_modes(
        family: OemUsbKeyboardFamily,
        product_id: u16,
    ) -> Result<&'static [OemUsbHardwareMode], String> {
        let _ = Self::layout_entry(family, product_id)?;
        Ok(load_oem_catalog()
            .modes
            .get(&family)
            .map(Vec::as_slice)
            .unwrap_or(&[]))
    }

    pub const fn uses_wave_to_row_wave_translation(
        family: OemUsbKeyboardFamily,
        product_id: u16,
    ) -> bool {
        matches!(family, OemUsbKeyboardFamily::Sunrex)
            && product_id == Self::PH1673_SUNREX_PRODUCT_ID
    }

    pub const fn resolve_wire_mode_id(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        logical_mode_id: u8,
    ) -> u8 {
        if Self::uses_wave_to_row_wave_translation(family, product_id) {
            match logical_mode_id {
                Self::ORDINARY_WAVE_MODE_ID => Self::ROW_WAVE_MODE_ID,
                Self::PH1673_COLOR_CYCLE_MODE_ID => Self::OEM_RANDOM_BREATHING_MODE_ID,
                _ => logical_mode_id,
            }
        } else {
            logical_mode_id
        }
    }

    pub const fn normalize_logical_mode_id(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        saved_mode_id: u8,
    ) -> u8 {
        if Self::uses_wave_to_row_wave_translation(family, product_id)
            && saved_mode_id == Self::ROW_WAVE_MODE_ID
        {
            Self::ORDINARY_WAVE_MODE_ID
        } else {
            saved_mode_id
        }
    }

    pub fn get_editor_modes(
        family: OemUsbKeyboardFamily,
        product_id: u16,
    ) -> Result<Vec<OemUsbHardwareMode>, String> {
        let catalog = Self::get_supported_modes(family, product_id)?;
        if !Self::uses_wave_to_row_wave_translation(family, product_id) {
            return Ok(catalog.to_vec());
        }
        let row_wave = catalog
            .iter()
            .find(|m| m.id == Self::ROW_WAVE_MODE_ID)
            .ok_or_else(|| "Sunrex ROWWAVE mode missing".to_string())?;
        let mut out = Vec::with_capacity(catalog.len().saturating_sub(1));
        for m in catalog {
            if m.id == Self::ROW_WAVE_MODE_ID {
                continue;
            }
            if m.id == Self::ORDINARY_WAVE_MODE_ID {
                out.push(OemUsbHardwareMode {
                    id: m.id,
                    name: m.name.clone(),
                    flags: row_wave.flags,
                    speed_min: row_wave.speed_min,
                    speed_max: row_wave.speed_max,
                    brightness_min: row_wave.brightness_min,
                    brightness_max: row_wave.brightness_max,
                    default_speed: row_wave.default_speed,
                    default_brightness: row_wave.default_brightness,
                    default_direction: 0,
                    color_mode: row_wave.color_mode,
                });
            } else if m.id == Self::PH1673_COLOR_CYCLE_MODE_ID {
                out.push(OemUsbHardwareMode {
                    name: "Color Cycle".into(),
                    flags: 0,
                    default_speed: Self::PH1673_COLOR_CYCLE_RAW_SPEED as i32,
                    default_direction: 0,
                    ..m.clone()
                });
            } else {
                out.push(m.clone());
            }
        }
        Ok(out)
    }

    pub fn map_brightness_percent(percent: u8) -> u8 {
        percent.min(100) / 2
    }

    pub fn build_initialization_report() -> [u8; 65] {
        let mut report = [0u8; 65];
        report[1] = 0x41;
        report[2] = 1;
        report
    }

    pub fn write_commit_feature_report(
        commit_value: u8,
        report: &mut [u8; 9],
    ) -> Result<(), String> {
        if commit_value > 50 {
            return Err(format!("commit value {commit_value} out of range 0..=50"));
        }
        report[0] = 0;
        report[1] = 8;
        report[2] = 2;
        report[3] = 0x33;
        report[4] = 5;
        report[5] = commit_value;
        report[6] = 8;
        report[7] = 1;
        report[8] = !0x4Bu8.wrapping_add(commit_value);
        Ok(())
    }

    pub fn build_static_frame(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        colors: &[LightingRgb],
    ) -> Result<Vec<u8>, String> {
        let mut frame = vec![0u8; family.payload_length()];
        Self::fill_static_frame(family, product_id, colors, &mut frame)?;
        Ok(frame)
    }

    pub fn fill_static_frame_packed_rgb(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        packed_rgb: &[u32],
        destination: &mut [u8],
    ) -> Result<usize, String> {
        let entry = Self::layout_entry(family, product_id)?;
        if packed_rgb.len() > (entry.max_index + 1).max(0) as usize {
            return Err("Color count exceeds the recovered keyboard layout".into());
        }
        let length = family.payload_length();
        if destination.len() < length {
            return Err("Destination buffer is too small".into());
        }
        let frame = &mut destination[..length];
        frame.fill(0);
        for key in &entry.keys {
            if key.index < 0
                || key.index as usize >= packed_rgb.len()
                || key.slot < 0
                || key.slot as usize * 4 + 3 >= length
                || key.name == "Unused"
            {
                continue;
            }
            let offset = key.slot as usize * 4;
            let packed = packed_rgb[key.index as usize];
            frame[offset + 1] = Self::apply_led_gamma(((packed >> 16) & 0xFF) as u8);
            frame[offset + 2] = Self::apply_led_gamma(((packed >> 8) & 0xFF) as u8);
            frame[offset + 3] = Self::apply_led_gamma((packed & 0xFF) as u8);
        }
        Ok(length)
    }

    pub fn fill_static_frame(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        colors: &[LightingRgb],
        destination: &mut [u8],
    ) -> Result<usize, String> {
        let entry = Self::layout_entry(family, product_id)?;
        if colors.len() > (entry.max_index + 1).max(0) as usize {
            return Err("Color count exceeds the recovered keyboard layout".into());
        }
        let length = family.payload_length();
        if destination.len() < length {
            return Err("Destination buffer is too small".into());
        }
        let frame = &mut destination[..length];
        frame.fill(0);
        for key in &entry.keys {
            if key.index < 0
                || key.index as usize >= colors.len()
                || key.slot < 0
                || key.slot as usize * 4 + 3 >= length
                || key.name == "Unused"
            {
                continue;
            }
            let offset = key.slot as usize * 4;
            let c = colors[key.index as usize];
            frame[offset + 1] = Self::apply_led_gamma(c.r);
            frame[offset + 2] = Self::apply_led_gamma(c.g);
            frame[offset + 3] = Self::apply_led_gamma(c.b);
        }
        Ok(length)
    }

    /// Completion-driven per-key USB frame pacing `(before_body_ms, between_writes_ms, before_commit_ms)`.
    /// Matches published PreySense v3.4.8.5 (`OemUsbLightingProtocol.cs:145`): zero artificial
    /// per-frame delays across Acer/Chicony, Darfon, and Sunrex so streaming runs at the
    /// engine's 60 FPS phase-locked cadence (one-time 2 ms init and 15 ms mode spacing remain).
    pub const fn frame_pacing_ms(_family: OemUsbKeyboardFamily) -> (u32, u32, u32) {
        (0, 0, 0)
    }

    pub fn build_transfer(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        colors: &[LightingRgb],
        commit_value: u8,
    ) -> Result<OemUsbLightingTransfer, String> {
        let frame = Self::build_static_frame(family, product_id, colors)?;
        let mut commit = [0u8; 9];
        Self::write_commit_feature_report(commit_value, &mut commit)?;
        let mut writes = Vec::with_capacity(8);
        let mut offset = 0usize;
        while offset < frame.len() {
            let count = 64.min(frame.len() - offset);
            let mut report = vec![0u8; count + 1];
            report[1..1 + count].copy_from_slice(&frame[offset..offset + count]);
            writes.push(report);
            offset += 64;
        }
        let (before_body_delay_ms, between_writes_delay_ms, before_commit_delay_ms) =
            Self::frame_pacing_ms(family);
        Ok(OemUsbLightingTransfer {
            begin_feature_report: Self::BEGIN_FEATURE_REPORT,
            body_write_reports: writes,
            commit_feature_report: commit,
            before_body_delay_ms,
            between_writes_delay_ms,
            before_commit_delay_ms,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_mode_transfer(
        family: OemUsbKeyboardFamily,
        product_id: u16,
        mode_id: u8,
        color: LightingRgb,
        brightness_percent: u8,
        mut speed: Option<u8>,
        mut direction: u8,
        mut random_colors: bool,
    ) -> Result<Vec<OemUsbFeatureStep>, String> {
        let wire_mode_id = Self::resolve_wire_mode_id(family, product_id, mode_id);
        let ph1673 = Self::uses_wave_to_row_wave_translation(family, product_id);
        if ph1673 && mode_id == 0 {
            return Err("PH16-73 OFF uses the direct per-key zero-brightness transfer".into());
        }
        if ph1673 && mode_id == Self::PH1673_COLOR_CYCLE_MODE_ID {
            speed = Some(Self::PH1673_COLOR_CYCLE_RAW_SPEED);
            direction = 0;
            random_colors = true;
        } else if wire_mode_id != mode_id {
            direction = 0;
            random_colors = false;
        }

        let mode = Self::get_supported_modes(family, product_id)?
            .iter()
            .find(|m| m.id == wire_mode_id)
            .ok_or_else(|| {
                format!(
                    "Mode {mode_id:02X} is not a verified {} effect",
                    family.as_str()
                )
            })?;
        let mut raw_speed = speed.unwrap_or(mode.default_speed as u8);
        if mode.supports_speed()
            && ((raw_speed as i32) < mode.speed_min || (raw_speed as i32) > mode.speed_max)
        {
            return Err(format!("speed {raw_speed} out of range"));
        }
        if !mode.supports_speed() {
            raw_speed = mode.default_speed as u8;
        }
        if direction > 7 || (!mode.supports_direction() && direction != 0) {
            return Err(format!("direction {direction} unsupported"));
        }
        if random_colors && !mode.supports_random_colors() {
            return Err("Mode has no recovered random-color capability".into());
        }

        let brightness = Self::map_brightness_percent(brightness_percent);
        let rgb = if mode.supports_color() && !random_colors {
            color
        } else {
            LightingRgb::BLACK
        };

        let cmd = |data: [u8; 7]| -> Vec<u8> {
            let mut report = vec![0u8; 9];
            report[1..8].copy_from_slice(&data);
            let sum: u32 = data.iter().map(|&b| b as u32).sum();
            report[8] = !(sum as u8);
            report
        };
        let step = |report: Vec<u8>, is_final: bool| OemUsbFeatureStep {
            report,
            delay_after_ms: if is_final { 0 } else { 15 },
        };
        let begin = || cmd([0xB1, 0, 0, 0, 0, 0, 0]);
        let reset = || cmd([8, 2, 0, 0, 0, 0, 0]);
        let rgb_cmd = || cmd([0x14, 0, 0, rgb.r, rgb.g, rgb.b, 0]);

        if mode_id == 0 {
            if family == OemUsbKeyboardFamily::Sunrex {
                return Ok(vec![step(cmd([8, 1, 0, 0, 0, 0, 0]), true)]);
            }
            let fam_byte = if family == OemUsbKeyboardFamily::Darfon {
                0
            } else {
                2
            };
            return Ok(vec![
                step(begin(), false),
                step(reset(), false),
                step(cmd([0x14, 0, 0, 0, 0, 0, 0]), false),
                step(cmd([8, fam_byte, 1, 1, 0, 1, 0]), true),
            ]);
        }

        let wire_speed = 10u8.wrapping_sub(raw_speed);
        if family == OemUsbKeyboardFamily::Sunrex {
            let wire_dir = if wire_mode_id == Self::ORDINARY_WAVE_MODE_ID {
                direction + 1
            } else {
                0
            };
            let mode_report = cmd([
                8,
                2,
                wire_mode_id,
                wire_speed,
                brightness,
                if random_colors { 0xE0 } else { 0 },
                wire_dir,
            ]);
            return Ok(vec![
                step(begin(), false),
                step(reset(), false),
                step(mode_report, false),
                step(rgb_cmd(), true),
            ]);
        }

        let fam_byte = if family == OemUsbKeyboardFamily::Darfon {
            0
        } else {
            2
        };
        let native_mode = cmd([
            8,
            fam_byte,
            wire_mode_id,
            wire_speed,
            brightness,
            1,
            direction + 1,
        ]);
        if family == OemUsbKeyboardFamily::Darfon {
            Ok(vec![
                step(begin(), false),
                step(reset(), false),
                step(rgb_cmd(), false),
                step(native_mode, true),
            ])
        } else {
            Ok(vec![
                step(begin(), false),
                step(rgb_cmd(), false),
                step(native_mode, true),
            ])
        }
    }
}

// ── ModeKeyLighting ───────────────────────────────────────────────────────────

/// Operating-mode-following color palette recovered from PHN16S-71 BIOS V1.26 EC firmware.
#[derive(Debug)]
pub struct ModeKeyLighting;

impl ModeKeyLighting {
    pub const FOLLOW_OPERATING_MODE: i32 = -2;
    pub const EC_MODE_TRANSITION_DELAY: Duration = Duration::from_millis(1550);

    pub const SLOTS: &'static [(u8, &'static str, &'static str)] = &[
        (0x06, "Eco", "#10FF10"),
        (0x00, "Quiet", "#A0FF90"),
        (0x01, "Balanced", "#00AEC7"),
        (0x04, "Performance", "#2E09D0"),
        (0x05, "Turbo", "#C700FF"),
    ];

    pub const fn is_follow_mode(mode: i32) -> bool {
        mode == Self::FOLLOW_OPERATING_MODE
    }

    pub fn key(power_mode: u8) -> String {
        format!("{power_mode:02X}")
    }

    pub fn default_hex(power_mode: u8) -> Option<&'static str> {
        Self::SLOTS
            .iter()
            .find(|&&(m, _, _)| m == power_mode)
            .map(|&(_, _, h)| h)
    }

    pub fn normalize_hex(hex: Option<&str>) -> String {
        match hex.and_then(rgb_parse_hex) {
            Some(rgb) => format!("#{}", rgb_format_hex(rgb)),
            None => "#00E5FF".into(),
        }
    }

    pub fn is_default(power_mode: u8, color_hex: &str) -> bool {
        Self::default_hex(power_mode)
            .is_some_and(|def| Self::normalize_hex(Some(color_hex)).eq_ignore_ascii_case(def))
    }

    pub fn only_custom_overrides(colors: &HashMap<String, String>) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for (k, v) in colors {
            if let Ok(mode) = u8::from_str_radix(k.trim(), 16)
                && Self::default_hex(mode).is_some()
                && !Self::is_default(mode, v)
            {
                out.insert(Self::key(mode), Self::normalize_hex(Some(v)));
            }
        }
        out
    }

    pub fn shared_color_for(colors: Option<&HashMap<String, String>>, power_mode: u8) -> String {
        let key = Self::key(power_mode);
        if let Some(map) = colors
            && let Some((_, val)) = map.iter().find(|(k, _)| k.eq_ignore_ascii_case(&key))
            && !val.trim().is_empty()
            && !Self::is_default(power_mode, val)
        {
            return Self::normalize_hex(Some(val));
        }
        Self::default_hex(power_mode)
            .unwrap_or("#00E5FF")
            .to_string()
    }

    pub fn get_zone_colors(
        power_mode: u8,
        shared_colors: Option<&HashMap<String, String>>,
    ) -> [String; 4] {
        let c = Self::shared_color_for(shared_colors, power_mode);
        [c.clone(), c.clone(), c.clone(), c]
    }
}

// ── Acer Lighting Service Pipe Protocol ───────────────────────────────────────

#[derive(Debug)]
pub struct AcerLightingPipeProtocol;

impl AcerLightingPipeProtocol {
    pub const PIPE_NAME: &'static str = "AcerLightingService_NamedPipe";
    pub const MAXIMUM_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

    pub fn encode_request(command: u16, arguments: &[&[u8]]) -> Result<Vec<u8>, String> {
        if arguments.len() > u8::MAX as usize {
            return Err("too many pipe arguments".into());
        }
        let total = arguments
            .iter()
            .fold(3usize, |acc, a| acc.saturating_add(4 + a.len()));
        if total > Self::MAXIMUM_MESSAGE_BYTES {
            return Err("pipe request exceeds maximum message size".into());
        }
        let mut msg = Vec::with_capacity(total);
        msg.extend_from_slice(&command.to_le_bytes());
        msg.push(arguments.len() as u8);
        for arg in arguments {
            msg.extend_from_slice(&(arg.len() as u32).to_le_bytes());
            msg.extend_from_slice(arg);
        }
        Ok(msg)
    }

    pub fn decode_response(message: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        if message.is_empty() || message.len() > Self::MAXIMUM_MESSAGE_BYTES {
            return Err("invalid Acer pipe response length".into());
        }
        let count = message[0] as usize;
        let mut args = Vec::with_capacity(count);
        let mut off = 1usize;
        for _ in 0..count {
            if message.len() - off < 4 {
                return Err("truncated Acer pipe response length".into());
            }
            let len = u32::from_le_bytes([
                message[off],
                message[off + 1],
                message[off + 2],
                message[off + 3],
            ]) as usize;
            off += 4;
            if len > message.len() - off {
                return Err("truncated Acer pipe response argument".into());
            }
            args.push(message[off..off + len].to_vec());
            off += len;
        }
        if off != message.len() {
            return Err("trailing Acer pipe response data".into());
        }
        Ok(args)
    }
}

// ── LightingDeviceInfo & Target Deduplication ─────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightingEditorKind {
    Generic,
    FourZoneKeyboard,
    PerKeyKeyboard,
    LightBar,
    CoverLogo,
    ModeKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightingLedInfo {
    pub index: i32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightingModeInfo {
    pub value: i32,
    pub name: String,
    pub supports_speed: bool,
    pub supports_color: bool,
    pub supports_random_colors: bool,
    pub speed_min: i32,
    pub speed_max: i32,
    pub direction_flags: u32,
    pub default_direction: i32,
}

impl LightingModeInfo {
    pub fn native_speed(percent: i32, min: i32, max: i32) -> i32 {
        if max > min {
            (min as f64
                + ((max as f64 - min as f64) * percent.clamp(0, 100) as f64 / 100.0).round())
                as i32
        } else {
            min
        }
    }

    pub fn directions_for_flags(flags: u32) -> Vec<(i32, &'static str)> {
        let mut out = Vec::new();
        if (flags & 2) != 0 {
            out.push((0, "Left"));
            out.push((1, "Right"));
        }
        if (flags & 4) != 0 {
            out.push((2, "Up"));
            out.push((3, "Down"));
        }
        if (flags & 8) != 0 {
            out.push((4, "Horizontal"));
            out.push((5, "Vertical"));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightingDeviceInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub leds: Vec<LightingLedInfo>,
    pub modes: Vec<LightingModeInfo>,
    pub details: String,
}

impl LightingDeviceInfo {
    pub fn is_base_logo(&self) -> bool {
        let kind_logo = self.kind.eq_ignore_ascii_case("Logo");
        let name_l = self.name.to_ascii_lowercase();
        (kind_logo || name_l.contains("logo"))
            && (name_l.contains("base") || name_l.contains("palmrest"))
    }

    pub fn is_cover_logo(&self) -> bool {
        let kind_logo = self.kind.eq_ignore_ascii_case("Logo");
        let name_l = self.name.to_ascii_lowercase();
        (kind_logo || name_l.contains("logo")) && !self.is_base_logo()
    }

    pub fn is_mode_key(&self) -> bool {
        self.kind.eq_ignore_ascii_case("Hotkey")
    }

    pub fn has_named_keys(&self) -> bool {
        self.kind.eq_ignore_ascii_case("Keyboard")
            && self
                .leds
                .iter()
                .filter(|l| {
                    l.name.len() == 1
                        && l.name
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic())
                })
                .count()
                >= 20
    }

    pub fn is_light_bar(&self) -> bool {
        let norm = |s: &str| s.to_ascii_lowercase().replace([' ', '-'], "");
        let k = norm(&self.kind);
        let n = norm(&self.name);
        k.contains("lightbar")
            || n.contains("lightbar")
            || k.contains("dynamicbar")
            || n.contains("dynamicbar")
            || k.contains("milkyway")
            || n.contains("milkyway")
            || k.contains("infinitering")
            || n.contains("infinitering")
    }

    pub fn editor_kind(&self) -> LightingEditorKind {
        if self.is_mode_key() {
            LightingEditorKind::ModeKey
        } else if self.is_cover_logo() || self.is_base_logo() {
            LightingEditorKind::CoverLogo
        } else if self.has_named_keys() {
            LightingEditorKind::PerKeyKeyboard
        } else if self.kind.eq_ignore_ascii_case("Keyboard") && matches!(self.leds.len(), 3 | 4) {
            LightingEditorKind::FourZoneKeyboard
        } else if self.is_light_bar() {
            LightingEditorKind::LightBar
        } else {
            LightingEditorKind::Generic
        }
    }

    pub fn is_numpad_key_name(name: &str) -> bool {
        let compact = name.replace(' ', "").to_ascii_uppercase();
        matches!(
            compact.as_str(),
            "NUMLOCK" | "NUMLK" | "NUMENT" | "NUMENTER"
        ) || compact.starts_with("NUM/")
            || compact.starts_with("NUM*")
            || compact.starts_with("NUM-")
            || compact.starts_with("NUM+")
            || compact.starts_with("NUM.")
            || compact.starts_with("NUMBERPAD")
            || (compact.starts_with("NUM")
                && compact.len() == 4
                && compact.as_bytes()[3].is_ascii_digit())
    }

    pub fn is_tenkeyless_model(model: Option<&str>) -> bool {
        const PREFIXES: &[&str] = &["PT314", "PT14", "PH14", "PHN14", "ANV14", "SFX14", "CN314"];
        let Some(model) = model else {
            return false;
        };
        let upper = model.to_ascii_uppercase();
        PREFIXES.iter().any(|p| {
            upper.find(p).is_some_and(|idx| {
                idx + p.len() == upper.len()
                    || !upper.as_bytes()[idx + p.len()].is_ascii_alphanumeric()
            })
        })
    }

    fn physical_target(&self) -> String {
        if self.kind.eq_ignore_ascii_case("Keyboard") {
            return "keyboard".into();
        }
        let compact = self.name.to_ascii_lowercase().replace([' ', '-'], "");
        if compact.contains("turbokey") || compact.contains("modekey") {
            return "turbo-key".into();
        }
        if self.is_light_bar() {
            let lower = self.name.to_ascii_lowercase();
            let compact_name = lower.replace([' ', '-'], "");
            if compact_name.contains("infinitering") {
                return "bar-infinitering".into();
            }
            if compact_name.contains("milkyway") {
                return "bar-milkyway".into();
            }
            for side in ["front", "left", "right", "rear"] {
                if lower.contains(side) {
                    return format!("bar-{side}");
                }
            }
            return "bar".into();
        }
        if self.name.to_ascii_lowercase().contains("logo") {
            return if self.name.to_ascii_lowercase().contains("base") {
                "logo-base".into()
            } else {
                "logo-cover".into()
            };
        }
        self.id.clone()
    }

    pub fn unique_targets(devices: Vec<LightingDeviceInfo>) -> Vec<LightingDeviceInfo> {
        let mut groups: HashMap<String, Vec<LightingDeviceInfo>> = HashMap::new();
        for d in devices {
            groups.entry(d.physical_target()).or_default().push(d);
        }
        let mut chosen: Vec<LightingDeviceInfo> = groups
            .into_values()
            .filter_map(|mut group| {
                group.sort_by(|a, b| {
                    let rank_transport = |id: &str| {
                        if id.starts_with("usb:") {
                            0
                        } else if id.starts_with("acer-hid-") {
                            1
                        } else if id.starts_with("acer-ec-") {
                            2
                        } else {
                            3
                        }
                    };
                    let non_static_bar = |d: &LightingDeviceInfo| {
                        if d.is_light_bar() {
                            d.modes
                                .iter()
                                .filter(|m| m.value >= 0 && !m.name.eq_ignore_ascii_case("Static"))
                                .count()
                        } else {
                            0
                        }
                    };
                    b.has_named_keys()
                        .cmp(&a.has_named_keys())
                        .then_with(|| non_static_bar(b).cmp(&non_static_bar(a)))
                        .then_with(|| rank_transport(&a.id).cmp(&rank_transport(&b.id)))
                        .then_with(|| b.id.ends_with("-65").cmp(&a.id.ends_with("-65")))
                        .then_with(|| b.modes.len().cmp(&a.modes.len()))
                        .then_with(|| a.id.cmp(&b.id))
                });
                group.into_iter().next()
            })
            .collect();
        chosen.sort_by(|a, b| {
            let order = |d: &LightingDeviceInfo| {
                if d.kind.eq_ignore_ascii_case("Keyboard") {
                    0
                } else if d.is_cover_logo() {
                    1
                } else if d.is_base_logo() {
                    2
                } else if d.is_light_bar() {
                    3
                } else if d.is_mode_key() {
                    4
                } else {
                    5
                }
            };
            order(a).cmp(&order(b)).then_with(|| a.id.cmp(&b.id))
        });
        chosen
    }
}

/// Builds standard EC mode lists matching `OemLightingController.BuildEcModes`.
pub fn build_ec_modes(is_keyboard: bool, led_count: usize) -> Vec<LightingModeInfo> {
    let mut modes = vec![LightingModeInfo {
        value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
        name: "Mode".into(),
        supports_speed: false,
        supports_color: true,
        supports_random_colors: false,
        speed_min: 1,
        speed_max: 9,
        direction_flags: 0,
        default_direction: 0,
    }];
    if led_count > 1 {
        modes.push(LightingModeInfo {
            value: -1,
            name: "Custom colors".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        });
    }
    if is_keyboard {
        let names = [
            "Static",
            "Breathing",
            "Neon",
            "Wave",
            "Ripple",
            "Zoom",
            "Snake",
            "Disco",
        ];
        for (value, name) in names.iter().enumerate() {
            modes.push(LightingModeInfo {
                value: value as i32,
                name: (*name).into(),
                supports_speed: value != 0,
                supports_color: matches!(value, 0 | 1 | 4 | 6),
                supports_random_colors: false,
                speed_min: 1,
                speed_max: 9,
                direction_flags: if value == 3 {
                    0x0E
                } else if value == 4 {
                    2
                } else {
                    0
                },
                default_direction: 0,
            });
        }
    } else {
        let names = [
            "Breathing",
            "Neon",
            "Rainbow",
            "Wave",
            "Ripple",
            "Scanner",
            "Strobe",
        ];
        for (i, name) in names.iter().enumerate() {
            modes.push(LightingModeInfo {
                value: (i + 1) as i32,
                name: (*name).into(),
                supports_speed: true,
                supports_color: !name.eq_ignore_ascii_case("Rainbow"),
                supports_random_colors: false,
                speed_min: 0,
                speed_max: 10,
                direction_flags: if matches!(i + 1, 4..=6) { 0x02 } else { 0 },
                default_direction: 1,
            });
        }
    }
    modes
}

// ── Recording Fake Sink for Unit Testing ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedSinkCall {
    Frame {
        cells: Vec<LightingRgb>,
        brightness: u8,
    },
    Static {
        colors: Vec<LightingRgb>,
        brightness: u8,
    },
    Hardware {
        mode_id: i32,
        color: LightingRgb,
        speed: u8,
        brightness: u8,
        direction: i32,
        random_colors: bool,
    },
}

/// Hardware-free recording sink implementing `preysense_contracts::traits::LightingTransportSink`.
#[derive(Debug)]
pub struct RecordingLightingSink {
    pub id: String,
    pub kind: LightingSinkKind,
    pub led_count: usize,
    pub max_fps: u32,
    pub supports_hw: bool,
    pub next_result: bool,
    pub calls: Vec<RecordedSinkCall>,
}

impl RecordingLightingSink {
    pub fn new(
        id: impl Into<String>,
        kind: LightingSinkKind,
        led_count: usize,
        max_fps: u32,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            led_count,
            max_fps,
            supports_hw: true,
            next_result: true,
            calls: Vec::new(),
        }
    }

    pub fn frame_calls(&self) -> usize {
        self.calls
            .iter()
            .filter(|c| matches!(c, RecordedSinkCall::Frame { .. }))
            .count()
    }

    pub fn static_calls(&self) -> usize {
        self.calls
            .iter()
            .filter(|c| matches!(c, RecordedSinkCall::Static { .. }))
            .count()
    }

    pub fn hardware_calls(&self) -> usize {
        self.calls
            .iter()
            .filter(|c| matches!(c, RecordedSinkCall::Hardware { .. }))
            .count()
    }
}

/// Shared handle wrapper so tests can inspect calls recorded after transferring a sink to the engine.
#[derive(Debug, Clone)]
pub struct SharedRecordingSink(pub std::sync::Arc<Mutex<RecordingLightingSink>>);

impl SharedRecordingSink {
    pub fn new(sink: RecordingLightingSink) -> Self {
        Self(std::sync::Arc::new(Mutex::new(sink)))
    }
}

impl LightingTransportSink for SharedRecordingSink {
    fn device_id(&self) -> &str {
        // Store immutable leaked-free IDs? We can avoid leaking by caching on a wrapper instead.
        // For tests, provide a tiny concrete struct below when a borrowed &str is needed.
        "shared-recording-sink"
    }
    fn kind(&self) -> LightingSinkKind {
        self.0.lock().expect("sink lock").kind
    }
    fn led_count(&self) -> usize {
        self.0.lock().expect("sink lock").led_count
    }
    fn max_target_fps(&self) -> u32 {
        self.0.lock().expect("sink lock").max_fps
    }
    fn supports_hardware_effects(&self) -> bool {
        self.0.lock().expect("sink lock").supports_hw
    }
    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        self.0
            .lock()
            .expect("sink lock")
            .apply_frame(frame_cells, brightness_percent)
    }
    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        self.0
            .lock()
            .expect("sink lock")
            .apply_static(led_colors, brightness_percent)
    }
    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        self.0.lock().expect("sink lock").apply_hardware_effect(
            mode_id,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

impl LightingTransportSink for RecordingLightingSink {
    fn device_id(&self) -> &str {
        &self.id
    }
    fn kind(&self) -> LightingSinkKind {
        self.kind
    }
    fn led_count(&self) -> usize {
        self.led_count
    }
    fn max_target_fps(&self) -> u32 {
        self.max_fps
    }
    fn supports_hardware_effects(&self) -> bool {
        self.supports_hw
    }
    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        self.calls.push(RecordedSinkCall::Frame {
            cells: frame_cells.to_vec(),
            brightness: brightness_percent,
        });
        self.next_result
    }
    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        self.calls.push(RecordedSinkCall::Static {
            colors: led_colors.to_vec(),
            brightness: brightness_percent,
        });
        self.next_result
    }
    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        self.calls.push(RecordedSinkCall::Hardware {
            mode_id,
            color,
            speed: speed_percent,
            brightness: brightness_percent,
            direction,
            random_colors,
        });
        self.next_result
    }
}

/// Named handle wrapper allowing multiple recording sinks with distinct IDs in one engine.
#[derive(Debug, Clone)]
pub struct NamedRecordingSink {
    id: String,
    pub inner: std::sync::Arc<Mutex<RecordingLightingSink>>,
}

impl NamedRecordingSink {
    pub fn new(
        id: impl Into<String>,
        kind: LightingSinkKind,
        led_count: usize,
        max_fps: u32,
    ) -> Self {
        let id = id.into();
        let inner = std::sync::Arc::new(Mutex::new(RecordingLightingSink::new(
            id.clone(),
            kind,
            led_count,
            max_fps,
        )));
        Self { id, inner }
    }
}

impl LightingTransportSink for NamedRecordingSink {
    fn device_id(&self) -> &str {
        &self.id
    }
    fn kind(&self) -> LightingSinkKind {
        self.inner.lock().expect("sink lock").kind
    }
    fn led_count(&self) -> usize {
        self.inner.lock().expect("sink lock").led_count
    }
    fn max_target_fps(&self) -> u32 {
        self.inner.lock().expect("sink lock").max_fps
    }
    fn supports_hardware_effects(&self) -> bool {
        self.inner.lock().expect("sink lock").supports_hw
    }
    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        self.inner
            .lock()
            .expect("sink lock")
            .apply_frame(frame_cells, brightness_percent)
    }
    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        self.inner
            .lock()
            .expect("sink lock")
            .apply_static(led_colors, brightness_percent)
    }
    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        self.inner.lock().expect("sink lock").apply_hardware_effect(
            mode_id,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

/// Unused helper guard checking `HashSet` isn't needed elsewhere.
#[allow(dead_code)]
fn _check_set() -> HashSet<u8> {
    HashSet::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darfon_cover_logo_neon_uses_wire_0x08_speed_random_and_direction_encoding() {
        assert_eq!(
            DarfonCoverLogoProtocol::wire_mode_id(DarfonCoverLogoProtocol::MODE_NEON),
            Some(0x08)
        );
        assert_eq!(
            DarfonCoverLogoProtocol::wire_mode_id(DarfonCoverLogoProtocol::MODE_WAVE),
            Some(0x03)
        );
        assert_eq!(
            DarfonCoverLogoProtocol::wire_mode_id(DarfonCoverLogoProtocol::MODE_OFF),
            Some(0x00)
        );
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(1), 9);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(2), 7);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(3), 5);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(4), 3);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(5), 1);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(0), 9);
        assert_eq!(DarfonCoverLogoProtocol::encode_speed(99), 1);
        assert_eq!(DarfonCoverLogoProtocol::encode_random_flag(true), 0x08);
        assert_eq!(DarfonCoverLogoProtocol::encode_random_flag(false), 0x00);
        assert_eq!(DarfonCoverLogoProtocol::encode_direction(0), 1);
        assert_eq!(DarfonCoverLogoProtocol::encode_direction(3), 4);
        assert_eq!(
            DarfonCoverLogoProtocol::mode_inter_report_delay_ms(DarfonCoverLogoProtocol::MODE_NEON),
            50
        );
        assert_eq!(
            DarfonCoverLogoProtocol::mode_inter_report_delay_ms(DarfonCoverLogoProtocol::MODE_WAVE),
            50
        );
        assert_eq!(
            DarfonCoverLogoProtocol::mode_inter_report_delay_ms(DarfonCoverLogoProtocol::MODE_OFF),
            15
        );

        let (mut first, mut second) = ([0u8; 9], [0u8; 9]);
        DarfonCoverLogoProtocol::write_mode_reports(
            DarfonCoverLogoProtocol::MODE_NEON,
            100,
            &mut first,
            &mut second,
        )
        .unwrap();
        assert_eq!(
            first,
            [0x00, 0x14, 0x08, 0x00, 0x00, 0x00, 0x00, 0x02, 0xE1]
        );
        assert_eq!(
            second,
            [0x00, 0x08, 0x00, 0x08, 0x05, 100, 0x08, 0x01, 0x7D]
        );

        DarfonCoverLogoProtocol::write_mode_reports_with_params(
            DarfonCoverLogoProtocol::MODE_NEON,
            80,
            5,
            2,
            true,
            0,
            0,
            0,
            &mut first,
            &mut second,
        )
        .unwrap();
        assert_eq!(second[1..8], [0x08, 0x00, 0x08, 0x01, 80, 0x08, 0x03]);

        DarfonCoverLogoProtocol::write_mode_reports(
            DarfonCoverLogoProtocol::MODE_OFF,
            100,
            &mut first,
            &mut second,
        )
        .unwrap();
        assert_eq!(first[1..8], [0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(second[1..8], [0x08, 0x00, 0x00, 0x05, 0x00, 0x00, 0x01]);
    }

    #[test]
    fn darfon_verified_milkyway_and_infinitering_pids_and_packets() {
        for pid in [0xBA51, 0xA00A, 0xA01A, 0xA54A, 0xA56A] {
            assert!(DarfonCoverLogoProtocol::is_cover_logo_product(pid));
        }
        for pid in [0xA00A, 0xA01A, 0xA54A, 0xA56A] {
            assert!(DarfonCoverLogoProtocol::is_milkyway_product(pid));
            assert_eq!(
                DarfonCoverLogoProtocol::lightbar_kind_for_product(pid),
                Some(DarfonLightbarKind::MilkyWay)
            );
        }
        assert!(!DarfonCoverLogoProtocol::is_milkyway_product(0xBA51));
        for pid in [0xA20A, 0xA21A, 0xA55A] {
            assert!(DarfonCoverLogoProtocol::is_infinite_ring_product(pid));
            assert!(!DarfonCoverLogoProtocol::is_cover_logo_product(pid));
            assert_eq!(
                DarfonCoverLogoProtocol::lightbar_kind_for_product(pid),
                Some(DarfonLightbarKind::InfiniteRing)
            );
        }

        let mw_colors = DarfonLightbarProtocol::build_color_reports(
            DarfonLightbarKind::MilkyWay,
            80,
            0x10,
            0x20,
            0x30,
        );
        assert_eq!(mw_colors[0], [0x00, 0x08, 0x02, 0, 0, 0, 0, 0, 0xF5]);
        assert_eq!(mw_colors[1][1..8], [0x08, 0x00, 0x01, 0x05, 80, 0x01, 0x00]);
        assert_eq!(mw_colors[2], [0x00, 0x3A, 0, 0, 0, 0, 0, 0, 0xC5]);
        assert_eq!(
            mw_colors[3][1..8],
            [0x14, 0x00, 0x05, 0x10, 0x20, 0x30, 0x00]
        );

        let ring_colors = DarfonLightbarProtocol::build_color_reports(
            DarfonLightbarKind::InfiniteRing,
            80,
            0x10,
            0x20,
            0x30,
        );
        assert_eq!(
            ring_colors[3][1..8],
            [0x14, 0x00, 0x00, 0x10, 0x20, 0x30, 0x00]
        );

        let (mut m1, mut m2) = ([0u8; 9], [0u8; 9]);
        DarfonLightbarProtocol::write_mode_reports(
            DarfonLightbarKind::MilkyWay,
            DarfonLightbarProtocol::MODE_ROWWAVE,
            90,
            4,
            1,
            true,
            0xAA,
            0xBB,
            0xCC,
            &mut m1,
            &mut m2,
        )
        .unwrap();
        assert_eq!(m1[1..8], [0x14, 0x5D, 0x05, 0x00, 0x00, 0x00, 0x02]);
        assert_eq!(m2[1..8], [0x08, 0x05, 0x5D, 0x03, 90, 0x08, 0x02]);

        DarfonLightbarProtocol::write_mode_reports(
            DarfonLightbarKind::InfiniteRing,
            DarfonLightbarProtocol::MODE_BREATHING,
            75,
            2,
            0,
            false,
            0xAA,
            0xBB,
            0xCC,
            &mut m1,
            &mut m2,
        )
        .unwrap();
        assert_eq!(m1[1..8], [0x14, 0x02, 0x00, 0xAA, 0xBB, 0xCC, 0x02]);
        assert_eq!(m2[1..8], [0x08, 0x00, 0x02, 0x07, 75, 0x00, 0x01]);
    }

    #[test]
    fn kyd100_parse_base_info_clamps_logo_and_hotkey_zero_count_to_one() {
        let mut widths = HashMap::new();
        widths.insert(0x34, 1);
        widths.insert(0x32, 1);
        widths.insert(0x35, 1);
        widths.insert(0x31, 4);

        for target in [0x64u8, 0x65, 0x80, 0x83, 0x84] {
            let parsed = AcerHidLightingProtocol::parse_base_info(
                &[0xA3, target, 1, 5, 0, 0x02, 0, 0, 0],
                target,
                &widths,
            )
            .expect("logo/hotkey target with reported count=0 must clamp to 1");
            assert_eq!(parsed.led_count, 1);
        }

        // Keyboard / lightbar targets still reject reported count == 0.
        for target in [0x20u8, 0x21, 0x22, 0x23, 0x24, 0x25] {
            assert!(
                AcerHidLightingProtocol::parse_base_info(
                    &[0xA3, target, 1, 5, 0, 0x02, 0, 0, 0],
                    target,
                    &widths,
                )
                .is_none()
            );
        }
    }

    #[test]
    fn oem_usb_frame_pacing_is_completion_driven_zero_for_all_families() {
        assert_eq!(
            OemUsbLightingProtocol::frame_pacing_ms(OemUsbKeyboardFamily::Acer),
            (0, 0, 0)
        );
        assert_eq!(
            OemUsbLightingProtocol::frame_pacing_ms(OemUsbKeyboardFamily::Sunrex),
            (0, 0, 0)
        );
        assert_eq!(
            OemUsbLightingProtocol::frame_pacing_ms(OemUsbKeyboardFamily::Darfon),
            (0, 0, 0)
        );

        let sunrex =
            OemUsbLightingProtocol::build_transfer(OemUsbKeyboardFamily::Sunrex, 0x667B, &[], 25)
                .unwrap();
        assert_eq!(sunrex.before_body_delay_ms, 0);
        assert_eq!(sunrex.between_writes_delay_ms, 0);
        assert_eq!(sunrex.before_commit_delay_ms, 0);
        assert_eq!(sunrex.body_write_reports.len(), 8);

        let darfon =
            OemUsbLightingProtocol::build_transfer(OemUsbKeyboardFamily::Darfon, 0xBA51, &[], 25)
                .unwrap();
        assert_eq!(darfon.before_body_delay_ms, 0);
        assert_eq!(darfon.between_writes_delay_ms, 0);
        assert_eq!(darfon.before_commit_delay_ms, 0);
    }

    #[test]
    fn rgb_blocklist_and_dynamic_lighting_model_predicates_preserve_psee_guards() {
        assert!(AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Nitro ANV15-41"
        )));
        assert!(AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Nitro ANV15-51"
        )));
        assert!(AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Acer Nitro V 15 ANV15-41"
        )));
        assert!(!AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Nitro ANV15-42"
        )));
        assert!(!AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Predator PHN16-72"
        )));
        assert!(!AcerEcLightingProtocol::is_rgb_blocklisted_model(Some(
            "Predator PT314-51s"
        )));
        assert!(!AcerEcLightingProtocol::is_rgb_blocklisted_model(None));

        // Existing PHN16-72 and PT314-51s PSEE/legacy guards stay intact.
        assert!(AcerEcLightingProtocol::requires_psee_ec_enable(
            Some("Predator PT314-51s"),
            Some("Clubman_TLM")
        ));
        assert!(AcerEcLightingProtocol::requires_logo_psee(
            Some("Predator PHN16-72"),
            Some("EQE_RTX")
        ));
        assert!(AcerEcLightingProtocol::uses_legacy_lightbar_state(Some(
            "Predator PHN16-72"
        )));

        // Windows 11 Dynamic Lighting model matching.
        for model in [
            "Predator PH16-73",
            "Predator PH18-73",
            "Predator PH18-I71",
            "Predator PH18-I72",
            "Predator Triton PT14-52T",
        ] {
            assert!(is_dynamic_lighting_model(Some(model)));
            assert!(should_defer_to_windows_dynamic_lighting(Some(model), true));
            assert!(!should_defer_to_windows_dynamic_lighting(
                Some(model),
                false
            ));
        }
        assert!(!is_dynamic_lighting_model(Some("Predator PH16-72")));
        assert!(!should_defer_to_windows_dynamic_lighting(
            Some("Predator PHN16S-71"),
            true
        ));
    }

    #[test]
    fn requires_psee_ec_enable_handles_multibyte_utf8_boundary() {
        assert!(!AcerEcLightingProtocol::requires_psee_ec_enable(
            Some("Predatoré"),
            None
        ));
        assert!(AcerEcLightingProtocol::requires_psee_ec_enable(
            Some("Predator PT314-51s"),
            Some("Clubman_TLM")
        ));
    }
}
