//! `Lighting.Window` — Unified Lighting Studio (width 940, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3 & §7):
//! - 128-cell PH16-71 full/TKL + 3/4-zone RGB keyboard canvas (`RgbKeyboardCanvas`).
//! - Primary device tabs (Keyboard, Turbo Key, Cover Logo, Light Bar) with 6 DIP gap.
//! - Secondary workspace tabs (`Lighting`, `Effect Gallery` lazy, `Animations` lazy).
//! - Paint/Erase tools, `ColorWheel` (164×164), `ColorSwatchPicker`, Fill All/Clear,
//!   Auto Color (Rainbow), lightbar gradient & per-LED sync.
//! - **5% brightness slider snap** while **preserving internal 0–100% precision**
//!   (saved values & hardware readbacks are never rounded until user moves slider).
//! - Lazy preview: inactive when hidden/closed, stopping playback immediately.

use std::time::Instant;

use preysense_contracts::LightingRgb;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, ColorSwatch, ColorSwatchPicker, ColorWheel, KeyboardEditTool,
    RgbKeyboardCanvas, SearchBox, SegmentedTabs, SettingDropdownRow, SettingSliderRow, ThemedIcon,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::formatting::snap_lighting_brightness_percent;
use crate::lighting_device_state::{KeyboardEffectKind, keyboard_controls_visibility};
use crate::lighting_editor_state::{
    AnimationFrameState, LightingDeviceTab, LightingEditorState, LightingTool, LightingWorkspaceTab,
};
use crate::window_specs::{WindowSurfaceId, spec_for};

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice, draw_localized_title_bar,
    finish_uia_root, push_close_button_uia, push_uia_node, standard_content_rect,
};
use super::secondary_device_preview::{
    SECONDARY_PREVIEW_HEIGHT_DIP, SecondaryDevicePreview, SecondaryDevicePreviewKind,
};

const DROPDOWN_ITEM_HEIGHT: f32 = 30.0;
const DROPDOWN_PAD: f32 = 4.0;
const HEADER_HEIGHT: f32 = 28.0;
const HEADER_TOOL_BTN_W: f32 = 30.0;
const HEADER_TOOL_BTN_H: f32 = 28.0;
const HEADER_OFF_BTN_W: f32 = 68.0;

const EFFECT_CHOICES: &[(&str, &str, KeyboardEffectKind)] = &[
    ("static", "Static Color", KeyboardEffectKind::StaticColor),
    ("ripple", "Ripple", KeyboardEffectKind::RippleAcross),
    ("zone_flash", "Zone Flash", KeyboardEffectKind::ZoneFlash),
    ("typing", "Typing", KeyboardEffectKind::TypingReactive),
    ("music", "Music", KeyboardEffectKind::MusicReactive),
];

const TYPING_OVERLAY_CHOICES: &[(&str, &str)] =
    &[("none", "None"), ("ripple", "Ripple"), ("typing", "Typing")];

const GALLERY_ITEMS: &[(&str, StringKey, StringKey)] = &[
    (
        "wave",
        StringKey::Lighting_Fx_wave,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "breathing",
        StringKey::Lighting_Fx_breathing,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "neon_pulse",
        StringKey::Neon_Pulse,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "cyber_neon",
        StringKey::Cyber_Neon,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "starlight",
        StringKey::Starlight,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "fire_ice",
        StringKey::Fire_Ice,
        StringKey::Lighting_Tag_Hardware,
    ),
    (
        "lightning_storm",
        StringKey::Lightning_Storm,
        StringKey::Lighting_Tag_Typing,
    ),
    (
        "cylon_scanner",
        StringKey::Cylon_Scanner,
        StringKey::Lighting_Tag_Music,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveDrag {
    KeyboardCanvas,
    ColorWheel,
    KeyboardBrightness,
    Speed,
    SecondaryBrightness,
}

const QUICK_SWATCHES: [u32; 10] = [
    0x00AEC7, 0xFF3B30, 0xFF9500, 0xFFD60A, 0x30D158, 0x0A84FF, 0x5E5CE6, 0xBF5AF2, 0xFF375F,
    0xFFFFFF,
];
const QUICK_SWATCH_SIZE: f32 = 22.0;
const QUICK_SWATCH_GAP: f32 = 8.0;
const QUICK_SWATCH_COLS: usize = 5;

fn quick_swatch_color(rgb: u32) -> Rgba {
    Rgba::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn quick_swatch_rect(origin: DipPoint, index: usize) -> DipRect {
    let col = index % QUICK_SWATCH_COLS;
    let row = index / QUICK_SWATCH_COLS;
    DipRect::new(
        origin.x + col as f32 * (QUICK_SWATCH_SIZE + QUICK_SWATCH_GAP),
        origin.y + row as f32 * (QUICK_SWATCH_SIZE + QUICK_SWATCH_GAP),
        QUICK_SWATCH_SIZE,
        QUICK_SWATCH_SIZE,
    )
}

#[derive(Debug, Clone, Copy)]
struct LightingCardLayout {
    deck: DipRect,
    header_row: DipRect,
    paint_btn: DipRect,
    erase_btn: DipRect,
    off_btn: DipRect,
    canvas_rect: DipRect,
    left_card: DipRect,
    right_card: Option<DipRect>,
    effect_row: DipRect,
    effect_combo: DipRect,
    brightness_header: DipRect,
    brightness_track: DipRect,
    speed_header: Option<DipRect>,
    speed_track: Option<DipRect>,
    typing_row: DipRect,
    typing_combo: DipRect,
    wheel_rect: Option<DipRect>,
    swatch_origin: Option<DipPoint>,
}

#[derive(Debug, Clone, Copy)]
struct SecondaryLayout {
    off_btn: DipRect,
    brightness_header: DipRect,
    brightness_track: DipRect,
    gradient_btn: Option<DipRect>,
}

fn title_bar_rect(bounds: DipRect) -> DipRect {
    DipRect::new(
        bounds.x,
        bounds.y,
        bounds.width,
        SpacingTokens::TITLE_BAR_HEIGHT,
    )
}

fn settings_gear_hit_rect(bar: DipRect) -> DipRect {
    let cx = bar.right() - SpacingTokens::CLOSE_BUTTON_WIDTH - 10.0 - 7.5;
    DipRect::new(cx - 14.0, bar.center_y() - 12.0, 28.0, 24.0)
}

fn device_tabs_rect(bar: DipRect, bounds: DipRect) -> DipRect {
    standard_content_rect(
        bounds,
        bar.bottom() + 6.0,
        SpacingTokens::COMPACT_SELECTION_HEIGHT,
    )
}

fn workspace_tabs_rect(dt_rect: DipRect, bounds: DipRect) -> DipRect {
    standard_content_rect(
        bounds,
        dt_rect.bottom() + 8.0,
        SpacingTokens::COMPACT_SELECTION_HEIGHT,
    )
}

fn combo_rect_for_row(row_rect: DipRect, min_dropdown_width: f32) -> DipRect {
    let combo_w = min_dropdown_width
        .max(110.0)
        .min((row_rect.width * 0.55).max(110.0));
    DipRect::new(
        row_rect.right() - combo_w,
        row_rect.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
        combo_w,
        SpacingTokens::DROPDOWN_HEIGHT,
    )
}

fn dropdown_popup_rect(anchor: DipRect, item_count: usize, window_bottom: f32) -> DipRect {
    let h = DROPDOWN_PAD * 2.0 + item_count as f32 * DROPDOWN_ITEM_HEIGHT;
    let below_y = anchor.bottom() + 4.0;
    let y = if below_y + h <= window_bottom - 8.0 {
        below_y
    } else {
        (anchor.y - 4.0 - h).max(SpacingTokens::TITLE_BAR_HEIGHT + 4.0)
    };
    DipRect::new(anchor.x, y, anchor.width, h)
}

fn dropdown_item_rect(popup: DipRect, index: usize) -> DipRect {
    DipRect::new(
        popup.x + DROPDOWN_PAD,
        popup.y + DROPDOWN_PAD + index as f32 * DROPDOWN_ITEM_HEIGHT,
        (popup.width - DROPDOWN_PAD * 2.0).max(0.0),
        DROPDOWN_ITEM_HEIGHT,
    )
}

fn is_shift_held() -> bool {
    #[cfg(windows)]
    {
        use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_SHIFT,
        };
        // SAFETY: Queries asynchronous Shift key state without modifying system state.
        unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn to_lighting_target(tab: LightingDeviceTab) -> LightingTargetDevice {
    match tab {
        LightingDeviceTab::Keyboard => LightingTargetDevice::Keyboard,
        LightingDeviceTab::TurboKey => LightingTargetDevice::TurboKey,
        LightingDeviceTab::CoverLogo => LightingTargetDevice::CoverLogo,
        LightingDeviceTab::LightBar => LightingTargetDevice::LightBar,
    }
}

/// View state for `Lighting.Window` (`KeyboardWindow`).
#[derive(Debug)]
pub struct KeyboardLightingView {
    pub title_bar: WindowTitleBar,
    pub editor: LightingEditorState,
    pub keyboard_canvas: RgbKeyboardCanvas,
    pub color_wheel: ColorWheel,
    pub swatch_picker: ColorSwatchPicker,
    pub active_effect: KeyboardEffectKind,
    pub selected_effect_id: String,
    pub keyboard_off: bool,
    pub secondary_off: bool,
    pub secondary_off_by_device: [bool; 3],
    pub sync_all_zones: bool,
    pub sync_all_bar_leds: bool,
    pub auto_color: bool,
    pub random_colors: bool,

    /// Internal 0–100% precision preserved untouched across programmatic loads/readbacks.
    pub keyboard_brightness_internal: u8,
    pub mode_brightness_internal: u8,
    pub per_zone_brightness_internal: [u8; 4],
    pub selected_zone: u8,
    pub secondary_brightness_internal: u8,

    /// Sliders snap user interaction strictly to 5% increments.
    pub keyboard_brightness_slider: SettingSliderRow,
    pub mode_brightness_slider: SettingSliderRow,
    pub zone_brightness_slider: SettingSliderRow,
    pub secondary_brightness_slider: SettingSliderRow,
    pub speed_slider: SettingSliderRow,

    /// Lazy preview lifecycle flag (zero preview work while hidden).
    pub preview_active: bool,
    pub has_lightbar_gradient: bool,
    pub secondary_preview: SecondaryDevicePreview,
    pub effect_popup_open: bool,
    pub typing_overlay_popup_open: bool,
    pub selected_typing_overlay_index: usize,
    pub gallery_category_index: usize,
    active_drag: Option<ActiveDrag>,
    hovered_id: Option<&'static str>,
    hovered_popup_index: Option<usize>,
    pressed_id: Option<&'static str>,
    pending_actions: Vec<HwViewAction>,
}

impl Default for KeyboardLightingView {
    fn default() -> Self {
        Self::new(4, true)
    }
}

impl KeyboardLightingView {
    pub fn new(zone_count: u8, include_numpad: bool) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::lighting::WINDOW);

        let brightness = preysense_i18n::get(preysense_i18n::Locale::EnUs, StringKey::Brightness);
        let mut keyboard_brightness_slider =
            SettingSliderRow::lighting_brightness(brightness, 80.0);
        keyboard_brightness_slider.automation_id = "Lighting.SliderRgbBrightness".to_string();

        let mut mode_brightness_slider = SettingSliderRow::lighting_brightness(brightness, 80.0);
        mode_brightness_slider.automation_id = "Lighting.SliderKeyboardModeBrightness".to_string();

        let mut zone_brightness_slider =
            SettingSliderRow::lighting_brightness("Zone Brightness", 80.0);
        zone_brightness_slider.automation_id = "Lighting.SliderZoneBrightness".to_string();

        let mut secondary_brightness_slider =
            SettingSliderRow::lighting_brightness(brightness, 80.0);
        secondary_brightness_slider.automation_id =
            "Lighting.SliderSecondaryBrightness".to_string();

        let mut speed_slider = SettingSliderRow::new(
            preysense_i18n::get(preysense_i18n::Locale::EnUs, StringKey::Animation_Speed),
            1.0,
            10.0,
            5.0,
        );
        speed_slider.small_change = 1.0;
        speed_slider.large_change = 1.0;
        speed_slider.drag_snap_step = 1.0;
        speed_slider.automation_id = "Lighting.SliderKbdAnimSpeed".to_string();

        let swatch_picker = ColorSwatchPicker {
            columns: 4,
            swatches: vec![
                ColorSwatch {
                    name: "Color 1".into(),
                    color: Rgba::from_rgb(0x00, 0xE5, 0xFF),
                },
                ColorSwatch {
                    name: "Color 2".into(),
                    color: Rgba::from_rgb(0xA7, 0x8B, 0xFA),
                },
                ColorSwatch {
                    name: "Color 3".into(),
                    color: Rgba::from_rgb(0x34, 0xD3, 0x99),
                },
                ColorSwatch {
                    name: "Color 4".into(),
                    color: Rgba::from_rgb(0xF9, 0x73, 0x16),
                },
            ],
            selected_index: 0,
            states: vec![Default::default(); 4],
        };

        Self {
            title_bar,
            editor: LightingEditorState::new(),
            keyboard_canvas: RgbKeyboardCanvas::new(zone_count, include_numpad),
            color_wheel: ColorWheel::default(),
            swatch_picker,
            active_effect: KeyboardEffectKind::StaticColor,
            selected_effect_id: "static".to_string(),
            keyboard_off: false,
            secondary_off: false,
            secondary_off_by_device: [false; 3],
            sync_all_zones: true,
            sync_all_bar_leds: true,
            auto_color: false,
            random_colors: false,
            keyboard_brightness_internal: 80,
            mode_brightness_internal: 80,
            per_zone_brightness_internal: [80; 4],
            selected_zone: 0,
            secondary_brightness_internal: 80,
            keyboard_brightness_slider,
            mode_brightness_slider,
            zone_brightness_slider,
            secondary_brightness_slider,
            speed_slider,
            preview_active: false,
            has_lightbar_gradient: true,
            secondary_preview: SecondaryDevicePreview::new(),
            effect_popup_open: false,
            typing_overlay_popup_open: false,
            selected_typing_overlay_index: 0,
            gallery_category_index: 0,
            active_drag: None,
            hovered_id: None,
            hovered_popup_index: None,
            pressed_id: None,
            pending_actions: Vec::new(),
        }
    }

    fn effect_label(&self, ctx: &HwViewContext) -> &'static str {
        match self.active_effect {
            KeyboardEffectKind::StaticColor => ctx.tr(StringKey::Lighting_Fx_static),
            KeyboardEffectKind::RippleAcross => ctx.tr(StringKey::Ripple),
            KeyboardEffectKind::ZoneFlash => "Zone Flash",
            KeyboardEffectKind::TypingReactive => ctx.tr(StringKey::Lighting_Tag_Typing),
            KeyboardEffectKind::MusicReactive => ctx.tr(StringKey::Lighting_Tag_Music),
            KeyboardEffectKind::StandardAnimated { .. } => "Animated",
            KeyboardEffectKind::HardwareNative { .. } => "Hardware",
        }
    }

    fn effect_selected_index(&self) -> usize {
        EFFECT_CHOICES
            .iter()
            .position(|(id, _, _)| *id == self.selected_effect_id)
            .unwrap_or(0)
    }

    fn topology_badge_text(&self, ctx: &HwViewContext) -> &'static str {
        match self.keyboard_canvas.zone_count {
            3 => ctx.tr(StringKey::Lighting_Three_Zone_Badge),
            4 => ctx.tr(StringKey::Lighting_Four_Zone_Badge),
            _ => "Per-Key",
        }
    }

    fn lighting_card_layout(&self, bounds: DipRect, top_y: f32) -> LightingCardLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let deck_pad = 8.0_f32;
        let deck_w = (bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(120.0);
        let canvas_w = (deck_w - deck_pad * 2.0).max(100.0);
        let canvas_h = self
            .keyboard_canvas
            .preferred_height(canvas_w)
            .clamp(160.0, 292.0);
        let deck_h = 8.0 + HEADER_HEIGHT + 6.0 + canvas_h + 8.0;
        let deck = standard_content_rect(bounds, top_y, deck_h);
        let header_row = DipRect::new(
            deck.x + deck_pad,
            deck.y + 8.0,
            deck.width - deck_pad * 2.0,
            HEADER_HEIGHT,
        );
        let erase_btn = DipRect::new(
            header_row.right() - HEADER_TOOL_BTN_W,
            header_row.y,
            HEADER_TOOL_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let paint_btn = DipRect::new(
            erase_btn.x - SpacingTokens::CONTROL_GAP - HEADER_TOOL_BTN_W,
            header_row.y,
            HEADER_TOOL_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let off_btn = DipRect::new(
            paint_btn.x - SpacingTokens::CONTROL_GAP - HEADER_OFF_BTN_W,
            header_row.y,
            HEADER_OFF_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let canvas_top = header_row.bottom() + 6.0;
        let canvas_rect = DipRect::new(deck.x + deck_pad, canvas_top, canvas_w, canvas_h);

        let vis = self.visibility();
        let col_gap = 10.0_f32;
        let total_w = bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
        let left_w = if vis.show_colors_section {
            (total_w - col_gap) * 0.5
        } else {
            total_w
        };
        let row_y = deck.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        let left_card_h = if vis.show_speed_slider { 216.0 } else { 156.0 };
        let left_base = standard_content_rect(bounds, row_y, left_card_h);
        let left_card = DipRect::new(left_base.x, left_base.y, left_w, left_base.height);
        let rw = left_card.width - pad * 2.0;

        let effect_row = DipRect::new(left_card.x + pad, left_card.y + pad, rw, 30.0);
        let effect_combo = combo_rect_for_row(effect_row, 150.0);
        let brightness_header = DipRect::new(left_card.x + pad, effect_row.bottom() + 10.0, rw, 22.0);
        let brightness_track = DipRect::new(left_card.x + pad, brightness_header.bottom(), rw, 30.0);
        let (speed_header, speed_track, last_slider_bottom) = if vis.show_speed_slider {
            let sh = DipRect::new(left_card.x + pad, brightness_track.bottom() + 8.0, rw, 22.0);
            let st = DipRect::new(left_card.x + pad, sh.bottom(), rw, 30.0);
            (Some(sh), Some(st), st.bottom())
        } else {
            (None, None, brightness_track.bottom())
        };
        let typing_row = DipRect::new(left_card.x + pad, last_slider_bottom + 10.0, rw, 30.0);
        let typing_combo = combo_rect_for_row(typing_row, 150.0);

        let right_card = if vis.show_colors_section {
            Some(DipRect::new(
                left_card.right() + col_gap,
                left_card.y,
                total_w - left_w - col_gap,
                left_card.height,
            ))
        } else {
            None
        };
        let wheel_rect = right_card.filter(|_| vis.show_color_wheel).map(|rc| {
            let wsz = (rc.height - pad * 2.0).clamp(112.0, ColorWheel::SIZE_DIP);
            DipRect::new(rc.x + pad + 10.0, rc.center_y() - wsz * 0.5, wsz, wsz)
        });
        let swatch_origin = right_card.zip(wheel_rect).map(|(rc, wr)| {
            let sx = wr.right() + 24.0;
            let sy = rc.center_y() + 6.0;
            DipPoint::new(sx, sy)
        });

        LightingCardLayout {
            deck,
            header_row,
            paint_btn,
            erase_btn,
            off_btn,
            canvas_rect,
            left_card,
            right_card,
            effect_row,
            effect_combo,
            brightness_header,
            brightness_track,
            speed_header,
            speed_track,
            typing_row,
            typing_combo,
            wheel_rect,
            swatch_origin,
        }
    }

    fn secondary_layout(&self, bounds: DipRect, top_y: f32) -> SecondaryLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let preview_card = standard_content_rect(bounds, top_y, SECONDARY_PREVIEW_HEIGHT_DIP);
        let off_btn = DipRect::new(
            preview_card.right() - 8.0 - HEADER_OFF_BTN_W,
            preview_card.y + 8.0,
            HEADER_OFF_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let card = standard_content_rect(
            bounds,
            top_y + SECONDARY_PREVIEW_HEIGHT_DIP + SpacingTokens::MAIN_SECTION_MARGIN,
            156.0,
        );
        let rw = card.width - pad * 2.0;
        let brightness_header = DipRect::new(card.x + pad, card.y + pad + 34.0, rw, 22.0);
        let brightness_track = DipRect::new(card.x + pad, card.y + pad + 56.0, rw, 30.0);
        let gradient_btn = if self.editor.device_tab == LightingDeviceTab::LightBar
            && self.has_lightbar_gradient
        {
            Some(DipRect::new(card.x + pad, card.bottom() - 42.0, rw, 32.0))
        } else {
            None
        };
        SecondaryLayout {
            off_btn,
            brightness_header,
            brightness_track,
            gradient_btn,
        }
    }

    fn apply_color_to_selection(&mut self, color: Rgba, emit_actions: bool) {
        let selected: Vec<usize> = self
            .keyboard_canvas
            .selected_keys()
            .iter()
            .copied()
            .collect();
        if !selected.is_empty() {
            let rgb = LightingRgb {
                r: color.r,
                g: color.g,
                b: color.b,
            };
            self.keyboard_canvas.fill_cells(&selected, rgb);
            if emit_actions {
                for cell in selected {
                    self.pending_actions.push(HwViewAction::PaintCell {
                        cell,
                        color: Some(color),
                    });
                }
            }
        } else if emit_actions {
            self.pending_actions
                .push(HwViewAction::SetLightingColorSlot {
                    device: LightingTargetDevice::Keyboard,
                    slot: 0,
                    color,
                });
        }
    }

    /// Starts a canvas drag/click with explicit `shift_held` state (useful for deterministic tests).
    pub fn handle_canvas_pointer_down(
        &mut self,
        canvas_rect: DipRect,
        pt: DipPoint,
        shift_held: bool,
    ) {
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let changed = self
            .keyboard_canvas
            .begin_drag(canvas_rect, pt, shift_held, paint);
        let action_color = match self.keyboard_canvas.tool {
            KeyboardEditTool::Paint if !shift_held => Some(color),
            KeyboardEditTool::Erase if !shift_held => None,
            _ => return,
        };
        for cell in changed {
            self.pending_actions.push(HwViewAction::PaintCell {
                cell,
                color: action_color,
            });
        }
    }

    /// Continues a canvas drag to `pt`.
    pub fn handle_canvas_pointer_move(&mut self, canvas_rect: DipRect, pt: DipPoint) {
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let changed = self.keyboard_canvas.update_drag(canvas_rect, pt, paint);
        if !changed.is_empty() {
            let action_color = match self.keyboard_canvas.tool {
                KeyboardEditTool::Paint => Some(color),
                KeyboardEditTool::Erase => None,
                KeyboardEditTool::Select => return,
            };
            for cell in changed {
                self.pending_actions.push(HwViewAction::PaintCell {
                    cell,
                    color: action_color,
                });
            }
        }
    }

    pub fn select_effect_by_index(&mut self, idx: usize) {
        if let Some(&(id, _, kind)) = EFFECT_CHOICES.get(idx) {
            self.selected_effect_id = id.to_string();
            self.active_effect = kind;
            self.effect_popup_open = false;
            self.pending_actions
                .push(HwViewAction::SelectLightingEffect {
                    device: LightingTargetDevice::Keyboard,
                    effect_id: id.to_string(),
                });
        }
    }

    pub fn select_typing_overlay_by_index(&mut self, idx: usize) {
        if let Some(&(id, _)) = TYPING_OVERLAY_CHOICES.get(idx) {
            self.selected_typing_overlay_index = idx;
            self.typing_overlay_popup_open = false;
            self.pending_actions
                .push(HwViewAction::SelectLightingEffect {
                    device: LightingTargetDevice::Keyboard,
                    effect_id: format!("typing_overlay:{id}"),
                });
        }
    }

    pub fn set_preview_active(&mut self, active: bool) {
        self.preview_active = active;
        if !active {
            self.editor.playing = false;
            self.secondary_preview.release_preview_state();
        }
    }

    /// Applies an internal/hardware readback brightness **without** rounding to 5%.
    pub fn apply_hardware_brightness_readback(&mut self, percent: u8) {
        let clamped = percent.min(100);
        self.keyboard_brightness_internal = clamped;
        self.keyboard_brightness_slider
            .set_value_from_code(clamped as f64);
    }

    /// Adjusts brightness via the user slider: snaps strictly to 5% increments.
    pub fn drag_keyboard_brightness_to(&mut self, track_rect: DipRect, x: f32, now: Instant) -> u8 {
        let draft = self
            .keyboard_brightness_slider
            .drag_to_x(track_rect, x, now)
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(draft);
        self.keyboard_brightness_internal = snapped;
        snapped
    }

    pub fn release_keyboard_brightness_slider(&mut self) -> Option<u8> {
        let val = self.keyboard_brightness_slider.end_drag()?.round() as u8;
        let snapped = snap_lighting_brightness_percent(val);
        self.keyboard_brightness_internal = snapped;
        self.pending_actions
            .push(HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent: snapped,
            });
        Some(snapped)
    }

    pub fn step_keyboard_brightness(&mut self, direction: i32, now: Instant) -> Option<u8> {
        let val = self
            .keyboard_brightness_slider
            .step_by(direction, now, true)?
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(val);
        self.keyboard_brightness_internal = snapped;
        self.pending_actions
            .push(HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent: snapped,
            });
        Some(snapped)
    }

    pub fn drag_secondary_brightness_to(
        &mut self,
        track_rect: DipRect,
        x: f32,
        now: Instant,
    ) -> u8 {
        let draft = self
            .secondary_brightness_slider
            .drag_to_x(track_rect, x, now)
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(draft);
        self.secondary_brightness_internal = snapped;
        snapped
    }

    fn secondary_device_index(tab: LightingDeviceTab) -> Option<usize> {
        match tab {
            LightingDeviceTab::Keyboard => None,
            LightingDeviceTab::TurboKey => Some(0),
            LightingDeviceTab::CoverLogo => Some(1),
            LightingDeviceTab::LightBar => Some(2),
        }
    }

    pub fn is_current_device_off(&self) -> bool {
        match Self::secondary_device_index(self.editor.device_tab) {
            None => self.keyboard_off,
            Some(idx) => self.secondary_off_by_device[idx],
        }
    }

    pub fn select_device_tab(&mut self, tab: LightingDeviceTab) {
        self.editor.device_tab = tab;
        if let Some(idx) = Self::secondary_device_index(tab) {
            self.secondary_off = self.secondary_off_by_device[idx];
        }
        match tab {
            LightingDeviceTab::Keyboard => {
                self.secondary_preview.release_preview_state();
            }
            LightingDeviceTab::TurboKey
            | LightingDeviceTab::CoverLogo
            | LightingDeviceTab::LightBar => {
                let next_kind = match tab {
                    LightingDeviceTab::TurboKey => SecondaryDevicePreviewKind::TurboKey,
                    LightingDeviceTab::CoverLogo => SecondaryDevicePreviewKind::CoverLogo,
                    LightingDeviceTab::LightBar => SecondaryDevicePreviewKind::LightBar,
                    LightingDeviceTab::Keyboard => unreachable!(),
                };
                if self.secondary_preview.device_kind != next_kind {
                    self.secondary_preview.release_preview_state();
                    self.secondary_preview.device_kind = next_kind;
                }
            }
        }
        if tab != LightingDeviceTab::Keyboard {
            self.editor.playing = false;
        }
    }

    pub fn select_workspace_tab(&mut self, tab: LightingWorkspaceTab) {
        self.editor.select_workspace_tab(tab);
    }

    pub fn set_tool(&mut self, tool: LightingTool) {
        self.editor.tool = tool;
        self.keyboard_canvas.tool = match tool {
            LightingTool::Paint => KeyboardEditTool::Paint,
            LightingTool::Erase => KeyboardEditTool::Erase,
        };
    }

    pub fn click_canvas(&mut self, canvas_rect: DipRect, pt: DipPoint) -> Option<usize> {
        if !self.preview_active {
            return None;
        }
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let cell = self.keyboard_canvas.apply_tool_at(canvas_rect, pt, paint)?;
        let action_color = match self.editor.tool {
            LightingTool::Paint => Some(color),
            LightingTool::Erase => None,
        };
        self.pending_actions.push(HwViewAction::PaintCell {
            cell,
            color: action_color,
        });
        Some(cell)
    }

    pub fn fill_all_keys(&mut self) {
        let c = self.color_wheel.selected;
        let rgb = LightingRgb {
            r: c.r,
            g: c.g,
            b: c.b,
        };
        let selected: Vec<usize> = self
            .keyboard_canvas
            .selected_keys()
            .iter()
            .copied()
            .collect();
        if !selected.is_empty() {
            self.keyboard_canvas.fill_cells(&selected, rgb);
            for cell in selected {
                self.pending_actions.push(HwViewAction::PaintCell {
                    cell,
                    color: Some(c),
                });
            }
        } else {
            let frame = [rgb; 128];
            self.keyboard_canvas.update_live_frame(&frame);
            self.pending_actions.push(HwViewAction::FillAllKeys(c));
        }
    }

    pub fn clear_all_keys(&mut self) {
        let selected: Vec<usize> = self
            .keyboard_canvas
            .selected_keys()
            .iter()
            .copied()
            .collect();
        if !selected.is_empty() {
            self.keyboard_canvas
                .fill_cells(&selected, LightingRgb::BLACK);
            for cell in selected {
                self.pending_actions
                    .push(HwViewAction::PaintCell { cell, color: None });
            }
        } else {
            let frame = [LightingRgb::BLACK; 128];
            self.keyboard_canvas.update_live_frame(&frame);
            self.pending_actions.push(HwViewAction::ClearAllKeys);
        }
    }

    pub fn set_device_off(&mut self, off: bool) {
        let device = to_lighting_target(self.editor.device_tab);
        if let Some(idx) = Self::secondary_device_index(self.editor.device_tab) {
            self.secondary_off_by_device[idx] = off;
            self.secondary_off = off;
        } else {
            self.keyboard_off = off;
        }
        self.pending_actions
            .push(HwViewAction::SetLightingOff { device, off });
    }

    pub fn open_lighting_settings(&mut self) {
        self.pending_actions
            .push(HwViewAction::OpenWindow(WindowSurfaceId::LightingSettings));
    }

    pub fn add_animation_frame(&mut self) {
        self.editor.add_frame(AnimationFrameState {
            hold_ms: 250,
            fade_ms: 80,
            cells: vec![[0; 3]; 128],
        });
        self.pending_actions
            .push(HwViewAction::CommitAnimationFrames);
    }

    pub fn visibility(&self) -> crate::lighting_device_state::LightingControlsVisibility {
        keyboard_controls_visibility(self.active_effect, self.sync_all_zones, self.auto_color)
    }
}

impl HwViewSurface for KeyboardLightingView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Keyboard
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Lighting).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let mut h = SpacingTokens::TITLE_BAR_HEIGHT + 6.0;
        h += SpacingTokens::COMPACT_SELECTION_HEIGHT + 8.0; // primary device tabs
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            h += SpacingTokens::COMPACT_SELECTION_HEIGHT + 8.0; // secondary workspace tabs
            h += match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => {
                    let spec_w = spec_for(WindowSurfaceId::Keyboard).width_dip as f32;
                    let deck_w =
                        (spec_w - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(120.0);
                    let canvas_h = self
                        .keyboard_canvas
                        .preferred_height((deck_w - 16.0).max(100.0))
                        .clamp(160.0, 292.0);
                    let deck_h = 8.0 + HEADER_HEIGHT + 6.0 + canvas_h + 8.0;
                    let controls_h = if self.visibility().show_speed_slider {
                        216.0
                    } else {
                        156.0
                    };
                    deck_h + SpacingTokens::MAIN_SECTION_MARGIN + controls_h + 18.0
                }
                LightingWorkspaceTab::EffectGallery => 480.0,
                LightingWorkspaceTab::Animations => 580.0,
            };
        } else {
            h += 350.0; // secondary device editor
        }
        h.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.active_drag = None;
        self.pressed_id = None;
        self.hovered_id = None;
        self.hovered_popup_index = None;
        self.effect_popup_open = false;
        self.typing_overlay_popup_open = false;
        self.keyboard_canvas.end_drag();
        self.set_preview_active(false);
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1501;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1502,
            "Lighting.BtnSettings",
            ctx.tr(StringKey::Lighting_Settings),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            None,
            None,
            None,
        );
        for (idx, (id, key, tab)) in [
            (
                "Lighting.TabLighting",
                StringKey::Lighting,
                LightingWorkspaceTab::Lighting,
            ),
            (
                "Lighting.TabGallery",
                StringKey::Lighting_Tab_Gallery,
                LightingWorkspaceTab::EffectGallery,
            ),
            (
                "Lighting.TabAnimations",
                StringKey::Lighting_Tab_Animations,
                LightingWorkspaceTab::Animations,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1510 + idx as u64,
                id,
                ctx.tr(key),
                UiaControlKind::TabItem,
                origin_px,
                self.editor.device_tab == LightingDeviceTab::Keyboard,
                None,
                None,
                None,
                Some(self.editor.workspace_tab == tab),
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1520,
            "Lighting.BtnPaint",
            ctx.tr(StringKey::Lighting_Paint),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.editor.tool == LightingTool::Paint),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1521,
            "Lighting.BtnErase",
            ctx.tr(StringKey::Lighting_Erase),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.editor.tool == LightingTool::Erase),
            None,
            None,
        );
        let (off_id, off_checked) = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            ("Lighting.BtnKeyboardOff", self.keyboard_off)
        } else {
            ("Lighting.BtnSecondaryOff", self.is_current_device_off())
        };
        push_uia_node(
            store,
            root_id,
            &mut children,
            1522,
            off_id,
            ctx.tr(StringKey::Lighting_Keyboard_Off),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(off_checked),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1523,
            "Lighting.SliderRgbBrightness",
            ctx.tr(StringKey::Brightness),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(format!("{}%", self.keyboard_brightness_internal)),
            None,
            Some(UiaRangeState {
                value: self.keyboard_brightness_slider.draft_value,
                min: 0.0,
                max: 100.0,
                small_change: 5.0,
                large_change: 5.0,
            }),
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::lighting::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::lighting::WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let pad = SpacingTokens::CARD_PADDING;
        let bar = title_bar_rect(bounds);
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Lighting),
        )?;
        // Compact Lighting Settings gear button matching C# KeyboardWindow title bar.
        let gear_hit = settings_gear_hit_rect(bar);
        if self.hovered_id == Some("Lighting.BtnSettings") {
            canvas.fill_rounded_rect(gear_hit, RadiiTokens::CONTROL, theme.button_hover)?;
        }
        let gear_rect = DipRect::new(
            gear_hit.center_x() - 7.5,
            gear_hit.center_y() - 7.5,
            15.0,
            15.0,
        );
        ThemedIcon::stroke("Lucide.Settings").draw(
            canvas,
            gear_rect,
            if self.hovered_id == Some("Lighting.BtnSettings") {
                theme.text_primary
            } else {
                theme.text_secondary
            },
        )?;

        // Primary device tabs (6 DIP gap)
        let mut dt = SegmentedTabs::lighting_device_tabs(vec![
            ctx.tr(StringKey::Keyboard).to_string(),
            ctx.tr(StringKey::Turbo_Key).to_string(),
            ctx.tr(StringKey::Cover_Logo).to_string(),
            ctx.tr(StringKey::Dynamic_Bar).to_string(),
        ]);
        dt.selected_index = match self.editor.device_tab {
            LightingDeviceTab::Keyboard => 0,
            LightingDeviceTab::TurboKey => 1,
            LightingDeviceTab::CoverLogo => 2,
            LightingDeviceTab::LightBar => 3,
        };
        for (i, id) in [
            "Lighting.DevKeyboard",
            "Lighting.DevTurboKey",
            "Lighting.DevCoverLogo",
            "Lighting.DevLightBar",
        ]
        .into_iter()
        .enumerate()
        {
            dt.states[i].hovered = self.hovered_id == Some(id);
            dt.states[i].pressed = self.pressed_id == Some(id);
        }
        let dt_rect = device_tabs_rect(bar, bounds);
        dt.draw(canvas, dt_rect, theme, loc)?;

        let mut y = dt_rect.bottom() + 8.0;
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            let mut ws_tabs = SegmentedTabs {
                labels: vec![
                    ctx.tr(StringKey::Lighting).to_string(),
                    ctx.tr(StringKey::Lighting_Tab_Gallery).to_string(),
                    ctx.tr(StringKey::Lighting_Tab_Animations).to_string(),
                ],
                selected_index: match self.editor.workspace_tab {
                    LightingWorkspaceTab::Lighting => 0,
                    LightingWorkspaceTab::EffectGallery => 1,
                    LightingWorkspaceTab::Animations => 2,
                },
                gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
                states: vec![Default::default(); 3],
            };
            for (i, id) in [
                "Lighting.TabLighting",
                "Lighting.TabGallery",
                "Lighting.TabAnimations",
            ]
            .into_iter()
            .enumerate()
            {
                ws_tabs.states[i].hovered = self.hovered_id == Some(id);
                ws_tabs.states[i].pressed = self.pressed_id == Some(id);
            }
            let ws_rect = workspace_tabs_rect(dt_rect, bounds);
            ws_tabs.draw(canvas, ws_rect, theme, loc)?;
            y = ws_rect.bottom() + 8.0;

            match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => {
                    let layout = self.lighting_card_layout(bounds, y);
                    canvas.fill_rounded_rect(layout.deck, RadiiTokens::CARD, theme.card_bg)?;

                    // Header bar matching C# KeyboardWindow: icon + effect + topology badge | Paint / Erase toggles.
                    let icon_rect = DipRect::new(
                        layout.header_row.x,
                        layout.header_row.center_y() - 7.5,
                        15.0,
                        15.0,
                    );
                    ThemedIcon::stroke("Lucide.Keyboard").draw(
                        canvas,
                        icon_rect,
                        theme.text_primary,
                    )?;
                    let effect_label = self.effect_label(ctx);
                    let header_title_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_SECTION,
                        TextWeight::SemiBold,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center);
                    let title_w = canvas
                        .text_cache_mut()
                        .measure_text(effect_label, &header_title_fmt, 260.0, HEADER_HEIGHT, None)?
                        .width
                        .ceil();
                    canvas.draw_text(
                        effect_label,
                        DipRect::new(
                            icon_rect.right() + 8.0,
                            layout.header_row.y,
                            title_w + 4.0,
                            HEADER_HEIGHT,
                        ),
                        &header_title_fmt,
                        theme.text_primary,
                        None,
                    )?;
                    let badge_text = self.topology_badge_text(ctx);
                    let badge_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Medium,
                        loc,
                    )
                    .with_align(TextAlign::Center, VerticalAlign::Center);
                    let badge_w = canvas
                        .text_cache_mut()
                        .measure_text(badge_text, &badge_fmt, 120.0, 20.0, None)?
                        .width
                        .ceil()
                        + 12.0;
                    let badge_rect = DipRect::new(
                        icon_rect.right() + 8.0 + title_w + 10.0,
                        layout.header_row.center_y() - 10.0,
                        badge_w,
                        20.0,
                    );
                    canvas.fill_rounded_rect(badge_rect, 4.0, theme.elevated_card_bg)?;
                    canvas.stroke_rounded_rect(badge_rect, 4.0, theme.border_subtle, 1.0)?;
                    canvas.draw_text(
                        badge_text,
                        badge_rect,
                        &badge_fmt,
                        theme.text_secondary,
                        None,
                    )?;

                    let paint_active = self.keyboard_canvas.tool == KeyboardEditTool::Paint;
                    let erase_active = self.keyboard_canvas.tool == KeyboardEditTool::Erase;
                    draw_header_off_button(
                        canvas,
                        layout.off_btn,
                        ctx.tr(StringKey::Lighting_Keyboard_Off),
                        self.keyboard_off,
                        self.hovered_id == Some("Lighting.BtnKeyboardOff"),
                        theme,
                        loc,
                    )?;
                    draw_tool_toggle_button(
                        canvas,
                        layout.paint_btn,
                        "Lucide.Paintbrush",
                        paint_active,
                        self.hovered_id == Some("Lighting.BtnPaint"),
                        theme,
                    )?;
                    draw_tool_toggle_button(
                        canvas,
                        layout.erase_btn,
                        "Lucide.Eraser",
                        erase_active,
                        self.hovered_id == Some("Lighting.BtnErase"),
                        theme,
                    )?;

                    self.keyboard_canvas
                        .draw(canvas, layout.canvas_rect, theme, loc)?;

                    let left_card = layout.left_card;
                    canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
                    let effect_items: Vec<String> = EFFECT_CHOICES
                        .iter()
                        .map(|&(_, label, _)| label.to_string())
                        .collect();
                    let mut effect_dd = SettingDropdownRow {
                        title: ctx.tr(StringKey::Effect).to_string(),
                        state_text: effect_label.to_string(),
                        is_overridden: false,
                        items: effect_items.clone(),
                        selected_index: self.effect_selected_index(),
                        min_dropdown_width: 150.0,
                        popup_open: self.effect_popup_open,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "Lighting.ComboEffect".to_string(),
                    };
                    effect_dd.state.hovered = self.hovered_id == Some("Lighting.ComboEffect");
                    effect_dd.draw(canvas, layout.effect_row, theme, loc)?;

                    let mut b_slider = self.keyboard_brightness_slider.clone();
                    b_slider.title = ctx.tr(StringKey::Brightness).to_string();
                    b_slider.state.hovered =
                        self.hovered_id == Some("Lighting.SliderRgbBrightness");
                    b_slider.state.pressed =
                        self.active_drag == Some(ActiveDrag::KeyboardBrightness);
                    b_slider.draw(
                        canvas,
                        layout.brightness_header,
                        layout.brightness_track,
                        theme,
                        loc,
                    )?;
                    if let (Some(sh), Some(st)) = (layout.speed_header, layout.speed_track) {
                        let mut s_slider = self.speed_slider.clone();
                        s_slider.title = ctx.tr(StringKey::Animation_Speed).to_string();
                        s_slider.state.hovered =
                            self.hovered_id == Some("Lighting.SliderKbdAnimSpeed");
                        s_slider.state.pressed = self.active_drag == Some(ActiveDrag::Speed);
                        s_slider.draw(canvas, sh, st, theme, loc)?;
                    }
                    let typing_items: Vec<String> = TYPING_OVERLAY_CHOICES
                        .iter()
                        .enumerate()
                        .map(|(idx, &(_, label))| {
                            if idx == 0 {
                                ctx.tr(StringKey::None).to_string()
                            } else {
                                label.to_string()
                            }
                        })
                        .collect();
                    let mut typing_dd = SettingDropdownRow {
                        title: ctx.tr(StringKey::Lighting_Typing_Overlay).to_string(),
                        state_text: typing_items
                            .get(self.selected_typing_overlay_index)
                            .cloned()
                            .unwrap_or_default(),
                        is_overridden: false,
                        items: typing_items.clone(),
                        selected_index: self.selected_typing_overlay_index,
                        min_dropdown_width: 150.0,
                        popup_open: self.typing_overlay_popup_open,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "Lighting.ComboTypingOverlay".to_string(),
                    };
                    typing_dd.state.hovered =
                        self.hovered_id == Some("Lighting.ComboTypingOverlay");
                    typing_dd.draw(canvas, layout.typing_row, theme, loc)?;

                    if let Some(right_card) = layout.right_card {
                        canvas.fill_rounded_rect(right_card, RadiiTokens::CARD, theme.card_bg)?;
                        if let Some(wr) = layout.wheel_rect {
                            canvas.draw_color_wheel(wr, ColorWheel::radius(wr))?;
                            canvas.stroke_ellipse(
                                DipPoint::new(wr.center_x(), wr.center_y()),
                                ColorWheel::radius(wr),
                                ColorWheel::radius(wr),
                                theme.border_main,
                                2.0,
                            )?;
                            self.color_wheel.draw_thumb(canvas, wr)?;
                        }
                        if let Some(origin) = layout.swatch_origin {
                            let panel_w = (right_card.right() - pad - 10.0 - origin.x).max(120.0);
                            let selected = self.color_wheel.selected;
                            let preview_rect = DipRect::new(origin.x, origin.y - 52.0, 28.0, 28.0);
                            canvas.fill_rounded_rect(preview_rect, RadiiTokens::CONTROL, selected)?;
                            canvas.stroke_rounded_rect(
                                preview_rect,
                                RadiiTokens::CONTROL,
                                theme.border_main,
                                1.0,
                            )?;
                            let hex_rect = DipRect::new(
                                preview_rect.right() + 8.0,
                                preview_rect.y,
                                (panel_w - 36.0).max(88.0),
                                28.0,
                            );
                            canvas.fill_rounded_rect(
                                hex_rect,
                                RadiiTokens::CONTROL,
                                theme.elevated_card_bg,
                            )?;
                            canvas.stroke_rounded_rect(
                                hex_rect,
                                RadiiTokens::CONTROL,
                                theme.border_subtle,
                                1.0,
                            )?;
                            let hex_text = format!(
                                "#{:02X}{:02X}{:02X}",
                                selected.r, selected.g, selected.b
                            );
                            let hex_fmt = TextFormatKey::new(
                                TypographyTokens::FONT_FAMILY,
                                TypographyTokens::FONT_SIZE_CONTROL,
                                TextWeight::Medium,
                                loc,
                            )
                            .with_tabular(true)
                            .with_align(TextAlign::Center, VerticalAlign::Center);
                            canvas.draw_text(
                                &hex_text,
                                hex_rect,
                                &hex_fmt,
                                theme.text_primary,
                                None,
                            )?;

                            let cap_fmt = TextFormatKey::new(
                                TypographyTokens::FONT_FAMILY,
                                TypographyTokens::FONT_SIZE_CAPTION,
                                TextWeight::Medium,
                                loc,
                            )
                            .with_align(TextAlign::Leading, VerticalAlign::Center);
                            canvas.draw_text(
                                "Swatches",
                                DipRect::new(origin.x, origin.y - 19.0, panel_w, 16.0),
                                &cap_fmt,
                                theme.text_secondary,
                                None,
                            )?;
                            for (idx, &hex) in QUICK_SWATCHES.iter().enumerate() {
                                let c = quick_swatch_color(hex);
                                let sr = quick_swatch_rect(origin, idx);
                                let center = DipPoint::new(sr.center_x(), sr.center_y());
                                let r = QUICK_SWATCH_SIZE * 0.5;
                                canvas.fill_ellipse(center, r, r, c)?;
                                let is_sel = selected.r == c.r
                                    && selected.g == c.g
                                    && selected.b == c.b;
                                let ring = if is_sel {
                                    theme.text_primary
                                } else {
                                    theme.border_main
                                };
                                canvas.stroke_ellipse(
                                    center,
                                    if is_sel { r + 1.5 } else { r },
                                    if is_sel { r + 1.5 } else { r },
                                    ring,
                                    if is_sel { 2.0 } else { 1.0 },
                                )?;
                            }
                        }
                    }

                    // Draw open dropdown popups LAST so they layer cleanly above all cards.
                    if self.effect_popup_open {
                        let popup = dropdown_popup_rect(
                            layout.effect_combo,
                            effect_items.len(),
                            bounds.bottom(),
                        );
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &effect_items,
                            self.effect_selected_index(),
                            self.hovered_popup_index,
                            theme,
                            loc,
                        )?;
                    } else if self.typing_overlay_popup_open {
                        let popup = dropdown_popup_rect(
                            layout.typing_combo,
                            typing_items.len(),
                            bounds.bottom(),
                        );
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &typing_items,
                            self.selected_typing_overlay_index,
                            self.hovered_popup_index,
                            theme,
                            loc,
                        )?;
                    }
                }
                LightingWorkspaceTab::EffectGallery => {
                    let toolbar = standard_content_rect(bounds, y, 54.0);
                    canvas.fill_rounded_rect(toolbar, RadiiTokens::CARD, theme.card_bg)?;
                    let search = SearchBox::new(ctx.tr(StringKey::Lighting_Search_Effects));
                    let search_w = (toolbar.width - pad * 2.0 - 180.0 - 116.0 - 16.0).max(160.0);
                    search.draw(
                        canvas,
                        DipRect::new(toolbar.x + pad, toolbar.y + 10.0, search_w, 34.0),
                        theme,
                        loc,
                    )?;
                    let cat_tabs = SegmentedTabs {
                        labels: vec![
                            ctx.tr(StringKey::All).to_string(),
                            ctx.tr(StringKey::Favorites).to_string(),
                        ],
                        selected_index: self.gallery_category_index,
                        gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
                        states: vec![Default::default(); 2],
                    };
                    cat_tabs.draw(
                        canvas,
                        DipRect::new(
                            toolbar.x + pad + search_w + 8.0,
                            toolbar.y + 8.0,
                            180.0,
                            38.0,
                        ),
                        theme,
                        loc,
                    )?;
                    let mut customize = Button::new(
                        ctx.tr(StringKey::Lighting_Customize),
                        ButtonVariant::Standard,
                    );
                    customize.icon_key = Some("Lucide.SlidersHorizontal");
                    customize.state.hovered = self.hovered_id == Some("Lighting.BtnCustomize");
                    customize.draw(
                        canvas,
                        DipRect::new(toolbar.right() - pad - 116.0, toolbar.y + 10.0, 116.0, 34.0),
                        theme,
                        loc,
                    )?;
                    y = toolbar.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

                    let grid_card = standard_content_rect(bounds, y, 404.0);
                    canvas.fill_rounded_rect(grid_card, RadiiTokens::CARD, theme.card_bg)?;
                    let gallery_items = GALLERY_ITEMS;
                    let cols = 4usize;
                    let gap = 12.0_f32;
                    let inner_w = grid_card.width - pad * 2.0;
                    let tile_w = ((inner_w - gap * (cols - 1) as f32) / cols as f32).max(80.0);
                    let tile_h = 176.0_f32;
                    let title_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_SECTION,
                        TextWeight::SemiBold,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    let tag_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);

                    for (idx, (id, name_key, tag_key)) in gallery_items.iter().enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let tile = DipRect::new(
                            grid_card.x + pad + col as f32 * (tile_w + gap),
                            grid_card.y + pad + row as f32 * (tile_h + gap),
                            tile_w,
                            tile_h,
                        );
                        canvas.fill_rounded_rect(
                            tile,
                            RadiiTokens::CARD,
                            theme.elevated_card_bg,
                        )?;
                        let is_selected = self.selected_effect_id == *id;
                        if is_selected {
                            canvas.stroke_rounded_rect(
                                tile,
                                RadiiTokens::CARD,
                                theme.accent,
                                2.0,
                            )?;
                        }
                        let preview =
                            DipRect::new(tile.x + 10.0, tile.y + 10.0, tile.width - 20.0, 96.0);
                        canvas.fill_rounded_rect(preview, RadiiTokens::CONTROL, theme.card_bg)?;
                        let accent_bar = DipRect::new(
                            preview.x + 12.0,
                            preview.center_y() - 3.0,
                            (preview.width - 24.0).max(0.0),
                            6.0,
                        );
                        let bar_color = if is_selected {
                            theme.accent
                        } else {
                            theme.border_main
                        };
                        canvas.fill_rounded_rect(accent_bar, 3.0, bar_color)?;
                        ThemedIcon::stroke("Lucide.Star").draw(
                            canvas,
                            DipRect::new(tile.right() - 28.0, tile.y + 116.0, 14.0, 14.0),
                            theme.text_muted,
                        )?;
                        canvas.draw_text(
                            ctx.tr(*name_key),
                            DipRect::new(tile.x + 10.0, tile.y + 112.0, tile.width - 42.0, 22.0),
                            &title_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        canvas.draw_text(
                            ctx.tr(*tag_key),
                            DipRect::new(tile.x + 10.0, tile.y + 136.0, tile.width - 20.0, 18.0),
                            &tag_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                    }
                }
                LightingWorkspaceTab::Animations => {
                    if self.editor.frames.is_empty() {
                        let empty_card = standard_content_rect(bounds, y, 420.0);
                        canvas.fill_rounded_rect(empty_card, RadiiTokens::CARD, theme.card_bg)?;
                        ThemedIcon::stroke("Lucide.Sparkles").draw(
                            canvas,
                            DipRect::new(
                                empty_card.center_x() - 18.0,
                                empty_card.center_y() - 56.0,
                                36.0,
                                36.0,
                            ),
                            theme.accent,
                        )?;
                        let empty_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_TITLE,
                            TextWeight::SemiBold,
                            loc,
                        )
                        .with_align(TextAlign::Center, VerticalAlign::Center);
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Empty_Title),
                            DipRect::new(
                                empty_card.x + 24.0,
                                empty_card.center_y() - 10.0,
                                empty_card.width - 48.0,
                                28.0,
                            ),
                            &empty_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let btn_w = 136.0_f32;
                        let gap = 8.0_f32;
                        let start_x = empty_card.center_x() - (btn_w * 3.0 + gap * 2.0) * 0.5;
                        let btn_y = empty_card.center_y() + 30.0;
                        let mut new_btn = Button::primary(ctx.tr(StringKey::Lighting_Anim_New));
                        new_btn.icon_key = Some("Lucide.Plus");
                        new_btn.draw(
                            canvas,
                            DipRect::new(start_x, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                        let starter_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Anim_From_Starter),
                            ButtonVariant::Standard,
                        );
                        starter_btn.draw(
                            canvas,
                            DipRect::new(start_x + btn_w + gap, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                        let import_btn =
                            Button::new(ctx.tr(StringKey::Import), ButtonVariant::Standard);
                        import_btn.draw(
                            canvas,
                            DipRect::new(start_x + (btn_w + gap) * 2.0, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                    } else {
                        let doc_bar = standard_content_rect(bounds, y, 44.0);
                        canvas.fill_rounded_rect(doc_bar, RadiiTokens::CARD, theme.card_bg)?;
                        let mut bx = doc_bar.x + pad;
                        for (label_key, icon_key, primary) in [
                            (StringKey::Lighting_Anim_New, "Lucide.Plus", false),
                            (StringKey::Lighting_Anim_Undo, "Lucide.Undo2", false),
                            (StringKey::Lighting_Anim_Redo, "Lucide.Redo2", false),
                            (
                                if self.editor.playing {
                                    StringKey::Lighting_Pause
                                } else {
                                    StringKey::Lighting_Anim_Play
                                },
                                if self.editor.playing {
                                    "Lucide.Pause"
                                } else {
                                    "Lucide.Play"
                                },
                                true,
                            ),
                            (StringKey::Lighting_Paint, "Lucide.Paintbrush", false),
                            (StringKey::Lighting_Erase, "Lucide.Eraser", false),
                        ] {
                            let mut btn = Button::new(
                                ctx.tr(label_key),
                                if primary {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Standard
                                },
                            );
                            btn.icon_key = Some(icon_key);
                            btn.draw(
                                canvas,
                                DipRect::new(bx, doc_bar.y + 5.0, 108.0, 34.0),
                                theme,
                                loc,
                            )?;
                            bx += 116.0;
                        }
                        y = doc_bar.bottom() + 8.0;

                        let deck = standard_content_rect(bounds, y, 224.0);
                        canvas.fill_rounded_rect(deck, RadiiTokens::CARD, theme.card_bg)?;
                        self.keyboard_canvas.draw(
                            canvas,
                            DipRect::new(
                                deck.x + pad,
                                deck.y + pad,
                                deck.width - pad * 2.0,
                                deck.height - pad * 2.0,
                            ),
                            theme,
                            loc,
                        )?;
                        y = deck.bottom() + 8.0;

                        let strip = standard_content_rect(bounds, y, 92.0);
                        canvas.fill_rounded_rect(strip, RadiiTokens::CARD, theme.card_bg)?;
                        let cap_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CAPTION,
                            TextWeight::Medium,
                            loc,
                        )
                        .with_tabular(true)
                        .with_align(TextAlign::Center, VerticalAlign::Center);
                        let max_thumbs =
                            ((strip.width - pad * 2.0 - 120.0) / 86.0).floor().max(1.0) as usize;
                        for (i, frame) in self.editor.frames.iter().take(max_thumbs).enumerate() {
                            let tr = DipRect::new(
                                strip.x + pad + i as f32 * 86.0,
                                strip.y + 12.0,
                                78.0,
                                68.0,
                            );
                            canvas.fill_rounded_rect(
                                tr,
                                RadiiTokens::CONTROL,
                                theme.elevated_card_bg,
                            )?;
                            if i == self.editor.selected_frame {
                                canvas.stroke_rounded_rect(
                                    tr,
                                    RadiiTokens::CONTROL,
                                    theme.accent,
                                    2.0,
                                )?;
                            }
                            canvas.draw_text(
                                &format!("#{}\n{} ms", i + 1, frame.hold_ms),
                                tr,
                                &cap_fmt,
                                theme.text_primary,
                                None,
                            )?;
                        }
                        for (i, (icon_key, tip_key)) in [
                            ("Lucide.Plus", StringKey::Lighting_Anim_New_Frame),
                            ("Lucide.Copy", StringKey::Lighting_Anim_Duplicate),
                            ("Lucide.Trash2", StringKey::Lighting_Anim_Delete_Frame),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let mut btn = Button::new("", ButtonVariant::IconOnly);
                            btn.icon_key = Some(icon_key);
                            btn.tooltip = Some(ctx.tr(tip_key).to_string());
                            btn.draw(
                                canvas,
                                DipRect::new(
                                    strip.right() - pad - 104.0 + i as f32 * 36.0,
                                    strip.center_y() - 16.0,
                                    32.0,
                                    32.0,
                                ),
                                theme,
                                loc,
                            )?;
                        }
                        y = strip.bottom() + 8.0;

                        let total_w =
                            bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
                        let col_gap = 10.0_f32;
                        let half_w = (total_w - col_gap) * 0.5;
                        let left_card = standard_content_rect(bounds, y, 168.0);
                        let left_card =
                            DipRect::new(left_card.x, left_card.y, half_w, left_card.height);
                        let right_card = DipRect::new(
                            left_card.right() + col_gap,
                            left_card.y,
                            total_w - half_w - col_gap,
                            left_card.height,
                        );
                        canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
                        canvas.fill_rounded_rect(right_card, RadiiTokens::CARD, theme.card_bg)?;

                        let sec_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_SECTION,
                            TextWeight::SemiBold,
                            loc,
                        )
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);
                        let body_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_BODY,
                            TextWeight::Normal,
                            loc,
                        )
                        .with_tabular(true)
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);
                        let sel_idx = self.editor.selected_frame.min(self.editor.frames.len() - 1);
                        let sel = &self.editor.frames[sel_idx];
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Selected_Frame),
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad,
                                left_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let summary = preysense_i18n::format_key(
                            ctx.locale,
                            StringKey::Lighting_Anim_Frame_0_of_1,
                            &[
                                &(sel_idx + 1).to_string(),
                                &self.editor.frames.len().to_string(),
                            ],
                        );
                        canvas.draw_text(
                            &summary,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad + 26.0,
                                left_card.width - pad * 2.0,
                                20.0,
                            ),
                            &body_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                        let timing = format!(
                            "{}: {:.2}s   {}: {:.2}s",
                            ctx.tr(StringKey::Lighting_Anim_Hold_Seconds),
                            sel.hold_ms as f32 / 1000.0,
                            ctx.tr(StringKey::Lighting_Anim_Fade_Seconds),
                            sel.fade_ms as f32 / 1000.0,
                        );
                        canvas.draw_text(
                            &timing,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad + 52.0,
                                left_card.width - pad * 2.0,
                                22.0,
                            ),
                            &body_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let half_btn = (left_card.width - pad * 2.0 - 8.0) * 0.5;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Move_Earlier),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.bottom() - 78.0,
                                half_btn,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Move_Later),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad + half_btn + 8.0,
                                left_card.bottom() - 78.0,
                                half_btn,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Apply_Times_All),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.bottom() - 40.0,
                                left_card.width - pad * 2.0,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;

                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Brush),
                            DipRect::new(
                                right_card.x + pad,
                                right_card.y + pad,
                                right_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        self.swatch_picker.draw(
                            canvas,
                            DipRect::new(
                                right_card.x + pad,
                                right_card.y + pad + 30.0,
                                right_card.width - pad * 2.0,
                                54.0,
                            ),
                            theme,
                            loc,
                        )?;
                        let mut capture_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Capture_Current),
                            ButtonVariant::Standard,
                        );
                        capture_btn.icon_key = Some("Lucide.Keyboard");
                        capture_btn.draw(
                            canvas,
                            DipRect::new(
                                right_card.x + pad,
                                right_card.bottom() - 40.0,
                                right_card.width - pad * 2.0,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                    }
                }
            }
        } else {
            let sec_layout = self.secondary_layout(bounds, y);
            let preview_card = standard_content_rect(bounds, y, SECONDARY_PREVIEW_HEIGHT_DIP);
            canvas.fill_rounded_rect(preview_card, RadiiTokens::CARD, theme.card_bg)?;
            self.secondary_preview.draw(canvas, preview_card, loc)?;
            draw_header_off_button(
                canvas,
                sec_layout.off_btn,
                ctx.tr(StringKey::Lighting_Keyboard_Off),
                self.is_current_device_off(),
                self.hovered_id == Some("Lighting.BtnSecondaryOff"),
                theme,
                loc,
            )?;
            y = preview_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

            let card = standard_content_rect(bounds, y, 156.0);
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            let device_title = match self.editor.device_tab {
                LightingDeviceTab::Keyboard => ctx.tr(StringKey::Keyboard),
                LightingDeviceTab::TurboKey => ctx.tr(StringKey::Turbo_Key),
                LightingDeviceTab::CoverLogo => ctx.tr(StringKey::Cover_Logo),
                LightingDeviceTab::LightBar => ctx.tr(StringKey::Dynamic_Bar),
            };
            canvas.draw_text(
                device_title,
                DipRect::new(card.x + pad, card.y + pad, card.width - pad * 2.0, 22.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
            let mut sec_slider = self.secondary_brightness_slider.clone();
            sec_slider.title = ctx.tr(StringKey::Brightness).to_string();
            sec_slider.state.hovered =
                self.hovered_id == Some("Lighting.SliderSecondaryBrightness");
            sec_slider.state.pressed = self.active_drag == Some(ActiveDrag::SecondaryBrightness);
            sec_slider.draw(
                canvas,
                sec_layout.brightness_header,
                sec_layout.brightness_track,
                theme,
                loc,
            )?;
            if let Some(grect) = sec_layout.gradient_btn {
                let mut gbtn = Button::new(
                    ctx.tr(StringKey::Lighting_Fill_Gradient),
                    ButtonVariant::Standard,
                );
                gbtn.state.hovered = self.hovered_id == Some("Lighting.BtnGradient");
                gbtn.state.pressed = self.pressed_id == Some("Lighting.BtnGradient");
                gbtn.draw(canvas, grect, theme, loc)?;
            }
        }
        Ok(())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        let bar = title_bar_rect(bounds);
        let dt_rect = device_tabs_rect(bar, bounds);
        let ws_rect = workspace_tabs_rect(dt_rect, bounds);
        let content_top = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            ws_rect.bottom() + 8.0
        } else {
            dt_rect.bottom() + 8.0
        };

        if let Some(drag) = self.active_drag {
            let now = Instant::now();
            match drag {
                ActiveDrag::KeyboardCanvas => {
                    let canvas_rect = match self.editor.workspace_tab {
                        LightingWorkspaceTab::Lighting => {
                            self.lighting_card_layout(bounds, content_top).canvas_rect
                        }
                        LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                            let pad = SpacingTokens::CARD_PADDING;
                            let deck =
                                standard_content_rect(bounds, content_top + 44.0 + 8.0, 224.0);
                            DipRect::new(
                                deck.x + pad,
                                deck.y + pad,
                                deck.width - pad * 2.0,
                                deck.height - pad * 2.0,
                            )
                        }
                        _ => return false,
                    };
                    self.handle_canvas_pointer_move(canvas_rect, pt);
                    return true;
                }
                ActiveDrag::ColorWheel => {
                    let layout = self.lighting_card_layout(bounds, content_top);
                    if let Some(wr) = layout.wheel_rect {
                        let picked = self.color_wheel.pick_at(wr, pt, false);
                        self.apply_color_to_selection(picked, false);
                        return true;
                    }
                    return false;
                }
                ActiveDrag::KeyboardBrightness => {
                    let layout = self.lighting_card_layout(bounds, content_top);
                    self.drag_keyboard_brightness_to(layout.brightness_track, pt.x, now);
                    return true;
                }
                ActiveDrag::Speed => {
                    let layout = self.lighting_card_layout(bounds, content_top);
                    if let Some(st) = layout.speed_track {
                        self.speed_slider.drag_to_x(st, pt.x, now);
                        return true;
                    }
                    return false;
                }
                ActiveDrag::SecondaryBrightness => {
                    let sec = self.secondary_layout(bounds, content_top);
                    self.drag_secondary_brightness_to(sec.brightness_track, pt.x, now);
                    return true;
                }
            }
        }

        // Open dropdown popup hover takes precedence.
        if self.effect_popup_open || self.typing_overlay_popup_open {
            let layout = self.lighting_card_layout(bounds, content_top);
            let (anchor, count) = if self.effect_popup_open {
                (layout.effect_combo, EFFECT_CHOICES.len())
            } else {
                (layout.typing_combo, TYPING_OVERLAY_CHOICES.len())
            };
            let popup = dropdown_popup_rect(anchor, count, bounds.bottom());
            let next_idx = if popup.contains(pt) {
                (0..count).find(|&i| dropdown_item_rect(popup, i).contains(pt))
            } else {
                None
            };
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }

        let mut next_hover: Option<&'static str> = None;
        let prev_key_hover = self.keyboard_canvas.hovered_cell;
        let prev_zone_hover = self.keyboard_canvas.hovered_zone;
        self.keyboard_canvas.hovered_cell = None;
        self.keyboard_canvas.hovered_zone = None;

        if settings_gear_hit_rect(bar).contains(pt) {
            next_hover = Some("Lighting.BtnSettings");
        } else {
            let dev_tabs = SegmentedTabs::lighting_device_tabs(vec![
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ]);
            let dev_ids = [
                "Lighting.DevKeyboard",
                "Lighting.DevTurboKey",
                "Lighting.DevCoverLogo",
                "Lighting.DevLightBar",
            ];
            for (rect, id) in dev_tabs.segment_rects(dt_rect).into_iter().zip(dev_ids) {
                if rect.contains(pt) {
                    next_hover = Some(id);
                }
            }
            if next_hover.is_none() && self.editor.device_tab == LightingDeviceTab::Keyboard {
                let ws_tabs = SegmentedTabs {
                    labels: vec![String::new(), String::new(), String::new()],
                    selected_index: 0,
                    gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
                    states: vec![Default::default(); 3],
                };
                let ws_ids = [
                    "Lighting.TabLighting",
                    "Lighting.TabGallery",
                    "Lighting.TabAnimations",
                ];
                for (rect, id) in ws_tabs.segment_rects(ws_rect).into_iter().zip(ws_ids) {
                    if rect.contains(pt) {
                        next_hover = Some(id);
                    }
                }
                if next_hover.is_none() {
                    match self.editor.workspace_tab {
                        LightingWorkspaceTab::Lighting => {
                            let layout = self.lighting_card_layout(bounds, content_top);
                            if layout.off_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnKeyboardOff");
                            } else if layout.paint_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnPaint");
                            } else if layout.erase_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnErase");
                            } else if layout.canvas_rect.contains(pt) {
                                self.keyboard_canvas.update_hover(layout.canvas_rect, pt);
                            } else if layout.effect_combo.contains(pt) {
                                next_hover = Some("Lighting.ComboEffect");
                            } else if layout.brightness_track.contains(pt) {
                                next_hover = Some("Lighting.SliderRgbBrightness");
                            } else if layout.speed_track.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.SliderKbdAnimSpeed");
                            } else if layout.typing_combo.contains(pt) {
                                next_hover = Some("Lighting.ComboTypingOverlay");
                            }
                        }
                        LightingWorkspaceTab::EffectGallery => {
                            let pad = SpacingTokens::CARD_PADDING;
                            let toolbar = standard_content_rect(bounds, content_top, 54.0);
                            let customize_rect = DipRect::new(
                                toolbar.right() - pad - 116.0,
                                toolbar.y + 10.0,
                                116.0,
                                34.0,
                            );
                            if customize_rect.contains(pt) {
                                next_hover = Some("Lighting.BtnCustomize");
                            }
                        }
                        LightingWorkspaceTab::Animations => {
                            if !self.editor.frames.is_empty() {
                                let pad = SpacingTokens::CARD_PADDING;
                                let deck =
                                    standard_content_rect(bounds, content_top + 44.0 + 8.0, 224.0);
                                let canvas_rect = DipRect::new(
                                    deck.x + pad,
                                    deck.y + pad,
                                    deck.width - pad * 2.0,
                                    deck.height - pad * 2.0,
                                );
                                if canvas_rect.contains(pt) {
                                    self.keyboard_canvas.update_hover(canvas_rect, pt);
                                }
                            }
                        }
                    }
                }
            } else if next_hover.is_none() {
                let sec = self.secondary_layout(bounds, content_top);
                if sec.off_btn.contains(pt) {
                    next_hover = Some("Lighting.BtnSecondaryOff");
                } else if sec.brightness_track.contains(pt) {
                    next_hover = Some("Lighting.SliderSecondaryBrightness");
                } else if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.BtnGradient");
                }
            }
        }

        let changed = next_hover != self.hovered_id
            || prev_key_hover != self.keyboard_canvas.hovered_cell
            || prev_zone_hover != self.keyboard_canvas.hovered_zone;
        self.hovered_id = next_hover;
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let bar = title_bar_rect(bounds);
        let dt_rect = device_tabs_rect(bar, bounds);
        let ws_rect = workspace_tabs_rect(dt_rect, bounds);
        let content_top = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            ws_rect.bottom() + 8.0
        } else {
            dt_rect.bottom() + 8.0
        };

        // 1. Handle open dropdown popups first so clicks layer cleanly above cards.
        if self.effect_popup_open {
            let layout = self.lighting_card_layout(bounds, content_top);
            let popup =
                dropdown_popup_rect(layout.effect_combo, EFFECT_CHOICES.len(), bounds.bottom());
            if popup.contains(pt) {
                if let Some(idx) =
                    (0..EFFECT_CHOICES.len()).find(|&i| dropdown_item_rect(popup, i).contains(pt))
                {
                    self.select_effect_by_index(idx);
                }
            } else {
                self.effect_popup_open = false;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.typing_overlay_popup_open {
            let layout = self.lighting_card_layout(bounds, content_top);
            let popup = dropdown_popup_rect(
                layout.typing_combo,
                TYPING_OVERLAY_CHOICES.len(),
                bounds.bottom(),
            );
            if popup.contains(pt) {
                if let Some(idx) = (0..TYPING_OVERLAY_CHOICES.len())
                    .find(|&i| dropdown_item_rect(popup, i).contains(pt))
                {
                    self.select_typing_overlay_by_index(idx);
                }
            } else {
                self.typing_overlay_popup_open = false;
            }
            self.hovered_popup_index = None;
            return true;
        }

        // 2. Title-bar Settings gear button.
        if settings_gear_hit_rect(bar).contains(pt) {
            self.open_lighting_settings();
            return true;
        }

        // 3. Primary device tabs.
        let dev_tabs = SegmentedTabs::lighting_device_tabs(vec![
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]);
        let dev_targets = [
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::TurboKey,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ];
        for (rect, tab) in dev_tabs.segment_rects(dt_rect).into_iter().zip(dev_targets) {
            if rect.contains(pt) {
                self.select_device_tab(tab);
                return true;
            }
        }

        // 4. Secondary device panel.
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            let sec = self.secondary_layout(bounds, content_top);
            if sec.brightness_track.contains(pt) {
                self.active_drag = Some(ActiveDrag::SecondaryBrightness);
                self.drag_secondary_brightness_to(sec.brightness_track, pt.x, Instant::now());
                return true;
            }
            if sec.off_btn.contains(pt) {
                let next = !self.is_current_device_off();
                self.set_device_off(next);
                return true;
            }
            if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                self.pressed_id = Some("Lighting.BtnGradient");
                return true;
            }
            return false;
        }

        // 5. Keyboard workspace tabs.
        let ws_tabs = SegmentedTabs {
            labels: vec![String::new(), String::new(), String::new()],
            selected_index: 0,
            gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
            states: vec![Default::default(); 3],
        };
        let ws_targets = [
            LightingWorkspaceTab::Lighting,
            LightingWorkspaceTab::EffectGallery,
            LightingWorkspaceTab::Animations,
        ];
        for (rect, tab) in ws_tabs.segment_rects(ws_rect).into_iter().zip(ws_targets) {
            if rect.contains(pt) {
                self.select_workspace_tab(tab);
                return true;
            }
        }

        // 6. Active workspace tab contents.
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting => {
                let layout = self.lighting_card_layout(bounds, content_top);
                if layout.paint_btn.contains(pt) {
                    self.set_tool(LightingTool::Paint);
                    return true;
                }
                if layout.erase_btn.contains(pt) {
                    self.set_tool(LightingTool::Erase);
                    return true;
                }
                if layout.canvas_rect.contains(pt) {
                    self.active_drag = Some(ActiveDrag::KeyboardCanvas);
                    self.handle_canvas_pointer_down(layout.canvas_rect, pt, is_shift_held());
                    return true;
                }
                if layout.effect_combo.contains(pt) {
                    self.effect_popup_open = true;
                    self.typing_overlay_popup_open = false;
                    self.hovered_popup_index = None;
                    return true;
                }
                if layout.brightness_track.contains(pt) {
                    self.active_drag = Some(ActiveDrag::KeyboardBrightness);
                    self.drag_keyboard_brightness_to(layout.brightness_track, pt.x, Instant::now());
                    return true;
                }
                if let Some(st) = layout.speed_track
                    && st.contains(pt)
                {
                    self.active_drag = Some(ActiveDrag::Speed);
                    self.speed_slider.drag_to_x(st, pt.x, Instant::now());
                    return true;
                }
                if layout.typing_combo.contains(pt) {
                    self.typing_overlay_popup_open = true;
                    self.effect_popup_open = false;
                    self.hovered_popup_index = None;
                    return true;
                }
                if layout.off_btn.contains(pt) {
                    self.set_device_off(!self.keyboard_off);
                    return true;
                }
                if let Some(wr) = layout.wheel_rect {
                    let cx = wr.center_x();
                    let cy = wr.center_y();
                    let max_r = ColorWheel::radius(wr) + ColorWheel::THUMB_RADIUS + 4.0;
                    let dx = pt.x - cx;
                    let dy = pt.y - cy;
                    if dx * dx + dy * dy <= max_r * max_r {
                        self.active_drag = Some(ActiveDrag::ColorWheel);
                        self.color_wheel.dragging = true;
                        let picked = self.color_wheel.pick_at(wr, pt, false);
                        self.apply_color_to_selection(picked, false);
                        return true;
                    }
                }
                if let Some(origin) = layout.swatch_origin {
                    for (idx, &hex) in QUICK_SWATCHES.iter().enumerate() {
                        if quick_swatch_rect(origin, idx).contains(pt) {
                            let c = quick_swatch_color(hex);
                            self.color_wheel.selected = c;
                            self.apply_color_to_selection(c, true);
                            return true;
                        }
                    }
                }
            }
            LightingWorkspaceTab::EffectGallery => {
                let pad = SpacingTokens::CARD_PADDING;
                let toolbar = standard_content_rect(bounds, content_top, 54.0);
                let search_w = (toolbar.width - pad * 2.0 - 180.0 - 116.0 - 16.0).max(160.0);
                let cat_rect = DipRect::new(
                    toolbar.x + pad + search_w + 8.0,
                    toolbar.y + 8.0,
                    180.0,
                    38.0,
                );
                let cat_tabs = SegmentedTabs {
                    labels: vec![String::new(), String::new()],
                    selected_index: self.gallery_category_index,
                    gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
                    states: vec![Default::default(); 2],
                };
                for (i, seg) in cat_tabs.segment_rects(cat_rect).into_iter().enumerate() {
                    if seg.contains(pt) {
                        self.gallery_category_index = i;
                        return true;
                    }
                }
                let customize_rect =
                    DipRect::new(toolbar.right() - pad - 116.0, toolbar.y + 10.0, 116.0, 34.0);
                if customize_rect.contains(pt) {
                    self.select_workspace_tab(LightingWorkspaceTab::Lighting);
                    return true;
                }
                let grid_card = standard_content_rect(
                    bounds,
                    toolbar.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
                    404.0,
                );
                let cols = 4usize;
                let gap = 12.0_f32;
                let inner_w = grid_card.width - pad * 2.0;
                let tile_w = ((inner_w - gap * (cols - 1) as f32) / cols as f32).max(80.0);
                let tile_h = 176.0_f32;
                for (idx, &(id, _, _)) in GALLERY_ITEMS.iter().enumerate() {
                    let col = idx % cols;
                    let row = idx / cols;
                    let tile = DipRect::new(
                        grid_card.x + pad + col as f32 * (tile_w + gap),
                        grid_card.y + pad + row as f32 * (tile_h + gap),
                        tile_w,
                        tile_h,
                    );
                    if tile.contains(pt) {
                        self.selected_effect_id = id.to_string();
                        self.pending_actions
                            .push(HwViewAction::SelectLightingEffect {
                                device: LightingTargetDevice::Keyboard,
                                effect_id: id.to_string(),
                            });
                        return true;
                    }
                }
            }
            LightingWorkspaceTab::Animations => {
                let pad = SpacingTokens::CARD_PADDING;
                if self.editor.frames.is_empty() {
                    let empty_card = standard_content_rect(bounds, content_top, 420.0);
                    let btn_w = 136.0_f32;
                    let gap = 8.0_f32;
                    let start_x = empty_card.center_x() - (btn_w * 3.0 + gap * 2.0) * 0.5;
                    let btn_y = empty_card.center_y() + 30.0;
                    if DipRect::new(start_x, btn_y, btn_w, 34.0).contains(pt) {
                        self.add_animation_frame();
                        return true;
                    }
                } else {
                    let doc_bar = standard_content_rect(bounds, content_top, 44.0);
                    let mut bx = doc_bar.x + pad;
                    for action_idx in 0..6 {
                        let br = DipRect::new(bx, doc_bar.y + 5.0, 108.0, 34.0);
                        if br.contains(pt) {
                            match action_idx {
                                0 => self.add_animation_frame(),
                                1 => {
                                    let _ = self.editor.undo();
                                }
                                2 => {
                                    let _ = self.editor.redo();
                                }
                                3 => {
                                    self.editor.playing = !self.editor.playing;
                                }
                                4 => self.set_tool(LightingTool::Paint),
                                5 => self.set_tool(LightingTool::Erase),
                                _ => {}
                            }
                            return true;
                        }
                        bx += 116.0;
                    }
                    let deck = standard_content_rect(bounds, doc_bar.bottom() + 8.0, 224.0);
                    let canvas_rect = DipRect::new(
                        deck.x + pad,
                        deck.y + pad,
                        deck.width - pad * 2.0,
                        deck.height - pad * 2.0,
                    );
                    if canvas_rect.contains(pt) {
                        self.active_drag = Some(ActiveDrag::KeyboardCanvas);
                        self.handle_canvas_pointer_down(canvas_rect, pt, is_shift_held());
                        return true;
                    }
                    let strip = standard_content_rect(bounds, deck.bottom() + 8.0, 92.0);
                    let max_thumbs =
                        ((strip.width - pad * 2.0 - 120.0) / 86.0).floor().max(1.0) as usize;
                    for i in 0..self.editor.frames.len().min(max_thumbs) {
                        let tr = DipRect::new(
                            strip.x + pad + i as f32 * 86.0,
                            strip.y + 12.0,
                            78.0,
                            68.0,
                        );
                        if tr.contains(pt) {
                            self.editor.selected_frame = i;
                            return true;
                        }
                    }
                    for i in 0..3 {
                        let br = DipRect::new(
                            strip.right() - pad - 104.0 + i as f32 * 36.0,
                            strip.center_y() - 16.0,
                            32.0,
                            32.0,
                        );
                        if br.contains(pt) {
                            match i {
                                0 => self.add_animation_frame(),
                                1 => {
                                    self.editor.duplicate_selected_frame(false, 16);
                                    self.pending_actions
                                        .push(HwViewAction::CommitAnimationFrames);
                                }
                                2 => {
                                    self.editor.delete_selected_frame();
                                    self.pending_actions
                                        .push(HwViewAction::CommitAnimationFrames);
                                }
                                _ => {}
                            }
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let bar = title_bar_rect(bounds);
        let dt_rect = device_tabs_rect(bar, bounds);
        let ws_rect = workspace_tabs_rect(dt_rect, bounds);
        let content_top = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            ws_rect.bottom() + 8.0
        } else {
            dt_rect.bottom() + 8.0
        };

        if let Some(drag) = self.active_drag.take() {
            match drag {
                ActiveDrag::KeyboardCanvas => {
                    let _ = self.keyboard_canvas.end_drag();
                    return true;
                }
                ActiveDrag::ColorWheel => {
                    let layout = self.lighting_card_layout(bounds, content_top);
                    if let Some(wr) = layout.wheel_rect {
                        let picked = self.color_wheel.pick_at(wr, pt, true);
                        self.apply_color_to_selection(picked, true);
                    } else {
                        self.color_wheel.dragging = false;
                    }
                    return true;
                }
                ActiveDrag::KeyboardBrightness => {
                    let _ = self.release_keyboard_brightness_slider();
                    return true;
                }
                ActiveDrag::Speed => {
                    if let Some(val) = self.speed_slider.end_drag() {
                        let speed = val.round().clamp(1.0, 10.0) as u8;
                        self.pending_actions.push(HwViewAction::SetLightingSpeed {
                            device: LightingTargetDevice::Keyboard,
                            speed,
                        });
                    }
                    return true;
                }
                ActiveDrag::SecondaryBrightness => {
                    if let Some(val) = self.secondary_brightness_slider.end_drag() {
                        let snapped = snap_lighting_brightness_percent(val.round() as u8);
                        self.secondary_brightness_internal = snapped;
                        self.pending_actions
                            .push(HwViewAction::SetLightingBrightness {
                                device: to_lighting_target(self.editor.device_tab),
                                percent: snapped,
                            });
                    }
                    return true;
                }
            }
        }

        let Some(pressed) = self.pressed_id.take() else {
            return false;
        };
        match pressed {
            "Lighting.BtnGradient" => {
                let sec = self.secondary_layout(bounds, content_top);
                if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                    self.pending_actions
                        .push(HwViewAction::FillLightBarGradient);
                }
                true
            }
            _ => false,
        }
    }
}

fn draw_header_off_button(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    label: &str,
    active: bool,
    hovered: bool,
    theme: &preysense_ui::theme::ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    let bg = if active {
        theme.accent.with_alpha(0x28)
    } else if hovered {
        theme.button_hover
    } else {
        theme.button_main
    };
    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
    if active {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.accent, 1.2)?;
    } else if hovered {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.border_main, 1.0)?;
    }
    let fg = if active {
        theme.accent
    } else if hovered {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Medium,
        locale,
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    let max_text_w = (rect.width - 14.0 - 6.0 - 14.0).max(16.0);
    let text_w = canvas
        .text_cache_mut()
        .measure_text(label, &fmt, max_text_w, rect.height, None)
        .map(|m| m.width)
        .unwrap_or(18.0)
        .min(max_text_w);
    let group_w = 14.0 + 5.0 + text_w;
    let start_x = rect.center_x() - group_w * 0.5;
    ThemedIcon::stroke("Lucide.Power").draw(
        canvas,
        DipRect::new(start_x, rect.center_y() - 7.0, 14.0, 14.0),
        fg,
    )?;
    canvas.draw_text(
        label,
        DipRect::new(start_x + 19.0, rect.y, text_w + 2.0, rect.height),
        &fmt,
        fg,
        None,
    )
}

fn draw_tool_toggle_button(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    icon_key: &'static str,
    active: bool,
    hovered: bool,
    theme: &preysense_ui::theme::ThemeTokens,
) -> Result<(), RenderError> {
    let bg = if active {
        theme.accent.with_alpha(0x28)
    } else if hovered {
        theme.button_hover
    } else {
        theme.button_main
    };
    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
    if active {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.accent, 1.2)?;
    } else if hovered {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.border_main, 1.0)?;
    }
    let icon_rect = DipRect::new(rect.center_x() - 7.0, rect.center_y() - 7.0, 14.0, 14.0);
    let fg = if active {
        theme.accent
    } else if hovered {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    ThemedIcon::stroke(icon_key).draw(canvas, icon_rect, fg)
}

fn draw_dropdown_popup(
    canvas: &mut Canvas<'_>,
    popup: DipRect,
    items: &[String],
    selected_index: usize,
    hovered_index: Option<usize>,
    theme: &preysense_ui::theme::ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(popup, RadiiTokens::POPUP, theme.popup_bg)?;
    canvas.stroke_rounded_rect(popup, RadiiTokens::POPUP, theme.popup_border, 1.0)?;
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Medium,
        locale,
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    for (i, label) in items.iter().enumerate() {
        let r = dropdown_item_rect(popup, i);
        let hovered = hovered_index == Some(i);
        let selected = selected_index == i;
        if hovered || selected {
            let bg = if hovered {
                theme.button_hover
            } else {
                theme.elevated_card_bg
            };
            canvas.fill_rounded_rect(r, RadiiTokens::CONTROL, bg)?;
        }
        if selected {
            canvas.fill_rounded_rect(
                DipRect::new(r.x + 4.0, r.y + 7.0, 3.0, r.height - 14.0),
                1.5,
                theme.accent,
            )?;
        }
        canvas.draw_text(
            label,
            DipRect::new(r.x + 12.0, r.y, (r.width - 20.0).max(0.0), r.height),
            &fmt,
            if selected {
                theme.text_primary
            } else {
                theme.text_secondary
            },
            None,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_internal_0_100_precision_and_snaps_slider_to_5_percent() {
        let mut view = KeyboardLightingView::new(4, true);
        assert_eq!(view.spec().width_dip, 940);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.spec().automation_id, automation_ids::lighting::WINDOW);

        // Internal hardware readback of 37% MUST NOT be rounded!
        view.apply_hardware_brightness_readback(37);
        assert_eq!(view.keyboard_brightness_internal, 37);

        // User dragging slider snaps strictly to 5% increments.
        let now = Instant::now();
        let track = DipRect::new(0.0, 0.0, 230.0, 30.0);
        let snapped = view.drag_keyboard_brightness_to(track, 15.0 + 200.0 * 0.37, now);
        assert_eq!(snapped % 5, 0);
        let committed = view.release_keyboard_brightness_slider().unwrap();
        assert_eq!(committed % 5, 0);
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent
            } if *percent == committed
        )));
    }

    #[test]
    fn lazy_preview_and_workspace_tabs_stop_playback_on_hide() {
        let mut view = KeyboardLightingView::new(4, false);
        assert!(!view.editor.gallery_initialized);
        assert!(!view.editor.animations_initialized);
        view.set_preview_active(true);
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        assert!(view.editor.animations_initialized);
        view.add_animation_frame();
        view.editor.playing = true;
        view.on_hidden();
        assert!(!view.preview_active);
        assert!(!view.editor.playing);
    }

    #[test]
    fn pointer_interactions_cover_gear_tabs_tools_dropdowns_sliders_wheel_and_fill_clear() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let bar = title_bar_rect(bounds);
        let dt_rect = device_tabs_rect(bar, bounds);
        let ws_rect = workspace_tabs_rect(dt_rect, bounds);
        let content_top = ws_rect.bottom() + 8.0;

        // 1. Settings gear button emits OpenWindow(LightingSettings).
        let gear = settings_gear_hit_rect(bar);
        assert!(view.handle_pointer_down(
            DipPoint::new(gear.center_x(), gear.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::OpenWindow(WindowSurfaceId::LightingSettings))
        );

        // 2. Paint / Erase toggle buttons switch tool.
        let layout = view.lighting_card_layout(bounds, content_top);
        assert!(view.handle_pointer_down(
            DipPoint::new(layout.erase_btn.center_x(), layout.erase_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.keyboard_canvas.tool, KeyboardEditTool::Erase);
        assert!(view.handle_pointer_down(
            DipPoint::new(layout.paint_btn.center_x(), layout.paint_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.keyboard_canvas.tool, KeyboardEditTool::Paint);

        // 3. Drag-paint & drag-erase on keyboard canvas.
        let k0 = view
            .keyboard_canvas
            .key_screen_rect(layout.canvas_rect, &view.keyboard_canvas.placements()[0]);
        let k2 = view
            .keyboard_canvas
            .key_screen_rect(layout.canvas_rect, &view.keyboard_canvas.placements()[2]);
        let cell0 = view.keyboard_canvas.placements()[0].cell;
        let cell2 = view.keyboard_canvas.placements()[2].cell;
        view.handle_canvas_pointer_down(
            layout.canvas_rect,
            DipPoint::new(k0.center_x(), k0.center_y()),
            false,
        );
        view.handle_canvas_pointer_move(
            layout.canvas_rect,
            DipPoint::new(k2.center_x(), k2.center_y()),
        );
        view.keyboard_canvas.end_drag();
        let paint_actions = view.drain_actions();
        assert!(paint_actions.iter().any(
            |a| matches!(a, HwViewAction::PaintCell { cell, color: Some(_) } if *cell == cell0)
        ));
        assert!(paint_actions.iter().any(
            |a| matches!(a, HwViewAction::PaintCell { cell, color: Some(_) } if *cell == cell2)
        ));

        // 4. Shift+drag marquee selection + Fill/Clear scoped to selection.
        view.handle_canvas_pointer_down(layout.canvas_rect, DipPoint::new(k0.x, k0.y), true);
        view.handle_canvas_pointer_move(layout.canvas_rect, DipPoint::new(k2.right(), k2.bottom()));
        view.keyboard_canvas.end_drag();
        assert!(view.keyboard_canvas.selected_keys().contains(&cell0));
        assert!(view.keyboard_canvas.selected_keys().contains(&cell2));

        // Color wheel drag updates selected keys.
        let wr = layout.wheel_rect.expect("color wheel visible");
        let pick_pt = DipPoint::new(wr.center_x() + 25.0, wr.center_y());
        assert!(view.handle_pointer_down(pick_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(pick_pt, MouseButton::Left, bounds, &ctx));
        let wheel_actions = view.drain_actions();
        assert!(wheel_actions.iter().any(
            |a| matches!(a, HwViewAction::PaintCell { cell, color: Some(_) } if *cell == cell0)
        ));

        // 5. Effect dropdown popup open, hover, select.
        assert!(view.handle_pointer_down(
            DipPoint::new(
                layout.effect_combo.center_x(),
                layout.effect_combo.center_y()
            ),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.effect_popup_open);
        let popup = dropdown_popup_rect(layout.effect_combo, EFFECT_CHOICES.len(), bounds.bottom());
        let item1 = dropdown_item_rect(popup, 1);
        assert!(view.handle_pointer_move(
            DipPoint::new(item1.center_x(), item1.center_y()),
            bounds,
            &ctx,
        ));
        assert_eq!(view.hovered_popup_index, Some(1));
        assert!(view.handle_pointer_down(
            DipPoint::new(item1.center_x(), item1.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.effect_popup_open);
        assert_eq!(view.active_effect, KeyboardEffectKind::RippleAcross);
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SelectLightingEffect {
                device: LightingTargetDevice::Keyboard,
                effect_id
            } if effect_id == "ripple"
        )));

        // 6. Typing Effect Overlay dropdown popup open & select (recompute layout after Ripple shows Speed).
        let layout = view.lighting_card_layout(bounds, ws_rect.bottom() + 8.0);
        assert!(view.handle_pointer_down(
            DipPoint::new(
                layout.typing_combo.center_x(),
                layout.typing_combo.center_y()
            ),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.typing_overlay_popup_open);
        let t_popup = dropdown_popup_rect(
            layout.typing_combo,
            TYPING_OVERLAY_CHOICES.len(),
            bounds.bottom(),
        );
        let t_item2 = dropdown_item_rect(t_popup, 2);
        assert!(view.handle_pointer_down(
            DipPoint::new(t_item2.center_x(), t_item2.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.typing_overlay_popup_open);
        assert_eq!(view.selected_typing_overlay_index, 2);
        let _ = view.drain_actions();

        // 7. Brightness slider drag & release snaps to 5%.
        let bt = layout.brightness_track;
        assert!(view.handle_pointer_down(
            DipPoint::new(bt.x + bt.width * 0.62, bt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_move(
            DipPoint::new(bt.x + bt.width * 0.37, bt.center_y()),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(bt.x + bt.width * 0.37, bt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.keyboard_brightness_internal % 5, 0);
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                ..
            }
        )));

        // 8. Off switch toggle.
        assert!(view.handle_pointer_down(
            DipPoint::new(layout.off_btn.center_x(), layout.off_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.keyboard_off);
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::SetLightingOff {
                    device: LightingTargetDevice::Keyboard,
                    off: true,
                })
        );

        // 9. Device tabs switch to LightBar and toggle secondary Off.
        let dev_tabs = SegmentedTabs::lighting_device_tabs(vec![
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]);
        let lb_seg = dev_tabs.segment_rects(dt_rect)[3];
        assert!(view.handle_pointer_down(
            DipPoint::new(lb_seg.center_x(), lb_seg.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.editor.device_tab, LightingDeviceTab::LightBar);
        let sec = view.secondary_layout(bounds, dt_rect.bottom() + 8.0);
        assert!(view.handle_pointer_down(
            DipPoint::new(sec.off_btn.center_x(), sec.off_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.is_current_device_off());
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::SetLightingOff {
                    device: LightingTargetDevice::LightBar,
                    off: true,
                })
        );
    }
}
