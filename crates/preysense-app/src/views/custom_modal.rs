//! `Confirmation.Window` (`CustomModalDialog.xaml`) reusable modal shell:
//! - `MinWidth=380`, `MaxWidth=560`, `SizeToContent="WidthAndHeight"`, `ShowInTaskbar=false`.
//! - Supports `Info`, `Warning`, `Error`, and `Confirm` kinds.
//! - Wrapped/markdown body + optional `WarningPanel` with title, message, and bullet items.
//! - Enter confirms, Escape cancels/dismisses.
//! - Canonical AutomationIds: `Confirmation.Window`, `Confirmation.WarningPanel`,
//!   `Confirmation.WarningTitle`, `Confirmation.WarningMessage`,
//!   `Confirmation.WarningItemsList`, `Confirmation.CancelButton`, `Confirmation.ConfirmButton`.

use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, ModalShell, ScrollViewState, TextBox, ThemedIcon,
    WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::confirmation as ids;
use crate::markdown_notes::{MarkdownBlock, MarkdownInline, parse_release_notes};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_title_bar, draw_wrapped_text, estimate_wrapped_lines, footer_rect_for_window,
    title_bar_close_record, vk,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModalKind {
    Info,
    Warning,
    Error,
    #[default]
    Confirm,
}

#[derive(Debug, Clone)]
pub struct CustomModalSpec {
    pub kind: ModalKind,
    pub subtitle: String,
    pub message: String,
    pub warning_title: String,
    pub warning_message: String,
    pub warning_items: Vec<String>,
    pub confirm_label: Option<String>,
    pub secondary_label: Option<String>,
    pub cancel_label: Option<String>,
    pub show_cancel: bool,
    pub is_destructive: bool,
    pub input_value: Option<String>,
    pub input_placeholder: Option<String>,
}

impl Default for CustomModalSpec {
    fn default() -> Self {
        Self {
            kind: ModalKind::Confirm,
            subtitle: String::new(),
            message: String::new(),
            warning_title: String::new(),
            warning_message: String::new(),
            warning_items: Vec::new(),
            confirm_label: None,
            secondary_label: None,
            cancel_label: None,
            show_cancel: true,
            is_destructive: false,
            input_value: None,
            input_placeholder: None,
        }
    }
}

#[derive(Debug)]
struct ModalLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    body_rect: DipRect,
    input_rect: Option<DipRect>,
    warning_panel: Option<DipRect>,
    warning_title_rect: DipRect,
    warning_msg_rect: Option<DipRect>,
    warning_items_rect: DipRect,
    cancel_rect: Option<DipRect>,
    secondary_rect: Option<DipRect>,
    confirm_rect: DipRect,
}

#[derive(Debug)]
pub struct CustomModalView {
    pub spec: CustomModalSpec,
    pub input_box: TextBox,
    parsed_blocks: Vec<MarkdownBlock>,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
}

impl Default for CustomModalView {
    fn default() -> Self {
        Self::new(CustomModalSpec::default())
    }
}

impl CustomModalView {
    pub fn set_warning(&mut self, title: String, message: String, items: Vec<String>) {
        self.spec.warning_title = title;
        self.spec.warning_message = message;
        self.spec.warning_items = items;
    }

    pub fn new(spec: CustomModalSpec) -> Self {
        let parsed_blocks = if spec.message.trim().is_empty() {
            Vec::new()
        } else {
            parse_release_notes(Some(&spec.message))
        };
        let mut input_box = TextBox::new(
            spec.input_placeholder
                .as_deref()
                .unwrap_or(""),
        );
        input_box.automation_id = "Confirmation.InputBox".to_string();
        if let Some(initial) = spec.input_value.as_deref() {
            input_box.set_text(initial);
            input_box.focused = true;
            input_box.select_all();
        }
        Self {
            spec,
            input_box,
            parsed_blocks,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        }
    }

    pub fn input_text(&self) -> &str {
        self.input_box.text()
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.spec.message = message.into();
        self.parsed_blocks = if self.spec.message.trim().is_empty() {
            Vec::new()
        } else {
            parse_release_notes(Some(&self.spec.message))
        };
    }

    pub fn message_plain_text(&self) -> String {
        let mut out = Vec::new();
        for block in &self.parsed_blocks {
            match block {
                MarkdownBlock::Heading { inlines, .. }
                | MarkdownBlock::Paragraph { inlines, .. } => {
                    out.push(flatten_inlines(inlines));
                }
                MarkdownBlock::BulletList(items) => {
                    for it in items {
                        out.push(format!("• {}", flatten_inlines(it)));
                    }
                }
                MarkdownBlock::NumberedList(items) => {
                    for (i, it) in items.iter().enumerate() {
                        out.push(format!("{}. {}", i + 1, flatten_inlines(it)));
                    }
                }
                MarkdownBlock::Table { rows, .. } => {
                    for r in rows {
                        let cells: Vec<String> = r.iter().map(|c| flatten_inlines(c)).collect();
                        out.push(cells.join(" | "));
                    }
                }
            }
        }
        out.join("\n")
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
        _ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, ModalLayout) {
        let desired_w: f32 = if self.spec.warning_items.len() >= 3 || self.spec.message.len() > 140
        {
            500.0
        } else {
            420.0
        };
        let win_w = desired_w.clamp(
            SpacingTokens::MODAL_MIN_WIDTH,
            SpacingTokens::MODAL_MAX_WIDTH,
        );
        let pad_x = 14.0_f32;
        let inner_w = win_w - pad_x * 2.0;

        let has_input = self.spec.input_value.is_some();
        let plain = self.message_plain_text();
        let body_h = if has_input && plain.trim().is_empty() {
            0.0
        } else {
            let body_lines = estimate_wrapped_lines(&plain, inner_w, 6.2);
            (body_lines as f32 * 19.0).max(20.0)
        };
        let input_h = if has_input { 34.0 } else { 0.0 };
        let input_gap = if has_input && body_h > 0.0 { 10.0 } else { 0.0 };

        let show_warn =
            !self.spec.warning_items.is_empty() || !self.spec.warning_message.trim().is_empty();
        let (warn_h, warn_msg_h, warn_items_h) = if show_warn {
            let wm_h = if self.spec.warning_message.trim().is_empty() {
                0.0
            } else {
                estimate_wrapped_lines(&self.spec.warning_message, inner_w - 24.0, 7.2) as f32
                    * 18.0
                    + 6.0
            };
            let wi_h: f32 = self.warning_item_heights(inner_w - 24.0).iter().sum();
            (24.0 + 22.0 + wm_h + wi_h + 6.0, wm_h, wi_h)
        } else {
            (0.0, 0.0, 0.0)
        };

        let content_height =
            8.0 + body_h + input_gap + input_h + if show_warn { 12.0 + warn_h } else { 0.0 };

        let mut btn_count = 1usize; // confirm
        if self.spec.secondary_label.is_some() {
            btn_count += 1;
        }
        if self.spec.show_cancel {
            btn_count += 1;
        }
        let footer = WindowFooterSurface {
            buttons: (0..btn_count)
                .map(|_| Button::new("", ButtonVariant::Standard))
                .collect(),
        };
        let shell = ModalShell {
            title: self.spec.subtitle.clone(),
            body_height_dip: content_height,
            footer: footer.clone(),
        };
        let win_size = shell.compute_size(win_w, max_work_height_dip);
        let footer_rect = footer_rect_for_window(win_size);
        let scroll_h = (footer_rect.y
            - SpacingTokens::WINDOW_FOOTER_MARGIN.top
            - SpacingTokens::TITLE_BAR_HEIGHT)
            .max(0.0);
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_size.width,
            scroll_h,
        );

        let oy = SpacingTokens::TITLE_BAR_HEIGHT - self.scroll.scroll_y;
        let body_rect = DipRect::new(pad_x, 8.0 + oy, inner_w, body_h);
        let input_rect = has_input.then(|| {
            DipRect::new(
                pad_x,
                body_rect.bottom() + input_gap,
                inner_w,
                input_h,
            )
        });
        let after_body_y = input_rect.map_or(body_rect.bottom(), |r| r.bottom());
        let (warning_panel, warning_title_rect, warning_msg_rect, warning_items_rect) = if show_warn
        {
            let wp = DipRect::new(pad_x, after_body_y + 12.0, inner_w, warn_h);
            let wt = DipRect::new(wp.x + 12.0, wp.y + 12.0, wp.width - 24.0, 20.0);
            let wm = (warn_msg_h > 0.0)
                .then(|| DipRect::new(wp.x + 12.0, wt.bottom() + 4.0, wp.width - 24.0, warn_msg_h));
            let items_y = wm.map(|r| r.bottom()).unwrap_or(wt.bottom() + 4.0);
            let wi = DipRect::new(wp.x + 12.0, items_y, wp.width - 24.0, warn_items_h);
            (Some(wp), wt, wm, wi)
        } else {
            (None, DipRect::ZERO, None, DipRect::ZERO)
        };

        let rects = footer.action_rects(footer_rect);
        let mut idx = 0usize;
        let cancel_rect = if self.spec.show_cancel {
            let r = rects[idx];
            idx += 1;
            Some(r)
        } else {
            None
        };
        let secondary_rect = if self.spec.secondary_label.is_some() {
            let r = rects[idx];
            idx += 1;
            Some(r)
        } else {
            None
        };
        let confirm_rect = rects[idx];

        (
            win_size,
            ModalLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                body_rect,
                input_rect,
                warning_panel,
                warning_title_rect,
                warning_msg_rect,
                warning_items_rect,
                cancel_rect,
                secondary_rect,
                confirm_rect,
            },
        )
    }

    fn warning_item_heights(&self, width: f32) -> Vec<f32> {
        self.spec
            .warning_items
            .iter()
            .map(|item| {
                estimate_wrapped_lines(&format!("- {item}"), width, 7.2).max(1) as f32 * 18.0 + 2.0
            })
            .collect()
    }

    fn kind_icon_and_color(&self, ctx: &ViewContext) -> (&'static str, preysense_ui::theme::Rgba) {
        match self.spec.kind {
            ModalKind::Info => ("Lucide.Info", ctx.theme.accent),
            ModalKind::Warning => ("Lucide.TriangleAlert", ctx.theme.warning_text),
            ModalKind::Error => ("Lucide.CircleX", ctx.theme.danger),
            ModalKind::Confirm => ("Lucide.TriangleAlert", ctx.theme.warning_text),
        }
    }
}

fn flatten_inlines(inlines: &[MarkdownInline]) -> String {
    let mut s = String::new();
    for inl in inlines {
        match inl {
            MarkdownInline::Text(t)
            | MarkdownInline::Bold(t)
            | MarkdownInline::Italic(t)
            | MarkdownInline::Code(t) => s.push_str(t),
            MarkdownInline::Link { label, .. } => s.push_str(label),
        }
    }
    s
}

impl NativeView for CustomModalView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::CustomModalDialog
    }

    fn title(&self, _ctx: &ViewContext) -> String {
        self.spec.subtitle.clone()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, self.title(ctx));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = Some(l.footer_rect);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        if let Some(ir) = l.input_rect {
            frame.controls.push(ControlRecord {
                id,
                automation_id: "Confirmation.InputBox".to_string(),
                name: self.spec.subtitle.clone(),
                help_text: String::new(),
                kind: preysense_ui::uia::UiaControlKind::Edit,
                rect: ir,
                is_enabled: true,
                is_offscreen: false,
                is_keyboard_focusable: true,
                has_keyboard_focus: self.input_box.focused,
                value: Some(self.input_box.text().to_owned()),
                is_read_only: false,
                toggle_state: None,
                range_value: None,
                is_selected: None,
            });
            id += 1;
        }
        if let Some(wp) = l.warning_panel {
            frame.controls.push(ControlRecord::text(
                id,
                ids::WARNING_PANEL,
                self.spec.warning_title.clone(),
                wp,
                None,
            ));
            id += 1;
            frame.controls.push(ControlRecord::text(
                id,
                ids::WARNING_TITLE,
                self.spec.warning_title.clone(),
                l.warning_title_rect,
                Some(self.spec.warning_title.clone()),
            ));
            id += 1;
            if let Some(wm) = l.warning_msg_rect {
                frame.controls.push(ControlRecord::text(
                    id,
                    ids::WARNING_MESSAGE,
                    self.spec.warning_message.clone(),
                    wm,
                    Some(self.spec.warning_message.clone()),
                ));
                id += 1;
            }
            if !self.spec.warning_items.is_empty() {
                frame.controls.push(ControlRecord::text(
                    id,
                    ids::WARNING_ITEMS,
                    ctx.tr(StringKey::Confirmation_Warning_Items),
                    l.warning_items_rect,
                    Some(self.spec.warning_items.join(", ")),
                ));
                id += 1;
            }
        }
        frame.clip_content_controls(l.scroll_viewport);

        if let Some(cr) = l.cancel_rect {
            let label = self
                .spec
                .cancel_label
                .as_deref()
                .unwrap_or_else(|| ctx.tr(StringKey::Cancel));
            frame
                .controls
                .push(ControlRecord::button(id, ids::CANCEL, label, cr, true));
            id += 1;
        }
        if let (Some(sr), Some(slabel)) = (l.secondary_rect, self.spec.secondary_label.as_deref()) {
            frame.controls.push(ControlRecord::button(
                id,
                "Confirmation.SecondaryButton",
                slabel,
                sr,
                true,
            ));
            id += 1;
        }
        let ok_label = self
            .spec
            .confirm_label
            .as_deref()
            .unwrap_or_else(|| ctx.tr(StringKey::Apply));
        frame.controls.push(ControlRecord::button(
            id,
            ids::CONFIRM,
            ok_label,
            l.confirm_rect,
            true,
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
            &self.spec.subtitle,
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);
        if l.body_rect.height > 0.0 {
            draw_wrapped_text(
                canvas,
                l.body_rect,
                &self.message_plain_text(),
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Normal,
                ctx.theme.text_primary,
                ctx,
            )?;
        }
        if let Some(ir) = l.input_rect {
            self.input_box.draw(canvas, ir, &ctx.theme, ctx.locale.code())?;
        }
        if let Some(wp) = l.warning_panel {
            canvas.fill_rounded_rect(wp, RadiiTokens::CARD, ctx.theme.elevated_card_bg)?;
            let (icon_key, icon_color) = self.kind_icon_and_color(ctx);
            ThemedIcon::stroke(icon_key).draw(
                canvas,
                DipRect::new(
                    l.warning_title_rect.x,
                    l.warning_title_rect.y + 3.0,
                    14.0,
                    14.0,
                ),
                icon_color,
            )?;
            let t_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            let title = if self.spec.warning_title.is_empty() {
                ctx.tr(StringKey::Confirmation_Notice)
            } else {
                self.spec.warning_title.as_str()
            };
            canvas.draw_text(
                title,
                DipRect::new(
                    l.warning_title_rect.x + 20.0,
                    l.warning_title_rect.y,
                    (l.warning_title_rect.width - 20.0).max(0.0),
                    l.warning_title_rect.height,
                ),
                &t_fmt,
                icon_color,
                None,
            )?;
            if let Some(wm) = l.warning_msg_rect {
                draw_wrapped_text(
                    canvas,
                    wm,
                    &self.spec.warning_message,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Normal,
                    ctx.theme.text_secondary,
                    ctx,
                )?;
            }
            let heights = self.warning_item_heights(l.warning_items_rect.width);
            let mut item_y = l.warning_items_rect.y;
            for (item, h) in self.spec.warning_items.iter().zip(heights) {
                let ir = DipRect::new(
                    l.warning_items_rect.x,
                    item_y,
                    l.warning_items_rect.width,
                    h,
                );
                item_y += h;
                draw_wrapped_text(
                    canvas,
                    ir,
                    &format!("- {item}"),
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Normal,
                    ctx.theme.text_primary,
                    ctx,
                )?;
            }
        }
        canvas.pop_clip();

        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        let mut buttons = Vec::new();
        if self.spec.show_cancel {
            let mut b = Button::new(
                self.spec
                    .cancel_label
                    .as_deref()
                    .unwrap_or_else(|| ctx.tr(StringKey::Cancel)),
                ButtonVariant::Standard,
            );
            b.automation_id = ids::CANCEL.to_string();
            b.state = self.state_for(ids::CANCEL, true);
            buttons.push(b);
        }
        if let Some(slabel) = self.spec.secondary_label.as_deref() {
            let mut b = Button::new(slabel, ButtonVariant::Standard);
            b.automation_id = "Confirmation.SecondaryButton".to_string();
            b.state = self.state_for("Confirmation.SecondaryButton", true);
            buttons.push(b);
        }
        let mut ok_btn = Button::new(
            self.spec
                .confirm_label
                .as_deref()
                .unwrap_or_else(|| ctx.tr(StringKey::Apply)),
            if self.spec.is_destructive {
                ButtonVariant::SubtleDanger
            } else {
                ButtonVariant::Primary
            },
        );
        ok_btn.automation_id = ids::CONFIRM.to_string();
        ok_btn.state = self.state_for(ids::CONFIRM, true);
        buttons.push(ok_btn);

        let footer = WindowFooterSurface { buttons };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        if self.pressed_id.as_deref() == Some("Confirmation.InputBox") {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            if let Some(ir) = l.input_rect {
                return self.input_box.handle_pointer_drag(ir, pt);
            }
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
        if button == MouseButton::Left {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            if let Some(ir) = l.input_rect {
                let inside = ir.contains(pt);
                self.input_box.focused = inside;
                if inside {
                    self.input_box.handle_pointer_down(
                        ir,
                        pt,
                        preysense_ui::controls::is_shift_held(),
                    );
                    self.pressed_id = Some("Confirmation.InputBox".to_string());
                    return Vec::new();
                }
            }
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::ModalDismiss],
            ids::CANCEL => vec![ViewAction::ModalCancel],
            "Confirmation.SecondaryButton" => vec![ViewAction::ModalSecondary],
            ids::CONFIRM => vec![ViewAction::ModalConfirm],
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if self.spec.input_value.is_some() && self.input_box.focused {
            if key == vk::RETURN {
                return vec![ViewAction::ModalConfirm];
            }
            let ctrl = preysense_ui::controls::is_ctrl_held();
            let shift = preysense_ui::controls::is_shift_held();
            let _ = self.input_box.handle_key_down(key, ctrl, shift);
        }
        Vec::new()
    }

    fn handle_text_char(&mut self, ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        if self.spec.input_value.is_some() && self.input_box.focused && !ch.is_control() {
            self.input_box.insert_char(ch);
        }
        Vec::new()
    }

    fn ime_caret_rect(&self, ctx: &ViewContext) -> Option<DipRect> {
        if self.spec.input_value.is_none() || !self.input_box.focused {
            return None;
        }
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        let ir = l.input_rect?;
        Some(self.input_box.ime_caret_rect(ir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn custom_modal_enforces_width_bounds_warning_ids_and_enter_escape() {
        let ctx = ViewContext::new(
            WindowSurfaceId::CustomModalDialog,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.min_width_dip, Some(380));
        assert_eq!(ctx.spec.max_width_dip, Some(560));
        assert!(!ctx.spec.show_in_taskbar);

        let mut view = CustomModalView::new(CustomModalSpec {
            kind: ModalKind::Warning,
            subtitle: "Confirm".to_string(),
            message: "**Proceed** with mode change?".to_string(),
            warning_title: "Active Apps".to_string(),
            warning_message: "Close these first:".to_string(),
            warning_items: vec!["app1.exe".to_string(), "app2.exe".to_string()],
            confirm_label: Some("Continue".to_string()),
            show_cancel: true,
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 800.0);
        assert_eq!(view.title(&ctx), "Confirm");
        assert!(frame.window_size.width >= 380.0 && frame.window_size.width <= 560.0);
        for aid in [
            ids::WARNING_PANEL,
            ids::WARNING_TITLE,
            ids::WARNING_MESSAGE,
            ids::WARNING_ITEMS,
            ids::CANCEL,
            ids::CONFIRM,
        ] {
            assert!(frame.find_control(aid).is_some(), "missing {aid}");
        }
        assert_eq!(view.handle_key_down(vk::RETURN, &ctx), Vec::new());
        assert_eq!(view.handle_key_down(vk::ESCAPE, &ctx), Vec::new());

        let compact = CustomModalView::new(CustomModalSpec {
            subtitle: "Keep these display settings?".to_string(),
            message: "Reverting to previous display settings in 13 seconds.".to_string(),
            confirm_label: Some("Revert".to_string()),
            cancel_label: Some("Keep changes".to_string()),
            show_cancel: true,
            ..Default::default()
        });
        let (_, l) = compact.compute_layout(&ctx, 800.0);
        assert!(
            (l.footer_rect.y - l.body_rect.bottom() - SpacingTokens::WINDOW_FOOTER_MARGIN.top)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn custom_modal_wraps_long_gpu_active_app_items_and_routes_cancel_confirm() {
        let ctx = ViewContext::new(
            WindowSurfaceId::CustomModalDialog,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let long_item = "NVIDIA Broadcast — C:\\Program Files\\NVIDIA Corporation\\NVIDIA Broadcast\\NVIDIA Broadcast UI.exe (GPU accelerated effects)".to_string();
        let mut view = CustomModalView::new(CustomModalSpec {
            kind: ModalKind::Warning,
            subtitle: ctx.tr(StringKey::GpuMode_RestartDgpuOnly).to_string(),
            message: "Applications using the dGPU will be closed.".to_string(),
            warning_title: ctx
                .tr(StringKey::GpuMode_ActiveAppsWarningTitle)
                .to_string(),
            warning_message: ctx
                .tr(StringKey::GpuMode_ActiveAppsWarningNotice)
                .to_string(),
            warning_items: vec![long_item.clone(), "app2.exe".to_string()],
            confirm_label: Some(ctx.tr(StringKey::GpuMode_ApplyAndRestart).to_string()),
            show_cancel: true,
            ..Default::default()
        });
        let (_, l) = view.compute_layout(&ctx, 800.0);
        let heights = view.warning_item_heights(l.warning_items_rect.width);
        assert!(
            heights[0] > heights[1],
            "long item must wrap onto extra lines"
        );
        assert!((l.warning_items_rect.height - heights.iter().sum::<f32>()).abs() < 0.01);
        let panel = l.warning_panel.expect("warning panel");
        assert!(l.warning_items_rect.bottom() <= panel.bottom());

        let frame = view.build_frame(&ctx, 800.0);
        let items = frame
            .find_control(ids::WARNING_ITEMS)
            .expect("items control");
        assert_eq!(
            items.value.as_deref(),
            Some(format!("{long_item}, app2.exe").as_str())
        );

        for (aid, expected) in [
            (ids::CANCEL, ViewAction::ModalCancel),
            (ids::CONFIRM, ViewAction::ModalConfirm),
        ] {
            let r = frame.find_control(aid).expect("button").rect;
            let pt = DipPoint::new(r.x + r.width / 2.0, r.y + r.height / 2.0);
            assert!(
                view.handle_pointer_down(pt, MouseButton::Left, &ctx)
                    .is_empty()
            );
            assert_eq!(
                view.handle_pointer_up(pt, MouseButton::Left, &ctx),
                vec![expected]
            );
        }
    }
}
