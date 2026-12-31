//! Scan-code, HID, and ACPI/WMI hotkey tables, cross-transport deduplication,
//! and Predator modifier chord state matching `HotkeyCodeTable.cs`,
//! `HotkeyCoordinator.cs`, `HidModeKeyWatcher.DashboardActivationDeduplicator`,
//! and `PredatorShortcutState.cs`.

use std::sync::Mutex;

use crate::hotkey_capture::KeyboardShortcut;

pub const PREDATOR_SCAN_CODE: u32 = 0x75;
pub const MODE_KEY_SCAN_CODE: u32 = 0x85;
pub const COPILOT_SCAN_CODE: u32 = 0x6E;

pub const ACPI_MODE_KEY_CATEGORY: u8 = 0x07;
pub const ACPI_TURBO_KEY_ID: u8 = 0x04;
pub const ACPI_MODE_KEY_ID: u8 = 0x05;

pub const DEFAULT_DASHBOARD_WINDOW_MS: i64 = 400;
pub const KEYBOARD_HOLD_TIMEOUT_MS: i64 = 5000;
pub const DEFAULT_MODE_COOLDOWN_MS: i64 = 350;
pub const DEFAULT_BRIGHTNESS_COOLDOWN_MS: i64 = 150;
pub const SOFTWARE_BRIGHTNESS_STEP: i32 = 10;

/// Target device or device group for lighting brightness hotkeys (`Issue #189`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightingBrightnessTarget {
    Linked,
    Keyboard,
    DynamicBar,
    CoverLogo,
    TurboKey,
}

impl LightingBrightnessTarget {
    pub const ALL: [Self; 5] = [
        Self::Linked,
        Self::Keyboard,
        Self::DynamicBar,
        Self::CoverLogo,
        Self::TurboKey,
    ];

    pub const DEVICE_TARGETS: [Self; 4] = [
        Self::Keyboard,
        Self::DynamicBar,
        Self::CoverLogo,
        Self::TurboKey,
    ];

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Keyboard => "keyboard",
            Self::DynamicBar => "light_bar",
            Self::CoverLogo => "cover",
            Self::TurboKey => "turbo_key",
        }
    }

    pub const fn index(self) -> i32 {
        match self {
            Self::Linked => 0,
            Self::Keyboard => 1,
            Self::DynamicBar => 2,
            Self::CoverLogo => 3,
            Self::TurboKey => 4,
        }
    }

    pub const fn from_index(idx: i32) -> Option<Self> {
        match idx {
            0 => Some(Self::Linked),
            1 => Some(Self::Keyboard),
            2 => Some(Self::DynamicBar),
            3 => Some(Self::CoverLogo),
            4 => Some(Self::TurboKey),
            _ => None,
        }
    }
}

/// Steps brightness along the verified `[0, 25, 50, 75, 100]` firmware Fn ladder
/// matching `MainViewModel.StepFnBrightness` in `FnBrightnessStepTests.cs`.
pub fn step_fn_brightness(current: i32, steps: i32) -> i32 {
    const RUNGS: [i32; 5] = [0, 25, 50, 75, 100];
    let clamped = current.clamp(0, 100);
    if steps == 0 {
        return clamped;
    }
    if steps < 0 {
        let mut idx = RUNGS.iter().rposition(|&r| r < clamped);
        let mut remaining = steps.saturating_abs().saturating_sub(1);
        while remaining > 0 {
            match idx {
                Some(i) if i > 0 => {
                    idx = Some(i - 1);
                    remaining -= 1;
                }
                _ => return 0,
            }
        }
        idx.map_or(0, |i| RUNGS[i])
    } else {
        let mut idx = RUNGS.iter().position(|&r| r > clamped);
        let mut remaining = steps.saturating_sub(1);
        while remaining > 0 {
            match idx {
                Some(i) if i + 1 < RUNGS.len() => {
                    idx = Some(i + 1);
                    remaining -= 1;
                }
                _ => return 100,
            }
        }
        idx.map_or(100, |i| RUNGS[i])
    }
}

/// Steps brightness in finer software increments (`10%`), clamped to `0..=100`.
pub fn step_software_brightness(current: i32, delta: i8) -> u8 {
    let dir = i32::from(delta.signum());
    (current.clamp(0, 100) + dir * SOFTWARE_BRIGHTNESS_STEP).clamp(0, 100) as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyTransportSource {
    KeyboardHook,
    Hid,
    AcpiWmi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    Dashboard,
    Games,
    Overlay,
    Eco,
    Quiet,
    Balanced,
    Performance,
    Turbo,
    ModeKey,
    LightingBrightness {
        target: LightingBrightnessTarget,
        delta: i8,
    },
}

impl HotkeyAction {
    pub const fn power_mode(self) -> Option<u8> {
        match self {
            Self::Eco => Some(0x06),
            Self::Quiet => Some(0x00),
            Self::Balanced => Some(0x01),
            Self::Performance => Some(0x04),
            Self::Turbo => Some(0x05),
            _ => None,
        }
    }

    /// Stable Win32 `RegisterHotKey` ID offset relative to `HOTKEY_ID_BASE`.
    pub const fn hotkey_id_offset(self) -> i32 {
        match self {
            Self::Dashboard => 0,
            Self::Games => 1,
            Self::Overlay => 2,
            Self::Eco => 3,
            Self::Quiet => 4,
            Self::Balanced => 5,
            Self::Performance => 6,
            Self::Turbo => 7,
            Self::ModeKey => 8,
            Self::LightingBrightness { target, delta } => {
                9 + target.index() * 2 + if delta > 0 { 1 } else { 0 }
            }
        }
    }

    /// Reverse mapping from `WM_HOTKEY` offset back to `HotkeyAction`.
    pub const fn from_hotkey_id_offset(offset: i32) -> Option<Self> {
        match offset {
            0 => Some(Self::Dashboard),
            1 => Some(Self::Games),
            2 => Some(Self::Overlay),
            3 => Some(Self::Eco),
            4 => Some(Self::Quiet),
            5 => Some(Self::Balanced),
            6 => Some(Self::Performance),
            7 => Some(Self::Turbo),
            8 => Some(Self::ModeKey),
            9..=18 => {
                let rel = offset - 9;
                match LightingBrightnessTarget::from_index(rel / 2) {
                    Some(target) => Some(Self::LightingBrightness {
                        target,
                        delta: if rel % 2 == 1 { 1 } else { -1 },
                    }),
                    None => None,
                }
            }
            _ => None,
        }
    }
}

pub const fn is_brightness_down_code(code: u32) -> bool {
    matches!(
        code,
        0x11 | 0x1A | 0x44 | 0x57 | 0x78 | 0x7A | 0x7D | 0x8B | 0xC5
    )
}

pub const fn is_brightness_up_code(code: u32) -> bool {
    matches!(
        code,
        0x12 | 0x1B | 0x45 | 0x58 | 0x07 | 0x79 | 0x7C | 0x8C | 0xC4
    )
}

pub const fn try_get_brightness_delta(code: u32) -> Option<i32> {
    if is_brightness_down_code(code) {
        Some(-1)
    } else if is_brightness_up_code(code) {
        Some(1)
    } else {
        None
    }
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
    if sub_event_id == ACPI_MODE_KEY_ID && category <= 1 {
        return true;
    }
    category == 0x03 && (sub_event_id == 0x01 || param == ACPI_MODE_KEY_CATEGORY as u16)
}

/// Virtual-key bindings paired with the fixed Predator modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredatorShortcutBindings {
    pub games: u32,
    pub overlay: u32,
    pub eco: u32,
    pub quiet: u32,
    pub balanced: u32,
    pub performance: u32,
    pub turbo: u32,
}

impl Default for PredatorShortcutBindings {
    fn default() -> Self {
        Self {
            games: b'G' as u32,
            overlay: b'R' as u32,
            eco: b'1' as u32,
            quiet: b'2' as u32,
            balanced: b'3' as u32,
            performance: b'4' as u32,
            turbo: b'5' as u32,
        }
    }
}

impl PredatorShortcutBindings {
    pub(crate) fn find_exact(&self, key: u32) -> Option<HotkeyAction> {
        if self.games == key {
            Some(HotkeyAction::Games)
        } else if self.overlay == key {
            Some(HotkeyAction::Overlay)
        } else if self.eco == key {
            Some(HotkeyAction::Eco)
        } else if self.quiet == key {
            Some(HotkeyAction::Quiet)
        } else if self.balanced == key {
            Some(HotkeyAction::Balanced)
        } else if self.performance == key {
            Some(HotkeyAction::Performance)
        } else if self.turbo == key {
            Some(HotkeyAction::Turbo)
        } else {
            None
        }
    }

    pub fn find_action(&self, key: u32) -> Option<HotkeyAction> {
        self.find_exact(key).or_else(|| {
            if (0x61..=0x65).contains(&key) {
                self.find_exact(key - 0x30)
            } else {
                None
            }
        })
    }
}

#[derive(Debug, Default)]
struct DedupState {
    keyboard_down_ms: Option<i64>,
    unpaired_hid_ms: Option<i64>,
    keyboard_release_awaiting_hid_ms: Option<i64>,
    hid_paired: bool,
    suppress_keyboard_tap: bool,
    hid_down_ms: Option<i64>,
    hid_used_in_combo: bool,
    hid_handled_by_keyboard: bool,
}

#[derive(Debug)]
pub struct DashboardActivationDeduplicator {
    window_ms: i64,
    state: Mutex<DedupState>,
}

impl Default for DashboardActivationDeduplicator {
    fn default() -> Self {
        Self::new(DEFAULT_DASHBOARD_WINDOW_MS)
    }
}

impl DashboardActivationDeduplicator {
    pub fn new(window_ms: i64) -> Self {
        Self {
            window_ms: window_ms.max(0),
            state: Mutex::new(DedupState::default()),
        }
    }

    fn elapsed_within(then: Option<i64>, now: i64, max_ms: i64, inclusive: bool) -> bool {
        let Some(t) = then else {
            return false;
        };
        let Some(delta) = now.checked_sub(t) else {
            return false;
        };
        if inclusive {
            delta >= 0 && delta <= max_ms
        } else {
            delta >= 0 && delta < max_ms
        }
    }

    fn is_active_hold(ts: Option<i64>, now_ms: i64) -> bool {
        Self::elapsed_within(ts, now_ms, KEYBOARD_HOLD_TIMEOUT_MS, true)
    }

    fn within_window(&self, ts: Option<i64>, now_ms: i64) -> bool {
        Self::elapsed_within(ts, now_ms, self.window_ms, false)
    }

    pub fn keyboard_pressed(&self, now_ms: i64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.keyboard_down_ms = Some(now_ms);
        s.suppress_keyboard_tap = self.within_window(s.unpaired_hid_ms, now_ms);
        s.hid_paired = s.suppress_keyboard_tap;
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            s.hid_handled_by_keyboard = true;
            s.suppress_keyboard_tap |= s.hid_used_in_combo;
            s.hid_paired = true;
        }
        s.unpaired_hid_ms = None;
        s.keyboard_release_awaiting_hid_ms = None;
    }

    pub fn keyboard_released(&self, now_ms: i64, tap: bool) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.keyboard_down_ms.is_none() {
            return false;
        }
        s.keyboard_down_ms = None;
        s.keyboard_release_awaiting_hid_ms = if s.hid_paired { None } else { Some(now_ms) };
        tap && !s.suppress_keyboard_tap
    }

    pub fn cancel_keyboard_press(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.keyboard_down_ms = None;
    }

    pub fn hid_pressed(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            return false;
        }
        s.hid_down_ms = Some(now_ms);
        s.hid_used_in_combo = false;
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            s.hid_handled_by_keyboard = true;
        } else {
            s.hid_handled_by_keyboard = false;
        }
        true
    }

    pub fn is_hid_pressed(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            return true;
        }
        s.hid_down_ms = None;
        s.hid_used_in_combo = false;
        s.hid_handled_by_keyboard = false;
        false
    }

    fn suppress_held_hid_tap(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.hid_down_ms.is_some() {
            s.hid_used_in_combo = true;
        }
    }

    pub fn hid_released(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = s.hid_down_ms else {
            return false;
        };
        let tap = Self::is_active_hold(s.hid_down_ms, now_ms)
            && !s.hid_used_in_combo
            && !s.hid_handled_by_keyboard;
        s.hid_down_ms = None;
        s.hid_used_in_combo = false;
        s.hid_handled_by_keyboard = false;

        if !tap {
            return false;
        }
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            return false;
        }
        s.keyboard_down_ms = None;
        if self.within_window(s.keyboard_release_awaiting_hid_ms, now_ms) {
            s.keyboard_release_awaiting_hid_ms = None;
            return false;
        }
        s.keyboard_release_awaiting_hid_ms = None;
        s.unpaired_hid_ms = Some(now_ms);
        true
    }

    pub fn cancel_hid_press(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.hid_down_ms = None;
        s.hid_used_in_combo = false;
        s.hid_handled_by_keyboard = false;
    }

    pub fn try_activate_hid(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            return false;
        }
        s.keyboard_down_ms = None;
        if self.within_window(s.keyboard_release_awaiting_hid_ms, now_ms) {
            s.keyboard_release_awaiting_hid_ms = None;
            return false;
        }
        s.keyboard_release_awaiting_hid_ms = None;
        s.unpaired_hid_ms = Some(now_ms);
        true
    }
}

#[derive(Debug)]
struct CoordinatorCooldowns {
    last_mode_tick_ms: Option<i64>,
    last_brightness: [Option<(HotkeyTransportSource, i64)>; 2],
}

#[derive(Debug)]
pub struct HotkeyCoordinator {
    mode_cooldown_ms: i64,
    brightness_cooldown_ms: i64,
    cooldowns: Mutex<CoordinatorCooldowns>,
    pub dashboard: DashboardActivationDeduplicator,
}

impl Default for HotkeyCoordinator {
    fn default() -> Self {
        Self::new(
            DEFAULT_DASHBOARD_WINDOW_MS,
            DEFAULT_MODE_COOLDOWN_MS,
            DEFAULT_BRIGHTNESS_COOLDOWN_MS,
        )
    }
}

impl HotkeyCoordinator {
    pub fn new(
        dashboard_window_ms: i64,
        mode_cooldown_ms: i64,
        brightness_cooldown_ms: i64,
    ) -> Self {
        Self {
            mode_cooldown_ms: mode_cooldown_ms.max(0),
            brightness_cooldown_ms: brightness_cooldown_ms.max(0),
            cooldowns: Mutex::new(CoordinatorCooldowns {
                last_mode_tick_ms: None,
                last_brightness: [None; 2],
            }),
            dashboard: DashboardActivationDeduplicator::new(dashboard_window_ms),
        }
    }

    pub fn try_accept_mode_key(&self, _source: HotkeyTransportSource, now_ms: i64) -> bool {
        let mut c = self.cooldowns.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(last) = c.last_mode_tick_ms
            && now_ms
                .checked_sub(last)
                .is_some_and(|d| d >= 0 && d < self.mode_cooldown_ms)
        {
            return false;
        }
        c.last_mode_tick_ms = Some(now_ms);
        true
    }

    pub fn try_accept_brightness(
        &self,
        source: HotkeyTransportSource,
        delta: i32,
        now_ms: i64,
    ) -> bool {
        let mut c = self.cooldowns.lock().unwrap_or_else(|e| e.into_inner());
        // The hook already suppresses held-key repeats until key-up. Only filter
        // echoes from another transport, independently for each direction.
        let previous = &mut c.last_brightness[usize::from(delta > 0)];
        if let Some((last_source, last)) = *previous
            && last_source != source
            && now_ms
                .checked_sub(last)
                .is_some_and(|d| d >= 0 && d < self.brightness_cooldown_ms)
        {
            return false;
        }
        *previous = Some((source, now_ms));
        true
    }

    pub fn reset(&self) {
        let mut c = self.cooldowns.lock().unwrap_or_else(|e| e.into_inner());
        c.last_mode_tick_ms = None;
        c.last_brightness = [None; 2];
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyPress {
    last_down: i64,
    consumed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutDecision {
    pub consumed: bool,
    pub action: Option<HotkeyAction>,
    pub capture_predator: Option<bool>,
}

#[derive(Debug)]
struct ShortcutInner {
    hook_presses: Box<[Option<KeyPress>; 0x300]>,
    raw_presses: Box<[Option<KeyPress>; 0x300]>,
    owner: Option<isize>,
    pressed_at: i64,
    used: bool,
    capture_predator: Option<bool>,
    capture_submitted: bool,
}

#[derive(Debug)]
pub struct PredatorShortcutState<'a> {
    dashboard: Option<&'a DashboardActivationDeduplicator>,
    inner: Mutex<ShortcutInner>,
}

impl<'a> PredatorShortcutState<'a> {
    pub fn new(dashboard: Option<&'a DashboardActivationDeduplicator>) -> Self {
        Self {
            dashboard,
            inner: Mutex::new(ShortcutInner {
                hook_presses: Box::new([None; 0x300]),
                raw_presses: Box::new([None; 0x300]),
                owner: None,
                pressed_at: 0,
                used: false,
                capture_predator: None,
                capture_submitted: false,
            }),
        }
    }

    pub const fn is_modifier(vk: u32, scan: u32, extended: bool) -> bool {
        extended && scan == PREDATOR_SCAN_CODE && (vk == 0 || vk == 0xFF)
    }

    pub fn set_capture(&self, predator_chord: Option<bool>) {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // A modifier held across either boundary belongs to the recording.
        if predator_chord.is_some() || s.capture_predator.is_some() {
            s.used |= s.owner.is_some();
            if let Some(d) = self.dashboard {
                d.suppress_held_hid_tap();
            }
        }
        s.capture_predator = predator_chord;
        s.capture_submitted = false;
    }

    pub fn is_capturing(&self) -> bool {
        let s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        s.capture_predator.is_some()
    }

    pub fn retry_capture(&self) {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        s.capture_submitted = false;
    }

    pub fn reset_input(&self, focus_changed: bool) {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        s.raw_presses.fill(None);
        if !focus_changed {
            s.hook_presses.fill(None);
        }
        if s.owner.is_some() {
            s.owner = None;
            if let Some(d) = self.dashboard {
                d.cancel_keyboard_press();
            }
        }
        if !focus_changed && let Some(d) = self.dashboard {
            d.cancel_hid_press();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transition(
        &self,
        device: isize,
        vk: u32,
        scan: u32,
        extended: bool,
        down: bool,
        now: i64,
        bindings: Option<&PredatorShortcutBindings>,
    ) -> ShortcutDecision {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if s.owner.is_some()
            && !now
                .checked_sub(s.pressed_at)
                .is_some_and(|d| (0..=KEYBOARD_HOLD_TIMEOUT_MS).contains(&d))
        {
            s.owner = None;
            if let Some(d) = self.dashboard {
                d.cancel_keyboard_press();
            }
        }

        if Self::is_modifier(vk, scan, extended) {
            if down && s.owner.is_none() {
                s.owner = Some(device);
                s.pressed_at = now;
                s.used = s.capture_predator.is_some();
                if let Some(d) = self.dashboard {
                    d.keyboard_pressed(now);
                }
            } else if !down && s.owner == Some(device) {
                s.owner = None;
                let fire = self
                    .dashboard
                    .map(|d| d.keyboard_released(now, !s.used))
                    .unwrap_or(!s.used);
                if fire {
                    return ShortcutDecision {
                        consumed: true,
                        action: Some(HotkeyAction::Dashboard),
                        capture_predator: None,
                    };
                }
            }
            return ShortcutDecision {
                consumed: true,
                action: None,
                capture_predator: None,
            };
        }

        if vk == 0 || vk >= 0xFF {
            return ShortcutDecision {
                consumed: false,
                action: None,
                capture_predator: None,
            };
        }
        if device != 0 && s.owner.is_some_and(|o| o != 0 && o != device) {
            return ShortcutDecision {
                consumed: false,
                action: None,
                capture_predator: None,
            };
        }

        let is_hook = device == 0;
        let slot = if scan > 0 && scan <= 0xFF {
            (scan + if extended { 0x100 } else { 0 }) as usize
        } else {
            (0x200 + vk) as usize
        };

        let existing = if is_hook {
            s.hook_presses[slot]
        } else {
            s.raw_presses[slot]
        };

        if !down {
            let consumed = existing.is_some_and(|p| p.consumed);
            if is_hook {
                s.hook_presses[slot] = None;
            } else {
                s.raw_presses[slot] = None;
            }
            return ShortcutDecision {
                consumed,
                action: None,
                capture_predator: None,
            };
        }

        if let Some(held) = existing
            && now
                .checked_sub(held.last_down)
                .is_some_and(|d| (0..=KEYBOARD_HOLD_TIMEOUT_MS).contains(&d))
        {
            let updated = Some(KeyPress {
                last_down: now,
                consumed: held.consumed,
            });
            if is_hook {
                s.hook_presses[slot] = updated;
            } else {
                s.raw_presses[slot] = updated;
            }
            return ShortcutDecision {
                consumed: held.consumed,
                action: None,
                capture_predator: None,
            };
        }

        let mut modifier = s.owner == Some(device)
            || (s.owner.is_none() && self.dashboard.is_some_and(|d| d.is_hid_pressed(now)));
        if modifier {
            let other = if is_hook {
                s.raw_presses[slot]
            } else {
                s.hook_presses[slot]
            };
            modifier = !matches!(
                other,
                Some(prev)
                    if prev.consumed
                        && now
                            .checked_sub(prev.last_down)
                            .is_some_and(|d| (0..=KEYBOARD_HOLD_TIMEOUT_MS).contains(&d))
            );
        }

        // Capture owns the whole press, including repeats and release. Let modifiers
        // reach Windows so the next key can read their actual down state.
        let recording = s.capture_predator.is_some();
        let capture_key = recording && KeyboardShortcut::is_supported_key(vk);
        let capture_predator = if capture_key && !s.capture_submitted && is_hook {
            // Keep actions muted until the UI acknowledges this event.
            s.capture_submitted = true;
            s.capture_predator
        } else {
            None
        };
        let action = if modifier && !recording {
            bindings.and_then(|b| b.find_action(vk))
        } else {
            None
        };
        // Raw Input cannot suppress a foreground message, but it must remember
        // that the window is recording this key if a hook repeat arrives later.
        let consumed = action.is_some() || capture_key;
        if consumed {
            s.used = true;
            if let Some(d) = self.dashboard {
                d.suppress_held_hid_tap();
            }
        }

        let press = Some(KeyPress {
            last_down: now,
            consumed,
        });
        if is_hook {
            s.hook_presses[slot] = press;
        } else {
            s.raw_presses[slot] = press;
        }
        ShortcutDecision {
            consumed,
            action,
            capture_predator,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_capture_suppresses_echoes_from_either_keyboard_path() {
        let bindings = PredatorShortcutBindings::default();
        for (first, owner) in [(0, 42), (42, 0)] {
            let state = PredatorShortcutState::new(None);
            let press = |device, down, now| {
                state.transition(device, b'G' as u32, 0x22, false, down, now, Some(&bindings))
            };
            state.set_capture(Some(true));
            state.transition(owner, 0xff, PREDATOR_SCAN_CODE, true, true, 100, None);
            // The window records foreground keys when the hook misses the first down.
            assert_eq!(
                press(first, true, 101).capture_predator,
                (first == 0).then_some(true)
            );
            state.set_capture(None);
            assert_eq!(press(owner, true, 102).action, None);
            assert_eq!(press(owner, true, 103).action, None);
            press(owner, false, 104);
            assert!(press(first, false, 105).consumed);
            assert_eq!(press(owner, true, 106).action, Some(HotkeyAction::Games));
        }
    }

    #[test]
    fn hotkey_capture_cancellation_does_not_turn_held_predator_into_a_tap() {
        let dedup = DashboardActivationDeduplicator::default();
        let state = PredatorShortcutState::new(Some(&dedup));
        state.transition(0, 0xff, PREDATOR_SCAN_CODE, true, true, 100, None);
        state.set_capture(Some(true));
        state.set_capture(None);
        let release = state.transition(0, 0xff, PREDATOR_SCAN_CODE, true, false, 110, None);
        assert_eq!(release.action, None);

        state.set_capture(Some(true));
        assert!(dedup.hid_pressed(600));
        state.set_capture(None);
        assert!(!dedup.hid_released(610));
        assert!(dedup.hid_pressed(700));
        assert!(dedup.hid_released(710));
    }

    #[test]
    fn deduplicates_predator_tap_across_keyboard_and_hid() {
        let dedup = DashboardActivationDeduplicator::default();
        let state = PredatorShortcutState::new(Some(&dedup));

        // Keyboard make -> HID report while held -> Keyboard release fires once.
        let _ = state.transition(0, 0xFF, PREDATOR_SCAN_CODE, true, true, 1000, None);
        assert!(!dedup.try_activate_hid(1050));
        let rel = state.transition(0, 0xFF, PREDATOR_SCAN_CODE, true, false, 1100, None);
        assert_eq!(rel.action, Some(HotkeyAction::Dashboard));

        // Keyboard make -> release -> trailing HID report within 400ms is suppressed.
        let dedup2 = DashboardActivationDeduplicator::default();
        let state2 = PredatorShortcutState::new(Some(&dedup2));
        let _ = state2.transition(0, 0xFF, PREDATOR_SCAN_CODE, true, true, 2000, None);
        let rel2 = state2.transition(0, 0xFF, PREDATOR_SCAN_CODE, true, false, 2050, None);
        assert_eq!(rel2.action, Some(HotkeyAction::Dashboard));
        assert!(!dedup2.try_activate_hid(2150));
    }

    #[test]
    fn chord_with_g_and_numpad_digits_matches_bindings() {
        let dedup = DashboardActivationDeduplicator::default();
        let state = PredatorShortcutState::new(Some(&dedup));
        let bindings = PredatorShortcutBindings::default();

        let _ = state.transition(
            0,
            0xFF,
            PREDATOR_SCAN_CODE,
            true,
            true,
            2000,
            Some(&bindings),
        );
        let g = state.transition(0, b'G' as u32, 0x22, false, true, 2020, Some(&bindings));
        assert_eq!(g.action, Some(HotkeyAction::Games));
        assert!(g.consumed);
        let rel = state.transition(
            0,
            0xFF,
            PREDATOR_SCAN_CODE,
            true,
            false,
            2060,
            Some(&bindings),
        );
        assert_eq!(rel.action, None);

        // Numpad 5 resolves to Turbo.
        assert_eq!(bindings.find_action(0x65), Some(HotkeyAction::Turbo));
    }

    #[test]
    fn coordinator_enforces_mode_and_brightness_cooldowns() {
        let coord = HotkeyCoordinator::default();
        assert!(coord.try_accept_mode_key(HotkeyTransportSource::KeyboardHook, 1000));
        assert!(!coord.try_accept_mode_key(HotkeyTransportSource::Hid, 1200));
        assert!(coord.try_accept_mode_key(HotkeyTransportSource::AcpiWmi, 1350));

        assert!(coord.try_accept_brightness(HotkeyTransportSource::KeyboardHook, 1, 1000));
        assert!(!coord.try_accept_brightness(HotkeyTransportSource::Hid, 1, 1100));
        assert!(coord.try_accept_brightness(HotkeyTransportSource::Hid, -1, 1100));
    }

    #[test]
    fn rapid_brightness_presses_accept_new_cycles_and_filter_transport_echoes() {
        use HotkeyTransportSource::{AcpiWmi, Hid, KeyboardHook};

        let coord = HotkeyCoordinator::default();
        assert!(coord.try_accept_brightness(KeyboardHook, 1, 1000));
        assert!(!coord.try_accept_brightness(Hid, 1, 1010));
        assert!(coord.try_accept_brightness(KeyboardHook, 1, 1020));
        assert!(coord.try_accept_brightness(KeyboardHook, -1, 1040));
        assert!(!coord.try_accept_brightness(AcpiWmi, 1, 1169));
        assert!(coord.try_accept_brightness(Hid, 1, 1170));
        assert!(coord.try_accept_brightness(Hid, 1, 1180));
        coord.reset();
        assert!(coord.try_accept_brightness(KeyboardHook, 1, 1181));
    }

    #[test]
    fn brightness_and_mode_scan_codes_do_not_overlap_copilot_or_predator() {
        assert!(!is_chassis_mode_scan_code(COPILOT_SCAN_CODE));
        assert!(!is_chassis_mode_scan_code(PREDATOR_SCAN_CODE));
        assert!(is_chassis_mode_scan_code(MODE_KEY_SCAN_CODE));
        assert!(!is_acpi_mode_key_event(0x01, 0x11, 0));
        assert!(is_acpi_mode_key_event(0x07, 0x05, 0));
    }

    #[test]
    fn handles_non_monotonic_and_extreme_timestamps_without_overflow() {
        let dedup = DashboardActivationDeduplicator::default();
        let state = PredatorShortcutState::new(Some(&dedup));
        let bindings = PredatorShortcutBindings::default();
        let _ = state.transition(
            0,
            0xFF,
            PREDATOR_SCAN_CODE,
            true,
            true,
            i64::MAX,
            Some(&bindings),
        );
        let d = state.transition(0, b'G' as u32, 0x22, false, true, i64::MIN, Some(&bindings));
        assert_eq!(d.action, None);
        assert!(!d.consumed);
    }

    #[test]
    fn fn_brightness_ladder_and_hotkey_offsets_match_oracle() {
        let cases = [
            (60, -1, 50),
            (50, -1, 25),
            (60, -2, 25),
            (60, 1, 75),
            (75, 1, 100),
            (50, 1, 75),
            (1, -1, 0),
            (99, 1, 100),
            (0, -1, 0),
            (100, 1, 100),
            (60, 0, 60),
            (60, i32::MIN, 0),
            (60, i32::MAX, 100),
        ];
        for (current, steps, expected) in cases {
            assert_eq!(step_fn_brightness(current, steps), expected);
        }
        assert_eq!(step_software_brightness(60, -1), 50);
        assert_eq!(step_software_brightness(60, 1), 70);
        assert_eq!(step_software_brightness(5, -1), 0);
        assert_eq!(step_software_brightness(95, 1), 100);

        for target in LightingBrightnessTarget::ALL {
            for delta in [-1i8, 1i8] {
                let action = HotkeyAction::LightingBrightness { target, delta };
                assert_eq!(
                    HotkeyAction::from_hotkey_id_offset(action.hotkey_id_offset()),
                    Some(action)
                );
            }
        }
        // Ordinary F11/F12 (non-0xFF/0x00/0x08 vk) are never treated as Fn brightness in tray_host;
        // verify scan codes match the oracle vector (0x57 down, 0x58 up).
        assert_eq!(try_get_brightness_delta(0x57), Some(-1));
        assert_eq!(try_get_brightness_delta(0x58), Some(1));
    }
}
