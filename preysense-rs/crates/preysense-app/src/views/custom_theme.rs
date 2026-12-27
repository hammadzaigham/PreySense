//! `CustomTheme.Window` native view (`Width=460`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `CustomThemeWindow.xaml` and Worker E2 requirements:
//! - Editable 7-slot `General.CustomTheme` palette (`background`, `surface`, `control`,
//!   `text`, `secondary`, `border`, `accent`).
//! - Shared 164×164 `ColorWheel` bound to the active slot + hex `TextBox` per slot.
//! - Live WCAG AA 4.5:1 readability status (`preysense_config::themes::is_readable` & `contrast_ratio`).
//! - Graphite fallback preview card when invalid/unreadable.
//! - Footer actions: `Reset`, `Cancel`, `Apply`.

use preysense_config::themes::{
    ApplicationPalette, DEFAULT_APPLICATION_THEME, application_palette, contrast_ratio,
    is_readable, is_rgb_hex,
};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, ColorWheel, InteractionState, ScrollViewState, TextBox,
    WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_color_swatch,
    draw_scrollbar_if_needed, draw_title_bar, draw_wrapped_text, footer_rect_for_window,
    title_bar_close_record, vk,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSlot {
    Background = 0,
    Surface = 1,
    Control = 2,
    Text = 3,
    Secondary = 4,
    Border = 5,
    Accent = 6,
}

impl PaletteSlot {
    pub const ALL: [Self; 7] = [
        Self::Background,
        Self::Surface,
        Self::Control,
        Self::Text,
        Self::Secondary,
        Self::Border,
        Self::Accent,
    ];

    pub const fn label_key(self) -> StringKey {
        match self {
            Self::Background => StringKey::Theme_Background,
            Self::Surface => StringKey::Theme_Surface,
            Self::Control => StringKey::Theme_Control,
            Self::Text => StringKey::Theme_Text,
            Self::Secondary => StringKey::Theme_Secondary_Text,
            Self::Border => StringKey::Theme_Border,
            Self::Accent => StringKey::Accent_Color,
        }
    }

    pub const fn automation_id(self) -> &'static str {
        match self {
            Self::Background => "CustomTheme.BackgroundHex",
            Self::Surface => "CustomTheme.SurfaceHex",
            Self::Control => "CustomTheme.ControlHex",
            Self::Text => "CustomTheme.TextHex",
            Self::Secondary => "CustomTheme.SecondaryHex",
            Self::Border => "CustomTheme.BorderHex",
            Self::Accent => "CustomTheme.AccentHex",
        }
    }
}

#[derive(Debug)]
struct CustomThemeLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    wheel_card: DipRect,
    wheel_rect: DipRect,
    preview_rect: DipRect,
    palette_card: DipRect,
    slot_rows: [DipRect; 7],
    hex_boxes: [DipRect; 7],
    wcag_rect: DipRect,
    btn_reset: DipRect,
    btn_cancel: DipRect,
    btn_apply: DipRect,
}

#[derive(Debug)]
pub struct CustomThemeView {
    boxes: [TextBox; 7],
    active_slot: PaletteSlot,
    wheel: ColorWheel,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    dragging_wheel: bool,
}

impl Default for CustomThemeView {
    fn default() -> Self {
        Self::new(application_palette(DEFAULT_APPLICATION_THEME, None))
    }
}

impl CustomThemeView {
    pub fn new(initial: ApplicationPalette) -> Self {
        let vals = [
            initial.background,
            initial.surface,
            initial.control,
            initial.text,
            initial.secondary,
            initial.border,
            initial.accent,
        ];
        let boxes = core::array::from_fn(|i| {
            let mut b = TextBox::new("#000000");
            b.set_text(vals[i].to_ascii_uppercase());
            b.automation_id = PaletteSlot::ALL[i].automation_id().to_string();
            b
        });
        let mut wheel = ColorWheel::default();
        if let Some(c) = Rgba::from_hex(boxes[6].text()) {
            wheel.selected = c;
            wheel.draft = c;
        }
        Self {
            boxes,
            active_slot: PaletteSlot::Accent,
            wheel,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            dragging_wheel: false,
        }
    }

    pub fn current_palette(&self) -> ApplicationPalette {
        ApplicationPalette {
            background: self.boxes[0].text().trim().to_ascii_uppercase(),
            surface: self.boxes[1].text().trim().to_ascii_uppercase(),
            control: self.boxes[2].text().trim().to_ascii_uppercase(),
            text: self.boxes[3].text().trim().to_ascii_uppercase(),
            secondary: self.boxes[4].text().trim().to_ascii_uppercase(),
            border: self.boxes[5].text().trim().to_ascii_uppercase(),
            accent: self.boxes[6].text().trim().to_ascii_uppercase(),
        }
    }

    /// Returns the effective palette: user's draft if WCAG AA 4.5:1 readable,
    /// otherwise Graphite fallback.
    pub fn effective_preview_palette(&self) -> (ApplicationPalette, bool) {
        let draft = self.current_palette();
        if is_readable(&draft) {
            (draft, false)
        } else {
            (application_palette(DEFAULT_APPLICATION_THEME, None), true)
        }
    }

    pub fn min_text_contrast(&self) -> Option<f64> {
        let p = self.current_palette();
        if !p.is_valid() {
            return None;
        }
        let surfaces = [&p.background, &p.surface, &p.control];
        let texts = [&p.text, &p.secondary];
        let mut min_ratio = f64::INFINITY;
        for s in surfaces {
            for t in texts {
                if let Some(r) = contrast_ratio(s, t) {
                    min_ratio = min_ratio.min(r);
                }
            }
        }
        min_ratio.is_finite().then_some(min_ratio)
    }

    pub fn set_slot_hex(&mut self, slot: PaletteSlot, hex: &str) {
        self.boxes[slot as usize].set_text(hex.trim().to_ascii_uppercase());
        if self.active_slot == slot
            && let Some(c) = Rgba::from_hex(hex)
        {
            self.wheel.selected = c;
            self.wheel.draft = c;
        }
    }

    pub fn reset_to_graphite(&mut self) {
        let g = application_palette(DEFAULT_APPLICATION_THEME, None);
        self.set_slot_hex(PaletteSlot::Background, &g.background);
        self.set_slot_hex(PaletteSlot::Surface, &g.surface);
        self.set_slot_hex(PaletteSlot::Control, &g.control);
        self.set_slot_hex(PaletteSlot::Text, &g.text);
        self.set_slot_hex(PaletteSlot::Secondary, &g.secondary);
        self.set_slot_hex(PaletteSlot::Border, &g.border);
        self.set_slot_hex(PaletteSlot::Accent, &g.accent);
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, CustomThemeLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let row_h = 34.0_f32;

        let wheel_card_h = cp * 2.0 + ColorWheel::SIZE_DIP;
        let palette_card_h = cp * 2.0 + row_h * 7.0 + 38.0;
        let content_height =
            8.0 + wheel_card_h + SpacingTokens::MAIN_SECTION_MARGIN + palette_card_h + 10.0;

        let footer_h = WindowFooterSurface::desired_height();
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + content_height
            + footer_h
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical();
        let win_size = ctx.clamp_content_size(win_w, total, max_work_height_dip);
        let footer_rect = footer_rect_for_window(win_size);
        let scroll_h = (footer_rect.y
            - SpacingTokens::WINDOW_FOOTER_MARGIN.top
            - SpacingTokens::TITLE_BAR_HEIGHT)
            .max(0.0);
        let scroll_viewport = DipRect::new(0.0, SpacingTokens::TITLE_BAR_HEIGHT, win_w, scroll_h);

        let oy = SpacingTokens::TITLE_BAR_HEIGHT - self.scroll.scroll_y;
        let wheel_card = DipRect::new(pad_x, 8.0 + oy, card_w, wheel_card_h);
        let wheel_rect = DipRect::new(
            wheel_card.x + cp,
            wheel_card.y + cp,
            ColorWheel::SIZE_DIP,
            ColorWheel::SIZE_DIP,
        );
        let preview_rect = DipRect::new(
            wheel_rect.right() + 14.0,
            wheel_card.y + cp + 8.0,
            (inner_w - ColorWheel::SIZE_DIP - 14.0).max(80.0),
            ColorWheel::SIZE_DIP - 16.0,
        );

        let palette_card = DipRect::new(
            pad_x,
            wheel_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            card_w,
            palette_card_h,
        );
        let slot_rows = core::array::from_fn(|i| {
            DipRect::new(
                palette_card.x + cp,
                palette_card.y + cp + i as f32 * row_h,
                inner_w,
                row_h,
            )
        });
        let hex_boxes = core::array::from_fn(|i| {
            DipRect::new(
                slot_rows[i].right() - 112.0,
                slot_rows[i].center_y() - 15.0,
                112.0,
                30.0,
            )
        });
        let wcag_rect = DipRect::new(
            palette_card.x + cp,
            palette_card.y + cp + row_h * 7.0 + 4.0,
            inner_w,
            34.0,
        );

        let footer = WindowFooterSurface {
            buttons: vec![
                Button::new("", ButtonVariant::Standard),
                Button::new("", ButtonVariant::Standard),
                Button::primary(""),
            ],
        };
        let fr = footer.action_rects(footer_rect);

        (
            win_size,
            CustomThemeLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                wheel_card,
                wheel_rect,
                preview_rect,
                palette_card,
                slot_rows,
                hex_boxes,
                wcag_rect,
                btn_reset: fr[0],
                btn_cancel: fr[1],
                btn_apply: fr[2],
            },
        )
    }
}

impl NativeView for CustomThemeView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::CustomTheme
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::Custom_Theme).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Custom_Theme));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = Some(l.footer_rect);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        frame.controls.push(ControlRecord::button(
            id,
            "CustomTheme.ColorWheel",
            ctx.tr(self.active_slot.label_key()),
            l.wheel_rect,
            true,
        ));
        id += 1;

        for slot in PaletteSlot::ALL {
            let idx = slot as usize;
            frame.controls.push(ControlRecord::edit(
                id,
                slot.automation_id(),
                ctx.tr(slot.label_key()),
                l.hex_boxes[idx],
                self.boxes[idx].text(),
                self.boxes[idx].focused,
            ));
            id += 1;
        }

        let readable = is_readable(&self.current_palette());
        frame.controls.push(ControlRecord::text(
            id,
            "CustomTheme.WcagStatus",
            "WCAG AA",
            l.wcag_rect,
            Some(if readable { "PASS" } else { "FALLBACK" }.to_string()),
        ));
        id += 1;

        frame.controls.push(ControlRecord::button(
            id,
            "CustomTheme.Reset",
            ctx.tr(StringKey::Reset),
            l.btn_reset,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "CustomTheme.Cancel",
            ctx.tr(StringKey::Cancel),
            l.btn_cancel,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "CustomTheme.Apply",
            ctx.tr(StringKey::Apply),
            l.btn_apply,
            readable,
        ));

        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) = self.compute_layout(ctx, frame.window_size.height);
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Custom_Theme),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        // Color wheel + live preview card (falls back to Graphite when unreadable)
        canvas.fill_rounded_rect(l.wheel_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let wr = l.wheel_rect;
        let rad = ColorWheel::radius(wr);
        for step in (1..=6).rev() {
            let frac = step as f32 / 6.0;
            let hue = ((step * 60) % 360) as f64;
            canvas.stroke_ellipse(
                DipPoint::new(wr.center_x(), wr.center_y()),
                rad * frac,
                rad * frac,
                Rgba::from_hsv(hue, frac as f64, 1.0).with_alpha(96),
                rad / 6.0,
            )?;
        }
        self.wheel.draw_thumb(canvas, wr)?;

        let (prev_pal, using_fallback) = self.effective_preview_palette();
        let bg = Rgba::from_hex(&prev_pal.background).unwrap_or(ctx.theme.window_shell_bg);
        let surf = Rgba::from_hex(&prev_pal.surface).unwrap_or(ctx.theme.card_bg);
        let fg = Rgba::from_hex(&prev_pal.text).unwrap_or(ctx.theme.text_primary);
        let sec = Rgba::from_hex(&prev_pal.secondary).unwrap_or(ctx.theme.text_secondary);
        let acc = Rgba::from_hex(&prev_pal.accent).unwrap_or(ctx.theme.accent);
        canvas.fill_rounded_rect(l.preview_rect, RadiiTokens::CARD, bg)?;
        let inner_card = DipRect::new(
            l.preview_rect.x + 10.0,
            l.preview_rect.y + 10.0,
            (l.preview_rect.width - 20.0).max(0.0),
            (l.preview_rect.height - 20.0).max(0.0),
        );
        canvas.fill_rounded_rect(inner_card, RadiiTokens::CONTROL, surf)?;
        let title_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_SECTION,
            TextWeight::SemiBold,
            ctx.locale.code(),
        );
        canvas.draw_text(
            if using_fallback {
                "Graphite Fallback"
            } else {
                "Live Preview"
            },
            DipRect::new(
                inner_card.x + 10.0,
                inner_card.y + 8.0,
                inner_card.width - 20.0,
                20.0,
            ),
            &title_fmt,
            fg,
            None,
        )?;
        let sec_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            ctx.locale.code(),
        );
        canvas.draw_text(
            ctx.tr(self.active_slot.label_key()),
            DipRect::new(
                inner_card.x + 10.0,
                inner_card.y + 32.0,
                inner_card.width - 20.0,
                18.0,
            ),
            &sec_fmt,
            sec,
            None,
        )?;
        canvas.fill_rounded_rect(
            DipRect::new(
                inner_card.x + 10.0,
                inner_card.bottom() - 28.0,
                inner_card.width - 20.0,
                18.0,
            ),
            4.0,
            acc,
        )?;

        // 7 editable palette rows
        canvas.fill_rounded_rect(l.palette_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let row_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        for slot in PaletteSlot::ALL {
            let idx = slot as usize;
            let row = l.slot_rows[idx];
            if slot == self.active_slot {
                canvas.fill_rounded_rect(row, RadiiTokens::CONTROL, ctx.theme.control_selected)?;
            }
            canvas.draw_text(
                ctx.tr(slot.label_key()),
                DipRect::new(
                    row.x + 6.0,
                    row.y,
                    (l.hex_boxes[idx].x - row.x - 40.0).max(0.0),
                    row.height,
                ),
                &row_fmt,
                ctx.theme.text_primary,
                None,
            )?;
            let hex = self.boxes[idx].text();
            let sw_color = if is_rgb_hex(hex.trim()) {
                Rgba::from_hex(hex).unwrap_or(ctx.theme.button_main)
            } else {
                ctx.theme.danger
            };
            draw_color_swatch(
                canvas,
                DipRect::new(l.hex_boxes[idx].x - 28.0, row.center_y() - 11.0, 22.0, 22.0),
                sw_color,
                ctx,
            )?;
            self.boxes[idx].draw(canvas, l.hex_boxes[idx], &ctx.theme, ctx.locale.code())?;
        }

        let readable = is_readable(&self.current_palette());
        let status_text = match self.min_text_contrast() {
            Some(ratio) if readable => {
                format!("WCAG AA 4.5:1 Pass (min contrast {ratio:.2}:1)")
            }
            Some(ratio) => format!(
                "{} (min contrast {ratio:.2}:1; Graphite fallback active)",
                ctx.tr(StringKey::Custom_Theme_Invalid)
            ),
            None => format!(
                "{} (Graphite fallback active)",
                ctx.tr(StringKey::Custom_Theme_Invalid)
            ),
        };
        draw_wrapped_text(
            canvas,
            l.wcag_rect,
            &status_text,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Medium,
            if readable {
                ctx.theme.success_text
            } else {
                ctx.theme.warning_text
            },
            ctx,
        )?;

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        // Footer: Reset / Cancel / Apply
        let mut btn_reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        btn_reset.state = self.state_for("CustomTheme.Reset", true);
        let mut btn_cancel = Button::new(ctx.tr(StringKey::Cancel), ButtonVariant::Standard);
        btn_cancel.state = self.state_for("CustomTheme.Cancel", true);
        let mut btn_apply = Button::primary(ctx.tr(StringKey::Apply));
        btn_apply.state = self.state_for("CustomTheme.Apply", readable);
        let footer = WindowFooterSurface {
            buttons: vec![btn_reset, btn_cancel, btn_apply],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        if self.dragging_wheel {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let picked = self.wheel.pick_at(l.wheel_rect, pt, false);
            self.boxes[self.active_slot as usize].set_text(picked.to_rgb_hex());
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame.hit_control(pt).map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            self.hovered_id = next;
            true
        } else {
            false
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if button != MouseButton::Left {
            return Vec::new();
        }
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if l.wheel_rect.contains(pt) {
            self.dragging_wheel = true;
            self.wheel.dragging = true;
            let picked = self.wheel.pick_at(l.wheel_rect, pt, false);
            self.boxes[self.active_slot as usize].set_text(picked.to_rgb_hex());
            return Vec::new();
        }
        for slot in PaletteSlot::ALL {
            let i = slot as usize;
            if l.slot_rows[i].contains(pt) {
                self.active_slot = slot;
                if let Some(c) = Rgba::from_hex(self.boxes[i].text()) {
                    self.wheel.selected = c;
                    self.wheel.draft = c;
                }
            }
            self.boxes[i].focused = l.hex_boxes[i].contains(pt);
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if self.dragging_wheel {
            self.dragging_wheel = false;
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let picked = self.wheel.pick_at(l.wheel_rect, pt, true);
            self.boxes[self.active_slot as usize].set_text(picked.to_rgb_hex());
            return Vec::new();
        }
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" | "CustomTheme.Cancel" => {
                vec![ViewAction::CloseWindow(WindowSurfaceId::CustomTheme)]
            }
            "CustomTheme.Reset" => {
                self.reset_to_graphite();
                vec![ViewAction::ResetCustomTheme]
            }
            "CustomTheme.Apply" => {
                let pal = self.current_palette();
                if is_readable(&pal) {
                    vec![ViewAction::ApplyCustomTheme(pal)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        let active = &mut self.boxes[self.active_slot as usize];
        match key {
            vk::ESCAPE => vec![ViewAction::CloseWindow(WindowSurfaceId::CustomTheme)],
            vk::BACK if active.focused => {
                active.backspace();
                Vec::new()
            }
            vk::DELETE if active.focused => {
                active.delete_forward();
                Vec::new()
            }
            vk::LEFT if active.focused => {
                active.move_caret(-1);
                Vec::new()
            }
            vk::RIGHT if active.focused => {
                active.move_caret(1);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_text_char(&mut self, ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        let b = &mut self.boxes[self.active_slot as usize];
        if b.focused && b.text().len() < 7 && (ch == '#' || ch.is_ascii_hexdigit()) {
            b.insert_char(ch.to_ascii_uppercase());
        }
        Vec::new()
    }

    fn ime_caret_rect(&self, ctx: &ViewContext) -> Option<DipRect> {
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        let idx = self.active_slot as usize;
        self.boxes[idx]
            .focused
            .then(|| self.boxes[idx].ime_caret_rect(l.hex_boxes[idx]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn custom_theme_enforces_wcag_aa_and_graphite_fallback() {
        let ctx = ViewContext::new(
            WindowSurfaceId::CustomTheme,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = CustomThemeView::default();
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control("CustomTheme.Apply").unwrap().is_enabled);
        assert_eq!(
            frame
                .find_control("CustomTheme.WcagStatus")
                .unwrap()
                .value
                .as_deref(),
            Some("PASS")
        );

        // Make text unreadable against Graphite dark background.
        view.set_slot_hex(PaletteSlot::Text, "#222222");
        let (effective, used_fallback) = view.effective_preview_palette();
        assert!(used_fallback);
        assert_eq!(
            effective,
            application_palette(DEFAULT_APPLICATION_THEME, None)
        );
        let frame_bad = view.build_frame(&ctx, 900.0);
        assert!(
            !frame_bad
                .find_control("CustomTheme.Apply")
                .unwrap()
                .is_enabled
        );
        assert_eq!(
            frame_bad
                .find_control("CustomTheme.WcagStatus")
                .unwrap()
                .value
                .as_deref(),
            Some("FALLBACK")
        );

        // Reset restores valid Graphite palette and emits ResetCustomTheme.
        let rst = frame_bad.find_control("CustomTheme.Reset").unwrap().rect;
        let pt = DipPoint::new(rst.center_x(), rst.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::ResetCustomTheme]
        );
        assert!(!view.effective_preview_palette().1);

        // Unfocused Backspace must not mutate the active slot's hex string.
        let before = view.current_palette().accent;
        let _ = view.handle_key_down(vk::BACK, &ctx);
        assert_eq!(view.current_palette().accent, before);
    }
}
