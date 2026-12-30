//! Shared text inputs matching `RoundedTextBoxStyle`, `SearchTextBoxStyle`,
//! and `RoundedPasswordBoxStyle` (`DESIGN.md` + `SearchBoxBehavior.cs`).

use std::borrow::Cow;
use std::cell::RefCell;
use std::time::{Duration, Instant};

use crate::dpi::{DipPoint, DipRect};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};
use crate::window::{clipboard_get_text, clipboard_set_text};

use super::primitives::{InteractionState, ThemedIcon};

const TEXT_PAD_X: f32 = 8.0;
const PLACEHOLDER_INSET: f32 = 2.0;
const CARET_WIDTH: f32 = 1.5;
const CARET_HEIGHT: f32 = 16.0;
const CARET_EDGE_PAD: f32 = 2.0;
const MEASURE_MAX_WIDTH: f32 = 4000.0;
const SEARCH_ICON_LEFT: f32 = 11.0;
const SEARCH_ICON_SIZE: f32 = 14.0;
const SEARCH_TEXT_LEFT: f32 = 33.0;
const SEARCH_CLEAR_SIZE: f32 = 22.0;
const SEARCH_CLEAR_RIGHT: f32 = 6.0;
const SEARCH_CLEAR_TEXT_GAP: f32 = 32.0;
const SEARCH_EMPTY_RIGHT_PAD: f32 = 10.0;
const MASK_BULLET: char = '•';

/// Resolves the shared Fluent input fill and 1 DIP border.
///
/// Pointer and programmatic focus use `InputFocusBgBrush` + `BorderMainBrush`.
/// Keyboard/controller focus uses `AccentMutedBrush`. The bright
/// `ControlFocusedBorderBrush` ring is never applied to text inputs.
pub fn input_surface_colors(
    focused: bool,
    state: InteractionState,
    theme: &ThemeTokens,
) -> (Rgba, Rgba) {
    let state = state.effective();
    if state.disabled {
        (theme.disabled_control, Rgba::TRANSPARENT)
    } else if focused && state.keyboard_focused {
        (theme.input_focus_bg, theme.accent_muted)
    } else if focused {
        (theme.input_focus_bg, theme.border_main)
    } else if state.hovered {
        (theme.button_hover, theme.border_main)
    } else {
        (theme.input_bg, theme.border_subtle)
    }
}

/// Horizontal scroll that keeps the caret inside the clipped text viewport.
pub fn scroll_to_keep_caret(
    current_scroll: f32,
    caret_unscrolled_x: f32,
    viewport_left: f32,
    viewport_right: f32,
    content_width: f32,
) -> f32 {
    let viewport_width = (viewport_right - viewport_left).max(0.0);
    let max_scroll = (content_width - viewport_width).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let mut scroll = current_scroll.clamp(0.0, max_scroll);
    let caret_view = caret_unscrolled_x - scroll;
    let min_visible = viewport_left + CARET_EDGE_PAD;
    let max_visible = viewport_right - CARET_EDGE_PAD - CARET_WIDTH;
    if caret_view < min_visible {
        scroll = caret_unscrolled_x - min_visible;
    } else if caret_view > max_visible {
        scroll = caret_unscrolled_x - max_visible;
    }
    scroll.clamp(0.0, max_scroll)
}

/// Maps a click x-position onto a caret index using prefix widths (`widths[i]` is
/// the width of the first `i` characters).
pub fn caret_index_from_x(click_x: f32, origin_x: f32, prefix_widths: &[f32]) -> usize {
    if prefix_widths.is_empty() {
        return 0;
    }
    let target = click_x - origin_x;
    if target <= 0.0 {
        return 0;
    }
    let last = prefix_widths.len() - 1;
    if target >= prefix_widths[last] {
        return last;
    }
    for i in 1..prefix_widths.len() {
        let left = prefix_widths[i - 1];
        let right = prefix_widths[i];
        if target < (left + right) * 0.5 {
            return i - 1;
        }
    }
    last
}

#[derive(Debug, Clone, Default)]
struct PaintCache {
    origin_x: f32,
    scroll_x: f32,
    caret_prefix_width: f32,
    last_text: String,
    last_locale: String,
    prefix_widths: Vec<f32>,
    valid: bool,
}

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
const DOUBLE_CLICK_MAX_DIST_DIP: f32 = 6.0;
/// Standard Windows caret blink half-period (on for 530 ms, off for 530 ms).
pub const CARET_BLINK_HALF_PERIOD: Duration = Duration::from_millis(530);

std::thread_local! {
    static ACTIVE_CARET_BLINK: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Clears the focused caret blink marker before painting a window frame.
pub fn begin_caret_blink_frame() {
    ACTIVE_CARET_BLINK.with(|slot| slot.set(None));
}

fn record_active_caret_blink(origin: Instant) {
    ACTIVE_CARET_BLINK.with(|slot| slot.set(Some(origin)));
}

/// Returns the next blink toggle deadline when a focused text input was drawn
/// in the most recent frame, or `None` when idle (zero idle timers).
pub fn next_caret_blink_deadline(now: Instant) -> Option<Instant> {
    let origin = ACTIVE_CARET_BLINK.with(std::cell::Cell::get)?;
    let elapsed = now.saturating_duration_since(origin).as_nanos();
    let half = CARET_BLINK_HALF_PERIOD.as_nanos();
    let next_step = (elapsed / half).saturating_add(1);
    let delta_ns = next_step.saturating_mul(half);
    Some(origin + Duration::from_nanos(delta_ns.min(u128::from(u64::MAX)) as u64))
}

fn is_caret_visible(origin: Instant, now: Instant) -> bool {
    let elapsed = now.saturating_duration_since(origin).as_nanos();
    let half = CARET_BLINK_HALF_PERIOD.as_nanos();
    (elapsed / half).is_multiple_of(2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

fn classify_char(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Whitespace
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

/// Returns the character index of the previous word boundary for `Ctrl+Left` / `Ctrl+Backspace`.
pub fn prev_word_boundary(text: &str, caret_char_idx: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = caret_char_idx.min(chars.len());
    while i > 0 && classify_char(chars[i - 1]) == CharClass::Whitespace {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let class = classify_char(chars[i - 1]);
    while i > 0 && classify_char(chars[i - 1]) == class {
        i -= 1;
    }
    i
}

/// Returns the character index of the next word boundary for `Ctrl+Right` / `Ctrl+Delete`.
pub fn next_word_boundary(text: &str, caret_char_idx: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = caret_char_idx.min(len);
    while i < len && classify_char(chars[i]) == CharClass::Whitespace {
        i += 1;
    }
    if i >= len {
        return len;
    }
    let class = classify_char(chars[i]);
    while i < len && classify_char(chars[i]) == class {
        i += 1;
    }
    while i < len && classify_char(chars[i]) == CharClass::Whitespace {
        i += 1;
    }
    i
}

fn is_double_click(prev: Option<(Instant, DipPoint)>, now: Instant, pt: DipPoint) -> bool {
    let Some((t, p)) = prev else {
        return false;
    };
    now.saturating_duration_since(t) <= DOUBLE_CLICK_WINDOW
        && (pt.x - p.x).abs() <= DOUBLE_CLICK_MAX_DIST_DIP
        && (pt.y - p.y).abs() <= DOUBLE_CLICK_MAX_DIST_DIP
}

fn caret_index_from_cache(
    cache: &RefCell<PaintCache>,
    click_x: f32,
    fallback_rect: DipRect,
    char_count: usize,
) -> usize {
    let c = cache.borrow();
    if c.valid && c.prefix_widths.len() == char_count + 1 {
        return caret_index_from_x(click_x + c.scroll_x, c.origin_x, &c.prefix_widths);
    }
    if char_count == 0 {
        return 0;
    }
    let rel = (click_x - fallback_rect.x).max(0.0);
    let avg = 7.5_f32;
    ((rel / avg).round() as usize).min(char_count)
}

/// Returns `true` when either Shift key is down in the calling thread's message state.
pub fn is_shift_held() -> bool {
    use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_SHIFT,
    };
    // SAFETY: Read-only Win32 thread-synchronized key state query matching `WM_KEYDOWN`.
    unsafe { (GetKeyState(i32::from(VK_SHIFT.0)) as u16 & 0x8000) != 0 }
}

/// Returns `true` when either Control key is down in the calling thread's message state.
pub fn is_ctrl_held() -> bool {
    use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL,
    };
    // SAFETY: Read-only Win32 thread-synchronized key state query matching `WM_KEYDOWN`.
    unsafe { (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0 }
}

/// Shared editable text input with 6 DIP corner radius, caret, IME composition
/// preview, pointer vs keyboard-only focus border, and disabled surface.
#[derive(Debug, Clone)]
pub struct TextBox {
    text: String,
    pub placeholder: String,
    pub ime_composition: String,
    pub caret_char_index: usize,
    pub focused: bool,
    pub state: InteractionState,
    pub min_height: f32,
    pub padding_x: f32,
    pub text_align: TextAlign,
    pub automation_id: String,
    selection_anchor: Option<usize>,
    last_click: Option<(Instant, DipPoint)>,
    caret_blink_origin: Instant,
    paint_cache: RefCell<PaintCache>,
}

impl TextBox {
    pub fn new(placeholder: impl Into<String>) -> Self {
        Self {
            text: String::new(),
            placeholder: placeholder.into(),
            ime_composition: String::new(),
            caret_char_index: 0,
            focused: false,
            state: InteractionState::default(),
            min_height: 30.0,
            padding_x: TEXT_PAD_X,
            text_align: TextAlign::Leading,
            automation_id: String::new(),
            selection_anchor: None,
            last_click: None,
            caret_blink_origin: Instant::now(),
            paint_cache: RefCell::new(PaintCache::default()),
        }
    }

    pub fn reset_caret_blink(&mut self) {
        self.caret_blink_origin = Instant::now();
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret_char_index = self.text.chars().count();
        self.collapse_selection();
        self.ime_composition.clear();
    }

    /// Programmatic or pointer focus with the caret ready for typing and no
    /// keyboard focus ring.
    pub fn focus_for_typing(&mut self) {
        self.focused = true;
        self.state.keyboard_focused = false;
        self.caret_end();
        self.reset_caret_blink();
    }

    pub fn collapse_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn select_all(&mut self) {
        let count = self.char_count();
        if count == 0 {
            self.caret_char_index = 0;
            self.selection_anchor = None;
            return;
        }
        self.selection_anchor = Some(0);
        self.caret_char_index = count;
    }

    pub fn selected_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let caret = self.caret_char_index.min(self.char_count());
        let anchor = anchor.min(self.char_count());
        if anchor == caret {
            None
        } else {
            Some((anchor.min(caret), anchor.max(caret)))
        }
    }

    pub fn selected_text(&self) -> &str {
        let Some((start, end)) = self.selected_range() else {
            return "";
        };
        let start_b = char_to_byte(&self.text, start);
        let end_b = char_to_byte(&self.text, end);
        &self.text[start_b..end_b]
    }

    pub fn caret_home(&mut self) {
        self.caret_char_index = 0;
        self.collapse_selection();
    }

    pub fn caret_end(&mut self) {
        self.caret_char_index = self.char_count();
        self.collapse_selection();
    }

    pub fn set_caret(&mut self, index: usize, extend: bool) {
        let index = index.min(self.char_count());
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret_char_index.min(self.char_count()));
            }
        } else {
            self.collapse_selection();
        }
        self.caret_char_index = index;
        if self.selection_anchor == Some(self.caret_char_index) {
            self.collapse_selection();
        }
        self.reset_caret_blink();
    }

    pub fn place_caret_from_x(
        &mut self,
        click_x: f32,
        origin_x: f32,
        prefix_widths: &[f32],
        extend: bool,
    ) {
        let (scroll, origin) = {
            let cache = self.paint_cache.borrow();
            if cache.valid {
                (cache.scroll_x, cache.origin_x)
            } else {
                (0.0, origin_x)
            }
        };
        let index = caret_index_from_x(click_x + scroll, origin, prefix_widths);
        self.set_caret(index, extend);
    }

    /// Handles a left mouse button press inside `field_rect`, positioning the caret
    /// at the clicked character (extending selection when `shift` is held) or selecting
    /// all text on a double-click.
    pub fn handle_pointer_down(&mut self, field_rect: DipRect, pt: DipPoint, shift: bool) -> bool {
        if self.state.disabled {
            return false;
        }
        let now = Instant::now();
        self.focused = true;
        self.state.keyboard_focused = false;
        self.caret_blink_origin = now;
        if !shift && is_double_click(self.last_click, now, pt) {
            self.last_click = None;
            self.select_all();
            return true;
        }
        let inner = self.content_rect(field_rect);
        let idx = caret_index_from_cache(&self.paint_cache, pt.x, inner, self.char_count());
        self.set_caret(idx, shift);
        self.last_click = Some((now, pt));
        true
    }

    /// Handles pointer drag while left mouse button is held after `handle_pointer_down`,
    /// extending the text selection to the dragged character index.
    pub fn handle_pointer_drag(&mut self, field_rect: DipRect, pt: DipPoint) -> bool {
        if self.state.disabled || !self.focused {
            return false;
        }
        let prev = (self.caret_char_index, self.selection_anchor);
        let inner = self.content_rect(field_rect);
        let idx = caret_index_from_cache(&self.paint_cache, pt.x, inner, self.char_count());
        self.set_caret(idx, true);
        (self.caret_char_index, self.selection_anchor) != prev
    }

    /// Handles standard editing, selection (`Shift+Arrows/Home/End`, `Ctrl+A`), and
    /// clipboard (`Ctrl+C/X/V`, `Shift+Insert`) virtual keys. Returns `true` if handled.
    pub fn handle_key_down(&mut self, vk: u16, ctrl: bool, shift: bool) -> bool {
        if self.state.disabled {
            return false;
        }
        if shift && !ctrl && vk == 0x2D {
            self.paste_from_clipboard();
            return true;
        }
        if ctrl {
            match vk {
                0x41 => {
                    self.select_all();
                    return true;
                }
                0x43 => {
                    let sel = self.selected_text();
                    if !sel.is_empty() {
                        clipboard_set_text(
                            preysense_platform::windows::Win32::Foundation::HWND::default(),
                            sel,
                        );
                    }
                    return true;
                }
                0x58 => {
                    let sel = self.selected_text().to_string();
                    if !sel.is_empty() {
                        clipboard_set_text(
                            preysense_platform::windows::Win32::Foundation::HWND::default(),
                            &sel,
                        );
                        self.delete_selection();
                    }
                    return true;
                }
                0x56 => {
                    self.paste_from_clipboard();
                    return true;
                }
                0x08 => {
                    self.delete_word_backward();
                    return true;
                }
                0x2E => {
                    self.delete_word_forward();
                    return true;
                }
                0x25 => {
                    let target = prev_word_boundary(&self.text, self.caret_char_index);
                    self.set_caret(target, shift);
                    return true;
                }
                0x27 => {
                    let target = next_word_boundary(&self.text, self.caret_char_index);
                    self.set_caret(target, shift);
                    return true;
                }
                0x24 => {
                    self.set_caret(0, shift);
                    return true;
                }
                0x23 => {
                    self.set_caret(self.char_count(), shift);
                    return true;
                }
                _ => {}
            }
        }
        match vk {
            0x08 => {
                self.backspace();
                true
            }
            0x2E => {
                self.delete_forward();
                true
            }
            0x25 => {
                self.move_caret_by(-1, shift);
                true
            }
            0x27 => {
                self.move_caret_by(1, shift);
                true
            }
            0x24 => {
                self.set_caret(0, shift);
                true
            }
            0x23 => {
                self.set_caret(self.char_count(), shift);
                true
            }
            _ => false,
        }
    }

    /// Pointer-down helper for hex color inputs: delegates to standard caret
    /// placement, double-click select-all, and drag-selection without forcing
    /// select-all on a normal single click.
    pub fn handle_hex_pointer_down(&mut self, rect: DipRect, pt: DipPoint, shift: bool) -> bool {
        if self.state.disabled || !rect.contains(pt) {
            return false;
        }
        self.handle_pointer_down(rect, pt, shift)
    }

    fn paste_from_clipboard(&mut self) {
        if let Some(clip) = clipboard_get_text(
            preysense_platform::windows::Win32::Foundation::HWND::default(),
        ) {
            let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
            if !clean.is_empty() {
                self.insert_str(&clean);
            }
        }
    }

    fn paste_hex_text(&mut self, clip: &str) {
        let trimmed = clip.trim();
        let digits: String = trimmed
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(6)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if digits.len() == 6 {
            self.text = format!("#{digits}");
            self.caret_char_index = self.char_count();
            self.collapse_selection();
            self.reset_caret_blink();
            return;
        }
        let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
        if !clean.is_empty() {
            self.insert_str(&clean);
        }
        self.sanitize_hex_text();
    }

    /// Key-down helper for `#RRGGBB` hex color inputs: delegates to standard
    /// `handle_key_down` (arrows, Home/End, Shift-select, Backspace/Delete,
    /// Ctrl+A/C/X/V, Shift+Insert) and sanitizes pasted text to uppercase `#`
    /// plus up to 6 hex digits. Pasting a full 6-digit hex color replaces the
    /// current value even if it was not selected.
    pub fn handle_hex_key_down(&mut self, vk: u16, ctrl: bool, shift: bool) -> bool {
        if self.state.disabled {
            return false;
        }
        if (ctrl && vk == 0x56) || (shift && !ctrl && vk == 0x2D) {
            if let Some(clip) = clipboard_get_text(
                preysense_platform::windows::Win32::Foundation::HWND::default(),
            ) {
                self.paste_hex_text(&clip);
            }
            return true;
        }
        self.handle_key_down(vk, ctrl, shift)
    }

    /// Character input helper for `#RRGGBB` hex color inputs (7-char cap, `#`
    /// only at position 0, uppercase ASCII hex normalization, selection-aware).
    pub fn handle_hex_char(&mut self, ch: char) -> bool {
        if self.state.disabled || ch.is_control() {
            return false;
        }
        if ch != '#' && !ch.is_ascii_hexdigit() {
            return false;
        }
        let (sel_start, sel_len) = self
            .selected_range()
            .map(|(s, e)| (s, e - s))
            .unwrap_or((self.caret_char_index.min(self.char_count()), 0));
        let remaining_len = self.char_count().saturating_sub(sel_len);
        if ch == '#' {
            if sel_start != 0 {
                return false;
            }
            let keeps_existing_hash = self
                .text
                .chars()
                .enumerate()
                .any(|(i, c)| c == '#' && !(i >= sel_start && i < sel_start + sel_len));
            if keeps_existing_hash {
                return false;
            }
        }
        if remaining_len >= 7 {
            return false;
        }
        self.insert_char(ch.to_ascii_uppercase());
        true
    }

    /// Character input helper for decimal numeric inputs (`0-9` and at most one `.`,
    /// selection-aware, capped to `max_len` characters).
    pub fn handle_decimal_char(&mut self, ch: char, max_len: usize) -> bool {
        if self.state.disabled || ch.is_control() {
            return false;
        }
        if !ch.is_ascii_digit() && ch != '.' {
            return false;
        }
        let (sel_start, sel_len) = self
            .selected_range()
            .map(|(s, e)| (s, e - s))
            .unwrap_or((self.caret_char_index.min(self.char_count()), 0));
        let remaining_len = self.char_count().saturating_sub(sel_len);
        if remaining_len >= max_len {
            return false;
        }
        if ch == '.' {
            let keeps_dot = self
                .text
                .chars()
                .enumerate()
                .any(|(i, c)| c == '.' && !(i >= sel_start && i < sel_start + sel_len));
            if keeps_dot {
                return false;
            }
        }
        self.insert_char(ch);
        true
    }

    fn sanitize_hex_text(&mut self) {
        let trimmed = self.text.trim();
        let has_hash = trimmed.starts_with('#');
        let digits: String = trimmed
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(6)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let mut out = String::with_capacity(digits.len() + usize::from(has_hash));
        if has_hash {
            out.push('#');
        }
        out.push_str(&digits);
        self.text = out;
        self.caret_char_index = self.caret_char_index.min(self.char_count());
        self.collapse_selection();
    }

    pub fn horizontal_scroll(&self) -> f32 {
        let cache = self.paint_cache.borrow();
        if cache.valid {
            cache.scroll_x
        } else {
            0.0
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.state.disabled || ch.is_control() {
            return;
        }
        self.delete_selection();
        let byte = char_to_byte(&self.text, self.caret_char_index);
        self.text.insert(byte, ch);
        self.caret_char_index += 1;
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.state.disabled {
            return;
        }
        self.delete_selection();
        let byte = char_to_byte(&self.text, self.caret_char_index);
        self.text.insert_str(byte, s);
        self.caret_char_index += s.chars().count();
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn backspace(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        if self.caret_char_index == 0 {
            return;
        }
        let start = char_to_byte(&self.text, self.caret_char_index - 1);
        let end = char_to_byte(&self.text, self.caret_char_index);
        self.text.replace_range(start..end, "");
        self.caret_char_index -= 1;
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn delete_word_backward(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        if self.caret_char_index == 0 {
            return;
        }
        let target = prev_word_boundary(&self.text, self.caret_char_index);
        let start = char_to_byte(&self.text, target);
        let end = char_to_byte(&self.text, self.caret_char_index);
        self.text.replace_range(start..end, "");
        self.caret_char_index = target;
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn delete_word_forward(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        let count = self.char_count();
        if self.caret_char_index >= count {
            return;
        }
        let target = next_word_boundary(&self.text, self.caret_char_index);
        let start = char_to_byte(&self.text, self.caret_char_index);
        let end = char_to_byte(&self.text, target);
        self.text.replace_range(start..end, "");
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn delete_forward(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        let count = self.char_count();
        if self.caret_char_index >= count {
            return;
        }
        let start = char_to_byte(&self.text, self.caret_char_index);
        let end = char_to_byte(&self.text, self.caret_char_index + 1);
        self.text.replace_range(start..end, "");
        self.collapse_selection();
        self.reset_caret_blink();
    }

    pub fn move_caret(&mut self, delta: isize) {
        self.move_caret_by(delta, false);
    }

    pub fn move_caret_by(&mut self, delta: isize, extend: bool) {
        if !extend && let Some((start, end)) = self.selected_range() {
            self.caret_char_index = if delta < 0 { start } else { end };
            self.collapse_selection();
            return;
        }
        let max = self.char_count() as isize;
        let next = (self.caret_char_index as isize + delta).clamp(0, max) as usize;
        self.set_caret(next, extend);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.ime_composition.clear();
        self.caret_char_index = 0;
        self.collapse_selection();
    }

    pub fn content_rect(&self, field_rect: DipRect) -> DipRect {
        DipRect::new(
            field_rect.x + self.padding_x,
            field_rect.y,
            (field_rect.width - self.padding_x * 2.0).max(0.0),
            field_rect.height,
        )
    }

    pub fn ime_caret_rect(&self, field_rect: DipRect) -> DipRect {
        let inner = self.content_rect(field_rect);
        let cache = self.paint_cache.borrow();
        let prefix = if cache.valid {
            cache.caret_prefix_width
        } else {
            self.caret_char_index as f32 * 7.0
        };
        let origin = if cache.valid { cache.origin_x } else { inner.x };
        let scroll = if cache.valid { cache.scroll_x } else { 0.0 };
        caret_dip_rect(origin + prefix - scroll, inner)
    }

    fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selected_range() else {
            return false;
        };
        let start_b = char_to_byte(&self.text, start);
        let end_b = char_to_byte(&self.text, end);
        self.text.replace_range(start_b..end_b, "");
        self.caret_char_index = start;
        self.collapse_selection();
        true
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_with(canvas, rect, theme, locale, None, None)
    }

    /// Draws without cloning so `paint_cache` stays populated for accurate caret placement.
    pub fn draw_with(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        placeholder_override: Option<&str>,
        state_override: Option<InteractionState>,
    ) -> Result<(), RenderError> {
        let state = state_override.unwrap_or(self.state);
        draw_input_chrome(canvas, rect, input_surface_colors(self.focused, state, theme))?;
        let inner = self.content_rect(rect);
        draw_text_content(
            canvas,
            inner,
            TextPaint {
                text: &self.text,
                ime_comp: &self.ime_composition,
                placeholder: placeholder_override.unwrap_or(&self.placeholder),
                caret_idx: self.caret_char_index,
                selection: self.selected_range(),
                focused: self.focused,
                disabled: state.disabled,
                text_align: self.text_align,
                caret_blink_origin: self.caret_blink_origin,
            },
            theme,
            locale,
            Some(&self.paint_cache),
        )
    }
}

/// Search field matching `SearchTextBoxStyle`: 34 DIP high, left muted `Lucide.Search`
/// icon, inline clear button when non-empty, NO auto-focus on open, `Ctrl+F` focus helper.
#[derive(Debug, Clone)]
pub struct SearchBox {
    pub inner: TextBox,
    pub clear_hovered: bool,
}

impl SearchBox {
    pub fn new(placeholder: impl Into<String>) -> Self {
        let mut inner = TextBox::new(placeholder);
        inner.min_height = SpacingTokens::STANDARD_ACTION_HEIGHT;
        inner.padding_x = 0.0;
        Self {
            inner,
            clear_hovered: false,
        }
    }

    /// Predator/Nitro + G and `Ctrl+F` programmatic focus: caret ready, no bright ring.
    pub fn focus_for_typing(&mut self) {
        self.inner.focus_for_typing();
    }

    pub fn icon_rect(&self, rect: DipRect) -> DipRect {
        DipRect::new(
            rect.x + SEARCH_ICON_LEFT,
            rect.center_y() - SEARCH_ICON_SIZE * 0.5,
            SEARCH_ICON_SIZE,
            SEARCH_ICON_SIZE,
        )
    }

    pub fn text_rect(&self, rect: DipRect) -> DipRect {
        let clear_rect = self.clear_button_rect(rect);
        let right_pad = if clear_rect.is_some() {
            SEARCH_CLEAR_TEXT_GAP
        } else {
            SEARCH_EMPTY_RIGHT_PAD
        };
        DipRect::new(
            rect.x + SEARCH_TEXT_LEFT,
            rect.y,
            (rect.width - SEARCH_TEXT_LEFT - right_pad).max(0.0),
            rect.height,
        )
    }

    pub fn clear_button_rect(&self, rect: DipRect) -> Option<DipRect> {
        if self.inner.text().is_empty() && self.inner.ime_composition.is_empty() {
            return None;
        }
        Some(DipRect::new(
            rect.right() - SEARCH_CLEAR_RIGHT - SEARCH_CLEAR_SIZE,
            rect.center_y() - SEARCH_CLEAR_SIZE * 0.5,
            SEARCH_CLEAR_SIZE,
            SEARCH_CLEAR_SIZE,
        ))
    }

    pub fn handle_click(&mut self, rect: DipRect, pt: DipPoint) -> bool {
        if let Some(cr) = self.clear_button_rect(rect)
            && cr.contains(pt)
        {
            self.inner.clear();
            self.inner.focus_for_typing();
            return true;
        }
        false
    }

    pub fn place_caret_from_click(
        &mut self,
        rect: DipRect,
        pt: DipPoint,
        prefix_widths: &[f32],
        extend: bool,
    ) {
        let text = self.text_rect(rect);
        self.inner
            .place_caret_from_x(pt.x, text.x, prefix_widths, extend);
        self.inner.focused = true;
        self.inner.state.keyboard_focused = false;
    }

    /// Handles left-button press inside `rect`. Returns `true` if the inline clear button was clicked.
    pub fn handle_pointer_down(&mut self, rect: DipRect, pt: DipPoint, shift: bool) -> bool {
        if self.inner.state.disabled {
            return false;
        }
        if let Some(clear) = self.clear_button_rect(rect)
            && clear.contains(pt)
        {
            self.inner.clear();
            self.inner.focused = true;
            self.inner.state.keyboard_focused = false;
            self.inner.last_click = None;
            return true;
        }
        let text = self.text_rect(rect);
        let now = Instant::now();
        self.inner.focused = true;
        self.inner.state.keyboard_focused = false;
        if !shift && is_double_click(self.inner.last_click, now, pt) {
            self.inner.last_click = None;
            self.inner.select_all();
            return false;
        }
        let idx =
            caret_index_from_cache(&self.inner.paint_cache, pt.x, text, self.inner.char_count());
        self.inner.set_caret(idx, shift);
        self.inner.last_click = Some((now, pt));
        false
    }

    pub fn handle_pointer_drag(&mut self, rect: DipRect, pt: DipPoint) -> bool {
        if self.inner.state.disabled || !self.inner.focused {
            return false;
        }
        let text = self.text_rect(rect);
        let prev = (self.inner.caret_char_index, self.inner.selection_anchor);
        let idx =
            caret_index_from_cache(&self.inner.paint_cache, pt.x, text, self.inner.char_count());
        self.inner.set_caret(idx, true);
        (self.inner.caret_char_index, self.inner.selection_anchor) != prev
    }

    pub fn handle_key_down(&mut self, vk: u16, ctrl: bool, shift: bool) -> bool {
        self.inner.handle_key_down(vk, ctrl, shift)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_with_placeholder(canvas, rect, theme, locale, None)
    }

    /// Draws without cloning so `paint_cache` stays populated for accurate caret placement.
    pub fn draw_with_placeholder(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        placeholder_override: Option<&str>,
    ) -> Result<(), RenderError> {
        let box_rect = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            if rect.height > 0.0 {
                rect.height
            } else {
                SpacingTokens::STANDARD_ACTION_HEIGHT
            },
        );
        draw_input_chrome(
            canvas,
            box_rect,
            input_surface_colors(self.inner.focused, self.inner.state, theme),
        )?;
        let icon_color = if self.inner.state.disabled {
            theme.text_muted.with_alpha(160)
        } else {
            theme.text_muted
        };
        ThemedIcon::stroke("Lucide.Search").draw(canvas, self.icon_rect(box_rect), icon_color)?;

        let text_rect = self.text_rect(box_rect);
        draw_text_content(
            canvas,
            text_rect,
            TextPaint {
                text: self.inner.text(),
                ime_comp: &self.inner.ime_composition,
                placeholder: placeholder_override.unwrap_or(&self.inner.placeholder),
                caret_idx: self.inner.caret_char_index,
                selection: self.inner.selected_range(),
                focused: self.inner.focused,
                disabled: self.inner.state.disabled,
                text_align: self.inner.text_align,
                caret_blink_origin: self.inner.caret_blink_origin,
            },
            theme,
            locale,
            Some(&self.inner.paint_cache),
        )?;

        if let Some(cr) = self.clear_button_rect(box_rect) {
            if self.clear_hovered && !self.inner.state.disabled {
                canvas.fill_rounded_rect(cr, RadiiTokens::CHECKBOX, theme.button_hover)?;
            }
            let x_icon = DipRect::new(cr.center_x() - 6.0, cr.center_y() - 6.0, 12.0, 12.0);
            let fg = if self.inner.state.disabled {
                theme.text_muted
            } else if self.clear_hovered {
                theme.text_primary
            } else {
                theme.text_muted
            };
            ThemedIcon::stroke("Lucide.X").draw(canvas, x_icon, fg)?;
        }
        Ok(())
    }
}

/// Masked secret input matching `RoundedPasswordBoxStyle` (never prints plaintext in `Debug`).
#[derive(Clone)]
pub struct PasswordBox {
    secret: String,
    pub placeholder: String,
    pub focused: bool,
    pub state: InteractionState,
    pub automation_id: String,
    pub caret_char_index: usize,
    selection_anchor: Option<usize>,
    last_click: Option<(Instant, DipPoint)>,
    caret_blink_origin: Instant,
    paint_cache: RefCell<PaintCache>,
}

impl core::fmt::Debug for PasswordBox {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PasswordBox")
            .field("len", &self.secret.chars().count())
            .field("focused", &self.focused)
            .field("caret_char_index", &self.caret_char_index)
            .field("automation_id", &self.automation_id)
            .finish()
    }
}

impl PasswordBox {
    pub fn new(placeholder: impl Into<String>) -> Self {
        Self {
            secret: String::new(),
            placeholder: placeholder.into(),
            focused: false,
            state: InteractionState::default(),
            automation_id: String::new(),
            caret_char_index: 0,
            selection_anchor: None,
            last_click: None,
            caret_blink_origin: Instant::now(),
            paint_cache: RefCell::new(PaintCache::default()),
        }
    }

    pub fn reset_caret_blink(&mut self) {
        self.caret_blink_origin = Instant::now();
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }

    pub fn set_secret(&mut self, value: impl Into<String>) {
        self.secret = value.into();
        self.caret_char_index = self.char_count();
        self.selection_anchor = None;
    }

    pub fn masked_display(&self) -> String {
        MASK_BULLET.to_string().repeat(self.char_count())
    }

    pub fn focus_for_typing(&mut self) {
        self.focused = true;
        self.state.keyboard_focused = false;
        self.caret_char_index = self.char_count();
        self.selection_anchor = None;
        self.reset_caret_blink();
    }

    pub fn collapse_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn select_all(&mut self) {
        let count = self.char_count();
        if count == 0 {
            self.caret_char_index = 0;
            self.selection_anchor = None;
            return;
        }
        self.selection_anchor = Some(0);
        self.caret_char_index = count;
    }

    pub fn selected_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let caret = self.caret_char_index.min(self.char_count());
        let anchor = anchor.min(self.char_count());
        if anchor == caret {
            None
        } else {
            Some((anchor.min(caret), anchor.max(caret)))
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.state.disabled || ch.is_control() {
            return;
        }
        self.delete_selection();
        let byte = char_to_byte(&self.secret, self.caret_char_index);
        self.secret.insert(byte, ch);
        self.caret_char_index += 1;
        self.selection_anchor = None;
        self.reset_caret_blink();
    }

    pub fn backspace(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        if self.caret_char_index == 0 {
            return;
        }
        let start = char_to_byte(&self.secret, self.caret_char_index - 1);
        let end = char_to_byte(&self.secret, self.caret_char_index);
        self.secret.replace_range(start..end, "");
        self.caret_char_index -= 1;
        self.selection_anchor = None;
        self.reset_caret_blink();
    }

    pub fn delete_forward(&mut self) {
        if self.state.disabled {
            return;
        }
        if self.delete_selection() {
            self.reset_caret_blink();
            return;
        }
        if self.caret_char_index >= self.char_count() {
            return;
        }
        let start = char_to_byte(&self.secret, self.caret_char_index);
        let end = char_to_byte(&self.secret, self.caret_char_index + 1);
        self.secret.replace_range(start..end, "");
        self.selection_anchor = None;
        self.reset_caret_blink();
    }

    pub fn move_caret_by(&mut self, delta: isize, extend: bool) {
        if !extend && let Some((start, end)) = self.selected_range() {
            self.caret_char_index = if delta < 0 { start } else { end };
            self.selection_anchor = None;
            return;
        }
        let max = self.char_count() as isize;
        let next = (self.caret_char_index as isize + delta).clamp(0, max) as usize;
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret_char_index.min(self.char_count()));
            }
        } else {
            self.selection_anchor = None;
        }
        self.caret_char_index = next;
        if self.selection_anchor == Some(self.caret_char_index) {
            self.selection_anchor = None;
        }
    }

    pub fn set_caret(&mut self, index: usize, extend: bool) {
        let index = index.min(self.char_count());
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret_char_index.min(self.char_count()));
            }
        } else {
            self.selection_anchor = None;
        }
        self.caret_char_index = index;
        if self.selection_anchor == Some(self.caret_char_index) {
            self.selection_anchor = None;
        }
        self.reset_caret_blink();
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.state.disabled {
            return;
        }
        self.delete_selection();
        let byte = char_to_byte(&self.secret, self.caret_char_index);
        self.secret.insert_str(byte, s);
        self.caret_char_index += s.chars().count();
        self.selection_anchor = None;
        self.reset_caret_blink();
    }

    pub fn handle_pointer_down(&mut self, field_rect: DipRect, pt: DipPoint, shift: bool) -> bool {
        if self.state.disabled {
            return false;
        }
        let now = Instant::now();
        self.focused = true;
        self.state.keyboard_focused = false;
        self.caret_blink_origin = now;
        if !shift && is_double_click(self.last_click, now, pt) {
            self.last_click = None;
            self.select_all();
            return true;
        }
        let inner = self.content_rect(field_rect);
        let idx = caret_index_from_cache(&self.paint_cache, pt.x, inner, self.char_count());
        self.set_caret(idx, shift);
        self.last_click = Some((now, pt));
        true
    }

    pub fn handle_pointer_drag(&mut self, field_rect: DipRect, pt: DipPoint) -> bool {
        if self.state.disabled || !self.focused {
            return false;
        }
        let prev = (self.caret_char_index, self.selection_anchor);
        let inner = self.content_rect(field_rect);
        let idx = caret_index_from_cache(&self.paint_cache, pt.x, inner, self.char_count());
        self.set_caret(idx, true);
        (self.caret_char_index, self.selection_anchor) != prev
    }

    pub fn handle_key_down(&mut self, vk: u16, ctrl: bool, shift: bool) -> bool {
        if self.state.disabled {
            return false;
        }
        if shift && !ctrl && vk == 0x2D {
            if let Some(clip) = clipboard_get_text(
                preysense_platform::windows::Win32::Foundation::HWND::default(),
            ) {
                let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
                if !clean.is_empty() {
                    self.insert_str(&clean);
                }
            }
            return true;
        }
        if ctrl {
            match vk {
                0x41 => {
                    self.select_all();
                    return true;
                }
                0x56 => {
                    if let Some(clip) = clipboard_get_text(
                        preysense_platform::windows::Win32::Foundation::HWND::default(),
                    ) {
                        let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            self.insert_str(&clean);
                        }
                    }
                    return true;
                }
                // Intentionally disallow Ctrl+C / Ctrl+X on masked secrets.
                0x43 | 0x58 => return true,
                _ => {}
            }
        }
        match vk {
            0x08 => {
                self.backspace();
                true
            }
            0x2E => {
                self.delete_forward();
                true
            }
            0x25 => {
                self.move_caret_by(-1, shift);
                true
            }
            0x27 => {
                self.move_caret_by(1, shift);
                true
            }
            0x24 => {
                self.set_caret(0, shift);
                true
            }
            0x23 => {
                self.set_caret(self.char_count(), shift);
                true
            }
            _ => false,
        }
    }

    pub fn content_rect(&self, field_rect: DipRect) -> DipRect {
        DipRect::new(
            field_rect.x + TEXT_PAD_X,
            field_rect.y,
            (field_rect.width - TEXT_PAD_X * 2.0).max(0.0),
            field_rect.height,
        )
    }

    pub fn ime_caret_rect(&self, field_rect: DipRect) -> DipRect {
        let inner = self.content_rect(field_rect);
        let cache = self.paint_cache.borrow();
        let prefix = if cache.valid {
            cache.caret_prefix_width
        } else {
            self.caret_char_index as f32 * 7.0
        };
        let origin = if cache.valid { cache.origin_x } else { inner.x };
        let scroll = if cache.valid { cache.scroll_x } else { 0.0 };
        caret_dip_rect(origin + prefix - scroll, inner)
    }

    fn char_count(&self) -> usize {
        self.secret.chars().count()
    }

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selected_range() else {
            return false;
        };
        let start_b = char_to_byte(&self.secret, start);
        let end_b = char_to_byte(&self.secret, end);
        self.secret.replace_range(start_b..end_b, "");
        self.caret_char_index = start;
        self.selection_anchor = None;
        true
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_with_placeholder(canvas, rect, theme, locale, None)
    }

    /// Draws without cloning so `paint_cache` stays populated for accurate caret placement.
    pub fn draw_with_placeholder(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        placeholder_override: Option<&str>,
    ) -> Result<(), RenderError> {
        draw_input_chrome(
            canvas,
            rect,
            input_surface_colors(self.focused, self.state, theme),
        )?;
        const STATIC_BULLETS: &str =
            "••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••";
        let char_count = self.char_count();
        let masked_owned;
        let masked: &str = if char_count <= 64 {
            &STATIC_BULLETS[..char_count * MASK_BULLET.len_utf8()]
        } else {
            masked_owned = "•".repeat(char_count);
            &masked_owned
        };
        draw_text_content(
            canvas,
            self.content_rect(rect),
            TextPaint {
                text: masked,
                ime_comp: "",
                placeholder: placeholder_override.unwrap_or(&self.placeholder),
                caret_idx: self.caret_char_index.min(char_count),
                selection: self.selected_range(),
                focused: self.focused,
                disabled: self.state.disabled,
                text_align: TextAlign::Leading,
                caret_blink_origin: self.caret_blink_origin,
            },
            theme,
            locale,
            Some(&self.paint_cache),
        )
    }
}

struct TextPaint<'a> {
    text: &'a str,
    ime_comp: &'a str,
    placeholder: &'a str,
    caret_idx: usize,
    selection: Option<(usize, usize)>,
    focused: bool,
    disabled: bool,
    text_align: TextAlign,
    caret_blink_origin: Instant,
}

fn draw_input_chrome(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    (bg, border): (Rgba, Rgba),
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
    if border.a > 0 {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, border, 1.0)?;
    }
    Ok(())
}

fn caret_dip_rect(cx: f32, inner: DipRect) -> DipRect {
    let height = CARET_HEIGHT.min((inner.height - 8.0).max(12.0));
    DipRect::new(cx, inner.center_y() - height * 0.5, CARET_WIDTH, height)
}

fn input_format(locale: &str, text_align: TextAlign) -> TextFormatSpec<'_> {
    TextFormatSpec::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Normal,
        locale,
    )
    .with_align(text_align, VerticalAlign::Center)
}

fn leading_format(locale: &str) -> TextFormatSpec<'_> {
    input_format(locale, TextAlign::Leading)
}

fn measure_width(
    canvas: &mut Canvas<'_>,
    text: &str,
    fmt: TextFormatSpec<'_>,
    height: f32,
) -> Result<f32, RenderError> {
    if text.is_empty() {
        return Ok(0.0);
    }
    Ok(canvas
        .text_cache_mut()
        .measure_text_spec(text, fmt, MEASURE_MAX_WIDTH, height.max(1.0), None)?
        .width)
}

fn draw_text_content(
    canvas: &mut Canvas<'_>,
    inner: DipRect,
    paint: TextPaint<'_>,
    theme: &ThemeTokens,
    locale: &str,
    cache: Option<&RefCell<PaintCache>>,
) -> Result<(), RenderError> {
    canvas.push_clip(inner);
    let result = draw_text_content_clipped(canvas, inner, paint, theme, locale, cache);
    canvas.pop_clip();
    result
}

fn draw_text_content_clipped(
    canvas: &mut Canvas<'_>,
    inner: DipRect,
    paint: TextPaint<'_>,
    theme: &ThemeTokens,
    locale: &str,
    cache: Option<&RefCell<PaintCache>>,
) -> Result<(), RenderError> {
    let fmt = leading_format(locale);
    if paint.text.is_empty() && paint.ime_comp.is_empty() {
        if !paint.placeholder.is_empty() {
            let placeholder_fmt = input_format(locale, paint.text_align);
            let placeholder_rect = if paint.text_align == TextAlign::Leading {
                DipRect::new(
                    inner.x + PLACEHOLDER_INSET,
                    inner.y,
                    (inner.width - PLACEHOLDER_INSET).max(0.0),
                    inner.height,
                )
            } else {
                inner
            };
            canvas.draw_text_spec(
                paint.placeholder,
                placeholder_rect,
                placeholder_fmt,
                theme.text_muted,
                None,
            )?;
        }
        if paint.focused && !paint.disabled {
            record_active_caret_blink(paint.caret_blink_origin);
            let cx = match paint.text_align {
                TextAlign::Center => inner.center_x(),
                TextAlign::Trailing => inner.right() - CARET_WIDTH,
                TextAlign::Leading => inner.x,
            };
            if is_caret_visible(paint.caret_blink_origin, Instant::now()) {
                canvas.fill_rect(caret_dip_rect(cx, inner), theme.accent)?;
            }
            store_empty_paint_cache(cache, cx, locale);
        } else {
            store_empty_paint_cache(cache, inner.x, locale);
        }
        return Ok(());
    }

    let displayed: Cow<'_, str> = if paint.ime_comp.is_empty() {
        Cow::Borrowed(paint.text)
    } else {
        let byte = char_to_byte(paint.text, paint.caret_idx);
        let mut combined = String::with_capacity(paint.text.len() + paint.ime_comp.len());
        combined.push_str(&paint.text[..byte]);
        combined.push_str(paint.ime_comp);
        combined.push_str(&paint.text[byte..]);
        Cow::Owned(combined)
    };

    let displayed_chars = displayed.chars().count();
    let needs_prefix_rebuild = cache.is_none_or(|c| {
        let b = c.borrow();
        !b.valid
            || b.last_text != displayed.as_ref()
            || b.last_locale != locale
            || b.prefix_widths.len() != displayed_chars + 1
    });
    let mut rebuilt_widths: Option<Vec<f32>> = None;
    if needs_prefix_rebuild {
        let mut widths = Vec::with_capacity(displayed_chars + 1);
        widths.push(0.0);
        for (idx, ch) in displayed.char_indices() {
            let end = idx + ch.len_utf8();
            widths.push(measure_width(canvas, &displayed[..end], fmt, inner.height)?);
        }
        rebuilt_widths = Some(widths);
    }

    let (full_width, prefix_width, sel_widths) = {
        let cached_guard = cache.map(|c| c.borrow());
        let widths: &[f32] = match (&rebuilt_widths, &cached_guard) {
            (Some(w), _) => w.as_slice(),
            (None, Some(g)) => g.prefix_widths.as_slice(),
            (None, None) => &[],
        };
        let full_w = widths.last().copied().unwrap_or(0.0);
        let prefix_chars = (paint.caret_idx + paint.ime_comp.chars().count()).min(displayed_chars);
        let pref_w = widths.get(prefix_chars).copied().unwrap_or(full_w);
        let sel_w = paint.selection.map(|(s, e)| {
            let s_idx = s.min(displayed_chars);
            let e_idx = (e + paint.ime_comp.chars().count()).min(displayed_chars);
            (
                widths.get(s_idx).copied().unwrap_or(0.0),
                widths.get(e_idx).copied().unwrap_or(full_w),
            )
        });
        (full_w, pref_w, sel_w)
    };

    let start_x = aligned_start_x(inner, paint.text_align, full_width);
    let caret_unscrolled = start_x + prefix_width;
    let content_width = full_width.max(prefix_width);
    let scroll = if paint.focused && !paint.disabled {
        let previous = cache.map(|c| c.borrow().scroll_x).unwrap_or(0.0);
        scroll_to_keep_caret(
            previous,
            caret_unscrolled,
            inner.x,
            inner.right(),
            content_width,
        )
    } else {
        0.0
    };
    if let Some(cache) = cache {
        let mut c = cache.borrow_mut();
        c.origin_x = start_x;
        c.scroll_x = scroll;
        c.caret_prefix_width = prefix_width;
        if let Some(widths) = rebuilt_widths {
            c.last_text.clear();
            c.last_text.push_str(&displayed);
            c.last_locale.clear();
            c.last_locale.push_str(locale);
            c.prefix_widths = widths;
        }
        c.valid = true;
    }

    if let Some((start_w, end_w)) = sel_widths
        && paint.focused
        && !paint.disabled
    {
        let sel_x = start_x + start_w - scroll;
        let sel_w = (end_w - start_w).max(0.0);
        if sel_w > 0.0 {
            let sel_h = CARET_HEIGHT.min((inner.height - 8.0).max(12.0));
            canvas.fill_rect(
                DipRect::new(sel_x, inner.center_y() - sel_h * 0.5, sel_w, sel_h),
                theme.accent.with_alpha(0x66),
            )?;
        }
    }

    let fg = if paint.disabled {
        theme.text_muted
    } else {
        theme.text_primary
    };
    let draw_width = content_width + CARET_EDGE_PAD;
    let text_rect = DipRect::new(start_x - scroll, inner.y, draw_width.max(1.0), inner.height);
    canvas.draw_text_spec(&displayed, text_rect, fmt, fg, None)?;

    if !paint.ime_comp.is_empty() {
        let ime_start = paint.caret_idx;
        let ime_end = ime_start + paint.ime_comp.chars().count();
        let ime_start_b = char_to_byte(&displayed, ime_start.min(displayed_chars));
        let ime_end_b = char_to_byte(&displayed, ime_end.min(displayed_chars));
        let ime_start_w = measure_width(canvas, &displayed[..ime_start_b], fmt, inner.height)?;
        let ime_end_w = measure_width(canvas, &displayed[..ime_end_b], fmt, inner.height)?;
        let ux = start_x + ime_start_w - scroll;
        let uw = (ime_end_w - ime_start_w).max(1.0);
        canvas.fill_rect(
            DipRect::new(ux, inner.center_y() + CARET_HEIGHT * 0.5, uw, 1.0),
            theme.accent_muted,
        )?;
    }

    if paint.focused && !paint.disabled {
        record_active_caret_blink(paint.caret_blink_origin);
        if is_caret_visible(paint.caret_blink_origin, Instant::now()) {
            let cx = (caret_unscrolled - scroll).clamp(inner.x, inner.right() - CARET_WIDTH);
            canvas.fill_rect(caret_dip_rect(cx, inner), theme.accent)?;
        }
    }
    Ok(())
}

fn aligned_start_x(inner: DipRect, text_align: TextAlign, full_width: f32) -> f32 {
    match text_align {
        TextAlign::Leading => inner.x,
        TextAlign::Center => {
            if full_width <= inner.width {
                (inner.center_x() - full_width * 0.5).max(inner.x)
            } else {
                inner.x
            }
        }
        TextAlign::Trailing => {
            if full_width <= inner.width {
                (inner.right() - full_width).max(inner.x)
            } else {
                inner.x
            }
        }
    }
}

fn store_empty_paint_cache(cache: Option<&RefCell<PaintCache>>, origin_x: f32, locale: &str) {
    if let Some(cache) = cache {
        let mut c = cache.borrow_mut();
        c.origin_x = origin_x;
        c.scroll_x = 0.0;
        c.caret_prefix_width = 0.0;
        c.last_text.clear();
        c.last_locale.clear();
        c.last_locale.push_str(locale);
        c.prefix_widths.clear();
        c.prefix_widths.push(0.0);
        c.valid = true;
    }
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programmatic_and_pointer_focus_use_understated_border_not_bright_ring() {
        let theme = ThemeTokens::default();
        let pointer = InteractionState {
            hovered: false,
            pressed: false,
            disabled: false,
            keyboard_focused: false,
        };
        let (bg, border) = input_surface_colors(true, pointer, &theme);
        assert_eq!(bg, theme.input_focus_bg);
        assert_eq!(border, theme.border_main);
        assert_ne!(border, theme.accent);
        assert_ne!(border, theme.control_focused_border);
        assert_ne!(border, theme.accent_muted);

        let mut search = SearchBox::new("Search Games");
        search.focus_for_typing();
        assert!(search.inner.focused);
        assert!(!search.inner.state.keyboard_focused);
        let (_, search_border) =
            input_surface_colors(search.inner.focused, search.inner.state, &theme);
        assert_eq!(search_border, theme.border_main);
        assert_ne!(search_border, theme.control_focused_border);

        let dark = ThemeTokens::resolve(
            preysense_contracts::domain::ApplicationTheme::Dark,
            None,
            None,
            false,
        );
        let (_, dark_border) = input_surface_colors(true, pointer, &dark);
        assert_eq!(dark_border, dark.border_main);
        assert_ne!(dark_border, dark.accent);
        assert_ne!(dark_border, dark.control_focused_border);
    }

    #[test]
    fn keyboard_focus_uses_accent_muted_and_hover_is_subtle() {
        let theme = ThemeTokens::default();
        let keyboard = InteractionState {
            hovered: false,
            pressed: false,
            disabled: false,
            keyboard_focused: true,
        };
        let (bg, border) = input_surface_colors(true, keyboard, &theme);
        assert_eq!(bg, theme.input_focus_bg);
        assert_eq!(border, theme.accent_muted);

        let hover = InteractionState {
            hovered: true,
            pressed: false,
            disabled: false,
            keyboard_focused: false,
        };
        let (hover_bg, hover_border) = input_surface_colors(false, hover, &theme);
        assert_eq!(hover_bg, theme.button_hover);
        assert_eq!(hover_border, theme.border_main);

        let disabled = InteractionState {
            hovered: true,
            pressed: false,
            disabled: true,
            keyboard_focused: true,
        };
        let (dis_bg, dis_border) = input_surface_colors(true, disabled, &theme);
        assert_eq!(dis_bg, theme.disabled_control);
        assert_eq!(dis_border, Rgba::TRANSPARENT);
    }

    #[test]
    fn selection_replaces_on_insert_and_collapses_on_arrow() {
        let mut box_ = TextBox::new("");
        box_.set_text("Portal");
        box_.select_all();
        assert_eq!(box_.selected_text(), "Portal");
        box_.insert_char('H');
        assert_eq!(box_.text(), "H");
        assert!(box_.selected_range().is_none());

        box_.set_text("Hades");
        box_.set_caret(1, false);
        box_.move_caret_by(3, true);
        assert_eq!(box_.selected_text(), "ade");
        box_.move_caret(-1);
        assert_eq!(box_.caret_char_index, 1);
        assert!(box_.selected_range().is_none());
        box_.backspace();
        assert_eq!(box_.text(), "ades");
    }

    #[test]
    fn long_text_scroll_keeps_caret_inside_viewport() {
        let viewport_left = 10.0;
        let viewport_right = 110.0;
        let content_width = 260.0;
        let caret_at_end = 10.0 + 250.0;
        let scroll = scroll_to_keep_caret(
            0.0,
            caret_at_end,
            viewport_left,
            viewport_right,
            content_width,
        );
        assert!(scroll > 0.0);
        let caret_view = caret_at_end - scroll;
        assert!(caret_view <= viewport_right - CARET_EDGE_PAD);
        assert!(caret_view >= viewport_left);

        let caret_home = 10.0;
        let scrolled_home =
            scroll_to_keep_caret(scroll, caret_home, viewport_left, viewport_right, content_width);
        assert_eq!(scrolled_home, 0.0);

        let fitted = scroll_to_keep_caret(12.0, 40.0, 0.0, 120.0, 80.0);
        assert_eq!(fitted, 0.0);
    }

    #[test]
    fn caret_hit_testing_and_search_metrics_match_fluent_insets() {
        let widths = [0.0, 8.0, 16.0, 24.0];
        assert_eq!(caret_index_from_x(0.0, 0.0, &widths), 0);
        assert_eq!(caret_index_from_x(5.0, 0.0, &widths), 1);
        assert_eq!(caret_index_from_x(20.0, 0.0, &widths), 3);

        let mut field = TextBox::new("");
        field.set_text("abc");
        field.place_caret_from_x(5.0, 0.0, &widths, false);
        assert_eq!(field.caret_char_index, 1);
        field.place_caret_from_x(20.0, 0.0, &widths, true);
        assert_eq!(field.selected_range(), Some((1, 3)));

        let search = SearchBox::new("Search Games");
        let rect = DipRect::new(16.0, 46.0, 528.0, 34.0);
        let icon = search.icon_rect(rect);
        assert_eq!(icon.x, 27.0);
        assert_eq!(icon.width, 14.0);
        assert_eq!(icon.height, 14.0);
        assert!((icon.center_y() - rect.center_y()).abs() < 0.01);
        assert!(search.clear_button_rect(rect).is_none());

        let mut filled = SearchBox::new("Search Games");
        filled.inner.set_text("Hades");
        let clear = filled.clear_button_rect(rect).expect("clear button");
        assert_eq!(clear.width, 22.0);
        assert_eq!(clear.height, 22.0);
        assert_eq!(clear.right(), rect.right() - 6.0);
        let text = filled.text_rect(rect);
        assert_eq!(text.x, rect.x + 33.0);
        assert!(text.right() <= clear.x);
    }

    #[test]
    fn masked_password_never_exposes_secret_and_keeps_editing() {
        let mut password = PasswordBox::new("SteamGridDB API Key");
        password.set_secret("sgdb_secret_123");
        assert_eq!(password.masked_display(), "•••••••••••••••");
        assert!(!format!("{password:?}").contains("sgdb_secret_123"));
        password.select_all();
        password.insert_char('x');
        assert_eq!(password.secret(), "x");
        assert_eq!(password.masked_display(), "•");
        password.backspace();
        assert!(password.secret().is_empty());
        assert!(!format!("{password:?}").contains("secret"));
    }

    #[test]
    fn clear_button_click_empties_search_and_keeps_quiet_focus() {
        let mut search = SearchBox::new("Search Games");
        search.inner.set_text("Celeste");
        let rect = DipRect::new(0.0, 0.0, 240.0, 34.0);
        let clear = search.clear_button_rect(rect).unwrap();
        assert!(search.handle_click(rect, DipPoint::new(clear.center_x(), clear.center_y())));
        assert!(search.inner.text().is_empty());
        assert!(search.inner.focused);
        assert!(!search.inner.state.keyboard_focused);
    }

    #[test]
    fn text_box_pointer_click_drag_double_click_and_shift_selection() {
        let mut field = TextBox::new("#000000");
        field.set_text("#ABCDEF");
        let rect = DipRect::new(0.0, 0.0, 120.0, 30.0);

        // Single click focuses and places caret; drag extends selection.
        assert!(field.handle_pointer_down(rect, DipPoint::new(14.0, 15.0), false));
        assert!(field.focused);
        assert!(field.selected_range().is_none());
        assert!(field.handle_pointer_drag(rect, DipPoint::new(110.0, 15.0)));
        assert!(field.selected_range().is_some());

        // Shift+Left/Right/Home/End and Ctrl+A update selection cleanly.
        assert!(field.handle_key_down(0x41, true, false));
        assert_eq!(field.selected_range(), Some((0, 7)));
        field.insert_char('X');
        assert_eq!(field.text(), "X");
        assert!(field.selected_range().is_none());

        // Double-click selects all text.
        field.set_text("#123456");
        let p = DipPoint::new(40.0, 15.0);
        assert!(field.handle_pointer_down(rect, p, false));
        assert!(field.handle_pointer_down(rect, p, false));
        assert_eq!(field.selected_range(), Some((0, 7)));
    }

    #[test]
    fn text_box_ctrl_word_navigation_selection_deletion_and_blink() {
        let mut field = TextBox::new("");
        field.set_text("hello world foo-bar");
        assert_eq!(field.caret_char_index, 19);

        // Ctrl+Left jumps by punctuation/word boundaries.
        assert!(field.handle_key_down(0x25, true, false));
        assert_eq!(field.caret_char_index, 16); // "bar"
        assert!(field.handle_key_down(0x25, true, false));
        assert_eq!(field.caret_char_index, 15); // "-"
        assert!(field.handle_key_down(0x25, true, true));
        assert_eq!(field.selected_text(), "foo");

        // Ctrl+Backspace deletes the selection when active.
        assert!(field.handle_key_down(0x08, true, false));
        assert_eq!(field.text(), "hello world -bar");

        // Ctrl+Right skips punctuation then whitespace.
        assert!(field.handle_key_down(0x27, true, false));
        assert_eq!(field.caret_char_index, 13);

        // Ctrl+Home jumps to start; Ctrl+Delete deletes first word + trailing space.
        assert!(field.handle_key_down(0x24, true, false));
        assert_eq!(field.caret_char_index, 0);
        assert!(field.handle_key_down(0x2E, true, false));
        assert_eq!(field.text(), "world -bar");

        // Caret blink toggles on a 530 ms half-period.
        let origin = Instant::now();
        assert!(is_caret_visible(origin, origin));
        assert!(!is_caret_visible(origin, origin + CARET_BLINK_HALF_PERIOD));
        assert!(is_caret_visible(origin, origin + CARET_BLINK_HALF_PERIOD * 2));
        begin_caret_blink_frame();
        assert_eq!(next_caret_blink_deadline(origin), None);
        record_active_caret_blink(origin);
        assert_eq!(
            next_caret_blink_deadline(origin + Duration::from_millis(100)),
            Some(origin + CARET_BLINK_HALF_PERIOD)
        );
    }

    #[test]
    fn hex_paste_replaces_existing_value_without_selection() {
        let mut field = TextBox::new("#000000");
        field.set_text("#00AEC7");
        field.set_caret(field.char_count(), false);

        field.paste_hex_text("  #ff00aa\r\n");
        assert_eq!(field.text(), "#FF00AA");
        assert_eq!(field.caret_char_index, 7);

        field.paste_hex_text("12bc34");
        assert_eq!(field.text(), "#12BC34");

        field.paste_hex_text("not-a-color");
        assert_eq!(field.text(), "#12BC34");
    }
}
