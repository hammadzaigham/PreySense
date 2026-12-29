//! Port of `ProfileManager.cs`, `GameModeSession.cs`, `HotkeyCodeTable.cs`,
//! `HotkeyCoordinator.cs`, and `AcerOperatingModeTiming.cs`.

use preysense_contracts::{ModeKeyBehavior, PowerMode, PowerSourceKind};

/// Canonical settle window after Acer `SetGamingMiscSetting(0x0B)` mode changes.
pub const OPERATING_MODE_TRANSITION_MS: u64 = 2000;

/// Default battery source-profile fallback (Eco = `0x06`).
pub const DEFAULT_BATTERY_SOURCE_MODE: PowerMode = PowerMode::Eco;

/// Hotkey scan / ACPI constants matching `HotkeyCodeTable.cs`.
pub const PREDATOR_SCAN_CODE: u32 = 0x75;
pub const MODE_KEY_SCAN_CODE: u32 = 0x85;
pub const COPILOT_SCAN_CODE: u32 = 0x6E;
pub const ACPI_MODE_KEY_CATEGORY: u8 = 0x07;
pub const ACPI_TURBO_KEY_ID: u8 = 0x04;
pub const ACPI_MODE_KEY_ID: u8 = 0x05;

pub const DEFAULT_MODE_COOLDOWN_MS: i64 = 350;
pub const DEFAULT_BRIGHTNESS_COOLDOWN_MS: i64 = 150;

pub const fn is_supported_mode(mode: u8) -> bool {
    matches!(mode, 0x00 | 0x01 | 0x04 | 0x05 | 0x06)
}

/// Parses Acer WMI `GetGamingMiscSetting(0x000A)` bitmask byte `((output >> 8) & 0xFF)`
/// into canonical cycling order: Eco -> Quiet -> Balanced -> Performance -> Turbo.
pub fn parse_supported_profiles_mask(mask: u8) -> Vec<PowerMode> {
    PowerMode::ALL
        .into_iter()
        .filter(|m| (mask & (1u8 << m.to_wmi_byte())) != 0)
        .collect()
}

/// True when `mode` is supported by firmware AND available on `power_source`.
/// Performance (`0x04`) and Turbo (`0x05`) require AC power.
pub fn is_mode_available_for_power_source(
    mode: PowerMode,
    power_source: PowerSourceKind,
    supported_modes: &[PowerMode],
) -> bool {
    if !supported_modes.contains(&mode) {
        return false;
    }
    !(power_source == PowerSourceKind::Battery && mode.requires_ac())
}

/// Filters firmware-supported modes to those currently available on `power_source`,
/// preserving canonical order (`Eco -> Quiet -> Balanced -> Performance -> Turbo`).
pub fn get_available_modes(
    supported_modes: &[PowerMode],
    power_source: PowerSourceKind,
) -> Vec<PowerMode> {
    if supported_modes.is_empty() {
        return Vec::new();
    }
    PowerMode::ALL
        .into_iter()
        .filter(|&m| is_mode_available_for_power_source(m, power_source, supported_modes))
        .collect()
}

/// Cycles to the next available mode in canonical order, skipping unavailable modes.
pub fn cycle_mode(current: PowerMode, available_modes: &[PowerMode]) -> PowerMode {
    if available_modes.is_empty() {
        return current;
    }
    if let Some(idx) = available_modes.iter().position(|&m| m == current) {
        available_modes[(idx + 1) % available_modes.len()]
    } else if available_modes.contains(&PowerMode::Balanced) {
        PowerMode::Balanced
    } else {
        available_modes[0]
    }
}

pub const fn mode_key_toggle_target(behavior: ModeKeyBehavior) -> Option<PowerMode> {
    match behavior {
        ModeKeyBehavior::ToggleTurbo => Some(PowerMode::Turbo),
        ModeKeyBehavior::TogglePerformance => Some(PowerMode::Performance),
        ModeKeyBehavior::Cycle => None,
    }
}

/// Resolves the next mode triggered by the physical Mode/Turbo key, maintaining
/// previous-mode memory for toggle behaviors.
pub fn resolve_mode_key_target(
    current_mode: PowerMode,
    available_modes: &[PowerMode],
    behavior: ModeKeyBehavior,
    previous_mode: &mut Option<PowerMode>,
) -> PowerMode {
    let Some(target) = mode_key_toggle_target(behavior) else {
        *previous_mode = None;
        return cycle_mode(current_mode, available_modes);
    };
    if current_mode != target {
        if !available_modes.contains(&target) {
            return current_mode;
        }
        *previous_mode = available_modes
            .contains(&current_mode)
            .then_some(current_mode);
        return target;
    }
    let restore = previous_mode.take();
    if let Some(prev) = restore
        && prev != target
        && available_modes.contains(&prev)
    {
        return prev;
    }
    if available_modes.contains(&PowerMode::Balanced) {
        return PowerMode::Balanced;
    }
    available_modes
        .iter()
        .copied()
        .find(|&m| m != target)
        .unwrap_or(current_mode)
}

/// Resolves a runtime fallback mode when a requested mode is unsupported or unavailable on battery,
/// without mutating persisted configuration.
pub fn resolve_fallback_mode(
    requested: PowerMode,
    supported_modes: &[PowerMode],
    power_source: PowerSourceKind,
) -> PowerMode {
    let available = get_available_modes(supported_modes, power_source);
    if available.contains(&requested) {
        return requested;
    }
    if available.is_empty() {
        return if supported_modes.contains(&PowerMode::Balanced) {
            PowerMode::Balanced
        } else {
            supported_modes
                .first()
                .copied()
                .unwrap_or(PowerMode::Balanced)
        };
    }
    if power_source == PowerSourceKind::Battery {
        if available.contains(&PowerMode::Eco) {
            return PowerMode::Eco;
        }
        if available.contains(&PowerMode::Quiet) {
            return PowerMode::Quiet;
        }
    }
    if available.contains(&PowerMode::Balanced) {
        PowerMode::Balanced
    } else if available.contains(&PowerMode::Quiet) {
        PowerMode::Quiet
    } else if available.contains(&PowerMode::Eco) {
        PowerMode::Eco
    } else {
        available[0]
    }
}

pub const fn mode_to_profile_name(mode: PowerMode) -> &'static str {
    mode.config_key()
}

pub const fn source_profile_index(mode: PowerMode) -> usize {
    match mode {
        PowerMode::Eco => 0,
        PowerMode::Quiet => 1,
        PowerMode::Balanced => 2,
        PowerMode::Performance => 3,
        PowerMode::Turbo => 4,
    }
}

pub const fn source_profile_mode(index: usize) -> Option<PowerMode> {
    if index < PowerMode::ALL.len() {
        Some(PowerMode::ALL[index])
    } else {
        None
    }
}

pub const fn battery_source_profile_index_or_default(index: isize) -> usize {
    if index >= 0 && (index as usize) < PowerMode::ALL.len() {
        index as usize
    } else {
        source_profile_index(DEFAULT_BATTERY_SOURCE_MODE)
    }
}

pub const fn battery_source_profile_mode_or_default(index: isize) -> PowerMode {
    PowerMode::ALL[battery_source_profile_index_or_default(index)]
}

/// Preserves the pre-game mode while respecting later manual or power-source changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameModeSession {
    before: Option<PowerMode>,
    applied: Option<PowerMode>,
}

impl GameModeSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&mut self, current_mode: PowerMode, game_mode: PowerMode) {
        if self.before.is_none() {
            self.before = Some(current_mode);
        }
        self.applied = Some(game_mode);
    }

    pub fn end(&mut self, current_mode: PowerMode) -> Option<PowerMode> {
        let restore = self.restore_mode(current_mode);
        self.before = None;
        self.applied = None;
        restore
    }

    pub fn restore_mode(&self, current_mode: PowerMode) -> Option<PowerMode> {
        if self.applied == Some(current_mode) {
            self.before
        } else {
            None
        }
    }
}

/// Brightness down codes mirrored from `HotkeyCodeTable.cs`.
pub const fn is_brightness_down_code(code: u32) -> bool {
    matches!(
        code,
        0x11 | 0x1A | 0x44 | 0x57 | 0x78 | 0x7A | 0x7D | 0x8B | 0xC5
    )
}

/// Brightness up codes mirrored from `HotkeyCodeTable.cs`.
pub const fn is_brightness_up_code(code: u32) -> bool {
    matches!(
        code,
        0x12 | 0x1B | 0x45 | 0x58 | 0x07 | 0x79 | 0x7C | 0x8C | 0xC4
    )
}

pub const fn is_known_brightness_scan_code(scan_code: u32) -> bool {
    matches!(scan_code, 0x02 | 0x84)
        || is_brightness_down_code(scan_code)
        || is_brightness_up_code(scan_code)
}

pub const fn is_chassis_mode_scan_code(scan_code: u32) -> bool {
    scan_code != COPILOT_SCAN_CODE
        && scan_code != PREDATOR_SCAN_CODE
        && !is_known_brightness_scan_code(scan_code)
        && matches!(scan_code, MODE_KEY_SCAN_CODE | 0x6A | 0x6B | 0x7E)
}

const fn is_acpi_brightness_code(code: u32) -> bool {
    code != 0x07
        && (matches!(code, 0x02 | 0x84)
            || is_brightness_down_code(code)
            || is_brightness_up_code(code))
}

pub const fn is_acpi_brightness_event(category: u8, sub_event_id: u8, param: u16) -> bool {
    if is_acpi_brightness_code(sub_event_id as u32) {
        return true;
    }
    if category == 0x01
        && matches!(
            sub_event_id,
            0x11 | 0x12 | 0x02 | 0x1A | 0x1B | 0x44 | 0x45 | 0x57 | 0x58
        )
    {
        return true;
    }
    is_acpi_brightness_code(param as u32)
}

pub const fn is_acpi_mode_key_event(category: u8, sub_event_id: u8, param: u16) -> bool {
    if is_acpi_brightness_event(category, sub_event_id, param) {
        return false;
    }
    if category == ACPI_MODE_KEY_CATEGORY
        && (matches!(sub_event_id, ACPI_MODE_KEY_ID | ACPI_TURBO_KEY_ID)
            || param == ACPI_MODE_KEY_ID as u16)
    {
        return true;
    }
    if category == ACPI_MODE_KEY_CATEGORY && sub_event_id == 0 && param == 0 {
        return true;
    }
    if category == ACPI_MODE_KEY_ID && sub_event_id <= 1 {
        return true;
    }
    if sub_event_id == ACPI_MODE_KEY_ID && matches!(category, 0 | 1) {
        return true;
    }
    category == 0x03 && (sub_event_id == 0x01 || param == ACPI_MODE_KEY_CATEGORY as u16)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyTransportSource {
    KeyboardHook,
    Hid,
    AcpiWmi,
}

/// Cross-transport hotkey cooldown coordinator matching `HotkeyCoordinator.cs`.
#[derive(Debug)]
pub struct HotkeyCoordinator {
    mode_cooldown_ms: i64,
    brightness_cooldown_ms: i64,
    last_mode_tick_ms: Option<i64>,
    last_brightness_tick_ms: Option<i64>,
    last_brightness_delta: i32,
}

impl Default for HotkeyCoordinator {
    fn default() -> Self {
        Self::new(DEFAULT_MODE_COOLDOWN_MS, DEFAULT_BRIGHTNESS_COOLDOWN_MS)
    }
}

impl HotkeyCoordinator {
    pub fn new(mode_cooldown_ms: i64, brightness_cooldown_ms: i64) -> Self {
        Self {
            mode_cooldown_ms: mode_cooldown_ms.max(0),
            brightness_cooldown_ms: brightness_cooldown_ms.max(0),
            last_mode_tick_ms: None,
            last_brightness_tick_ms: None,
            last_brightness_delta: 0,
        }
    }

    pub fn try_accept_mode_key(&mut self, _source: HotkeyTransportSource, now_ms: i64) -> bool {
        if let Some(last) = self.last_mode_tick_ms
            && now_ms >= last
            && now_ms - last < self.mode_cooldown_ms
        {
            return false;
        }
        self.last_mode_tick_ms = Some(now_ms);
        true
    }

    pub fn try_accept_brightness(
        &mut self,
        _source: HotkeyTransportSource,
        delta: i32,
        now_ms: i64,
    ) -> bool {
        if let Some(last) = self.last_brightness_tick_ms
            && self.last_brightness_delta == delta
            && now_ms >= last
            && now_ms - last < self.brightness_cooldown_ms
        {
            return false;
        }
        self.last_brightness_tick_ms = Some(now_ms);
        self.last_brightness_delta = delta;
        true
    }

    pub fn reset(&mut self) {
        self.last_mode_tick_ms = None;
        self.last_brightness_tick_ms = None;
        self.last_brightness_delta = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mask_and_power_source_availability_match_oracle() {
        // Eco(6)=64, Quiet(0)=1, Balanced(1)=2, Perf(4)=16, Turbo(5)=32 -> mask 0x73
        let all = parse_supported_profiles_mask(0b0111_0011);
        assert_eq!(all, PowerMode::ALL);

        assert_eq!(
            get_available_modes(&all, PowerSourceKind::Ac),
            PowerMode::ALL
        );
        assert_eq!(
            get_available_modes(&all, PowerSourceKind::Battery),
            vec![PowerMode::Eco, PowerMode::Quiet, PowerMode::Balanced]
        );

        let three_mode = vec![
            PowerMode::Quiet,
            PowerMode::Balanced,
            PowerMode::Performance,
        ];
        assert_eq!(
            get_available_modes(&three_mode, PowerSourceKind::Battery),
            vec![PowerMode::Quiet, PowerMode::Balanced]
        );
    }

    #[test]
    fn cycling_toggle_and_battery_fallback() {
        let ac = PowerMode::ALL;
        assert_eq!(cycle_mode(PowerMode::Eco, &ac), PowerMode::Quiet);
        assert_eq!(cycle_mode(PowerMode::Turbo, &ac), PowerMode::Eco);

        let mut prev = None;
        assert_eq!(
            resolve_mode_key_target(
                PowerMode::Quiet,
                &ac,
                ModeKeyBehavior::ToggleTurbo,
                &mut prev
            ),
            PowerMode::Turbo
        );
        assert_eq!(prev, Some(PowerMode::Quiet));
        assert_eq!(
            resolve_mode_key_target(
                PowerMode::Turbo,
                &ac,
                ModeKeyBehavior::ToggleTurbo,
                &mut prev
            ),
            PowerMode::Quiet
        );
        assert_eq!(prev, None);

        assert_eq!(
            resolve_fallback_mode(PowerMode::Turbo, &ac, PowerSourceKind::Battery),
            PowerMode::Eco
        );
        assert_eq!(
            resolve_fallback_mode(
                PowerMode::Performance,
                &[
                    PowerMode::Quiet,
                    PowerMode::Balanced,
                    PowerMode::Performance
                ],
                PowerSourceKind::Battery
            ),
            PowerMode::Quiet
        );
        assert_eq!(battery_source_profile_mode_or_default(-1), PowerMode::Eco);
    }

    #[test]
    fn game_mode_session_respects_manual_override() {
        let mut session = GameModeSession::new();
        session.begin(PowerMode::Balanced, PowerMode::Turbo);
        assert_eq!(
            session.restore_mode(PowerMode::Turbo),
            Some(PowerMode::Balanced)
        );
        assert_eq!(session.restore_mode(PowerMode::Quiet), None);
        assert_eq!(session.end(PowerMode::Quiet), None);
    }

    #[test]
    fn hotkey_codes_and_cooldown_coordinator() {
        assert!(!is_acpi_mode_key_event(0x07, 0x11, 0));
        assert!(is_acpi_mode_key_event(0x07, 0x05, 0x01));
        assert!(is_acpi_mode_key_event(0x07, 0x04, 0));
        assert!(is_acpi_brightness_event(0x01, 0x11, 0));
        assert!(is_chassis_mode_scan_code(MODE_KEY_SCAN_CODE));
        assert!(!is_chassis_mode_scan_code(PREDATOR_SCAN_CODE));
        assert!(!is_chassis_mode_scan_code(COPILOT_SCAN_CODE));

        let mut hc = HotkeyCoordinator::default();
        assert!(hc.try_accept_mode_key(HotkeyTransportSource::AcpiWmi, 1000));
        assert!(!hc.try_accept_mode_key(HotkeyTransportSource::Hid, 1200));
        assert!(hc.try_accept_mode_key(HotkeyTransportSource::Hid, 1400));
        assert!(hc.try_accept_brightness(HotkeyTransportSource::Hid, 1, 2000));
        assert!(!hc.try_accept_brightness(HotkeyTransportSource::KeyboardHook, 1, 2100));
        assert!(hc.try_accept_brightness(HotkeyTransportSource::KeyboardHook, -1, 2100));
    }
}
