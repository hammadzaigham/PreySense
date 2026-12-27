//! Shared text inputs matching `RoundedTextBoxStyle`, `SearchTextBoxStyle`,
//! and `RoundedPasswordBoxStyle` (`DESIGN.md` + `SearchBoxBehavior.cs`).

use std::borrow::Cow;

use crate::dpi::{DipPoint, DipRect};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::{InteractionState, ThemedIcon};

fn resolve_input_surface(
    focused: bool,
    state: InteractionState,
    theme: &ThemeTokens,
) -> (Rgba, Rgba) {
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
    pub automation_id: String,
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
            padding_x: 8.0,
            automation_id: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret_char_index = self.text.chars().count();
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.state.disabled || ch.is_control() {
            return;
        }
        let byte = char_to_byte(&self.text, self.caret_char_index);
        self.text.insert(byte, ch);
        self.caret_char_index += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.state.disabled {
            return;
        }
        let byte = char_to_byte(&self.text, self.caret_char_index);
        self.text.insert_str(byte, s);
        self.caret_char_index += s.chars().count();
    }

    pub fn backspace(&mut self) {
        if self.state.disabled || self.caret_char_index == 0 {
            return;
        }
        let start = char_to_byte(&self.text, self.caret_char_index - 1);
        let end = char_to_byte(&self.text, self.caret_char_index);
        self.text.replace_range(start..end, "");
        self.caret_char_index -= 1;
    }

    pub fn delete_forward(&mut self) {
        let count = self.text.chars().count();
        if self.state.disabled || self.caret_char_index >= count {
            return;
        }
        let start = char_to_byte(&self.text, self.caret_char_index);
        let end = char_to_byte(&self.text, self.caret_char_index + 1);
        self.text.replace_range(start..end, "");
    }

    pub fn move_caret(&mut self, delta: isize) {
        let max = self.text.chars().count() as isize;
        self.caret_char_index = (self.caret_char_index as isize + delta).clamp(0, max) as usize;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.ime_composition.clear();
        self.caret_char_index = 0;
    }

    pub fn ime_caret_rect(&self, field_rect: DipRect) -> DipRect {
        DipRect::new(
            field_rect.x
                + self.padding_x
                + (self.caret_char_index as f32 * 7.0).min((field_rect.width - 20.0).max(0.0)),
            field_rect.y + 4.0,
            2.0,
            (field_rect.height - 8.0).max(12.0),
        )
    }

    fn resolve_surface(&self, theme: &ThemeTokens) -> (Rgba, Rgba) {
        resolve_input_surface(self.focused, self.state, theme)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (bg, border) = self.resolve_surface(theme);
        canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
        if border.a > 0 {
            canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, border, 1.0)?;
        }
        let inner = DipRect::new(
            rect.x + self.padding_x,
            rect.y,
            (rect.width - self.padding_x * 2.0).max(0.0),
            rect.height,
        );
        draw_text_content(
            canvas,
            inner,
            &self.text,
            &self.ime_composition,
            &self.placeholder,
            self.caret_char_index,
            self.focused,
            self.state.disabled,
            theme,
            locale,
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

    pub fn clear_button_rect(&self, rect: DipRect) -> Option<DipRect> {
        if self.inner.text().is_empty() && self.inner.ime_composition.is_empty() {
            return None;
        }
        Some(DipRect::new(
            rect.right() - 28.0,
            rect.center_y() - 11.0,
            22.0,
            22.0,
        ))
    }

    pub fn handle_click(&mut self, rect: DipRect, pt: DipPoint) -> bool {
        if let Some(cr) = self.clear_button_rect(rect)
            && cr.contains(pt)
        {
            self.inner.clear();
            self.inner.focused = true;
            return true;
        }
        false
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let box_rect = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        );
        let (bg, border) = self.inner.resolve_surface(theme);
        canvas.fill_rounded_rect(box_rect, RadiiTokens::CONTROL, bg)?;
        if border.a > 0 {
            canvas.stroke_rounded_rect(box_rect, RadiiTokens::CONTROL, border, 1.0)?;
        }
        let icon_rect = DipRect::new(box_rect.x + 11.0, box_rect.center_y() - 7.0, 14.0, 14.0);
        ThemedIcon::stroke("Lucide.Search").draw(canvas, icon_rect, theme.text_muted)?;

        let clear_rect = self.clear_button_rect(box_rect);
        let right_pad = if clear_rect.is_some() { 32.0 } else { 10.0 };
        let text_rect = DipRect::new(
            box_rect.x + 33.0,
            box_rect.y,
            (box_rect.width - 33.0 - right_pad).max(0.0),
            box_rect.height,
        );
        draw_text_content(
            canvas,
            text_rect,
            self.inner.text(),
            &self.inner.ime_composition,
            &self.inner.placeholder,
            self.inner.caret_char_index,
            self.inner.focused,
            self.inner.state.disabled,
            theme,
            locale,
        )?;

        if let Some(cr) = clear_rect {
            if self.clear_hovered {
                canvas.fill_rounded_rect(cr, 4.0, theme.button_hover)?;
            }
            let x_icon = DipRect::new(cr.center_x() - 6.0, cr.center_y() - 6.0, 12.0, 12.0);
            let fg = if self.clear_hovered {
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
}

impl core::fmt::Debug for PasswordBox {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PasswordBox")
            .field("len", &self.secret.chars().count())
            .field("focused", &self.focused)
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
        }
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }

    pub fn set_secret(&mut self, value: impl Into<String>) {
        self.secret = value.into();
    }

    pub fn masked_display(&self) -> String {
        "•".repeat(self.secret.chars().count())
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (bg, border) = resolve_input_surface(self.focused, self.state, theme);
        canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
        if border.a > 0 {
            canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, border, 1.0)?;
        }
        const STATIC_BULLETS: &str =
            "••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••";
        let char_count = self.secret.chars().count();
        let masked_owned;
        let masked: &str = if char_count <= 64 {
            &STATIC_BULLETS[..char_count * '•'.len_utf8()]
        } else {
            masked_owned = "•".repeat(char_count);
            &masked_owned
        };
        let inner = DipRect::new(
            rect.x + 8.0,
            rect.y,
            (rect.width - 16.0).max(0.0),
            rect.height,
        );
        draw_text_content(
            canvas,
            inner,
            masked,
            "",
            &self.placeholder,
            char_count,
            self.focused,
            self.state.disabled,
            theme,
            locale,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_content(
    canvas: &mut Canvas<'_>,
    inner: DipRect,
    text: &str,
    ime_comp: &str,
    placeholder: &str,
    caret_idx: usize,
    focused: bool,
    disabled: bool,
    theme: &ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    let fmt = TextFormatSpec::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Normal,
        locale,
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center);
    canvas.push_clip(inner);
    if text.is_empty() && ime_comp.is_empty() {
        canvas.draw_text_spec(placeholder, inner, fmt, theme.text_muted, None)?;
        if focused && !disabled {
            let caret = DipRect::new(inner.x, inner.center_y() - 8.0, 1.5, 16.0);
            canvas.fill_rect(caret, theme.accent)?;
        }
    } else {
        let displayed: Cow<'_, str> = if ime_comp.is_empty() {
            Cow::Borrowed(text)
        } else {
            let byte = char_to_byte(text, caret_idx);
            let mut combined = String::with_capacity(text.len() + ime_comp.len());
            combined.push_str(&text[..byte]);
            combined.push_str(ime_comp);
            combined.push_str(&text[byte..]);
            Cow::Owned(combined)
        };
        let fg = if disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        canvas.draw_text_spec(&displayed, inner, fmt, fg, None)?;
        if focused && !disabled {
            let prefix_chars = caret_idx + ime_comp.chars().count();
            let prefix_end = char_to_byte(&displayed, prefix_chars);
            let prefix = &displayed[..prefix_end];
            let m = canvas.text_cache_mut().measure_text_spec(
                prefix,
                fmt,
                2000.0,
                inner.height,
                None,
            )?;
            let cx = (inner.x + m.width).min(inner.right() - 1.5);
            canvas.fill_rect(
                DipRect::new(cx, inner.center_y() - 8.0, 1.5, 16.0),
                theme.accent,
            )?;
        }
    }
    canvas.pop_clip();
    Ok(())
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}
