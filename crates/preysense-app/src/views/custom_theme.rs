//! `CustomTheme.Window` native view (`Width=460`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! providing the editable 7-slot `General.CustomTheme` palette (`background`, `surface`,
//! `control`, `text`, `secondary`, `border`, `accent`) with live color swatches and hex inputs.
//! Footer actions: `Reset`, `Cancel` (standalone), `Apply`.

use preysense_config::themes::{
    ApplicationPalette, DEFAULT_APPLICATION_THEME, application_palette, is_rgb_hex,
};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, ScrollViewState, TextBox, ThemedIcon,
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
    draw_scrollbar_if_needed, draw_title_bar, footer_rect_for_window, title_bar_close_record, vk,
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

const READABILITY_WARNING_HEIGHT: f32 = 20.0;
const READABILITY_WARNING_GAP: f32 = 6.0;

#[derive(Debug)]
struct CustomThemeLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    cards: EditorCardRects,
    warning_rect: Option<DipRect>,
    btn_reset: DipRect,
    btn_cancel: DipRect,
    btn_apply: DipRect,
}

#[derive(Debug)]
struct EditorCardRects {
    palette_card: DipRect,
    slot_rows: [DipRect; 7],
    hex_boxes: [DipRect; 7],
}

#[derive(Debug)]
pub(crate) struct EmbeddedCustomThemeLayout {
    pub total_rect: DipRect,
    cards: EditorCardRects,
    warning_rect: Option<DipRect>,
    pub footer_rect: DipRect,
    pub btn_reset: DipRect,
    pub btn_apply: DipRect,
}

#[derive(Debug)]
pub struct CustomThemeView {
    initial_palette: ApplicationPalette,
    boxes: [TextBox; 7],
    active_slot: PaletteSlot,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    dragging_box: Option<usize>,
}

impl Default for CustomThemeView {
    fn default() -> Self {
        Self::new(application_palette(DEFAULT_APPLICATION_THEME, None))
    }
}

impl CustomThemeView {
    pub fn new(initial: ApplicationPalette) -> Self {
        let initial_palette = initial.clone();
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
        Self {
            initial_palette,
            boxes,
            active_slot: PaletteSlot::Accent,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            dragging_box: None,
        }
    }

    pub fn initial_palette(&self) -> &ApplicationPalette {
        &self.initial_palette
    }

    /// Replaces the editor draft palette (used when revealing the embedded editor on theme switch).
    pub(crate) fn load_palette(&mut self, palette: &ApplicationPalette) {
        self.initial_palette = palette.clone();
        let vals = [
            &palette.background,
            &palette.surface,
            &palette.control,
            &palette.text,
            &palette.secondary,
            &palette.border,
            &palette.accent,
        ];
        for (i, val) in vals.iter().enumerate() {
            self.boxes[i].set_text(val.trim().to_ascii_uppercase());
        }
    }

    pub(crate) fn clear_interaction_state(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        self.dragging_box = None;
        for b in &mut self.boxes {
            b.focused = false;
        }
    }

    pub(crate) fn embedded_height() -> f32 {
        let cp = SpacingTokens::CARD_PADDING;
        let row_h = 38.0_f32;
        let palette_card_h = cp * 2.0 + row_h * 7.0;
        palette_card_h + SpacingTokens::MAIN_SECTION_MARGIN + WindowFooterSurface::desired_height()
    }

    pub(crate) fn embedded_height_current(&self) -> f32 {
        Self::embedded_height()
            + if self.needs_readability_warning() {
                READABILITY_WARNING_GAP + READABILITY_WARNING_HEIGHT
            } else {
                0.0
            }
    }

    fn needs_readability_warning(&self) -> bool {
        let pal = self.current_palette();
        pal.is_valid() && !pal.is_readable()
    }

    fn compute_card_rects(x: f32, y: f32, width: f32) -> EditorCardRects {
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = (width - cp * 2.0).max(0.0);
        let row_h = 38.0_f32;
        let palette_card_h = cp * 2.0 + row_h * 7.0;

        let palette_card = DipRect::new(x, y, width, palette_card_h);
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
                slot_rows[i].right() - 118.0,
                slot_rows[i].center_y() - 15.0,
                112.0,
                30.0,
            )
        });
        EditorCardRects {
            palette_card,
            slot_rows,
            hex_boxes,
        }
    }

    pub(crate) fn compute_embedded_layout(
        &self,
        x: f32,
        y: f32,
        width: f32,
    ) -> EmbeddedCustomThemeLayout {
        let cards = Self::compute_card_rects(x, y, width);
        let warning_rect = self.needs_readability_warning().then(|| {
            DipRect::new(
                x + 4.0,
                cards.palette_card.bottom() + READABILITY_WARNING_GAP,
                (width - 8.0).max(0.0),
                READABILITY_WARNING_HEIGHT,
            )
        });
        let footer_top = warning_rect
            .map_or(cards.palette_card.bottom(), |r| r.bottom())
            + SpacingTokens::MAIN_SECTION_MARGIN;
        let footer_h = WindowFooterSurface::desired_height();
        let footer_rect = DipRect::new(x, footer_top, width, footer_h);
        let footer = WindowFooterSurface {
            buttons: vec![
                Button::new("", ButtonVariant::Standard),
                Button::primary(""),
            ],
        };
        let fr = footer.action_rects(footer_rect);
        let total_rect = DipRect::new(x, y, width, footer_rect.bottom() - y);
        EmbeddedCustomThemeLayout {
            total_rect,
            cards,
            warning_rect,
            footer_rect,
            btn_reset: fr[0],
            btn_apply: fr[1],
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

    pub fn set_slot_hex(&mut self, slot: PaletteSlot, hex: &str) {
        self.boxes[slot as usize].set_text(hex.trim().to_ascii_uppercase());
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
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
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
        let row_h = 38.0_f32;
        let palette_card_h = cp * 2.0 + row_h * 7.0;
        let show_warning = self.needs_readability_warning();
        let warn_extra = if show_warning {
            READABILITY_WARNING_GAP + READABILITY_WARNING_HEIGHT
        } else {
            0.0
        };
        let content_height = 8.0 + palette_card_h + warn_extra + 10.0;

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

        let clamped_scroll = self
            .scroll
            .scroll_y
            .clamp(0.0, (content_height - scroll_h).max(0.0));
        let oy = SpacingTokens::TITLE_BAR_HEIGHT - clamped_scroll;
        let cards = Self::compute_card_rects(pad_x, 8.0 + oy, card_w);
        let warning_rect = show_warning.then(|| {
            DipRect::new(
                pad_x + 4.0,
                cards.palette_card.bottom() + READABILITY_WARNING_GAP,
                (card_w - 8.0).max(0.0),
                READABILITY_WARNING_HEIGHT,
            )
        });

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
                cards,
                warning_rect,
                btn_reset: fr[0],
                btn_cancel: fr[1],
                btn_apply: fr[2],
            },
        )
    }

    fn push_card_controls(
        &self,
        next_id: &mut u64,
        controls: &mut Vec<ControlRecord>,
        cards: &EditorCardRects,
        ctx: &ViewContext,
    ) {
        for slot in PaletteSlot::ALL {
            let idx = slot as usize;
            controls.push(ControlRecord::edit(
                *next_id,
                slot.automation_id(),
                ctx.tr(slot.label_key()),
                cards.hex_boxes[idx],
                self.boxes[idx].text(),
                self.boxes[idx].focused,
            ));
            *next_id += 1;
        }
    }

    pub(crate) fn push_embedded_controls(
        &self,
        next_id: &mut u64,
        controls: &mut Vec<ControlRecord>,
        l: &EmbeddedCustomThemeLayout,
        ctx: &ViewContext,
    ) {
        self.push_card_controls(next_id, controls, &l.cards, ctx);
        if let Some(wr) = l.warning_rect {
            controls.push(ControlRecord::text(
                *next_id,
                "CustomTheme.ReadabilityWarning",
                ctx.tr(StringKey::Theme_Low_Contrast_Warning),
                wr,
                Some(ctx.tr(StringKey::Theme_Low_Contrast_Warning).to_string()),
            ));
            *next_id += 1;
        }
        let valid = self.current_palette().is_valid();
        controls.push(ControlRecord::button(
            *next_id,
            "CustomTheme.Reset",
            ctx.tr(StringKey::Reset),
            l.btn_reset,
            true,
        ));
        *next_id += 1;
        controls.push(ControlRecord::button(
            *next_id,
            "CustomTheme.Apply",
            ctx.tr(StringKey::Apply),
            l.btn_apply,
            valid,
        ));
        *next_id += 1;
    }

    fn paint_editor_cards(
        &self,
        canvas: &mut Canvas<'_>,
        cards: &EditorCardRects,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(cards.palette_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let row_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        for slot in PaletteSlot::ALL {
            let idx = slot as usize;
            let row = cards.slot_rows[idx];
            if slot == self.active_slot {
                canvas.fill_rounded_rect(row, RadiiTokens::CONTROL, ctx.theme.control_selected)?;
            }
            canvas.draw_text(
                ctx.tr(slot.label_key()),
                DipRect::new(
                    row.x + 8.0,
                    row.y,
                    (cards.hex_boxes[idx].x - row.x - 42.0).max(0.0),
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
                DipRect::new(
                    cards.hex_boxes[idx].x - 28.0,
                    row.center_y() - 11.0,
                    22.0,
                    22.0,
                ),
                sw_color,
                ctx,
            )?;
            self.boxes[idx].draw(canvas, cards.hex_boxes[idx], &ctx.theme, ctx.locale.code())?;
        }
        Ok(())
    }

    fn draw_readability_warning(
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let icon_rect = DipRect::new(rect.x, rect.center_y() - 6.5, 13.0, 13.0);
        ThemedIcon::stroke("Lucide.TriangleAlert").draw(
            canvas,
            icon_rect,
            ctx.theme.warning_text,
        )?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            ctx.tr(StringKey::Theme_Low_Contrast_Warning),
            DipRect::new(
                icon_rect.right() + 6.0,
                rect.y,
                (rect.right() - icon_rect.right() - 6.0).max(0.0),
                rect.height,
            ),
            &fmt,
            ctx.theme.warning_text,
            None,
        )
    }

    pub(crate) fn paint_embedded(
        &self,
        canvas: &mut Canvas<'_>,
        l: &EmbeddedCustomThemeLayout,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        self.paint_editor_cards(canvas, &l.cards, ctx)?;
        if let Some(wr) = l.warning_rect {
            Self::draw_readability_warning(canvas, wr, ctx)?;
        }
        let valid = self.current_palette().is_valid();
        let mut btn_reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        btn_reset.state = self.state_for("CustomTheme.Reset", true);
        let mut btn_apply = Button::primary(ctx.tr(StringKey::Apply));
        btn_apply.state = self.state_for("CustomTheme.Apply", valid);
        let footer = WindowFooterSurface {
            buttons: vec![btn_reset, btn_apply],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    pub(crate) fn handle_embedded_pointer_move(
        &mut self,
        pt: DipPoint,
        l: &EmbeddedCustomThemeLayout,
        clip: DipRect,
    ) -> bool {
        if let Some(i) = self.dragging_box {
            return self.boxes[i].handle_pointer_drag(l.cards.hex_boxes[i], pt);
        }
        let next = if clip.contains(pt) {
            let valid = self.current_palette().is_valid();
            if l.btn_reset.contains(pt) {
                Some("CustomTheme.Reset".to_owned())
            } else if valid && l.btn_apply.contains(pt) {
                Some("CustomTheme.Apply".to_owned())
            } else {
                PaletteSlot::ALL.iter().find_map(|&slot| {
                    l.cards.hex_boxes[slot as usize]
                        .contains(pt)
                        .then(|| slot.automation_id().to_owned())
                })
            }
        } else {
            None
        };
        if next != self.hovered_id {
            self.hovered_id = next;
            true
        } else {
            false
        }
    }

    pub(crate) fn handle_embedded_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        l: &EmbeddedCustomThemeLayout,
        clip: DipRect,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        if !clip.contains(pt) {
            for b in &mut self.boxes {
                b.focused = false;
            }
            return false;
        }
        let mut hit_slot = false;
        let shift = crate::views_hw::common::is_shift_held();
        self.dragging_box = None;
        for slot in PaletteSlot::ALL {
            let i = slot as usize;
            if l.cards.slot_rows[i].contains(pt) {
                self.active_slot = slot;
                hit_slot = true;
            }
            if l.cards.hex_boxes[i].contains(pt) {
                self.boxes[i].handle_pointer_down(l.cards.hex_boxes[i], pt, shift);
                self.dragging_box = Some(i);
            } else {
                self.boxes[i].focused = false;
            }
        }
        if hit_slot {
            return true;
        }
        if l.btn_reset.contains(pt) {
            self.pressed_id = Some("CustomTheme.Reset".to_owned());
            return true;
        }
        if l.btn_apply.contains(pt) {
            if self.current_palette().is_valid() {
                self.pressed_id = Some("CustomTheme.Apply".to_owned());
            }
            return true;
        }
        l.total_rect.contains(pt)
    }

    pub(crate) fn handle_embedded_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        l: &EmbeddedCustomThemeLayout,
        clip: DipRect,
    ) -> (bool, Vec<ViewAction>) {
        let dragged = self.dragging_box.take().is_some();
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return (false, Vec::new());
        }
        if dragged {
            return (true, Vec::new());
        }
        if clip.contains(pt) {
            if pressed.as_deref() == Some("CustomTheme.Reset") && l.btn_reset.contains(pt) {
                self.reset_to_graphite();
                return (true, Vec::new());
            }
            if pressed.as_deref() == Some("CustomTheme.Apply") && l.btn_apply.contains(pt) {
                let pal = self.current_palette();
                if pal.is_valid() {
                    return (true, vec![ViewAction::ApplyCustomTheme(pal)]);
                }
                return (true, Vec::new());
            }
        }
        (pressed.is_some(), Vec::new())
    }

    pub(crate) fn handle_embedded_key_down(&mut self, key: u16) -> Option<Vec<ViewAction>> {
        let idx = self.active_slot as usize;
        if !self.boxes[idx].focused {
            return None;
        }
        if key == vk::ESCAPE {
            self.boxes[idx].focused = false;
            return Some(Vec::new());
        }
        let handled = self.boxes[idx].handle_hex_key_down(
            key,
            preysense_ui::controls::is_ctrl_held(),
            preysense_ui::controls::is_shift_held(),
        );
        handled.then(Vec::new)
    }

    pub(crate) fn handle_embedded_text_char(&mut self, ch: char) -> bool {
        let idx = self.active_slot as usize;
        if !self.boxes[idx].focused {
            return false;
        }
        self.boxes[idx].handle_hex_char(ch)
    }

    pub(crate) fn embedded_ime_caret_rect(&self, l: &EmbeddedCustomThemeLayout) -> Option<DipRect> {
        let idx = self.active_slot as usize;
        self.boxes[idx]
            .focused
            .then(|| self.boxes[idx].ime_caret_rect(l.cards.hex_boxes[idx]))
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

        self.push_card_controls(&mut id, &mut frame.controls, &l.cards, ctx);
        if let Some(wr) = l.warning_rect {
            frame.controls.push(ControlRecord::text(
                id,
                "CustomTheme.ReadabilityWarning",
                ctx.tr(StringKey::Theme_Low_Contrast_Warning),
                wr,
                Some(ctx.tr(StringKey::Theme_Low_Contrast_Warning).to_string()),
            ));
            id += 1;
        }

        let valid = self.current_palette().is_valid();

        frame.clip_content_controls(l.scroll_viewport);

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
            valid,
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
        self.paint_editor_cards(canvas, &l.cards, ctx)?;
        if let Some(wr) = l.warning_rect {
            Self::draw_readability_warning(canvas, wr, ctx)?;
        }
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
        btn_apply.state = self.state_for("CustomTheme.Apply", self.current_palette().is_valid());
        let footer = WindowFooterSurface {
            buttons: vec![btn_reset, btn_cancel, btn_apply],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn cancel_pointer(&mut self) {
        self.clear_interaction_state();
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        if let Some(i) = self.dragging_box {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            return self.boxes[i].handle_pointer_drag(l.cards.hex_boxes[i], pt);
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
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
        self.dragging_box = None;
        if l.scroll_viewport.contains(pt) {
            let shift = crate::views_hw::common::is_shift_held();
            for slot in PaletteSlot::ALL {
                let i = slot as usize;
                if l.cards.slot_rows[i].contains(pt) {
                    self.active_slot = slot;
                }
                if l.cards.hex_boxes[i].contains(pt) {
                    self.boxes[i].handle_pointer_down(l.cards.hex_boxes[i], pt, shift);
                    self.dragging_box = Some(i);
                } else {
                    self.boxes[i].focused = false;
                }
            }
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        self.pressed_id = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        let dragged = self.dragging_box.take().is_some();
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left || dragged {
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
                Vec::new()
            }
            "CustomTheme.Apply" => {
                let pal = self.current_palette();
                if pal.is_valid() {
                    vec![ViewAction::ApplyCustomTheme(pal)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        let idx = self.active_slot as usize;
        let focused = self.boxes[idx].focused;
        if key == vk::ESCAPE {
            return vec![ViewAction::CloseWindow(WindowSurfaceId::CustomTheme)];
        }
        if focused {
            let _ = self.boxes[idx].handle_hex_key_down(
                key,
                preysense_ui::controls::is_ctrl_held(),
                preysense_ui::controls::is_shift_held(),
            );
        }
        Vec::new()
    }

    fn handle_text_char(&mut self, ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        let idx = self.active_slot as usize;
        if self.boxes[idx].focused {
            let _ = self.boxes[idx].handle_hex_char(ch);
        }
        Vec::new()
    }

    fn ime_caret_rect(&self, ctx: &ViewContext) -> Option<DipRect> {
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        let idx = self.active_slot as usize;
        self.boxes[idx]
            .focused
            .then(|| self.boxes[idx].ime_caret_rect(l.cards.hex_boxes[idx]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn custom_theme_omits_wheel_brightness_preview_and_validates_hex() {
        let ctx = ViewContext::new(
            WindowSurfaceId::CustomTheme,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = CustomThemeView::default();
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control("CustomTheme.Apply").unwrap().is_enabled);
        assert!(frame.find_control("CustomTheme.ColorWheel").is_none());
        assert!(frame.find_control("CustomTheme.BrightnessSlider").is_none());
        assert!(frame.find_control("CustomTheme.WcagStatus").is_none());

        // Valid #RRGGBB stays enabled.
        view.set_slot_hex(PaletteSlot::Text, "#222222");
        let frame_low = view.build_frame(&ctx, 900.0);
        assert!(
            frame_low
                .find_control("CustomTheme.Apply")
                .unwrap()
                .is_enabled
        );
        let apply_rect = frame_low.find_control("CustomTheme.Apply").unwrap().rect;
        let apt = DipPoint::new(apply_rect.center_x(), apply_rect.center_y());
        let _ = view.handle_pointer_down(apt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(apt, MouseButton::Left, &ctx),
            vec![ViewAction::ApplyCustomTheme(view.current_palette())]
        );

        // Invalid hex disables Apply.
        view.set_slot_hex(PaletteSlot::Text, "#22");
        let frame_bad = view.build_frame(&ctx, 900.0);
        assert!(
            !frame_bad
                .find_control("CustomTheme.Apply")
                .unwrap()
                .is_enabled
        );

        // Reset restores valid Graphite palette in draft ONLY.
        let rst = frame_bad.find_control("CustomTheme.Reset").unwrap().rect;
        let pt = DipPoint::new(rst.center_x(), rst.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.current_palette().is_valid());

        // Unfocused Backspace must not mutate the active slot's hex string.
        let before = view.current_palette().accent;
        let _ = view.handle_key_down(vk::BACK, &ctx);
        assert_eq!(view.current_palette().accent, before);

        // Mouse wheel scrolls cleanly when window height is constrained.
        let mut tight = ctx.clone();
        tight.max_work_height_dip = 220.0;
        assert!(view.handle_mouse_wheel(DipPoint::new(200.0, 120.0), -1.0, &tight));
        assert!(view.scroll.scroll_y > 0.0);
    }

    #[test]
    fn embedded_custom_theme_layout_omits_cancel_wheel_brightness_and_handles_events() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = CustomThemeView::default();
        let emb = view.compute_embedded_layout(14.0, 120.0, 432.0);
        assert!((emb.total_rect.height - CustomThemeView::embedded_height()).abs() < 0.01);
        assert!((emb.btn_reset.width - emb.btn_apply.width).abs() < 0.01);
        assert!(emb.btn_reset.right() < emb.btn_apply.x);

        let mut next_id = 100;
        let mut controls = Vec::new();
        view.push_embedded_controls(&mut next_id, &mut controls, &emb, &ctx);
        assert!(
            controls
                .iter()
                .all(|c| c.automation_id != "CustomTheme.Cancel")
        );
        assert!(
            controls
                .iter()
                .all(|c| c.automation_id != "CustomTheme.ColorWheel")
        );
        assert!(
            controls
                .iter()
                .all(|c| c.automation_id != "CustomTheme.BrightnessSlider")
        );
        assert!(
            controls
                .iter()
                .all(|c| c.automation_id != "CustomTheme.WcagStatus")
        );
        assert!(
            controls
                .iter()
                .any(|c| c.automation_id == "CustomTheme.Reset")
        );
        assert!(
            controls
                .iter()
                .any(|c| c.automation_id == "CustomTheme.Apply")
        );

        // Focus accent hex box, Escape unfocuses without closing parent.
        let box_pt = DipPoint::new(
            emb.cards.hex_boxes[PaletteSlot::Accent as usize].center_x(),
            emb.cards.hex_boxes[PaletteSlot::Accent as usize].center_y(),
        );
        assert!(view.handle_embedded_pointer_down(box_pt, MouseButton::Left, &emb, emb.total_rect));
        assert!(view.embedded_ime_caret_rect(&emb).is_some());
        assert_eq!(view.handle_embedded_key_down(vk::ESCAPE), Some(Vec::new()));
        assert!(view.embedded_ime_caret_rect(&emb).is_none());

        // Apply emits ApplyCustomTheme when palette is valid.
        let apply_pt = DipPoint::new(emb.btn_apply.center_x(), emb.btn_apply.center_y());
        assert!(view.handle_embedded_pointer_down(
            apply_pt,
            MouseButton::Left,
            &emb,
            emb.total_rect
        ));
        let (handled, actions) =
            view.handle_embedded_pointer_up(apply_pt, MouseButton::Left, &emb, emb.total_rect);
        assert!(handled);
        assert_eq!(
            actions,
            vec![ViewAction::ApplyCustomTheme(view.current_palette())]
        );
    }
}
