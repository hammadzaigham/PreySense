//! `Hotkeys.Window` native view (`Width=510`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `HotkeysWindow.xaml` and reusing `hotkey_codes` + `hotkey_capture`:
//! - 9 rows: Dashboard (Predator), Games, Overlay, Eco, Quiet, Balanced, Performance, Turbo, Mode Key.
//! - Predator chord reassignment with swap-on-conflict warning banner.
//! - Global shortcut capture + inline Clear button.
//! - Mode Key behavior selector (`Cycle Modes` / `Toggle Turbo` / `Toggle Performance`).
//! - Footer: `Reset to Default`.

use preysense_contracts::ModeKeyBehavior;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, ScrollViewState, SettingDropdownRow,
    WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::hotkeys as ids;
use crate::hotkey_capture::{KeyboardShortcut, key_name, reassign_predator_key};
use crate::hotkey_codes::{HotkeyAction, PredatorShortcutBindings};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_title_bar, draw_wrapped_text, footer_rect_for_window, title_bar_close_record, vk,
};

pub const HOTKEY_ROW_ORDER: [(HotkeyAction, StringKey); 9] = [
    (HotkeyAction::Dashboard, StringKey::Hotkey_Dashboard),
    (HotkeyAction::Games, StringKey::Games),
    (HotkeyAction::Overlay, StringKey::Overlay),
    (HotkeyAction::Eco, StringKey::Eco),
    (HotkeyAction::Quiet, StringKey::Quiet),
    (HotkeyAction::Balanced, StringKey::Balanced),
    (HotkeyAction::Performance, StringKey::Performance),
    (HotkeyAction::Turbo, StringKey::Turbo),
    (HotkeyAction::ModeKey, StringKey::Mode_Key),
];

#[derive(Debug, Clone)]
pub struct HotkeyRowData {
    pub action: HotkeyAction,
    pub global_shortcut: Option<KeyboardShortcut>,
    pub registered: bool,
    pub can_edit: bool,
}

#[derive(Debug, Clone)]
pub struct HotkeysSnapshot {
    pub rows: Vec<HotkeyRowData>,
    pub predator_bindings: PredatorShortcutBindings,
    pub mode_key_behavior: ModeKeyBehavior,
    pub performance_supported: bool,
    pub turbo_supported: bool,
    pub status_banner: Option<String>,
}

impl Default for HotkeysSnapshot {
    fn default() -> Self {
        Self {
            rows: HOTKEY_ROW_ORDER
                .into_iter()
                .map(|(action, _)| HotkeyRowData {
                    action,
                    global_shortcut: None,
                    registered: true,
                    can_edit: true,
                })
                .collect(),
            predator_bindings: PredatorShortcutBindings::default(),
            mode_key_behavior: ModeKeyBehavior::Cycle,
            performance_supported: true,
            turbo_supported: true,
            status_banner: None,
        }
    }
}

#[derive(Debug)]
struct RowLayout {
    action: HotkeyAction,
    row_rect: DipRect,
    predator_btn: Option<DipRect>,
    record_btn: DipRect,
    clear_btn: Option<DipRect>,
}

#[derive(Debug)]
struct HotkeysLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    rows_card: DipRect,
    rows: Vec<RowLayout>,
    status_rect: Option<DipRect>,
    mode_key_card: DipRect,
    mode_key_row: DipRect,
    btn_reset: DipRect,
}

#[derive(Debug)]
pub struct HotkeysView {
    pub snapshot: HotkeysSnapshot,
    recording: Option<(HotkeyAction, bool)>, // (action, predator_chord)
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
}

impl Default for HotkeysView {
    fn default() -> Self {
        Self::new(HotkeysSnapshot::default())
    }
}

impl HotkeysView {
    pub fn new(snapshot: HotkeysSnapshot) -> Self {
        Self {
            snapshot,
            recording: None,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        }
    }

    pub fn predator_key_for(&self, action: HotkeyAction) -> Option<u32> {
        let b = &self.snapshot.predator_bindings;
        match action {
            HotkeyAction::Games => Some(b.games),
            HotkeyAction::Overlay => Some(b.overlay),
            HotkeyAction::Eco => Some(b.eco),
            HotkeyAction::Quiet => Some(b.quiet),
            HotkeyAction::Balanced => Some(b.balanced),
            HotkeyAction::Performance => Some(b.performance),
            HotkeyAction::Turbo => Some(b.turbo),
            _ => None,
        }
    }

    /// Applies a captured shortcut or Predator chord key, surfacing conflict/swap messages.
    pub fn apply_captured_key(
        &mut self,
        action: HotkeyAction,
        predator_chord: bool,
        shortcut: KeyboardShortcut,
    ) -> Option<ViewAction> {
        self.recording = None;
        if predator_chord {
            let prev = self.snapshot.predator_bindings;
            if let Some(swapped) = reassign_predator_key(prev, action, shortcut.virtual_key) {
                if swapped != prev {
                    self.snapshot.predator_bindings = swapped;
                    self.snapshot.status_banner =
                        Some("Updated Predator chord (conflicting key swapped).".to_string());
                }
                return Some(ViewAction::AssignPredatorKey {
                    action,
                    virtual_key: shortcut.virtual_key,
                });
            }
            self.snapshot.status_banner = Some("Unsupported Predator chord key.".to_string());
            return None;
        }
        if shortcut.modifiers == 0 && shortcut.virtual_key == vk::ESCAPE as u32 {
            return Some(ViewAction::CancelHotkeyCapture);
        }
        if !shortcut.is_valid() {
            self.snapshot.status_banner = Some(
                "Invalid shortcut combination (F12, Win+G, or Shift-only text keys are reserved)."
                    .to_string(),
            );
            return None;
        }
        // Detect global shortcut conflict against existing rows.
        if let Some(other) = self
            .snapshot
            .rows
            .iter()
            .find(|r| r.action != action && r.global_shortcut == Some(shortcut))
        {
            self.snapshot.status_banner = Some(format!(
                "Shortcut {} conflicts with {:?} and will be reassigned.",
                shortcut.format_display(),
                other.action
            ));
        } else {
            self.snapshot.status_banner = None;
        }
        Some(ViewAction::AssignHotkey { action, shortcut })
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn row_label_key(action: HotkeyAction) -> StringKey {
        HOTKEY_ROW_ORDER
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, k)| *k)
            .unwrap_or(StringKey::Hotkeys)
    }

    fn action_slug(action: HotkeyAction) -> &'static str {
        match action {
            HotkeyAction::Dashboard => "Dashboard",
            HotkeyAction::Games => "Games",
            HotkeyAction::Overlay => "Overlay",
            HotkeyAction::Eco => "Eco",
            HotkeyAction::Quiet => "Quiet",
            HotkeyAction::Balanced => "Balanced",
            HotkeyAction::Performance => "Performance",
            HotkeyAction::Turbo => "Turbo",
            HotkeyAction::ModeKey => "ModeKey",
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, HotkeysLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let row_h = 34.0_f32;
        let status_h = if self.snapshot.status_banner.is_some() {
            34.0
        } else {
            0.0
        };

        let rows_card_h = cp * 2.0 + row_h * self.snapshot.rows.len() as f32 + status_h;
        let mode_card_h = cp * 2.0 + row_h;
        let content_height =
            8.0 + rows_card_h + SpacingTokens::MAIN_SECTION_MARGIN + mode_card_h + 10.0;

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
        let rows_card = DipRect::new(pad_x, 8.0 + oy, card_w, rows_card_h);
        let mut rows = Vec::with_capacity(self.snapshot.rows.len());
        let mut y = rows_card.y + cp;
        for row in &self.snapshot.rows {
            let row_rect = DipRect::new(rows_card.x + cp, y, inner_w, row_h);
            let record_btn = DipRect::new(
                row_rect.right() - 168.0,
                row_rect.center_y() - 15.0,
                168.0,
                30.0,
            );
            let clear_btn = row.global_shortcut.map(|_| {
                DipRect::new(
                    record_btn.right() - 26.0,
                    record_btn.center_y() - 11.0,
                    22.0,
                    22.0,
                )
            });
            let has_pred = !matches!(row.action, HotkeyAction::Dashboard | HotkeyAction::ModeKey);
            let predator_btn = has_pred
                .then(|| DipRect::new(record_btn.x - 94.0, row_rect.center_y() - 15.0, 86.0, 30.0));
            rows.push(RowLayout {
                action: row.action,
                row_rect,
                predator_btn,
                record_btn,
                clear_btn,
            });
            y += row_h;
        }
        let status_rect = self
            .snapshot
            .status_banner
            .as_ref()
            .map(|_| DipRect::new(rows_card.x + cp, y + 4.0, inner_w, 28.0));

        let mode_key_card = DipRect::new(
            pad_x,
            rows_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            card_w,
            mode_card_h,
        );
        let mode_key_row = DipRect::new(mode_key_card.x + cp, mode_key_card.y + cp, inner_w, row_h);

        let footer = WindowFooterSurface {
            buttons: vec![Button::new("", ButtonVariant::Standard)],
        };
        let fr = footer.action_rects(footer_rect);

        (
            win_size,
            HotkeysLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                rows_card,
                rows,
                status_rect,
                mode_key_card,
                mode_key_row,
                btn_reset: fr[0],
            },
        )
    }
}

impl NativeView for HotkeysView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Hotkeys
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::Hotkeys).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Hotkeys));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = Some(l.footer_rect);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        for (rl, data) in l.rows.iter().zip(&self.snapshot.rows) {
            let slug = Self::action_slug(rl.action);
            if let Some(pb) = rl.predator_btn {
                let name = format!(
                    "{} ({})",
                    ctx.tr(Self::row_label_key(rl.action)),
                    ctx.tr(StringKey::Predator)
                );
                frame.controls.push(ControlRecord::button(
                    id,
                    format!("Hotkeys.Predator.{slug}"),
                    name,
                    pb,
                    data.can_edit,
                ));
                id += 1;
            }
            frame.controls.push(ControlRecord::button(
                id,
                format!("Hotkeys.Global.{slug}"),
                ctx.tr(Self::row_label_key(rl.action)),
                rl.record_btn,
                data.can_edit,
            ));
            id += 1;
            if let Some(cb) = rl.clear_btn {
                frame.controls.push(ControlRecord::button(
                    id,
                    format!("Hotkeys.Clear.{slug}"),
                    ctx.tr(StringKey::Clear),
                    cb,
                    true,
                ));
                id += 1;
            }
        }

        let behavior_label = match self.snapshot.mode_key_behavior {
            ModeKeyBehavior::Cycle => ctx.tr(StringKey::Cycle_Modes),
            ModeKeyBehavior::ToggleTurbo => ctx.tr(StringKey::Toggle_Turbo),
            ModeKeyBehavior::TogglePerformance => ctx.tr(StringKey::Toggle_Performance),
        };
        frame.controls.push(ControlRecord::combo(
            id,
            ids::MODE_KEY_BEHAVIOR,
            ctx.tr(StringKey::Mode_Key_Behavior),
            l.mode_key_row,
            behavior_label,
            true,
        ));
        id += 1;

        frame.controls.push(ControlRecord::button(
            id,
            "Hotkeys.Reset",
            ctx.tr(StringKey::Reset_To_Default),
            l.btn_reset,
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
            ctx.tr(StringKey::Hotkeys),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        canvas.fill_rounded_rect(l.rows_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let label_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let hint_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center);

        for (rl, data) in l.rows.iter().zip(&self.snapshot.rows) {
            let slug = Self::action_slug(rl.action);
            let label = ctx.tr(Self::row_label_key(rl.action));
            let label_right = rl
                .predator_btn
                .map(|b| b.x - 8.0)
                .unwrap_or(rl.record_btn.x - 8.0);
            canvas.draw_text(
                label,
                DipRect::new(
                    rl.row_rect.x,
                    rl.row_rect.y,
                    (label_right - rl.row_rect.x).max(40.0),
                    rl.row_rect.height,
                ),
                &label_fmt,
                if data.can_edit {
                    ctx.theme.text_primary
                } else {
                    ctx.theme.text_muted
                },
                None,
            )?;

            if let Some(pb) = rl.predator_btn {
                let is_rec = self.recording == Some((rl.action, true));
                let k_text = if is_rec {
                    ctx.tr(StringKey::Hotkey_Record_Key).to_string()
                } else {
                    self.predator_key_for(rl.action)
                        .and_then(key_name)
                        .map(|k| format!("P+{k}"))
                        .unwrap_or_default()
                };
                let mut b = Button::new(
                    k_text,
                    if is_rec {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Standard
                    },
                );
                b.state = self.state_for(&format!("Hotkeys.Predator.{slug}"), data.can_edit);
                b.draw(canvas, pb, &ctx.theme, ctx.locale.code())?;
            } else {
                let fixed = if rl.action == HotkeyAction::Dashboard {
                    ctx.tr(StringKey::Predator)
                } else {
                    ctx.tr(StringKey::Chassis_Key)
                };
                canvas.draw_text(
                    fixed,
                    DipRect::new(
                        rl.record_btn.x - 94.0,
                        rl.row_rect.y,
                        86.0,
                        rl.row_rect.height,
                    ),
                    &hint_fmt,
                    ctx.theme.text_secondary,
                    None,
                )?;
            }

            let is_rec_g = self.recording == Some((rl.action, false));
            let g_text = if is_rec_g {
                ctx.tr(StringKey::Hotkey_Record).to_string()
            } else if let Some(s) = data.global_shortcut {
                s.format_display()
            } else {
                ctx.tr(StringKey::Hotkey_Add).to_string()
            };
            let mut rec_btn = Button::new(
                g_text,
                if is_rec_g {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Standard
                },
            );
            rec_btn.state = self.state_for(&format!("Hotkeys.Global.{slug}"), data.can_edit);
            rec_btn.draw(canvas, rl.record_btn, &ctx.theme, ctx.locale.code())?;

            if let Some(cb) = rl.clear_btn {
                let mut clear = Button::new("", ButtonVariant::IconOnly);
                clear.icon_key = Some("Lucide.X");
                clear.state = self.state_for(&format!("Hotkeys.Clear.{slug}"), true);
                clear.draw(canvas, cb, &ctx.theme, ctx.locale.code())?;
            }
        }

        if let (Some(sr), Some(msg)) = (l.status_rect, self.snapshot.status_banner.as_deref()) {
            draw_wrapped_text(
                canvas,
                sr,
                msg,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.warning_text,
                ctx,
            )?;
        }

        canvas.fill_rounded_rect(l.mode_key_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Mode_Key_Behavior).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: vec![
                ctx.tr(StringKey::Cycle_Modes).to_string(),
                ctx.tr(StringKey::Toggle_Turbo).to_string(),
                ctx.tr(StringKey::Toggle_Performance).to_string(),
            ],
            selected_index: self.snapshot.mode_key_behavior as usize,
            min_dropdown_width: 180.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(ids::MODE_KEY_BEHAVIOR, true),
            automation_id: ids::MODE_KEY_BEHAVIOR.to_string(),
        }
        .draw(canvas, l.mode_key_row, &ctx.theme, ctx.locale.code())?;

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        let mut btn_reset =
            Button::new(ctx.tr(StringKey::Reset_To_Default), ButtonVariant::Standard);
        btn_reset.state = self.state_for("Hotkeys.Reset", true);
        let footer = WindowFooterSurface {
            buttons: vec![btn_reset],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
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
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        let id = hit.automation_id.as_str();
        if id == "BtnClose" {
            self.recording = None;
            return vec![ViewAction::CloseWindow(WindowSurfaceId::Hotkeys)];
        }
        if id == "Hotkeys.Reset" {
            self.recording = None;
            self.snapshot.status_banner = None;
            self.snapshot.predator_bindings = PredatorShortcutBindings::default();
            return vec![ViewAction::ResetHotkeysToDefault];
        }
        if id == ids::MODE_KEY_BEHAVIOR {
            let next = match self.snapshot.mode_key_behavior {
                ModeKeyBehavior::Cycle => ModeKeyBehavior::ToggleTurbo,
                ModeKeyBehavior::ToggleTurbo => ModeKeyBehavior::TogglePerformance,
                ModeKeyBehavior::TogglePerformance => ModeKeyBehavior::Cycle,
            };
            self.snapshot.mode_key_behavior = next;
            return vec![ViewAction::SetModeKeyBehavior(next)];
        }
        for (action, _) in HOTKEY_ROW_ORDER {
            let slug = Self::action_slug(action);
            if id == format!("Hotkeys.Clear.{slug}") {
                self.recording = None;
                if let Some(row) = self.snapshot.rows.iter_mut().find(|r| r.action == action) {
                    row.global_shortcut = None;
                }
                return vec![ViewAction::ClearHotkey(action)];
            }
            if id == format!("Hotkeys.Predator.{slug}") {
                if self.recording == Some((action, true)) {
                    self.recording = None;
                    return vec![ViewAction::CancelHotkeyCapture];
                }
                self.recording = Some((action, true));
                return vec![ViewAction::BeginHotkeyCapture {
                    action,
                    predator_chord: true,
                }];
            }
            if id == format!("Hotkeys.Global.{slug}") {
                if self.recording == Some((action, false)) {
                    self.recording = None;
                    return vec![ViewAction::CancelHotkeyCapture];
                }
                self.recording = Some((action, false));
                return vec![ViewAction::BeginHotkeyCapture {
                    action,
                    predator_chord: false,
                }];
            }
        }
        Vec::new()
    }

    fn handle_mouse_wheel(&mut self, _pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        if let Some(vp) = frame.scroll_viewport {
            self.scroll.viewport_height = vp.height;
            self.scroll.content_height = frame.content_height;
            let prev = self.scroll.scroll_y;
            self.scroll.scroll_by(-delta_notches * 48.0);
            return (self.scroll.scroll_y - prev).abs() > 0.1;
        }
        false
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if key == vk::ESCAPE {
            if self.recording.is_some() {
                self.recording = None;
                return vec![ViewAction::CancelHotkeyCapture];
            }
            return vec![ViewAction::CloseWindow(WindowSurfaceId::Hotkeys)];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn hotkeys_view_supports_capture_swap_warning_and_reset() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 510);
        assert!(!ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Hotkeys.Window");

        let mut view = HotkeysView::default();
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control(ids::MODE_KEY_BEHAVIOR).is_some());
        assert!(frame.find_control("Hotkeys.Predator.Turbo").is_some());

        // Trigger Predator chord swap (Turbo -> '1', swapping with Eco).
        let act = view.apply_captured_key(
            HotkeyAction::Turbo,
            true,
            KeyboardShortcut {
                modifiers: 0,
                virtual_key: b'1' as u32,
            },
        );
        assert!(matches!(
            act,
            Some(ViewAction::AssignPredatorKey {
                action: HotkeyAction::Turbo,
                virtual_key: 0x31
            })
        ));
        assert_eq!(view.snapshot.predator_bindings.turbo, b'1' as u32);
        assert_eq!(view.snapshot.predator_bindings.eco, b'5' as u32);
        assert!(view.snapshot.status_banner.is_some());

        // Reject reserved F12 shortcut.
        assert!(
            view.apply_captured_key(
                HotkeyAction::Overlay,
                false,
                KeyboardShortcut {
                    modifiers: 2,
                    virtual_key: 0x7B
                }
            )
            .is_none()
        );
    }
}
