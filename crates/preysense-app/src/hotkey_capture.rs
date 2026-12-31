//! `HotkeysWindow` shortcut validation, formatting, conflict detection, and
//! Predator chord swap-on-reassign matching `KeyboardShortcut.cs`,
//! `HotkeyConfig.cs`, and `PredatorShortcutKeys.cs`.

use crate::hotkey_codes::{HotkeyAction, PredatorShortcutBindings};

pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

pub const VK_F12: u32 = 0x7B;
pub const VK_G: u32 = 0x47;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyboardShortcut {
    pub modifiers: u32,
    pub virtual_key: u32,
}

impl KeyboardShortcut {
    pub fn captured(
        vk: u32,
        predator_chord: bool,
        alt_context: bool,
        down: impl Fn(i32) -> bool,
    ) -> Self {
        let mut modifiers = 0;
        if !predator_chord {
            if alt_context || down(0x12) {
                modifiers |= MOD_ALT;
            }
            for (key, flag) in [(0x11, MOD_CONTROL), (0x10, MOD_SHIFT)] {
                if down(key) {
                    modifiers |= flag;
                }
            }
            if down(0x5b) || down(0x5c) {
                modifiers |= MOD_WIN;
            }
        }
        Self {
            modifiers,
            virtual_key: vk,
        }
    }

    pub fn is_text_key(vk: u32) -> bool {
        matches!(
            vk,
            0x30..=0x39
                | 0x41..=0x5A
                | 0x60..=0x6F
                | 0xBA..=0xC0
                | 0xDB..=0xDE
                | 0xE2
                | 0x20
                | 0x08
                | 0x09
                | 0x0D
        )
    }

    pub fn is_supported_key(vk: u32) -> bool {
        matches!(
            vk,
            0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69 | 0x70..=0x87
        ) || named_key_str(vk).is_some()
    }

    pub fn is_valid(self) -> bool {
        self.modifiers > 0
            && self.modifiers <= 15
            && (!Self::is_text_key(self.virtual_key) || (self.modifiers & 0x0B) != 0)
            && Self::is_supported_key(self.virtual_key)
            && self.virtual_key != VK_F12 // Windows reserves F12 for debuggers.
            && !(self.modifiers == MOD_WIN && self.virtual_key == VK_G) // Preserve Xbox Game Bar.
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
        if !(2..=5).contains(&parts.len()) {
            return None;
        }
        let mut modifiers = 0u32;
        for &part in &parts[..parts.len() - 1] {
            let flag = match part.to_ascii_uppercase().as_str() {
                "ALT" => MOD_ALT,
                "CTRL" => MOD_CONTROL,
                "SHIFT" => MOD_SHIFT,
                "WIN" => MOD_WIN,
                _ => return None,
            };
            if (modifiers & flag) != 0 {
                return None;
            }
            modifiers |= flag;
        }
        let key = parts[parts.len() - 1].to_ascii_uppercase();
        let vk = parse_key_name(&key)?;
        let candidate = Self {
            modifiers,
            virtual_key: vk,
        };
        candidate.is_valid().then_some(candidate)
    }

    pub fn format_display(self) -> String {
        let mut parts = Vec::with_capacity(5);
        if (self.modifiers & MOD_WIN) != 0 {
            parts.push("Win".to_string());
        }
        if (self.modifiers & MOD_CONTROL) != 0 {
            parts.push("Ctrl".to_string());
        }
        if (self.modifiers & MOD_ALT) != 0 {
            parts.push("Alt".to_string());
        }
        if (self.modifiers & MOD_SHIFT) != 0 {
            parts.push("Shift".to_string());
        }
        if let Some(k) = key_name(self.virtual_key) {
            parts.push(k);
        }
        parts.join("+")
    }
}

fn named_key_str(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x1B => "Esc",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0x13 => "Pause",
        0x6A => "NumMultiply",
        0x6B => "NumAdd",
        0x6D => "NumSubtract",
        0x6E => "NumDecimal",
        0x6F => "NumDivide",
        0xBA => "Semicolon",
        0xBB => "Equals",
        0xBC => "Comma",
        0xBD => "Minus",
        0xBE => "Period",
        0xBF => "Slash",
        0xC0 => "Grave",
        0xDB => "LeftBracket",
        0xDC => "Backslash",
        0xDD => "RightBracket",
        0xDE => "Quote",
        0x14 => "CapsLock",
        0x2C => "PrintScreen",
        0x5D => "Menu",
        0x90 => "NumLock",
        0x91 => "ScrollLock",
        0xE2 => "Oem102",
        0xA6 => "BrowserBack",
        0xA7 => "BrowserForward",
        0xA8 => "BrowserRefresh",
        0xA9 => "BrowserStop",
        0xAA => "BrowserSearch",
        0xAB => "BrowserFavorites",
        0xAC => "BrowserHome",
        0xAD => "Mute",
        0xAE => "VolumeDown",
        0xAF => "VolumeUp",
        0xB0 => "MediaNext",
        0xB1 => "MediaPrevious",
        0xB2 => "MediaStop",
        0xB3 => "MediaPlayPause",
        0xB4 => "LaunchMail",
        0xB5 => "LaunchMedia",
        0xB6 => "LaunchApp1",
        0xB7 => "LaunchApp2",
        _ => return None,
    })
}

fn parse_key_name(upper: &str) -> Option<u32> {
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(rest) = upper.strip_prefix('F')
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n);
    }
    if upper.len() == 4
        && let Some(rest) = upper.strip_prefix("NUM")
        && let Some(d) = rest.bytes().next()
        && d.is_ascii_digit()
    {
        return Some(0x60 + (d - b'0') as u32);
    }
    [
        0x08, 0x09, 0x0D, 0x13, 0x14, 0x1B, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28,
        0x2C, 0x2D, 0x2E, 0x5D, 0x6A, 0x6B, 0x6D, 0x6E, 0x6F, 0x90, 0x91, 0xA6, 0xA7, 0xA8, 0xA9,
        0xAA, 0xAB, 0xAC, 0xAD, 0xAE, 0xAF, 0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xBA,
        0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0, 0xDB, 0xDC, 0xDD, 0xDE, 0xE2,
    ]
    .into_iter()
    .find(|&vk| named_key_str(vk).is_some_and(|n| n.eq_ignore_ascii_case(upper)))
}

pub fn key_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => named_key_str(vk).map(ToOwned::to_owned),
    }
}

/// Reassigns a Predator chord key, swapping with the previous owner if already bound.
pub fn reassign_predator_key(
    bindings: PredatorShortcutBindings,
    action: HotkeyAction,
    key: u32,
) -> Option<PredatorShortcutBindings> {
    if !KeyboardShortcut::is_supported_key(key) {
        return None;
    }
    let get = |b: &PredatorShortcutBindings, a: HotkeyAction| match a {
        HotkeyAction::Games => Some(b.games),
        HotkeyAction::Overlay => Some(b.overlay),
        HotkeyAction::Eco => Some(b.eco),
        HotkeyAction::Quiet => Some(b.quiet),
        HotkeyAction::Balanced => Some(b.balanced),
        HotkeyAction::Performance => Some(b.performance),
        HotkeyAction::Turbo => Some(b.turbo),
        _ => None,
    };
    let set = |b: &mut PredatorShortcutBindings, a: HotkeyAction, val: u32| match a {
        HotkeyAction::Games => b.games = val,
        HotkeyAction::Overlay => b.overlay = val,
        HotkeyAction::Eco => b.eco = val,
        HotkeyAction::Quiet => b.quiet = val,
        HotkeyAction::Balanced => b.balanced = val,
        HotkeyAction::Performance => b.performance = val,
        HotkeyAction::Turbo => b.turbo = val,
        _ => {}
    };

    let prev = get(&bindings, action)?;
    if prev == key {
        return Some(bindings);
    }
    let mut updated = bindings;
    if let Some(candidate) = bindings.find_exact(key) {
        set(&mut updated, candidate, prev);
    }
    set(&mut updated, action, key);
    Some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_capture_uses_modifiers_only_for_global_shortcuts() {
        let key = b'K' as u32;
        let down = |vk| matches!(vk, 0x11 | 0x12 | 0x5c);
        let global = KeyboardShortcut::captured(key, false, false, down);
        assert_eq!(global.format_display(), "Win+Ctrl+Alt+K");
        assert_eq!(KeyboardShortcut::captured(key, true, true, down).modifiers, 0);
        let alt_p = KeyboardShortcut::captured(0x50, false, true, |_| false);
        assert_eq!(alt_p, KeyboardShortcut::parse("Alt+P").unwrap());
        let mixed = KeyboardShortcut::captured(0x50, false, true, |vk| matches!(vk, 0x10 | 0x11));
        assert_eq!(mixed, KeyboardShortcut::parse("Ctrl+Alt+Shift+P").unwrap());
    }

    #[test]
    fn rejects_reserved_f12_win_g_and_shift_only_text_keys() {
        assert!(KeyboardShortcut::parse("Ctrl+F12").is_none());
        assert!(KeyboardShortcut::parse("Win+G").is_none());
        assert!(KeyboardShortcut::parse("Shift+A").is_none());
        assert!(KeyboardShortcut::parse("Shift+F5").is_some());
        let parsed = KeyboardShortcut::parse("Alt+Ctrl+R").expect("should parse");
        assert_eq!(parsed.format_display(), "Ctrl+Alt+R");
    }

    #[test]
    fn swaps_predator_keys_on_reassign_conflict() {
        let initial = PredatorShortcutBindings::default();
        let swapped =
            reassign_predator_key(initial, HotkeyAction::Turbo, b'1' as u32).expect("should swap");
        assert_eq!(swapped.turbo, b'1' as u32);
        assert_eq!(swapped.eco, b'5' as u32);
    }
}
