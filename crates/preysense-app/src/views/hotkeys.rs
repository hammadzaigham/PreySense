//! `Hotkeys.Window` native view (`Width=510`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `HotkeysWindow.xaml` and reusing `hotkey_codes` + `hotkey_capture`:
//! - 9 rows: Dashboard (Predator), Games, Overlay, Eco, Quiet, Balanced, Performance, Turbo, Mode Key.
//! - Predator chord reassignment with swap-on-conflict warning banner.
//! - Global shortcut capture + inline Clear button.
//! - Mode Key behavior selector (`Cycle Modes` / `Toggle Turbo` / `Toggle Performance`).
//! - Footer: `Reset to Default`.

use std::time::Instant;

use preysense_contracts::ModeKeyBehavior;
use preysense_i18n::{Locale, StringKey};
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use preysense_ui::controls::{
    Button, ButtonVariant, DropdownPopup, DropdownPopupState, InteractionState, ScrollViewState,
    SettingDropdownRow, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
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
    draw_title_bar, draw_wrapped_text, footer_rect_for_window, push_popup_item_controls,
    title_bar_close_record, vk,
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

const HOTKEYS_POPUP_NODE_BASE: u64 = 0x2300;
const HOTKEYS_MODE_KEY_POPUP_KEY: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RecordingTarget {
    action: HotkeyAction,
    predator_chord: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HotkeyStatusBanner {
    Unavailable,
    PredatorChordSwapped,
    PredatorKeyUnsupported,
    InvalidCombination,
    AlreadyAssigned {
        shortcut: String,
        action: HotkeyAction,
    },
}

impl HotkeyStatusBanner {
    fn format(&self, locale: Locale) -> String {
        match self {
            Self::Unavailable => preysense_i18n::get(locale, StringKey::Hotkey_Unavailable).to_string(),
            Self::PredatorChordSwapped => {
                preysense_i18n::get(locale, StringKey::Hotkey_Predator_Chord_Swapped).to_string()
            }
            Self::PredatorKeyUnsupported => {
                preysense_i18n::get(locale, StringKey::Hotkey_Predator_Key_Unsupported).to_string()
            }
            Self::InvalidCombination => {
                preysense_i18n::get(locale, StringKey::Hotkey_Invalid_Combination).to_string()
            }
            Self::AlreadyAssigned { shortcut, action } => {
                let owner_key = match action {
                    HotkeyAction::Dashboard => StringKey::Hotkey_Dashboard,
                    HotkeyAction::Games => StringKey::Games,
                    HotkeyAction::Overlay => StringKey::Overlay,
                    HotkeyAction::ModeKey => StringKey::Mode_Key,
                    HotkeyAction::Eco => StringKey::Eco,
                    HotkeyAction::Quiet => StringKey::Quiet,
                    HotkeyAction::Balanced => StringKey::Balanced,
                    HotkeyAction::Performance => StringKey::Performance,
                    HotkeyAction::Turbo => StringKey::Turbo,
                    HotkeyAction::LightingBrightness { .. } => StringKey::Lighting_Brightness,
                };
                preysense_i18n::format_key(
                    locale,
                    StringKey::Hotkey_Already_Assigned_Format,
                    &[shortcut, preysense_i18n::get(locale, owner_key)],
                )
            }
        }
    }
}

#[derive(Debug)]
pub struct HotkeysView {
    pub snapshot: HotkeysSnapshot,
    banner_kind: Option<HotkeyStatusBanner>,
    last_auto_banner: Option<String>,
    recording: Option<RecordingTarget>,
    scroll: ScrollViewState,
    thumb_offset: Option<f32>,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    popup: DropdownPopupState,
    motion: MotionEngine,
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
            banner_kind: None,
            last_auto_banner: None,
            recording: None,
            scroll: ScrollViewState::default(),
            thumb_offset: None,
            hovered_id: None,
            pressed_id: None,
            popup: DropdownPopupState::default(),
            motion: MotionEngine::default(),
        }
    }

    fn mode_key_behaviors(&self) -> Vec<ModeKeyBehavior> {
        let mut out = vec![ModeKeyBehavior::Cycle];
        if self.snapshot.turbo_supported {
            out.push(ModeKeyBehavior::ToggleTurbo);
        }
        if self.snapshot.performance_supported {
            out.push(ModeKeyBehavior::TogglePerformance);
        }
        out
    }

    fn mode_key_items(&self, ctx: &ViewContext) -> Vec<String> {
        self.mode_key_behaviors()
            .into_iter()
            .map(|b| match b {
                ModeKeyBehavior::Cycle => ctx.tr(StringKey::Cycle_Modes).to_string(),
                ModeKeyBehavior::ToggleTurbo => ctx.tr(StringKey::Toggle_Turbo).to_string(),
                ModeKeyBehavior::TogglePerformance => {
                    ctx.tr(StringKey::Toggle_Performance).to_string()
                }
            })
            .collect()
    }

    fn mode_key_selected_index(&self) -> usize {
        self.mode_key_behaviors()
            .iter()
            .position(|&b| b == self.snapshot.mode_key_behavior)
            .unwrap_or(0)
    }

    fn mode_key_popup(&self, l: &HotkeysLayout, win_size: DipSize, scroll_y: f32) -> DropdownPopup {
        let combo_w = 180.0_f32.min((l.mode_key_row.width * 0.55).max(110.0));
        let anchor = DipRect::new(
            l.mode_key_row.right() - combo_w,
            l.mode_key_row.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
            combo_w,
            SpacingTokens::DROPDOWN_HEIGHT,
        );
        DropdownPopup::compute(
            anchor,
            DipRect::new(0.0, 0.0, win_size.width, win_size.height),
            SpacingTokens::TITLE_BAR_HEIGHT,
            180.0,
            self.mode_key_behaviors().len(),
            scroll_y,
        )
    }

    fn sync_motion_allowed(&mut self, ctx: &ViewContext) {
        self.motion
            .set_animations_allowed(animations_allowed_for(ctx.reduced_motion));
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

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    fn capture_foreground_key(&mut self, key: u16, alt_context: bool) -> Option<ViewAction> {
        let target = self.recording?;
        let vk = u32::from(key);
        if !KeyboardShortcut::is_supported_key(vk) {
            return None;
        }
        let shortcut = KeyboardShortcut::captured(vk, target.predator_chord, alt_context, |key| {
            // SAFETY: Read the modifier state associated with this window message.
            unsafe { GetKeyState(key) < 0 }
        });
        Some(
            self.apply_captured_key(target.action, target.predator_chord, shortcut)
                .unwrap_or(ViewAction::CancelHotkeyCapture),
        )
    }

    pub(crate) fn is_recording_for(&self, action: HotkeyAction, predator_chord: bool) -> bool {
        self.recording
            == Some(RecordingTarget {
                action,
                predator_chord,
            })
    }

    /// Resets any active hotkey capture cleanly. Returns `true` if a capture was in progress.
    pub fn cancel_recording(&mut self) -> bool {
        self.pressed_id = None;
        self.hovered_id = None;
        self.recording.take().is_some()
    }

    /// Called when the Hotkeys window loses focus (e.g. Alt+Tab / external click) so capture
    /// never remains stuck waiting for input.
    pub fn on_focus_lost(&mut self) -> Option<ViewAction> {
        self.cancel_recording()
            .then_some(ViewAction::CancelHotkeyCapture)
    }

    /// Called when the Hotkeys window is hidden or closed so any active capture is aborted.
    pub fn on_hidden(&mut self) -> Option<ViewAction> {
        self.cancel_recording()
            .then_some(ViewAction::CancelHotkeyCapture)
    }

    fn set_banner_kind(&mut self, kind: HotkeyStatusBanner) {
        let text = kind.format(Locale::EnUs);
        self.banner_kind = Some(kind);
        self.last_auto_banner = Some(text.clone());
        self.snapshot.status_banner = Some(text);
    }

    pub(crate) fn show_shortcut_unavailable(&mut self) {
        self.set_banner_kind(HotkeyStatusBanner::Unavailable);
    }

    fn clear_banner(&mut self) {
        self.banner_kind = None;
        self.last_auto_banner = None;
        self.snapshot.status_banner = None;
    }

    /// Applies a captured shortcut or Predator chord key, surfacing conflict/swap messages.
    pub fn apply_captured_key(
        &mut self,
        action: HotkeyAction,
        predator_chord: bool,
        shortcut: KeyboardShortcut,
    ) -> Option<ViewAction> {
        self.recording = None;
        if shortcut.modifiers == 0 && shortcut.virtual_key == vk::ESCAPE as u32 {
            return Some(ViewAction::CancelHotkeyCapture);
        }
        if predator_chord {
            let prev = self.snapshot.predator_bindings;
            if let Some(swapped) = reassign_predator_key(prev, action, shortcut.virtual_key) {
                if swapped != prev && prev.find_exact(shortcut.virtual_key).is_some() {
                    self.set_banner_kind(HotkeyStatusBanner::PredatorChordSwapped);
                } else {
                    self.clear_banner();
                }
                self.snapshot.predator_bindings = swapped;
                return Some(ViewAction::AssignPredatorKey {
                    action,
                    virtual_key: shortcut.virtual_key,
                });
            }
            self.set_banner_kind(HotkeyStatusBanner::PredatorKeyUnsupported);
            return None;
        }
        if !shortcut.is_valid() {
            self.set_banner_kind(HotkeyStatusBanner::InvalidCombination);
            return None;
        }
        // Reject duplicate global shortcuts instead of creating conflicting duplicates.
        if let Some(other) = self
            .snapshot
            .rows
            .iter()
            .find(|r| r.action != action && r.global_shortcut == Some(shortcut))
        {
            self.set_banner_kind(HotkeyStatusBanner::AlreadyAssigned {
                shortcut: shortcut.format_display(),
                action: other.action,
            });
            return None;
        }
        if let Some(row) = self.snapshot.rows.iter_mut().find(|r| r.action == action) {
            row.global_shortcut = Some(shortcut);
        }
        self.clear_banner();
        Some(ViewAction::AssignHotkey { action, shortcut })
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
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
            HotkeyAction::LightingBrightness { .. } => "LightingBrightness",
        }
    }

    fn status(&self, ctx: &ViewContext) -> Option<String> {
        if let Some(raw) = self.snapshot.status_banner.as_deref() {
            if self.last_auto_banner.as_deref() == Some(raw)
                && let Some(kind) = self.banner_kind.as_ref()
            {
                return Some(kind.format(ctx.locale));
            }
            return Some(raw.to_string());
        }
        self.snapshot
            .rows
            .iter()
            .any(|row| !row.registered && row.global_shortcut.is_some())
            .then(|| ctx.tr(StringKey::Hotkey_Unavailable).to_string())
    }

    fn sync_scroll(&mut self, ctx: &ViewContext) -> DipRect {
        let (_, layout) = self.compute_layout(ctx, ctx.max_work_height_dip);
        self.scroll.viewport_height = layout.scroll_viewport.height;
        self.scroll.content_height = layout.content_height;
        self.scroll.scroll_by(0.0);
        super::common::scrollbar_track(layout.scroll_viewport)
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
        let status_h = if self.status(ctx).is_some() {
            34.0
        } else {
            0.0
        };

        let row_gap = SpacingTokens::STANDARD_ROW_MARGIN_V;
        let row_count = self.snapshot.rows.len();
        let rows_card_h = cp * 2.0
            + row_h * row_count as f32
            + row_gap * row_count.saturating_sub(1) as f32
            + status_h;
        let mode_card_h = cp * 2.0 + row_h;
        let content_height = 8.0 + rows_card_h + SpacingTokens::MAIN_SECTION_MARGIN + mode_card_h;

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

        let oy = SpacingTokens::TITLE_BAR_HEIGHT
            - self
                .scroll
                .scroll_y
                .clamp(0.0, (content_height - scroll_h).max(0.0));
        let rows_card = DipRect::new(pad_x, 8.0 + oy, card_w, rows_card_h);
        let mut rows = Vec::with_capacity(self.snapshot.rows.len());
        let mut y = rows_card.y + cp;
        for row in &self.snapshot.rows {
            let row_rect = DipRect::new(rows_card.x + cp, y, inner_w, row_h);
            let slot_x = row_rect.right() - 148.0;
            let btn_y = row_rect.center_y() - 15.0;
            let (record_btn, clear_btn) = if row.global_shortcut.is_some() {
                let clear = DipRect::new(row_rect.right() - 28.0, btn_y, 28.0, 30.0);
                let rec = DipRect::new(slot_x, btn_y, (clear.x - slot_x - 4.0).max(40.0), 30.0);
                (rec, Some(clear))
            } else {
                (DipRect::new(slot_x, btn_y, 148.0, 30.0), None)
            };
            let has_pred = !matches!(row.action, HotkeyAction::Dashboard | HotkeyAction::ModeKey);
            let predator_btn = has_pred.then(|| DipRect::new(slot_x - 144.0, btn_y, 136.0, 30.0));
            rows.push(RowLayout {
                action: row.action,
                row_rect,
                predator_btn,
                record_btn,
                clear_btn,
            });
            y += row_h + row_gap;
        }
        let status_rect = self
            .status(ctx)
            .map(|_| DipRect::new(rows_card.x + cp, (y - row_gap) + 4.0, inner_w, 28.0));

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

    fn on_focus_lost(&mut self) -> Vec<ViewAction> {
        HotkeysView::on_focus_lost(self).into_iter().collect()
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.motion.clear_all();
        HotkeysView::on_hidden(self).into_iter().collect()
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
                let chord = self
                    .predator_key_for(rl.action)
                    .and_then(key_name)
                    .map(|k| {
                        ctx.tr_fmt(
                            StringKey::Hotkey_Key_Chord_Format,
                            &[ctx.tr(StringKey::Predator), &k],
                        )
                    });
                let mut rec = ControlRecord::button(
                    id,
                    format!("Hotkeys.Predator.{slug}"),
                    name,
                    pb,
                    data.can_edit,
                );
                rec.value = chord;
                frame.controls.push(rec);
                id += 1;
            }
            let mut global = ControlRecord::button(
                id,
                format!("Hotkeys.Global.{slug}"),
                ctx.tr(Self::row_label_key(rl.action)),
                rl.record_btn,
                data.can_edit,
            );
            global.value = data
                .global_shortcut
                .map(|shortcut| shortcut.format_display());
            if !data.registered && data.global_shortcut.is_some() {
                global.help_text = ctx.tr(StringKey::Hotkey_Unavailable).to_string();
            }
            frame.controls.push(global);
            id += 1;
            if let Some(cb) = rl.clear_btn {
                frame.controls.push(ControlRecord::button(
                    id,
                    format!("Hotkeys.Clear.{slug}"),
                    ctx.tr(StringKey::Clear),
                    cb,
                    data.can_edit,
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

        frame.clip_content_controls(l.scroll_viewport);

        frame.controls.push(ControlRecord::button(
            id,
            "Hotkeys.Reset",
            ctx.tr(StringKey::Reset_To_Default),
            l.btn_reset,
            true,
        ));
        id += 1;
        if self.popup.is_open(HOTKEYS_MODE_KEY_POPUP_KEY) {
            let popup = self.mode_key_popup(&l, win_size, self.popup.scroll_y);
            let items = self.mode_key_items(ctx);
            push_popup_item_controls(&mut frame, &mut id, ids::MODE_KEY_BEHAVIOR, &popup, &items);
        }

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
        .with_align(TextAlign::Center, VerticalAlign::Center);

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
                let is_rec = self.is_recording_for(rl.action, true);
                let k_text = if is_rec {
                    ctx.tr(StringKey::Hotkey_Record_Key).to_string()
                } else {
                    self.predator_key_for(rl.action)
                        .and_then(key_name)
                        .map(|k| {
                            ctx.tr_fmt(
                                StringKey::Hotkey_Key_Chord_Format,
                                &[ctx.tr(StringKey::Predator), &k],
                            )
                        })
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
                b.automation_id = format!("Hotkeys.Predator.{slug}");
                b.state = self.state_for(&b.automation_id, data.can_edit);
                b.draw(canvas, pb, &ctx.theme, ctx.locale.code())?;
            } else {
                let fixed = if rl.action == HotkeyAction::Dashboard {
                    ctx.tr_fmt(StringKey::Hotkey_Key_Format, &[ctx.tr(StringKey::Predator)])
                } else {
                    ctx.tr(StringKey::Chassis_Key).to_string()
                };
                canvas.draw_text(
                    &fixed,
                    DipRect::new(
                        rl.record_btn.x - 144.0,
                        rl.row_rect.y,
                        136.0,
                        rl.row_rect.height,
                    ),
                    &hint_fmt,
                    ctx.theme.text_secondary,
                    None,
                )?;
            }

            let is_rec_g = self.is_recording_for(rl.action, false);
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
            rec_btn.automation_id = format!("Hotkeys.Global.{slug}");
            rec_btn.state = self.state_for(&rec_btn.automation_id, data.can_edit);
            rec_btn.draw(canvas, rl.record_btn, &ctx.theme, ctx.locale.code())?;
            if !data.registered && data.global_shortcut.is_some() && !is_rec_g {
                canvas.stroke_rounded_rect(
                    rl.record_btn,
                    RadiiTokens::CONTROL,
                    ctx.theme.warning_border,
                    1.5,
                )?;
            }

            if let Some(cb) = rl.clear_btn {
                let mut clear = Button::new("", ButtonVariant::IconOnly);
                clear.icon_key = Some("Lucide.X");
                clear.automation_id = format!("Hotkeys.Clear.{slug}");
                clear.state = self.state_for(&clear.automation_id, data.can_edit);
                clear.draw(canvas, cb, &ctx.theme, ctx.locale.code())?;
            }
        }

        if let (Some(sr), Some(msg)) = (l.status_rect, self.status(ctx)) {
            draw_wrapped_text(
                canvas,
                sr,
                &msg,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.warning_text,
                ctx,
            )?;
        }

        canvas.fill_rounded_rect(l.mode_key_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let mode_items = self.mode_key_items(ctx);
        SettingDropdownRow {
            title: ctx.tr(StringKey::Mode_Key_Behavior).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: mode_items.clone(),
            selected_index: self.mode_key_selected_index(),
            min_dropdown_width: 180.0,
            popup_open: self.popup.is_open(HOTKEYS_MODE_KEY_POPUP_KEY),
            can_reset: false,
            state: self.state_for(ids::MODE_KEY_BEHAVIOR, true),
            automation_id: ids::MODE_KEY_BEHAVIOR.to_string(),
        }
        .draw(canvas, l.mode_key_row, &ctx.theme, ctx.locale.code())?;

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        sc.scroll_by(0.0);
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        let mut btn_reset =
            Button::new(ctx.tr(StringKey::Reset_To_Default), ButtonVariant::Standard);
        btn_reset.automation_id = "Hotkeys.Reset".to_string();
        btn_reset.state = self.state_for("Hotkeys.Reset", true);
        let footer = WindowFooterSurface {
            buttons: vec![btn_reset],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())?;

        if let Some((_, progress, _)) = self
            .popup
            .render_target(&self.motion, HOTKEYS_POPUP_NODE_BASE)
        {
            let popup = self.mode_key_popup(&l, frame.window_size, self.popup.scroll_y);
            popup.draw_animated(
                canvas,
                &ctx.theme,
                ctx.locale.code(),
                &mode_items,
                Some(self.mode_key_selected_index()),
                self.popup.hovered_index,
                progress,
            )?;
        }
        Ok(())
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn has_open_popup(&self) -> bool {
        self.popup.open_key().is_some()
    }

    fn is_popup_item_hovered(&self) -> bool {
        self.popup.hovered_index.is_some()
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        self.popup = DropdownPopupState::default();
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        if let Some(offset) = self.thumb_offset {
            let track = self.sync_scroll(ctx);
            return self.scroll.scroll_to_pointer_y(track, pt.y - offset);
        }
        self.sync_motion_allowed(ctx);
        if self.popup.is_open(HOTKEYS_MODE_KEY_POPUP_KEY) {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let popup = self.mode_key_popup(&l, win_size, self.popup.scroll_y);
            let next_h = popup.hit(pt);
            if next_h != self.popup.hovered_index {
                self.popup.hovered_index = next_h;
                return true;
            }
            return false;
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
        self.sync_motion_allowed(ctx);
        if button == MouseButton::Left {
            if self.popup.is_open(HOTKEYS_MODE_KEY_POPUP_KEY) {
                let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
                let popup = self.mode_key_popup(&l, win_size, self.popup.scroll_y);
                let now = Instant::now();
                if let Some(idx) = popup.hit(pt) {
                    let behaviors = self.mode_key_behaviors();
                    let next = behaviors
                        .get(idx)
                        .copied()
                        .unwrap_or(ModeKeyBehavior::Cycle);
                    self.popup.last_popup = Some((HOTKEYS_MODE_KEY_POPUP_KEY, popup));
                    self.popup
                        .dismiss(&mut self.motion, HOTKEYS_POPUP_NODE_BASE, now);
                    if self.snapshot.mode_key_behavior != next {
                        self.snapshot.mode_key_behavior = next;
                        return vec![ViewAction::SetModeKeyBehavior(next)];
                    }
                    return Vec::new();
                }
                self.popup.last_popup = Some((HOTKEYS_MODE_KEY_POPUP_KEY, popup));
                self.popup
                    .dismiss(&mut self.motion, HOTKEYS_POPUP_NODE_BASE, now);
                return Vec::new();
            }
            let track = self.sync_scroll(ctx);
            if track.contains(pt)
                && let Some(thumb) = self.scroll.thumb_rect(track)
            {
                self.pressed_id = None;
                self.thumb_offset = Some(if (thumb.y..=thumb.bottom()).contains(&pt.y) {
                    pt.y - thumb.center_y()
                } else {
                    self.scroll.scroll_to_pointer_y(track, pt.y);
                    0.0
                });
                return Vec::new();
            }
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame
                .hit_control(pt)
                .filter(|c| c.is_enabled)
                .map(|c| c.automation_id.clone());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        let pressed = self.pressed_id.take();
        if let Some(offset) = self.thumb_offset.take() {
            let track = self.sync_scroll(ctx);
            self.scroll.scroll_to_pointer_y(track, pt.y - offset);
            return Vec::new();
        }
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            if self.recording.take().is_some() {
                return vec![ViewAction::CancelHotkeyCapture];
            }
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        let id = hit.automation_id.as_str();
        if id == "BtnClose" {
            let mut acts = Vec::new();
            if self.recording.take().is_some() {
                acts.push(ViewAction::CancelHotkeyCapture);
            }
            acts.push(ViewAction::CloseWindow(WindowSurfaceId::Hotkeys));
            return acts;
        }
        if id == "Hotkeys.Reset" {
            self.recording = None;
            self.clear_banner();
            self.snapshot.predator_bindings = PredatorShortcutBindings::default();
            self.scroll.scroll_y = 0.0;
            return vec![ViewAction::ResetHotkeysToDefault];
        }
        if id == ids::MODE_KEY_BEHAVIOR {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let popup = self.mode_key_popup(&l, win_size, 0.0);
            self.popup.last_popup = Some((HOTKEYS_MODE_KEY_POPUP_KEY, popup));
            self.popup.toggle(
                &mut self.motion,
                HOTKEYS_POPUP_NODE_BASE,
                HOTKEYS_MODE_KEY_POPUP_KEY,
                Instant::now(),
            );
            if self.recording.take().is_some() {
                return vec![ViewAction::CancelHotkeyCapture];
            }
            return Vec::new();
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
                let rec = RecordingTarget {
                    action,
                    predator_chord: true,
                };
                if self.recording == Some(rec) {
                    self.recording = None;
                    return vec![ViewAction::CancelHotkeyCapture];
                }
                self.recording = Some(rec);
                return vec![ViewAction::BeginHotkeyCapture {
                    action,
                    predator_chord: true,
                }];
            }
            if id == format!("Hotkeys.Global.{slug}") {
                let rec = RecordingTarget {
                    action,
                    predator_chord: false,
                };
                if self.recording == Some(rec) {
                    self.recording = None;
                    return vec![ViewAction::CancelHotkeyCapture];
                }
                self.recording = Some(rec);
                return vec![ViewAction::BeginHotkeyCapture {
                    action,
                    predator_chord: false,
                }];
            }
        }
        Vec::new()
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        if self.popup.any_open() {
            self.sync_motion_allowed(ctx);
            self.popup
                .dismiss(&mut self.motion, HOTKEYS_POPUP_NODE_BASE, Instant::now());
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        self.capture_foreground_key(key, false).into_iter().collect()
    }

    fn handle_alt_key_down(&mut self, key: u16) -> Option<ViewAction> {
        self.capture_foreground_key(key, true)
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        self.popup
            .clear_settled(&self.motion, HOTKEYS_POPUP_NODE_BASE);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn hotkey_capture_ends_when_opening_mode_key_menu() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = HotkeysView::default();
        let mut click = |id| {
            let frame = view.build_frame(&ctx, 900.0);
            let rect = frame.find_control(id).unwrap().rect;
            let pt = DipPoint::new(rect.center_x(), rect.center_y());
            view.handle_pointer_down(pt, MouseButton::Left, &ctx);
            view.handle_pointer_up(pt, MouseButton::Left, &ctx)
        };
        click("Hotkeys.Predator.Games");
        assert_eq!(
            click(ids::MODE_KEY_BEHAVIOR),
            vec![ViewAction::CancelHotkeyCapture]
        );
        assert!(view.has_open_popup());
        assert!(view.handle_key_down(b'G' as u16, &ctx).is_empty());
    }

    #[test]
    fn unregistered_global_hotkey_has_localized_feedback() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = HotkeysView::default();
        view.snapshot.rows[0].global_shortcut = Some(KeyboardShortcut {
            modifiers: 2,
            virtual_key: 0x70,
        });
        view.snapshot.rows[0].registered = false;
        let frame = view.build_frame(&ctx, 900.0);
        assert_eq!(
            frame
                .find_control("Hotkeys.Global.Dashboard")
                .unwrap()
                .help_text,
            ctx.tr(StringKey::Hotkey_Unavailable)
        );
        assert_eq!(
            view.status(&ctx).as_deref(),
            Some(ctx.tr(StringKey::Hotkey_Unavailable))
        );
        view.snapshot.rows[0].registered = true;
        assert!(view.status(&ctx).is_none());
    }

    #[test]
    fn hotkeys_view_supports_capture_swap_warning_and_reset() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 510);
        assert!(ctx.spec.show_in_taskbar);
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

        // Footer top gap equals exactly WINDOW_FOOTER_MARGIN.top (no double 20 DIP gap).
        let (win_size, l) = view.compute_layout(&ctx, 900.0);
        let post_frame = view.build_frame(&ctx, 900.0);
        assert_eq!(win_size.height, post_frame.window_size.height);
        let gap = l.footer_rect.y - l.mode_key_card.bottom();
        assert!(
            (gap - SpacingTokens::WINDOW_FOOTER_MARGIN.top).abs() < 0.1,
            "expected footer gap {}, got {gap}",
            SpacingTokens::WINDOW_FOOTER_MARGIN.top
        );

        // Clicking Mode Key Behavior opens popup and selecting item emits action.
        let mk_r = post_frame
            .find_control(ids::MODE_KEY_BEHAVIOR)
            .unwrap()
            .rect;
        let mpt = DipPoint::new(mk_r.center_x(), mk_r.center_y());
        let _ = view.handle_pointer_down(mpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(mpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.popup.is_open(HOTKEYS_MODE_KEY_POPUP_KEY));
        let popup = view.mode_key_popup(&l, win_size, 0.0);
        let r1 = popup.row_rect(1);
        let r1pt = DipPoint::new(r1.center_x(), r1.center_y());
        assert_eq!(
            view.handle_pointer_down(r1pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetModeKeyBehavior(ModeKeyBehavior::ToggleTurbo)]
        );
        assert!(!view.popup.any_open());
    }

    #[test]
    fn hotkeys_view_omits_lighting_shortcuts_and_clears_capture_on_focus_loss() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = HotkeysView::default();
        let frame = view.build_frame(&ctx, 1200.0);
        assert!(
            frame
                .find_control("Hotkeys.Lighting.CustomEnabled")
                .is_none()
        );
        assert!(
            frame
                .find_control("Hotkeys.Lighting.Keyboard.FollowFn")
                .is_none()
        );
        assert!(
            frame
                .find_control("Hotkeys.Lighting.Linked.Increase")
                .is_none()
        );
        assert!(
            frame
                .find_control("Hotkeys.Lighting.DynamicBar.Increase")
                .is_none()
        );

        let sc = KeyboardShortcut::parse("Ctrl+Alt+G").unwrap();
        assert_eq!(
            view.apply_captured_key(HotkeyAction::Games, false, sc),
            Some(ViewAction::AssignHotkey {
                action: HotkeyAction::Games,
                shortcut: sc,
            })
        );
        assert!(
            view.apply_captured_key(HotkeyAction::Overlay, false, sc)
                .is_none()
        );
        let frame = view.build_frame(&ctx, 1200.0);
        let rec_g = frame.find_control("Hotkeys.Global.Games").unwrap().rect;
        let clr_g = frame.find_control("Hotkeys.Clear.Games").unwrap().rect;
        assert!(rec_g.right() <= clr_g.x);
        let games_pt = DipPoint::new(rec_g.center_x(), rec_g.center_y());
        let _ = view.handle_pointer_down(games_pt, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(games_pt, MouseButton::Left, &ctx);
        assert!(view.is_recording());
        assert_eq!(view.on_focus_lost(), Some(ViewAction::CancelHotkeyCapture));
        assert!(!view.is_recording());
        assert_eq!(view.on_hidden(), None);
    }

    #[test]
    fn mode_key_popup_uses_filtered_item_count_and_selected_index() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = HotkeysView::default();
        view.snapshot.turbo_supported = false;
        view.snapshot.performance_supported = true;
        view.snapshot.mode_key_behavior = ModeKeyBehavior::TogglePerformance;
        assert_eq!(view.mode_key_behaviors().len(), 2);
        assert_eq!(view.mode_key_selected_index(), 1);
        let (win_size, l) = view.compute_layout(&ctx, 900.0);
        let popup = view.mode_key_popup(&l, win_size, 0.0);
        assert_eq!(popup.count, 2);
    }
}
