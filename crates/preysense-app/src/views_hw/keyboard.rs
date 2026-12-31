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

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Instant;

use preysense_contracts::LightingRgb;
use preysense_i18n::{Locale, StringKey};
use preysense_lighting::effects::{
    EffectCategory, EffectRegistry, EffectSettings, KeyShift, Rgb,
    ShiftDirection as LightingShiftDirection,
};
use preysense_lighting::layouts::{FRAME_CELL_COUNT, KeyMap, PhysicalLayout};
use preysense_lighting::profiles::{
    CustomSwatches, create_bundled_animation, normalize_lighting_display_name,
};
use preysense_ui::controls::{
    Button, ButtonVariant, ColorSwatch, ColorSwatchPicker, ColorWheel, InteractionState,
    KeyboardEditTool, RectangularSwitch, RgbKeyboardCanvas, ScrollViewState, SearchBox,
    SegmentedTabs, SettingDropdownRow, SettingSliderRow, SettingSwitchRow, TextBox, ThemedIcon,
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
use crate::lighting_device_state::{
    EffectColorCapabilities, KeyboardEffectKind, SECONDARY_MODE_FOLLOW_VALUE, SecondaryDeviceKind,
    SecondaryLightingModeKind, SecondaryLightingModeOption, discovered_secondary_modes,
    discovered_secondary_modes_for, effect_color_capabilities, keyboard_controls_visibility,
    secondary_controls_visibility,
};
use crate::lighting_editor_state::{
    AnimationFrameState, LightingDeviceTab, LightingEditorState, LightingTool, LightingWorkspaceTab,
};
use crate::window_specs::{WindowSurfaceId, spec_for};

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice,
    dip_rect_to_screen_px, draw_localized_title_bar, finish_uia_root, is_ctrl_held,
    is_shift_held, push_close_button_uia, push_uia_node, standard_content_rect,
};
use super::effect_thumbnail::{
    DEFAULT_THUMBNAIL_HEIGHT_DIP, EffectThumbnail, ThumbnailTopology, draw_mini_keyboard_cells,
};
use super::secondary_device_preview::{
    SECONDARY_PREVIEW_HEIGHT_DIP, SecondaryDevicePreview, SecondaryDevicePreviewKind,
    SecondaryPreviewEffectKind,
};

const DROPDOWN_ITEM_HEIGHT: f32 = 30.0;
const FRAME_MENU_ITEM_HEIGHT: f32 = 24.0;
const DROPDOWN_PAD: f32 = 4.0;
const HEADER_HEIGHT: f32 = 28.0;
const HEADER_TOOL_BTN_W: f32 = 30.0;
const HEADER_TOOL_BTN_H: f32 = 28.0;
const HEADER_OFF_BTN_W: f32 = HEADER_TOOL_BTN_W;
// Includes the music icon, gap, button padding and the longest localized label.
const DEMO_BEAT_WIDTH: f32 = 144.0;

const EFFECT_CHOICES: &[(&str, &str, KeyboardEffectKind)] = &[
    (
        "mode",
        "Mode",
        KeyboardEffectKind::HardwareNative {
            supports_color: false,
        },
    ),
    ("static", "Static Color", KeyboardEffectKind::StaticColor),
    ("ripple", "Ripple", KeyboardEffectKind::RippleAcross),
    ("zone_flash", "Zone Flash", KeyboardEffectKind::ZoneFlash),
    ("typing", "Typing", KeyboardEffectKind::TypingReactive),
    ("music", "Music", KeyboardEffectKind::MusicReactive),
];

const ANIM_DECK_PAD: f32 = 8.0;

fn build_typing_overlay_choices(zone_count: usize) -> Vec<(String, String)> {
    let mut out = vec![("none".to_string(), "Off".to_string())];
    for id in EffectRegistry::ids_for_zone_count(zone_count) {
        if let Some(fx) = EffectRegistry::create(id)
            && fx.works_as_overlay()
        {
            out.push((
                fx.id().to_string(),
                normalize_lighting_display_name(fx.name()),
            ));
        }
    }
    out
}

/// Keyboard animation speed slider level (1–10) to the stored 0–100 speed percent.
fn speed_level_to_percent(level: f64) -> u32 {
    let level = if level.is_finite() {
        level.round().clamp(1.0, 10.0)
    } else {
        5.0
    };
    level as u32 * 10
}

fn is_static_label(label: &str) -> bool {
    ["Static", "Static Color", "Custom Colors"]
        .iter()
        .any(|s| label.trim().eq_ignore_ascii_case(s))
}

const STATIC_PRESET_CHOICES: &[(&str, &str, Option<[u32; 4]>)] = &[
    ("Custom", "Custom", None),
    (
        "Predator",
        "Predator",
        Some([0x00AEC7, 0x00AEC7, 0x00AEC7, 0x00AEC7]),
    ),
    (
        "Stealth",
        "Stealth",
        Some([0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xFFFFFF]),
    ),
    (
        "Nord",
        "Nord",
        Some([0x88C0D0, 0x81A1C1, 0x5E81AC, 0xBF616A]),
    ),
    (
        "Gruvbox",
        "Gruvbox",
        Some([0xFB4934, 0xFE8019, 0xFABD2F, 0xB8BB26]),
    ),
    (
        "FireIce",
        "Fire & Ice",
        Some([0x00E5FF, 0x0077B6, 0xFFB703, 0xE71D36]),
    ),
    (
        "Synthwave",
        "Synthwave",
        Some([0xFF79C6, 0x9D4EDD, 0x36F9F6, 0xFEDE5D]),
    ),
    (
        "Sakura",
        "Sakura",
        Some([0xFF8FAB, 0xFFB3C6, 0xFFFFFF, 0xFB6F92]),
    ),
    (
        "Aurora",
        "Aurora",
        Some([0x00FFCC, 0x00B4D8, 0x5E60CE, 0x7209B7]),
    ),
];

/// Resolve the same palette for persistence that the keyboard preview displays.
pub(crate) fn static_preset_colors(tag: &str) -> Option<[Rgba; 4]> {
    STATIC_PRESET_CHOICES
        .iter()
        .find(|(id, _, _)| id.eq_ignore_ascii_case(tag))
        .and_then(|(_, _, colors)| *colors)
        .map(|colors| colors.map(quick_swatch_color))
}

const GALLERY_FILTER_ALL: &str = "__ALL__";
const GALLERY_FILTER_FAVORITES: &str = "__FAVORITES__";
const GALLERY_CHIP_HEIGHT: f32 = 32.0;
const GALLERY_PILL_GAP: f32 = 6.0;
const GALLERY_CUSTOMIZE_W: f32 = 152.0;
const GALLERY_TILE_GAP: f32 = 8.0;
const GALLERY_TILE_H: f32 = 136.0;
const GALLERY_THUMB_H: f32 = DEFAULT_THUMBNAIL_HEIGHT_DIP;
const GALLERY_MIN_TILE_W: f32 = 190.0;
const GALLERY_MAX_COLS: usize = 4;
const GALLERY_SCROLLBAR_GUTTER: f32 = 18.0;
const GALLERY_SCROLLBAR_WIDTH: f32 = 8.0;
const GALLERY_VIEWPORT_TARGET_H: f32 = GALLERY_TILE_H * 3.0 + GALLERY_TILE_GAP * 2.0;
const GALLERY_WHEEL_STEP_DIP: f32 = 56.0;
const GALLERY_OFFSCREEN_EVICT_SECS: f64 = 1.5;

const PREVIEW_WELL_BG: Rgba = Rgba::from_rgb(0x11, 0x13, 0x17);
const PREVIEW_WELL_BORDER: Rgba = Rgba::from_rgb(0x28, 0x2C, 0x34);
const PREVIEW_WELL_PAD: f32 = 10.0;
const SECONDARY_CARD_PAD: f32 = 8.0;
const SECONDARY_HEADER_H: f32 = HEADER_HEIGHT;
const SECONDARY_HEADER_GAP: f32 = 6.0;
const SECONDARY_PREVIEW_CARD_H: f32 = SECONDARY_CARD_PAD
    + SECONDARY_HEADER_H
    + SECONDARY_HEADER_GAP
    + PREVIEW_WELL_PAD * 2.0
    + SECONDARY_PREVIEW_HEIGHT_DIP
    + SECONDARY_CARD_PAD;

/// Category filter pill rendered in the Effect Gallery toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryCategoryPill {
    pub id: String,
    pub label_key: StringKey,
    pub fallback_label: String,
}

/// Real `EffectRegistry`-backed Effect Gallery tile state.
#[derive(Debug)]
struct GalleryEntry {
    id: String,
    name: String,
    category: String,
    uses_audio: bool,
    uses_keys: bool,
    is_hardware: bool,
    favorite: bool,
    thumbnail: EffectThumbnail,
}

#[derive(Debug, Clone)]
struct GalleryLayout {
    card: DipRect,
    search_rect: DipRect,
    customize_rect: DipRect,
    pills: Vec<(usize, DipRect)>,
    viewport: DipRect,
    scrollbar_track: DipRect,
    cols: usize,
    tile_w: f32,
    tile_h: f32,
    content_height: f32,
}

const NODE_LIGHTING_DEVICE_TABS: u64 = 0x3601;
const NODE_LIGHTING_WORKSPACE_TABS: u64 = 0x3602;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveDrag {
    KeyboardCanvas,
    ColorWheel,
    OverlayColorWheel,
    AnimColorWheel,
    KeyboardBrightness,
    AnimBrightness,
    Speed,
    SecondaryBrightness,
    SecondarySpeed,
    SecondaryWheel,
    GalleryScrollbar,
    AnimStripScrollbar,
    HexInput,
    OverlayHexInput,
    AnimHoldBox,
    AnimFadeBox,
    GallerySearch,
    GalleryAnimCustomMs,
}

#[derive(Debug, Clone, Copy)]
struct GalleryAnimMenuLayout {
    panel: DipRect,
    custom_box: DipRect,
    unit_rect: DipRect,
    apply_btn: DipRect,
}

#[derive(Debug)]
struct SecondaryDeviceState {
    color: Rgba,
    brightness: u8,
    speed: f64,
    speed_percent: u8,
    speed_level: f64,
    direction: u8,
    random_colors: bool,
    led_count: usize,
    is_neo: bool,
    is_base_logo: bool,
    continuous_bar: bool,
}

/// Direction for shifted frame duplication on the Animations tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Saved animation document managed in the Animations workspace tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationDocumentEntry {
    pub name: String,
    pub frames: Vec<AnimationFrameState>,
    pub music_sync_index: usize,
    pub typing_overlay_index: usize,
}

const ANIM_MUSIC_SYNC_CHOICES: &[(&str, StringKey)] = &[
    ("none", StringKey::Off),
    ("beat", StringKey::Lighting_Music_Beat),
    ("speed", StringKey::Lighting_Music_Speed),
    ("pulse", StringKey::Lighting_Music_Pulse),
];

const QUICK_SWATCHES: [u32; 10] = [
    0x00AEC7, 0xFF3B30, 0xFF9500, 0xFFD60A, 0x30D158, 0x0A84FF, 0x5E5CE6, 0xBF5AF2, 0xFF375F,
    0xFFFFFF,
];
const QUICK_SWATCH_SIZE: f32 = 22.0;
const QUICK_SWATCH_GAP: f32 = 6.0;
const QUICK_SWATCH_MAX_VISIBLE: usize = 11;

fn quick_swatch_color(rgb: u32) -> Rgba {
    Rgba::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn rgba_to_rgb_u32(c: Rgba) -> u32 {
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

fn swatch_cols_for_width(avail_w: f32) -> usize {
    let stride = QUICK_SWATCH_SIZE + QUICK_SWATCH_GAP;
    (((avail_w + QUICK_SWATCH_GAP) / stride).floor() as usize).clamp(4, 8)
}

fn swatch_slot_rect(origin: DipPoint, avail_w: f32, index: usize) -> DipRect {
    let cols = swatch_cols_for_width(avail_w);
    let col = index % cols;
    let row = index / cols;
    DipRect::new(
        origin.x + col as f32 * (QUICK_SWATCH_SIZE + QUICK_SWATCH_GAP),
        origin.y + row as f32 * (QUICK_SWATCH_SIZE + QUICK_SWATCH_GAP),
        QUICK_SWATCH_SIZE,
        QUICK_SWATCH_SIZE,
    )
}

#[derive(Debug, Clone)]
struct AnimationsLayout {
    doc_card: DipRect,
    doc_combo: DipRect,
    doc_new_btn: DipRect,
    doc_menu_btn: DipRect,
    empty_card: DipRect,
    empty_new_btn: DipRect,
    empty_import_btn: DipRect,
    deck_card: DipRect,
    paint_btn: DipRect,
    erase_btn: DipRect,
    undo_btn: DipRect,
    redo_btn: DipRect,
    play_btn: DipRect,
    canvas_rect: DipRect,
    strip_card: DipRect,
    strip_header_left: DipRect,
    strip_new_btn: DipRect,
    strip_copy_btn: DipRect,
    strip_paste_btn: DipRect,
    strip_del_btn: DipRect,
    strip_earlier_btn: DipRect,
    strip_later_btn: DipRect,
    strip_menu_btn: DipRect,
    strip_viewport: DipRect,
    strip_scrollbar_track: DipRect,
    strip_content_width: f32,
    strip_max_scroll: f32,
    thumb_rects: Vec<DipRect>,
    left_card: DipRect,
    hold_label: DipRect,
    hold_box: DipRect,
    fade_label: DipRect,
    fade_box: DipRect,
    music_row: DipRect,
    music_combo: DipRect,
    typing_row: DipRect,
    typing_combo: DipRect,
    combo_width: f32,
    right_card: DipRect,
    brush_wheel: DipRect,
    brush_preview: DipRect,
    brush_hex: DipRect,
    brush_swatch_origin: DipPoint,
    brush_swatch_width: f32,
    brush_bri_header: DipRect,
    brush_bri_track: DipRect,
}

#[derive(Debug, Clone, Copy)]
struct LightingCardLayout {
    deck: DipRect,
    header_row: DipRect,
    demo_beat_btn: Option<DipRect>,
    paint_btn: DipRect,
    erase_btn: DipRect,
    off_btn: DipRect,
    canvas_rect: DipRect,
    left_card: DipRect,
    right_card: Option<DipRect>,
    effect_row: DipRect,
    effect_combo: DipRect,
    preset_row: Option<DipRect>,
    preset_combo: Option<DipRect>,
    brightness_header: DipRect,
    brightness_track: DipRect,
    direction_row: Option<DipRect>,
    direction_combo: Option<DipRect>,
    speed_header: Option<DipRect>,
    speed_track: Option<DipRect>,
    typing_row: Option<DipRect>,
    typing_combo: Option<DipRect>,
    overlay_settings_btn: Option<DipRect>,
    overlay_settings_popup: Option<DipRect>,
    overlay_auto_row: Option<DipRect>,
    overlay_wheel_rect: Option<DipRect>,
    overlay_preview_rect: Option<DipRect>,
    overlay_hex_rect: Option<DipRect>,
    overlay_swatch_origin: Option<DipPoint>,
    overlay_swatch_width: f32,
    auto_color_row: Option<DipRect>,
    effect_slot_rects: [Option<DipRect>; 4],
    wheel_rect: Option<DipRect>,
    hex_rect: Option<DipRect>,
    swatch_origin: Option<DipPoint>,
    swatch_width: f32,
}

#[derive(Debug, Clone, Copy)]
struct SecondaryLayout {
    preview_card: DipRect,
    header_row: DipRect,
    off_btn: DipRect,
    preview_well: DipRect,
    preview_inner: DipRect,
    controls_card: DipRect,
    color_card: Option<DipRect>,
    mode_row: DipRect,
    mode_combo: DipRect,
    brightness_header: DipRect,
    brightness_track: DipRect,
    speed_header: Option<DipRect>,
    speed_track: Option<DipRect>,
    direction_row: Option<DipRect>,
    direction_combo: Option<DipRect>,
    random_colors_row: Option<DipRect>,
    sync_leds_row: Option<DipRect>,
    gradient_btn: Option<DipRect>,
    wheel: Option<DipRect>,
}

fn swatch_hex_rect(origin: DipPoint, width: f32) -> DipRect {
    DipRect::new(
        origin.x + 36.0,
        origin.y - 52.0,
        (width - 36.0).max(84.0),
        28.0,
    )
}

impl SecondaryLayout {
    fn swatch_area(&self) -> Option<(DipPoint, f32)> {
        let wheel = self.wheel?;
        let origin = DipPoint::new(wheel.right() + 20.0, wheel.center_y() + 1.0);
        Some((
            origin,
            self.color_card?.right() - SpacingTokens::CARD_PADDING - origin.x,
        ))
    }
}

fn device_tab_label(tab: LightingDeviceTab, ctx: &HwViewContext) -> &'static str {
    match tab {
        LightingDeviceTab::Keyboard => ctx.tr(StringKey::Keyboard),
        LightingDeviceTab::TurboKey => ctx.tr(StringKey::Turbo_Key),
        LightingDeviceTab::CoverLogo => ctx.tr(StringKey::Cover_Logo),
        LightingDeviceTab::LightBar => ctx.tr(StringKey::Dynamic_Bar),
    }
}

fn device_tab_id(tab: LightingDeviceTab) -> &'static str {
    match tab {
        LightingDeviceTab::Keyboard => "Lighting.DevKeyboard",
        LightingDeviceTab::TurboKey => "Lighting.DevTurboKey",
        LightingDeviceTab::CoverLogo => "Lighting.DevCoverLogo",
        LightingDeviceTab::LightBar => "Lighting.DevLightBar",
    }
}

fn direction_options_for_flags(flags: u32) -> Vec<(u8, StringKey)> {
    let mut out = Vec::new();
    if (flags & 2) != 0 {
        out.push((0, StringKey::Left));
        out.push((1, StringKey::Right));
    }
    if (flags & 4) != 0 {
        out.push((2, StringKey::Up));
        out.push((3, StringKey::Down));
    }
    if (flags & 8) != 0 {
        out.push((4, StringKey::Horizontal));
        out.push((5, StringKey::Vertical));
    }
    out
}

fn secondary_speed_to_percent(level: f64, min: i32, max: i32) -> u8 {
    if max > min {
        let ratio = ((level - f64::from(min)) / f64::from(max - min)).clamp(0.0, 1.0);
        (ratio * 100.0).round() as u8
    } else {
        50
    }
}

fn secondary_speed_from_percent(percent: u32, min: i32, max: i32) -> f64 {
    if max > min {
        f64::from(
            preysense_lighting::transports::LightingModeInfo::native_speed(
                percent.min(100) as i32,
                min,
                max,
            ),
        )
    } else {
        f64::from(min)
    }
}

fn secondary_speed_preview_multiplier(percent: u8) -> f64 {
    (f64::from(percent) / 50.0).clamp(0.25, 3.0)
}

fn category_string_key(category: &str) -> StringKey {
    match category {
        GALLERY_FILTER_ALL => StringKey::All,
        GALLERY_FILTER_FAVORITES => StringKey::Lighting_Favorites,
        EffectCategory::BASIC => StringKey::Lighting_Cat_Basic,
        EffectCategory::ANIMATED => StringKey::Lighting_Cat_Animated,
        EffectCategory::AMBIENT => StringKey::Lighting_Cat_Ambient,
        EffectCategory::PATTERNS => StringKey::Lighting_Cat_Patterns,
        EffectCategory::NATURE => StringKey::Lighting_Cat_Nature,
        EffectCategory::SPACE => StringKey::Lighting_Cat_Space,
        EffectCategory::RETRO => StringKey::Lighting_Cat_Retro,
        EffectCategory::SCI_FI => StringKey::Lighting_Cat_SciFi,
        EffectCategory::CELEBRATIONS => StringKey::Lighting_Cat_Celebrations,
        EffectCategory::HANDY => StringKey::Lighting_Cat_Handy,
        EffectCategory::MUSIC => StringKey::Lighting_Cat_Music,
        EffectCategory::SCREEN => StringKey::Lighting_Cat_Screen,
        EffectCategory::TYPING => StringKey::Lighting_Cat_Typing,
        EffectCategory::KEYBOARD => StringKey::Lighting_Cat_Keyboard,
        _ => StringKey::Lighting_Cat_Basic,
    }
}

fn describe_effect_tag(entry: &GalleryEntry, ctx: &HwViewContext) -> &'static str {
    if entry.uses_audio {
        ctx.tr(StringKey::Lighting_Tag_Music)
    } else if entry.uses_keys {
        ctx.tr(StringKey::Lighting_Tag_Typing)
    } else if entry.is_hardware {
        ctx.tr(StringKey::Lighting_Tag_Hardware)
    } else {
        ctx.tr(category_string_key(&entry.category))
    }
}

fn estimate_pill_width(label: &str, max_w: f32) -> f32 {
    let text_w: f32 = label
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                if ch.is_ascii_uppercase() {
                    7.4
                } else if matches!(ch, 'i' | 'l' | 'I' | ' ') {
                    4.2
                } else {
                    6.3
                }
            } else {
                12.5
            }
        })
        .sum();
    (text_w + 24.0).clamp(42.0, max_w.max(42.0))
}

fn sample_typing_cells() -> &'static [usize] {
    static CELLS: OnceLock<Vec<usize>> = OnceLock::new();
    CELLS.get_or_init(|| {
        KeyMap::KEYS
            .iter()
            .filter_map(|k| {
                let rect = PhysicalLayout::for_cell(k.cell)?;
                (rect.y >= 40.0 && rect.x < 850.0).then_some(k.cell)
            })
            .collect()
    })
}

fn gallery_tile_rect(gl: &GalleryLayout, visible_idx: usize, scroll_y: f32) -> DipRect {
    let cols = gl.cols.max(1);
    let col = visible_idx % cols;
    let row = visible_idx / cols;
    DipRect::new(
        gl.viewport.x + col as f32 * (gl.tile_w + GALLERY_TILE_GAP),
        gl.viewport.y + row as f32 * (gl.tile_h + GALLERY_TILE_GAP) - scroll_y,
        gl.tile_w,
        gl.tile_h,
    )
}

fn gallery_star_rect(tile: DipRect) -> DipRect {
    DipRect::new(
        tile.right() - 8.0 - 24.0,
        tile.y + 8.0 + GALLERY_THUMB_H + 12.0,
        24.0,
        24.0,
    )
}

fn gallery_content_height(visible_count: usize, cols: usize, tile_h: f32) -> f32 {
    if visible_count == 0 {
        return 0.0;
    }
    let rows = visible_count.div_ceil(cols.max(1));
    rows as f32 * tile_h + rows.saturating_sub(1) as f32 * GALLERY_TILE_GAP
}

use super::common::title_bar_rect;

fn settings_gear_hit_rect(bar: DipRect) -> DipRect {
    super::common::title_bar_settings_gear_rect(bar)
}

fn entry_matches_query(entry: &GalleryEntry, query_lower: &str, locale: Locale) -> bool {
    if entry.name.to_ascii_lowercase().contains(query_lower)
        || entry.id.to_ascii_lowercase().contains(query_lower)
        || entry.category.to_ascii_lowercase().contains(query_lower)
    {
        return true;
    }
    let cat_label = preysense_i18n::get(locale, category_string_key(&entry.category));
    if cat_label.to_lowercase().contains(query_lower) {
        return true;
    }
    if entry.uses_audio
        && preysense_i18n::get(locale, StringKey::Lighting_Tag_Music)
            .to_lowercase()
            .contains(query_lower)
    {
        return true;
    }
    if entry.uses_keys
        && preysense_i18n::get(locale, StringKey::Lighting_Tag_Typing)
            .to_lowercase()
            .contains(query_lower)
    {
        return true;
    }
    entry.is_hardware
        && preysense_i18n::get(locale, StringKey::Lighting_Tag_Hardware)
            .to_lowercase()
            .contains(query_lower)
}

fn workspace_tabs_rect_at(top_y: f32, bounds: DipRect) -> DipRect {
    standard_content_rect(bounds, top_y, SpacingTokens::COMPACT_SELECTION_HEIGHT)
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

fn dropdown_item_rect_for_count(popup: DipRect, count: usize, index: usize) -> DipRect {
    let item_h = if count == 0 {
        DROPDOWN_ITEM_HEIGHT
    } else {
        ((popup.height - DROPDOWN_PAD * 2.0) / count as f32).max(20.0)
    };
    DipRect::new(
        popup.x + DROPDOWN_PAD,
        popup.y + DROPDOWN_PAD + index as f32 * item_h,
        (popup.width - DROPDOWN_PAD * 2.0).max(0.0),
        item_h,
    )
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
    static_frame: [LightingRgb; 128],
    pub color_wheel: ColorWheel,
    pub swatch_picker: ColorSwatchPicker,
    pub custom_swatches: Vec<u32>,
    pub hex_input: TextBox,
    pub active_effect: KeyboardEffectKind,
    pub selected_effect_id: String,
    pub mode_preview_color: Option<LightingRgb>,
    pub keyboard_off: bool,
    pub secondary_off: bool,
    pub secondary_off_by_device: [bool; 3],
    pub secondary_mode_popup_open: bool,
    pub secondary_mode_popup_scroll_y: f32,
    pub secondary_direction_popup_open: bool,
    pub secondary_direction_popup_scroll_y: f32,
    secondary_mode_selected_index: [usize; 3],
    secondary_wheel: ColorWheel,
    secondary_devices: [SecondaryDeviceState; 3],
    secondary_mode_options: [Vec<SecondaryLightingModeOption>; 3],
    pub sync_all_zones: bool,
    pub sync_all_bar_leds: bool,
    bar_colors: std::collections::BTreeMap<i32, String>,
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
    pub secondary_speed_slider: SettingSliderRow,
    pub speed_slider: SettingSliderRow,

    /// Hardware-discovered lighting device tabs shown in the primary selector.
    /// Defaults to `[Keyboard]` so secondary tabs stay hidden until discovered.
    pub available_devices: Vec<LightingDeviceTab>,
    /// Hardware-discovered native keyboard modes `(effect_id, label, supports_color)`.
    pub hardware_effects: Vec<(String, String, bool)>,
    hardware_effect_supports_speed: std::collections::HashMap<String, bool>,
    hardware_effect_direction_flags: std::collections::HashMap<String, u32>,
    pub keyboard_direction: u8,
    pub direction_popup_open: bool,
    pub direction_popup_scroll_y: f32,
    /// Uses synthetic `DemoAudio` beat signal for audio-reactive effects instead of live loopback.
    pub demo_beat_enabled: bool,

    /// Lazy preview lifecycle flag (zero preview work while hidden).
    pub preview_active: bool,
    pub has_lightbar_gradient: bool,
    pub secondary_preview: SecondaryDevicePreview,
    pub effect_popup_open: bool,
    pub effect_popup_scroll_y: f32,
    pub preset_popup_open: bool,
    pub selected_static_preset_index: usize,
    pub typing_overlay_popup_open: bool,
    pub typing_overlay_popup_scroll_y: f32,
    pub selected_typing_overlay_index: usize,
    pub overlay_settings_popup_open: bool,
    pub overlay_auto_color: bool,
    pub overlay_color: Rgba,
    pub overlay_wheel: ColorWheel,
    pub overlay_hex_input: TextBox,
    pub effect_color_slots: [Rgba; 4],
    pub active_color_slot: usize,
    typing_overlay_choices: Vec<(String, String)>,
    effect_choices_cache: std::cell::RefCell<Option<Vec<(String, String, KeyboardEffectKind)>>>,
    estimated_pill_rows_cache: std::cell::Cell<Option<f32>>,
    pub animation_documents: Vec<AnimationDocumentEntry>,
    pub selected_animation_index: usize,
    pub anim_rename_index: Option<usize>,
    pub anim_rename_box: TextBox,
    pub anim_hold_box: TextBox,
    pub anim_fade_box: TextBox,
    pub anim_music_sync_index: usize,
    pub anim_typing_overlay_index: usize,
    pub anim_picker_open: bool,
    pub anim_doc_menu_open: bool,
    pub anim_frame_menu_open: bool,
    pub anim_music_popup_open: bool,
    pub anim_typing_popup_open: bool,
    pub anim_typing_popup_scroll_y: f32,
    pub gallery_anim_menu_open: bool,
    gallery_anim_menu_effect_id: Option<String>,
    gallery_anim_menu_anchor: Option<DipRect>,
    gallery_anim_menu_from_context: bool,
    pub gallery_anim_custom_ms_box: TextBox,
    anim_copied_frame: Option<AnimationFrameState>,
    anim_playback_elapsed_ms: f64,
    anim_playhead_frame: Option<usize>,
    anim_canvas_undo_pushed: bool,
    pub anim_timeline_scroll_x: f32,
    anim_strip_scrollbar_hovered: bool,
    anim_strip_scrollbar_dragging: bool,
    anim_strip_scrollbar_drag_offset: f32,
    hovered_swatch_index: Option<usize>,
    hovered_add_swatch: bool,
    hovered_overlay_swatch_index: Option<usize>,
    hovered_overlay_add_swatch: bool,
    pub gallery_search: SearchBox,
    pub gallery_scroll: ScrollViewState,
    pub active_gallery_category: String,
    pub gallery_category_index: usize,
    gallery_entries: Vec<GalleryEntry>,
    hw_preview_thumb: Option<EffectThumbnail>,
    gallery_categories: Vec<GalleryCategoryPill>,
    favorite_effect_ids: HashSet<String>,
    gallery_scrollbar_hovered: bool,
    gallery_scrollbar_dragging: bool,
    gallery_scrollbar_drag_offset: f32,
    hovered_gallery_index: Option<usize>,
    hovered_gallery_star_index: Option<usize>,
    hovered_gallery_pill_index: Option<usize>,
    last_bounds: Cell<Option<DipRect>>,
    last_locale: Cell<Locale>,
    body_scroll_y: f32,
    last_anim_now_ms: Option<u64>,
    anim_origin_ms: Option<u64>,
    next_sample_press_ms: u64,
    sample_press_cursor: usize,
    active_drag: Option<ActiveDrag>,
    hovered_id: Option<&'static str>,
    hovered_popup_index: Option<usize>,
    pressed_id: Option<&'static str>,
    popup_motion: preysense_ui::motion::MotionEngine,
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
            SettingSliderRow::lighting_brightness(brightness, 100.0);
        keyboard_brightness_slider.automation_id = "Lighting.SliderRgbBrightness".to_string();

        let mut mode_brightness_slider = SettingSliderRow::lighting_brightness(brightness, 100.0);
        mode_brightness_slider.automation_id = "Lighting.SliderKeyboardModeBrightness".to_string();

        let mut zone_brightness_slider =
            SettingSliderRow::lighting_brightness("Zone Brightness", 100.0);
        zone_brightness_slider.automation_id = "Lighting.SliderZoneBrightness".to_string();

        let mut secondary_brightness_slider =
            SettingSliderRow::lighting_brightness(brightness, 100.0);
        secondary_brightness_slider.automation_id =
            "Lighting.SliderSecondaryBrightness".to_string();

        let mut secondary_speed_slider = SettingSliderRow::new(
            preysense_i18n::get(preysense_i18n::Locale::EnUs, StringKey::Animation_Speed),
            1.0,
            5.0,
            1.0,
        );
        secondary_speed_slider.small_change = 1.0;
        secondary_speed_slider.large_change = 1.0;
        secondary_speed_slider.drag_snap_step = 1.0;
        secondary_speed_slider.automation_id = "Lighting.SliderSecondarySpeed".to_string();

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
                    color: Rgba::from_rgb(0x00, 0xAE, 0xC7),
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

        let mut hex_input = TextBox::new("#00AEC7");
        hex_input.set_text("#00E5FF");
        hex_input.text_align = TextAlign::Center;
        hex_input.automation_id = "Lighting.StudioHexInput".to_string();

        let default_overlay_color = Rgba::from_rgb(0xFF, 0x00, 0x80);
        let overlay_wheel = ColorWheel {
            selected: default_overlay_color,
            draft: default_overlay_color,
            ..ColorWheel::default()
        };
        let mut overlay_hex_input = TextBox::new("#FF0080");
        overlay_hex_input.set_text(default_overlay_color.to_rgb_hex());
        overlay_hex_input.text_align = TextAlign::Center;
        overlay_hex_input.automation_id = "Lighting.OverlayHexInput".to_string();

        let mut anim_rename_box = TextBox::new("Animation name");
        anim_rename_box.automation_id = "Lighting.AnimRenameBox".to_string();

        let mut anim_hold_box = TextBox::new("250");
        anim_hold_box.set_text("250");
        anim_hold_box.text_align = TextAlign::Trailing;
        anim_hold_box.automation_id = "Lighting.AnimHoldBox".to_string();

        let mut anim_fade_box = TextBox::new("80");
        anim_fade_box.set_text("80");
        anim_fade_box.text_align = TextAlign::Trailing;
        anim_fade_box.automation_id = "Lighting.AnimFadeBox".to_string();

        Self {
            title_bar,
            editor: LightingEditorState::new(),
            keyboard_canvas: RgbKeyboardCanvas::new(zone_count, include_numpad),
            static_frame: [LightingRgb::BLACK; 128],
            color_wheel: ColorWheel::default(),
            swatch_picker,
            custom_swatches: QUICK_SWATCHES.to_vec(),
            hex_input,
            active_effect: KeyboardEffectKind::HardwareNative {
                supports_color: false,
            },
            selected_effect_id: "mode".to_string(),
            mode_preview_color: None,
            keyboard_off: false,
            secondary_off: false,
            secondary_off_by_device: [false; 3],
            secondary_mode_popup_open: false,
            secondary_mode_popup_scroll_y: 0.0,
            secondary_direction_popup_open: false,
            secondary_direction_popup_scroll_y: 0.0,
            secondary_mode_selected_index: [0; 3],
            secondary_mode_options: std::array::from_fn(|_| discovered_secondary_modes(&[])),
            secondary_wheel: ColorWheel::default(),
            secondary_devices: std::array::from_fn(|_| SecondaryDeviceState {
                color: Rgba::from_rgb(0, 180, 216),
                brightness: 100,
                speed: 1.0,
                speed_percent: 50,
                speed_level: 1.0,
                direction: 1,
                random_colors: false,
                led_count: 1,
                is_neo: false,
                is_base_logo: false,
                continuous_bar: false,
            }),
            sync_all_zones: false,
            sync_all_bar_leds: false,
            bar_colors: Default::default(),
            auto_color: false,
            random_colors: false,
            keyboard_brightness_internal: 100,
            mode_brightness_internal: 100,
            per_zone_brightness_internal: [100; 4],
            selected_zone: 0,
            secondary_brightness_internal: 100,
            keyboard_brightness_slider,
            mode_brightness_slider,
            zone_brightness_slider,
            secondary_brightness_slider,
            secondary_speed_slider,
            speed_slider,
            available_devices: vec![LightingDeviceTab::Keyboard],
            hardware_effects: Vec::new(),
            hardware_effect_supports_speed: std::collections::HashMap::new(),
            hardware_effect_direction_flags: std::collections::HashMap::new(),
            keyboard_direction: 1,
            direction_popup_open: false,
            direction_popup_scroll_y: 0.0,
            demo_beat_enabled: false,
            preview_active: false,
            has_lightbar_gradient: true,
            secondary_preview: SecondaryDevicePreview::new(),
            effect_popup_open: false,
            effect_popup_scroll_y: 0.0,
            preset_popup_open: false,
            selected_static_preset_index: 0,
            typing_overlay_popup_open: false,
            typing_overlay_popup_scroll_y: 0.0,
            selected_typing_overlay_index: 0,
            overlay_settings_popup_open: false,
            overlay_auto_color: false,
            overlay_color: default_overlay_color,
            overlay_wheel,
            overlay_hex_input,
            effect_color_slots: [
                Rgba::from_rgb(0x00, 0xAE, 0xC7),
                Rgba::from_rgb(0xFF, 0x00, 0x80),
                Rgba::from_rgb(0x8C, 0x00, 0xFF),
                Rgba::from_rgb(0x00, 0xFF, 0x3C),
            ],
            active_color_slot: 0,
            typing_overlay_choices: build_typing_overlay_choices(zone_count as usize),
            effect_choices_cache: std::cell::RefCell::new(None),
            estimated_pill_rows_cache: std::cell::Cell::new(None),
            animation_documents: Vec::new(),
            selected_animation_index: 0,
            anim_rename_index: None,
            anim_rename_box,
            anim_hold_box,
            anim_fade_box,
            anim_music_sync_index: 0,
            anim_typing_overlay_index: 0,
            anim_picker_open: false,
            anim_doc_menu_open: false,
            anim_frame_menu_open: false,
            anim_music_popup_open: false,
            anim_typing_popup_open: false,
            anim_typing_popup_scroll_y: 0.0,
            gallery_anim_menu_open: false,
            gallery_anim_menu_effect_id: None,
            gallery_anim_menu_anchor: None,
            gallery_anim_menu_from_context: false,
            gallery_anim_custom_ms_box: {
                let mut bx = TextBox::new("5000");
                bx.set_text("5000");
                bx.text_align = TextAlign::Trailing;
                bx.automation_id = "Lighting.GalleryAnimCustomMsBox".to_string();
                bx
            },
            anim_copied_frame: None,
            anim_playback_elapsed_ms: 0.0,
            anim_playhead_frame: None,
            anim_canvas_undo_pushed: false,
            anim_timeline_scroll_x: 0.0,
            anim_strip_scrollbar_hovered: false,
            anim_strip_scrollbar_dragging: false,
            anim_strip_scrollbar_drag_offset: 0.0,
            hovered_swatch_index: None,
            hovered_add_swatch: false,
            hovered_overlay_swatch_index: None,
            hovered_overlay_add_swatch: false,
            gallery_search: SearchBox::new(""),
            gallery_scroll: ScrollViewState::default(),
            active_gallery_category: GALLERY_FILTER_ALL.to_string(),
            gallery_category_index: 0,
            gallery_entries: Vec::new(),
            hw_preview_thumb: None,
            gallery_categories: Vec::new(),
            favorite_effect_ids: HashSet::new(),
            gallery_scrollbar_hovered: false,
            gallery_scrollbar_dragging: false,
            gallery_scrollbar_drag_offset: 0.0,
            hovered_gallery_index: None,
            hovered_gallery_star_index: None,
            hovered_gallery_pill_index: None,
            last_bounds: Cell::new(None),
            last_locale: Cell::new(Locale::EnUs),
            body_scroll_y: 0.0,
            last_anim_now_ms: None,
            anim_origin_ms: None,
            next_sample_press_ms: 0,
            sample_press_cursor: 0,
            active_drag: None,
            hovered_id: None,
            hovered_popup_index: None,
            pressed_id: None,
            popup_motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        }
    }

    pub fn show_device_tabs(&self) -> bool {
        self.available_devices.len() > 1
    }

    /// Replaces the hardware-discovered device tabs, keeping at least `Keyboard`.
    /// Falls back cleanly to the first available tab if the active tab was removed.
    pub fn set_available_devices(&mut self, devices: Vec<LightingDeviceTab>) {
        let mut unique = Vec::with_capacity(devices.len());
        for tab in devices {
            if !unique.contains(&tab) {
                unique.push(tab);
            }
        }
        if unique.is_empty() {
            unique.push(LightingDeviceTab::Keyboard);
        }
        self.available_devices = unique;
        if !self.available_devices.contains(&self.editor.device_tab) {
            let fallback = self.available_devices[0];
            self.select_device_tab(fallback);
        }
    }

    /// Updates live metadata for the secondary device preview (Cover Logo / Light Bar / Turbo Key).
    #[allow(clippy::too_many_arguments)]
    pub fn set_secondary_device_metadata(
        &mut self,
        is_neo_logo: bool,
        is_continuous_light_bar: bool,
        led_count: usize,
        color_hex: impl Into<String>,
        brightness: u8,
        effect_mode: SecondaryPreviewEffectKind,
        speed: f64,
    ) {
        self.secondary_preview.is_neo_logo = is_neo_logo;
        self.secondary_preview.is_continuous_light_bar = is_continuous_light_bar;
        let color = color_hex.into();
        self.secondary_preview.color_hex = color.clone();
        let count = led_count.max(1);
        if self.secondary_preview.led_colors.len() != count {
            self.secondary_preview.led_colors = vec![color; count];
            self.secondary_preview.selected_led_index = None;
        } else {
            self.secondary_preview.led_colors.fill(color);
        }
        let clamped_bri = brightness.min(100);
        self.secondary_brightness_internal = clamped_bri;
        self.secondary_brightness_slider
            .set_value_from_code(clamped_bri as f64);
        self.secondary_preview.brightness = i32::from(clamped_bri);
        self.secondary_preview.effect_mode = effect_mode;
        self.secondary_preview.speed = if speed.is_finite() {
            speed.clamp(0.25, 3.0)
        } else {
            1.0
        };
        self.secondary_preview.invalidate_cached_frame();
        self.last_anim_now_ms = None;
        self.anim_origin_ms = None;
    }

    /// Infers thumbnail topology from the keyboard's active zone count (`0` = PerKey, `1..=3` = ThreeZone, `4..=8` = FourZone).
    pub fn thumbnail_topology(&self) -> ThumbnailTopology {
        match self.keyboard_canvas.zone_count {
            1..=3 => ThumbnailTopology::ThreeZone,
            4..=8 => ThumbnailTopology::FourZone,
            _ => ThumbnailTopology::PerKey,
        }
    }

    /// Updates the discovered keyboard zone count (`0` = PerKey, `3` = 3-Zone, `4` = 4-Zone)
    /// and refreshes topology-filtered Effect Gallery & effect choices cleanly.
    pub fn set_keyboard_zone_count(&mut self, zone_count: usize) {
        let next = match zone_count {
            1..=3 => 3u8,
            4..=8 => 4u8,
            _ => 0u8,
        };
        if self.keyboard_canvas.zone_count == next {
            return;
        }
        self.keyboard_canvas.set_zone_count(next);
        self.effect_choices_cache.borrow_mut().take();
        self.estimated_pill_rows_cache.set(None);
        let was_gallery_init = self.editor.gallery_initialized;
        self.close_all_popups();
        self.editor.gallery_initialized = false;
        self.gallery_entries.clear();
        self.gallery_categories.clear();
        self.gallery_scroll.scroll_y = 0.0;
        let prev_overlay_id = self
            .typing_overlay_choices
            .get(self.selected_typing_overlay_index)
            .map(|(id, _)| id.clone());
        let prev_anim_overlay_id = self
            .typing_overlay_choices
            .get(self.anim_typing_overlay_index)
            .map(|(id, _)| id.clone());
        self.typing_overlay_choices = build_typing_overlay_choices(next as usize);
        self.selected_typing_overlay_index = prev_overlay_id
            .and_then(|pid| {
                self.typing_overlay_choices
                    .iter()
                    .position(|(id, _)| id.eq_ignore_ascii_case(&pid))
            })
            .unwrap_or(0);
        self.anim_typing_overlay_index = prev_anim_overlay_id
            .and_then(|pid| {
                self.typing_overlay_choices
                    .iter()
                    .position(|(id, _)| id.eq_ignore_ascii_case(&pid))
            })
            .unwrap_or(0);
        let allowed = EffectRegistry::ids_for_zone_count(next as usize);
        if self.selected_effect_id.eq_ignore_ascii_case("custom")
            || !allowed
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&self.selected_effect_id))
        {
            self.selected_effect_id = "static".to_string();
            self.active_effect = KeyboardEffectKind::StaticColor;
        } else {
            self.active_effect = self.effect_kind_for_id(&self.selected_effect_id);
        }
        self.sync_canvas_interactivity();
        if was_gallery_init || self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery {
            self.ensure_gallery_initialized();
        }
    }

    /// Convenience setter mapping `ThumbnailTopology` directly onto `set_keyboard_zone_count`.
    pub fn set_keyboard_topology(&mut self, topology: ThumbnailTopology) {
        let count = match topology {
            ThumbnailTopology::PerKey => 0,
            ThumbnailTopology::ThreeZone => 3,
            ThumbnailTopology::FourZone => 4,
        };
        self.set_keyboard_zone_count(count);
    }

    /// Lazily populates the real `EffectRegistry` catalog and category pills filtered by active keyboard topology.
    pub fn ensure_gallery_initialized(&mut self) {
        if self.editor.gallery_initialized && !self.gallery_entries.is_empty() {
            return;
        }
        self.editor.gallery_initialized = true;
        let topology = self.thumbnail_topology();
        let effects: Vec<Box<dyn preysense_lighting::effects::Effect>> =
            EffectRegistry::ids_for_zone_count(self.keyboard_canvas.zone_count as usize)
                .into_iter()
                .filter(|id| !id.eq_ignore_ascii_case("custom"))
                .filter_map(EffectRegistry::create)
                .collect();
        let mut seen = HashSet::with_capacity(effects.len());
        let mut entries = Vec::with_capacity(effects.len());
        let mut category_order = Vec::new();

        for &cat in EffectCategory::ORDER {
            let mut has_any = false;
            for fx in &effects {
                if fx.category() != cat {
                    continue;
                }
                let id_lower = fx.id().to_ascii_lowercase();
                if !seen.insert(id_lower.clone()) {
                    continue;
                }
                has_any = true;
                entries.push(GalleryEntry {
                    id: fx.id().to_string(),
                    name: normalize_lighting_display_name(fx.name()),
                    category: fx.category().to_string(),
                    uses_audio: fx.uses_audio(),
                    uses_keys: fx.uses_keys(),
                    is_hardware: fx.built_in_effect().is_some(),
                    favorite: self.favorite_effect_ids.contains(&id_lower),
                    thumbnail: EffectThumbnail::new(fx.id(), topology),
                });
            }
            if has_any {
                category_order.push(cat.to_string());
            }
        }

        for fx in &effects {
            let id_lower = fx.id().to_ascii_lowercase();
            if !seen.insert(id_lower.clone()) {
                continue;
            }
            let cat = fx.category().to_string();
            if !category_order.contains(&cat) {
                category_order.push(cat.clone());
            }
            entries.push(GalleryEntry {
                id: fx.id().to_string(),
                name: normalize_lighting_display_name(fx.name()),
                category: cat,
                uses_audio: fx.uses_audio(),
                uses_keys: fx.uses_keys(),
                is_hardware: fx.built_in_effect().is_some(),
                favorite: self.favorite_effect_ids.contains(&id_lower),
                thumbnail: EffectThumbnail::new(fx.id(), topology),
            });
        }

        if self.keyboard_canvas.zone_count > 0 {
            let kb_cat = EffectCategory::KEYBOARD.to_string();
            for &(id, name, _hw_id, _supports_color) in ZONE_HARDWARE_GALLERY_EFFECTS {
                let id_lower = id.to_ascii_lowercase();
                if !seen.insert(id_lower.clone()) {
                    continue;
                }
                if !category_order.contains(&kb_cat) {
                    category_order.push(kb_cat.clone());
                }
                entries.push(GalleryEntry {
                    id: id.to_string(),
                    name: name.to_string(),
                    category: kb_cat.clone(),
                    uses_audio: false,
                    uses_keys: false,
                    is_hardware: true,
                    favorite: self.favorite_effect_ids.contains(&id_lower),
                    thumbnail: EffectThumbnail::new(id, topology),
                });
            }
        }

        let mut categories = Vec::with_capacity(category_order.len() + 2);
        categories.push(GalleryCategoryPill {
            id: GALLERY_FILTER_ALL.to_string(),
            label_key: StringKey::All,
            fallback_label: "All".to_string(),
        });
        categories.push(GalleryCategoryPill {
            id: GALLERY_FILTER_FAVORITES.to_string(),
            label_key: StringKey::Lighting_Favorites,
            fallback_label: "Favorites".to_string(),
        });
        for cat in category_order {
            categories.push(GalleryCategoryPill {
                label_key: category_string_key(&cat),
                fallback_label: cat.clone(),
                id: cat,
            });
        }

        self.gallery_entries = entries;
        self.gallery_categories = categories;
        if let Some(idx) = self
            .gallery_categories
            .iter()
            .position(|c| c.id == self.active_gallery_category)
        {
            self.gallery_category_index = idx;
        } else {
            self.active_gallery_category = GALLERY_FILTER_ALL.to_string();
            self.gallery_category_index = 0;
        }
        self.sync_gallery_scroll_bounds();
    }

    pub fn gallery_categories(&self) -> &[GalleryCategoryPill] {
        &self.gallery_categories
    }

    pub fn gallery_item_count(&self) -> usize {
        self.gallery_entries.len()
    }

    pub fn gallery_search_query(&self) -> &str {
        self.gallery_search.inner.text()
    }

    pub fn set_gallery_search_query(&mut self, query: impl Into<String>) {
        self.ensure_gallery_initialized();
        self.gallery_search.inner.set_text(query);
        self.reset_gallery_scroll_to_top();
    }

    pub fn focus_gallery_search(&mut self) {
        self.ensure_gallery_initialized();
        self.gallery_search.inner.focused = true;
    }

    pub fn select_gallery_category(&mut self, category_id: &str) -> bool {
        self.ensure_gallery_initialized();
        let Some(idx) = self
            .gallery_categories
            .iter()
            .position(|c| c.id == category_id)
        else {
            return false;
        };
        let changed = self.active_gallery_category != category_id;
        self.active_gallery_category = category_id.to_string();
        self.gallery_category_index = idx;
        self.reset_gallery_scroll_to_top();
        changed
    }

    pub fn set_gallery_favorites(&mut self, ids: impl IntoIterator<Item = String>) {
        self.favorite_effect_ids = ids.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        for entry in &mut self.gallery_entries {
            entry.favorite = self
                .favorite_effect_ids
                .contains(&entry.id.to_ascii_lowercase());
        }
        if self.active_gallery_category == GALLERY_FILTER_FAVORITES {
            self.clamp_gallery_scroll();
        }
    }

    pub fn toggle_gallery_favorite(&mut self, effect_id: &str) -> bool {
        self.ensure_gallery_initialized();
        let key = effect_id.to_ascii_lowercase();
        let now_fav = if self.favorite_effect_ids.contains(&key) {
            self.favorite_effect_ids.remove(&key);
            false
        } else {
            self.favorite_effect_ids.insert(key.clone());
            true
        };
        for entry in &mut self.gallery_entries {
            if entry.id.eq_ignore_ascii_case(&key) {
                entry.favorite = now_fav;
                break;
            }
        }
        if self.active_gallery_category == GALLERY_FILTER_FAVORITES {
            self.clamp_gallery_scroll();
        }
        now_fav
    }

    pub fn gallery_favorite_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .gallery_entries
            .iter()
            .filter(|e| e.favorite)
            .map(|e| e.id.as_str())
            .collect();
        if ids.is_empty() && !self.favorite_effect_ids.is_empty() {
            ids.extend(self.favorite_effect_ids.iter().map(String::as_str));
        }
        ids
    }

    pub fn filtered_gallery_ids(&self) -> Vec<&str> {
        let locale = self.last_locale.get();
        self.filtered_gallery_indices(locale)
            .into_iter()
            .map(|idx| self.gallery_entries[idx].id.as_str())
            .collect()
    }

    fn filtered_gallery_indices(&self, locale: Locale) -> Vec<usize> {
        let query = self.gallery_search.inner.text().trim().to_ascii_lowercase();
        let mut out = Vec::with_capacity(self.gallery_entries.len());
        for (idx, entry) in self.gallery_entries.iter().enumerate() {
            let cat_match = match self.active_gallery_category.as_str() {
                GALLERY_FILTER_ALL => true,
                GALLERY_FILTER_FAVORITES => entry.favorite,
                other => entry.category == other,
            };
            if !cat_match {
                continue;
            }
            if !query.is_empty() && !entry_matches_query(entry, &query, locale) {
                continue;
            }
            out.push(idx);
        }
        out
    }

    fn reset_gallery_scroll_to_top(&mut self) {
        self.gallery_scroll.scroll_y = 0.0;
        self.sync_gallery_scroll_bounds();
    }

    fn clamp_gallery_scroll(&mut self) {
        self.sync_gallery_scroll_bounds();
    }

    fn sync_gallery_scroll_bounds(&mut self) {
        let locale = self.last_locale.get();
        let ctx = HwViewContext {
            locale,
            ..Default::default()
        };
        let bounds = self.effective_bounds(&ctx);
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let gl = self.gallery_layout(bounds, content_top, &ctx);
        self.gallery_scroll.viewport_height = gl.viewport.height;
        self.gallery_scroll.content_height = gl.content_height;
        self.gallery_scroll.scroll_by(0.0);
        if self.filtered_gallery_indices(locale).is_empty() {
            self.release_gallery_thumbnails();
        }
    }

    fn effective_bounds(&self, ctx: &HwViewContext) -> DipRect {
        self.last_bounds.get().unwrap_or_else(|| {
            DipRect::new(
                0.0,
                0.0,
                spec_for(WindowSurfaceId::Keyboard).width_dip as f32,
                self.measure_height_dip(ctx),
            )
        })
    }

    fn release_gallery_thumbnails(&mut self) {
        for entry in &mut self.gallery_entries {
            if entry.thumbnail.holds_state() {
                entry.thumbnail.release();
            }
        }
    }

    fn effect_popup(
        &self,
        layout: &LightingCardLayout,
        bounds: DipRect,
        items: &[String],
    ) -> preysense_ui::controls::DropdownPopup {
        let min_w = preysense_ui::controls::DropdownPopup::estimate_width(
            items,
            layout.effect_combo.width.max(180.0),
            (bounds.width - 24.0).clamp(180.0, 280.0),
        );
        preysense_ui::controls::DropdownPopup::compute(
            layout.effect_combo,
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT,
            min_w,
            items.len(),
            self.effect_popup_scroll_y,
        )
    }

    fn gallery_effect_settings(&self) -> EffectSettings {
        let c1 = self.color_wheel.selected;
        let c2 = self
            .swatch_picker
            .swatches
            .get(1)
            .map(|s| s.color)
            .unwrap_or(Rgba::from_rgb(255, 0, 128));
        let c3 = self
            .swatch_picker
            .swatches
            .get(2)
            .map(|s| s.color)
            .unwrap_or(Rgba::from_rgb(140, 0, 255));
        let c4 = self
            .swatch_picker
            .swatches
            .get(3)
            .map(|s| s.color)
            .unwrap_or(Rgba::from_rgb(0, 255, 60));
        let speed = crate::services::lighting_host::effect_speed_multiplier(
            speed_level_to_percent(self.speed_slider.draft_value),
        );
        EffectSettings {
            color: LightingRgb::new(c1.r, c1.g, c1.b),
            color2: LightingRgb::new(c2.r, c2.g, c2.b),
            color3: LightingRgb::new(c3.r, c3.g, c3.b),
            color4: LightingRgb::new(c4.r, c4.g, c4.b),
            speed,
            auto_color: self.auto_color,
            zone_count: self.keyboard_canvas.zone_count as usize,
            direction: self.keyboard_direction,
        }
    }

    /// Stores hardware-discovered native keyboard lighting modes (`"hw:<value>"`).
    pub fn set_hardware_effects(&mut self, effects: Vec<(String, String, bool)>) {
        self.hardware_effects = effects;
        self.effect_choices_cache.borrow_mut().take();
        self.estimated_pill_rows_cache.set(None);
        if self
            .selected_effect_id
            .to_ascii_lowercase()
            .starts_with("hw:")
        {
            self.active_effect = self.effect_kind_for_id(&self.selected_effect_id);
        }
    }

    /// Stores per-mode `supports_speed` capability flags from discovered keyboard modes.
    pub fn set_hardware_effect_speed_caps(
        &mut self,
        caps: impl IntoIterator<Item = (String, bool)>,
    ) {
        self.hardware_effect_supports_speed.clear();
        for (id, supports_speed) in caps {
            self.hardware_effect_supports_speed
                .insert(id.to_ascii_lowercase(), supports_speed);
        }
    }

    /// Stores per-mode `direction_flags` capability bitmasks from discovered keyboard modes.
    pub fn set_hardware_effect_direction_flags(
        &mut self,
        caps: impl IntoIterator<Item = (String, u32)>,
    ) {
        self.hardware_effect_direction_flags.clear();
        for (id, flags) in caps {
            self.hardware_effect_direction_flags
                .insert(id.to_ascii_lowercase(), flags);
        }
    }

    fn keyboard_direction_flags(&self, id: &str) -> u32 {
        let lower = id.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "mode" | "hw:mode" | "static" | "custom" | "hw:0" | "hw:-1"
        ) || self.static_alias(id)
        {
            return 0;
        }
        if let Some(&flags) = self.hardware_effect_direction_flags.get(&lower) {
            return flags;
        }
        if let Some(resolved) = self.resolve_zone_gallery_hw_id(id)
            && let Some(&flags) = self
                .hardware_effect_direction_flags
                .get(&resolved.to_ascii_lowercase())
        {
            return flags;
        }
        // Fallback matching C# MainViewModel.LightingDirection.cs when no keyboard metadata
        // has been registered for HW:3 (Wave) or HW:4 (Shifting/Ripple).
        match lower.as_str() {
            "hw:3" => 0x06,
            "hw:4" => 0x02,
            _ => 0,
        }
    }

    pub fn keyboard_lighting_directions(&self) -> Vec<(u8, StringKey)> {
        if self.is_mode_effect() || self.selected_effect_id.eq_ignore_ascii_case("animation") {
            return Vec::new();
        }
        let flags = match self.active_effect {
            KeyboardEffectKind::HardwareNative { .. } => {
                self.keyboard_direction_flags(&self.selected_effect_id)
            }
            _ => EffectRegistry::direction_flags(&self.selected_effect_id),
        };
        direction_options_for_flags(flags)
    }

    pub fn show_keyboard_direction_selector(&self) -> bool {
        !self.keyboard_lighting_directions().is_empty()
    }

    fn keyboard_direction_automation_id(&self) -> &'static str {
        if self.keyboard_canvas.zone_count == 0 {
            "Lighting.ComboPerKeyDirection"
        } else {
            "Lighting.ComboDirection"
        }
    }

    pub fn select_keyboard_direction_by_index(&mut self, idx: usize) -> bool {
        let dirs = self.keyboard_lighting_directions();
        let Some(&(direction, _)) = dirs.get(idx) else {
            return false;
        };
        self.keyboard_direction = direction;
        self.direction_popup_open = false;
        self.direction_popup_scroll_y = 0.0;
        self.pending_actions
            .push(HwViewAction::SelectLightingDirection {
                device: LightingTargetDevice::Keyboard,
                direction,
            });
        true
    }

    fn resolved_device_tab_label(&self, tab: LightingDeviceTab, ctx: &HwViewContext) -> &'static str {
        if tab == LightingDeviceTab::CoverLogo && self.secondary_devices[1].is_base_logo {
            ctx.tr(StringKey::Base_Logo)
        } else {
            device_tab_label(tab, ctx)
        }
    }

    fn hardware_effect_supports_speed(&self, id: &str) -> bool {
        let lower = id.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "mode" | "hw:mode" | "static" | "custom" | "hw:0" | "hw:-1"
        ) || self.static_alias(id)
        {
            return false;
        }
        if let Some(&cap) = self.hardware_effect_supports_speed.get(&lower) {
            return cap;
        }
        if let Some(resolved) = self.resolve_zone_gallery_hw_id(id)
            && let Some(&cap) = self
                .hardware_effect_supports_speed
                .get(&resolved.to_ascii_lowercase())
        {
            return cap;
        }
        !lower.starts_with("hw:")
    }

    pub fn is_selected_effect_audio_reactive(&self) -> bool {
        if matches!(self.active_effect, KeyboardEffectKind::MusicReactive) {
            return true;
        }
        EffectRegistry::create(&self.selected_effect_id).is_some_and(|fx| fx.uses_audio())
    }

    fn is_mode_effect(&self) -> bool {
        self.selected_effect_id.eq_ignore_ascii_case("mode")
            || self.selected_effect_id.eq_ignore_ascii_case("hw:mode")
    }

    /// Updates the solid preview color shown for the active performance mode when `Effect = Mode`
    /// or when a secondary device tab is set to `FollowMode`.
    pub fn set_mode_preview_color(&mut self, color: Option<LightingRgb>) {
        if self.mode_preview_color == color {
            return;
        }
        self.mode_preview_color = color;
        if self.is_mode_effect() {
            self.restore_keyboard_preview();
        }
        if self.editor.device_tab != LightingDeviceTab::Keyboard
            && self
                .selected_secondary_mode(self.editor.device_tab)
                .is_some_and(|o| o.kind == SecondaryLightingModeKind::FollowMode)
        {
            self.refresh_secondary_preview();
        }
    }

    fn resolve_zone_gallery_hw_id(&self, gallery_id: &str) -> Option<String> {
        let legacy_id = zone_hardware_mode_for_id(gallery_id)?;
        if self.hardware_effects.is_empty() {
            return Some(legacy_id.to_owned());
        }
        let legacy_idx = legacy_id
            .strip_prefix("hw:")
            .and_then(|s| s.parse::<i32>().ok())?;
        let candidate_names =
            crate::lighting_device_state::zone_hardware_mode_names(legacy_idx)?;
        for target_name in candidate_names {
            if let Some((hw_id, _, _)) = self
                .hardware_effects
                .iter()
                .find(|(_, label, _)| label.trim().eq_ignore_ascii_case(target_name))
            {
                return Some(hw_id.clone());
            }
        }
        for target_name in candidate_names {
            let needle = target_name.to_ascii_lowercase();
            if let Some((hw_id, _, _)) = self.hardware_effects.iter().find(|(_, label, _)| {
                label.trim().to_ascii_lowercase().starts_with(&needle)
            }) {
                return Some(hw_id.clone());
            }
        }
        None
    }

    fn zone_gallery_display_name_for_hw_id(&self, hw_id: &str) -> Option<&'static str> {
        if self.keyboard_canvas.zone_count == 0 {
            return None;
        }
        ZONE_HARDWARE_GALLERY_EFFECTS
            .iter()
            .find(|&&(gallery_id, _, _, _)| {
                self.resolve_zone_gallery_hw_id(gallery_id)
                    .is_some_and(|resolved| resolved.eq_ignore_ascii_case(hw_id))
            })
            .map(|&(_, display_name, _, _)| display_name)
    }

    fn hardware_preview_gallery_id(&self) -> Option<&'static str> {
        let id = self.selected_effect_id.to_ascii_lowercase();
        if !id.starts_with("hw:") {
            return None;
        }
        let label = self
            .hardware_effects
            .iter()
            .find(|(eid, _, _)| eid.eq_ignore_ascii_case(&self.selected_effect_id))
            .map(|(_, name, _)| name.to_ascii_lowercase())
            .unwrap_or_default();
        if !label.is_empty() {
            if label.contains("static")
                || label.contains("custom")
                || label.contains("off")
                || label.contains("mode")
            {
                return None;
            }
            return if label.contains("breath") {
                Some("kb-breathing")
            } else if label.contains("neon") {
                Some("kb-neon")
            } else if label.contains("wave") || label.contains("rainbow") {
                Some("kb-wave")
            } else if label.contains("ripple") || label.contains("shift") {
                Some("kb-ripple")
            } else if label.contains("zoom") {
                Some("kb-zoom")
            } else if label.contains("snake") || label.contains("meteor") {
                Some("kb-snake")
            } else if label.contains("disco") || label.contains("twinkl") {
                Some("kb-disco")
            } else {
                Some("kb-wave")
            };
        }
        match id.as_str() {
            "hw:1" => Some("kb-breathing"),
            "hw:2" => Some("kb-neon"),
            "hw:3" => Some("kb-wave"),
            "hw:4" => Some("kb-ripple"),
            "hw:5" => Some("kb-zoom"),
            "hw:6" => Some("kb-snake"),
            "hw:7" => Some("kb-disco"),
            _ => Some("kb-wave"),
        }
    }

    fn render_hardware_mock_frame(&mut self, now_sec: f64, dt_sec: f64) -> Option<[LightingRgb; 128]> {
        if !self.preview_active
            || self.editor.device_tab != LightingDeviceTab::Keyboard
            || self.keyboard_off
        {
            self.hw_preview_thumb = None;
            return None;
        }
        let Some(preview_id) = self.hardware_preview_gallery_id() else {
            self.hw_preview_thumb = None;
            return None;
        };
        let topology = self.thumbnail_topology();
        let needs_rebuild = self.hw_preview_thumb.as_ref().is_none_or(|t| {
            t.topology() != topology || !t.effect_id().eq_ignore_ascii_case(preview_id)
        });
        if needs_rebuild {
            self.hw_preview_thumb = Some(EffectThumbnail::new(preview_id, topology));
        }
        let settings = self.gallery_effect_settings();
        let thumb = self.hw_preview_thumb.as_mut()?;
        thumb.advance(now_sec, dt_sec, &settings, false, &[]);
        Some(*thumb.display_cells())
    }

    fn restore_keyboard_preview(&mut self) {
        if !self.preview_active
            || self.editor.workspace_tab != LightingWorkspaceTab::Lighting
            || self.editor.device_tab != LightingDeviceTab::Keyboard
        {
            self.hw_preview_thumb = None;
            return;
        }
        if self.show_paint_tools() && !self.keyboard_off {
            self.hw_preview_thumb = None;
            self.keyboard_canvas.update_live_frame(&self.static_frame);
        } else if self.is_mode_effect()
            && !self.keyboard_off
            && let Some(color) = self.mode_preview_color
        {
            self.hw_preview_thumb = None;
            self.keyboard_canvas.update_live_frame(&[color; 128]);
        } else if let Some(frame) = self.render_hardware_mock_frame(0.0, 0.0) {
            self.keyboard_canvas.update_live_frame(&frame);
        } else {
            self.hw_preview_thumb = None;
            self.keyboard_canvas
                .update_live_frame(&[LightingRgb::BLACK; 128]);
        }
    }

    fn load_static_frame(&mut self, cfg: &preysense_config::schema::LightingSection) {
        let dev = cfg.devices.get("keyboard");
        let rgb = |c: Rgba| LightingRgb::new(c.r, c.g, c.b);
        let base = dev
            .and_then(|d| Rgba::from_hex(&d.color_hex))
            .unwrap_or(self.effect_color_slots[0]);
        self.static_frame.fill(rgb(base));
        if let Some(dev) = dev.filter(|d| d.individual_colors) {
            let count = self.keyboard_canvas.zone_count as usize;
            if matches!(count, 3 | 4) {
                let mut zones = [rgb(base); 4];
                let fallback = [
                    &cfg.keyboard.zone1_color_hex,
                    &cfg.keyboard.zone2_color_hex,
                    &cfg.keyboard.zone3_color_hex,
                    &cfg.keyboard.zone4_color_hex,
                ];
                for (index, zone) in zones.iter_mut().enumerate().take(count) {
                    let hex = dev
                        .led_colors
                        .get(&(index as i32))
                        .unwrap_or(fallback[index]);
                    if let Some(c) = Rgba::from_hex(hex) {
                        *zone = rgb(c);
                    }
                }
                preysense_lighting::layouts::ZoneLayout::spread(
                    &zones[..count],
                    &mut self.static_frame,
                    count,
                );
            } else {
                for (&cell, hex) in &dev.led_colors {
                    if let Some(slot) = self.static_frame.get_mut(cell as usize)
                        && let Some(c) = Rgba::from_hex(hex)
                    {
                        *slot = rgb(c);
                    }
                }
            }
        }
        self.restore_keyboard_preview();
    }

    pub fn shows_live_keyboard(&self) -> bool {
        self.preview_active
            && !self.keyboard_off
            && self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::Lighting
    }

    pub fn display_keyboard_frame(&mut self, cells: &[LightingRgb; 128]) -> bool {
        self.shows_live_keyboard()
            && self.active_drag.is_none()
            && self.keyboard_canvas.update_live_frame(cells)
    }

    fn next_sample_press_slice(&mut self, elapsed_ms: u64, out: &mut [usize; 1]) -> usize {
        if elapsed_ms >= self.next_sample_press_ms {
            let cells = sample_typing_cells();
            if !cells.is_empty() {
                out[0] = cells[self.sample_press_cursor % cells.len()];
                self.sample_press_cursor = self.sample_press_cursor.wrapping_add(1);
                self.next_sample_press_ms = elapsed_ms + 240;
                return 1;
            }
        }
        0
    }

    /// Only local previews need a simulation clock. The Lighting tab consumes actual deliveries.
    pub fn has_uninitialized_animation(&self) -> bool {
        self.last_anim_now_ms.is_none()
    }

    pub fn needs_animation_tick(&self) -> bool {
        if !self.preview_active {
            return false;
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            match self.editor.workspace_tab {
                LightingWorkspaceTab::EffectGallery => {
                    if !self.editor.gallery_initialized || self.gallery_entries.is_empty() {
                        return true;
                    }
                    !self
                        .filtered_gallery_indices(self.last_locale.get())
                        .is_empty()
                }
                LightingWorkspaceTab::Animations => {
                    self.editor.playing && !self.editor.frames.is_empty()
                }
                LightingWorkspaceTab::Lighting => {
                    !self.keyboard_off && self.hardware_preview_gallery_id().is_some()
                }
            }
        } else {
            !self.is_current_device_off()
                && self
                    .secondary_preview
                    .should_animate(self.preview_active, true)
        }
    }

    /// Advances live animated previews for visible Effect Gallery
    /// tiles, Animations tab playback, or the active secondary device preview.
    pub fn tick_animation(&mut self, now_ms: u64) -> bool {
        if !self.needs_animation_tick() {
            return false;
        }
        let origin = *self.anim_origin_ms.get_or_insert(now_ms);
        let elapsed_ms = now_ms.saturating_sub(origin);
        let delta_ms = match self.last_anim_now_ms {
            Some(prev) => now_ms.saturating_sub(prev),
            None if self.editor.workspace_tab == LightingWorkspaceTab::Animations => 0,
            None => 16,
        };
        self.last_anim_now_ms = Some(now_ms);
        let now_sec = elapsed_ms as f64 / 1000.0;
        let dt_sec = delta_ms.min(100) as f64 / 1000.0;

        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            return self.secondary_preview.tick(now_sec);
        }

        if self.editor.workspace_tab == LightingWorkspaceTab::Animations {
            return self.tick_animation_editor_playback(delta_ms.min(100) as f64);
        }

        if self.editor.workspace_tab == LightingWorkspaceTab::Lighting {
            if let Some(frame) = self.render_hardware_mock_frame(now_sec, dt_sec) {
                return self.keyboard_canvas.update_live_frame(&frame);
            }
            return false;
        }

        self.ensure_gallery_initialized();
        let locale = self.last_locale.get();
        let ctx = HwViewContext {
            locale,
            ..Default::default()
        };
        let bounds = self.effective_bounds(&ctx);
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let gl = self.gallery_layout(bounds, content_top, &ctx);
        self.gallery_scroll.viewport_height = gl.viewport.height;
        self.gallery_scroll.content_height = gl.content_height;
        self.gallery_scroll.scroll_by(0.0);
        let scroll_y = self.gallery_scroll.scroll_y;
        let filtered = self.filtered_gallery_indices(locale);
        if filtered.is_empty() {
            self.release_gallery_thumbnails();
            return false;
        }

        // Release thumbnails that were filtered out immediately.
        let mut is_filtered = vec![false; self.gallery_entries.len()];
        for &idx in &filtered {
            is_filtered[idx] = true;
        }
        for (idx, entry) in self.gallery_entries.iter_mut().enumerate() {
            if !is_filtered[idx] && entry.thumbnail.holds_state() {
                entry.thumbnail.release();
            }
        }

        let mut presses = [0usize; 1];
        let press_len = self.next_sample_press_slice(elapsed_ms, &mut presses);
        let press_slice = &presses[..press_len];

        let settings = self.gallery_effect_settings();
        let mut changed = false;
        for (vis_idx, entry_idx) in filtered.into_iter().enumerate() {
            let tile = gallery_tile_rect(&gl, vis_idx, scroll_y);
            let in_view =
                tile.bottom() >= gl.viewport.y - 20.0 && tile.y <= gl.viewport.bottom() + 20.0;
            let entry = &mut self.gallery_entries[entry_idx];
            if in_view {
                changed |= entry
                    .thumbnail
                    .advance(now_sec, dt_sec, &settings, true, press_slice);
                entry.thumbnail.last_seen_seconds = now_sec;
            } else if entry.thumbnail.holds_state()
                && now_sec - entry.thumbnail.last_seen_seconds > GALLERY_OFFSCREEN_EVICT_SECS
            {
                entry.thumbnail.release();
            }
        }
        changed
    }

    /// Deterministic keyboard handler for Effect Gallery `SearchBox` (`Ctrl+F`, typing, Backspace, Escape).
    pub fn handle_gallery_key_down(&mut self, vk: u16, ctrl_held: bool, shift_held: bool) -> bool {
        if self.editor.device_tab != LightingDeviceTab::Keyboard
            || self.editor.workspace_tab != LightingWorkspaceTab::EffectGallery
        {
            return false;
        }
        // Ctrl+F focuses the SearchBox.
        if ctrl_held && vk == 0x46 {
            self.focus_gallery_search();
            return true;
        }
        if !self.gallery_search.inner.focused {
            return false;
        }
        match vk {
            0x08 if ctrl_held => {
                self.gallery_search.inner.clear();
                self.reset_gallery_scroll_to_top();
                true
            }
            0x08 => {
                self.gallery_search.inner.backspace();
                self.reset_gallery_scroll_to_top();
                true
            }
            0x2E => {
                self.gallery_search.inner.delete_forward();
                self.reset_gallery_scroll_to_top();
                true
            }
            0x25 => {
                self.gallery_search.inner.move_caret(-1);
                true
            }
            0x27 => {
                self.gallery_search.inner.move_caret(1);
                true
            }
            0x24 => {
                self.gallery_search.inner.caret_char_index = 0;
                true
            }
            0x23 => {
                self.gallery_search.inner.caret_char_index =
                    self.gallery_search.inner.text().chars().count();
                true
            }
            0x20 => {
                self.gallery_search.inner.insert_char(' ');
                self.reset_gallery_scroll_to_top();
                true
            }
            0x30..=0x39 if !ctrl_held && !shift_held => {
                self.gallery_search.inner.insert_char(vk as u8 as char);
                self.reset_gallery_scroll_to_top();
                true
            }
            0x41..=0x5A if !ctrl_held => {
                let ch = if shift_held {
                    vk as u8 as char
                } else {
                    (vk as u8 as char).to_ascii_lowercase()
                };
                self.gallery_search.inner.insert_char(ch);
                self.reset_gallery_scroll_to_top();
                true
            }
            0xBD if !ctrl_held => {
                self.gallery_search
                    .inner
                    .insert_char(if shift_held { '_' } else { '-' });
                self.reset_gallery_scroll_to_top();
                true
            }
            0xBE if !ctrl_held && !shift_held => {
                self.gallery_search.inner.insert_char('.');
                self.reset_gallery_scroll_to_top();
                true
            }
            _ => false,
        }
    }

    fn body_content_height_dip(&self, bounds_width: f32) -> f32 {
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => {
                    let pad = SpacingTokens::CARD_PADDING;
                    let deck_w =
                        (bounds_width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(120.0);
                    let canvas_h = self
                        .keyboard_canvas
                        .preferred_height((deck_w - 16.0).max(100.0))
                        .clamp(160.0, 292.0);
                    let deck_h = 8.0 + HEADER_HEIGHT + 6.0 + canvas_h + 8.0;
                    let vis = self.visibility();
                    let mut left_body_h = 30.0;
                    if self.active_effect == KeyboardEffectKind::StaticColor {
                        left_body_h += 10.0 + 30.0;
                    }
                    left_body_h += 10.0 + 22.0 + 30.0;
                    if self.show_keyboard_direction_selector() {
                        left_body_h += 10.0 + 30.0;
                    }
                    if vis.show_speed_slider {
                        left_body_h += 8.0 + 22.0 + 30.0;
                    }
                    if self.show_typing_overlay() {
                        left_body_h += 10.0 + 30.0;
                    }
                    let min_right_h = if vis.show_colors_section { 196.0 } else { 0.0 };
                    let controls_h = (pad * 2.0 + left_body_h).max(min_right_h);
                    deck_h + SpacingTokens::MAIN_SECTION_MARGIN + controls_h
                }
                LightingWorkspaceTab::EffectGallery => 0.0,
                LightingWorkspaceTab::Animations => {
                    if self.editor.frames.is_empty() {
                        50.0 + 8.0 + 360.0
                    } else {
                        let deck_w =
                            (bounds_width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal())
                                .max(120.0);
                        let canvas_h = self
                            .keyboard_canvas
                            .preferred_height((deck_w - ANIM_DECK_PAD * 2.0).max(100.0))
                            .clamp(160.0, 292.0);
                        let deck_h = ANIM_DECK_PAD + 32.0 + 8.0 + canvas_h + ANIM_DECK_PAD;
                        50.0 + 8.0 + deck_h + 8.0 + 104.0 + 8.0 + 286.0
                    }
                }
            }
        } else {
            SECONDARY_PREVIEW_CARD_H
                + SpacingTokens::MAIN_SECTION_MARGIN
                + self.secondary_controls_card_h()
        }
    }

    fn body_viewport(&self, bounds: DipRect, content_y: f32) -> Option<EditorViewport> {
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
        {
            return None;
        }
        let body_h = self.body_content_height_dip(bounds.width);
        Some(EditorViewport::with_footer_height(
            bounds,
            content_y - bounds.y,
            body_h + 4.0,
            self.body_scroll_y,
            0.0,
        ))
    }

    fn body_top_y(&self, bounds: DipRect, content_y: f32) -> (Option<EditorViewport>, f32) {
        if let Some(vp) = self.body_viewport(bounds, content_y) {
            let top = content_y - vp.scroll.scroll_y;
            (Some(vp), top)
        } else {
            (None, content_y)
        }
    }

    fn nav_geometry(&self, bounds: DipRect) -> (DipRect, Option<DipRect>, Option<DipRect>, f32) {
        let bar = title_bar_rect(bounds);
        let mut y = bar.bottom() + 6.0;
        let dt_rect = if self.show_device_tabs() {
            let r = standard_content_rect(bounds, y, SpacingTokens::COMPACT_SELECTION_HEIGHT);
            y = r.bottom() + 8.0;
            Some(r)
        } else {
            None
        };
        let ws_rect = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            let r = workspace_tabs_rect_at(y, bounds);
            y = r.bottom() + 8.0;
            Some(r)
        } else {
            None
        };
        (bar, dt_rect, ws_rect, y)
    }

    fn gallery_layout(&self, bounds: DipRect, top_y: f32, ctx: &HwViewContext) -> GalleryLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let card_h = (bounds.bottom() - SpacingTokens::WINDOW_CONTENT_MARGIN.bottom - top_y)
            .max(pad * 2.0 + SpacingTokens::STANDARD_ACTION_HEIGHT + 120.0);
        let card = standard_content_rect(bounds, top_y, card_h);
        let inner_x = card.x + pad;
        let inner_w = (card.width - pad * 2.0).max(120.0);
        let search_rect = DipRect::new(
            inner_x,
            card.y + pad,
            inner_w,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        );

        let pills_top = search_rect.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        let customize_rect = DipRect::new(
            inner_x + inner_w - GALLERY_CUSTOMIZE_W,
            pills_top,
            GALLERY_CUSTOMIZE_W,
            GALLERY_CHIP_HEIGHT,
        );
        let pills_max_w =
            (inner_w - GALLERY_CUSTOMIZE_W - SpacingTokens::FOOTER_ACTION_GAP).max(80.0);
        let mut pills = Vec::with_capacity(self.gallery_categories.len());
        let mut px = inner_x;
        let mut py = pills_top;
        let row_right = inner_x + pills_max_w;
        for (idx, pill) in self.gallery_categories.iter().enumerate() {
            let pw = estimate_pill_width(ctx.tr(pill.label_key), pills_max_w);
            if px > inner_x && px + pw > row_right + 0.5 {
                px = inner_x;
                py += GALLERY_CHIP_HEIGHT + GALLERY_PILL_GAP;
            }
            pills.push((idx, DipRect::new(px, py, pw, GALLERY_CHIP_HEIGHT)));
            px += pw + GALLERY_PILL_GAP;
        }
        let pills_bottom = (py + GALLERY_CHIP_HEIGHT).max(customize_rect.bottom());

        let viewport_y = pills_bottom + SpacingTokens::CONTROL_GAP;
        let viewport_h = (card.bottom() - pad - viewport_y).max(80.0);
        let right_edge = card.right() - pad;
        let grid_w = (inner_w - GALLERY_SCROLLBAR_GUTTER).max(100.0);
        let cols = (((grid_w + GALLERY_TILE_GAP) / (GALLERY_MIN_TILE_W + GALLERY_TILE_GAP)).floor()
            as usize)
            .clamp(1, GALLERY_MAX_COLS);
        let tile_w = ((grid_w - GALLERY_TILE_GAP * (cols - 1) as f32) / cols as f32).max(100.0);
        let viewport = DipRect::new(inner_x, viewport_y, grid_w, viewport_h);
        let scrollbar_track = DipRect::new(
            right_edge - GALLERY_SCROLLBAR_WIDTH,
            viewport_y,
            GALLERY_SCROLLBAR_WIDTH,
            viewport_h,
        );
        let visible_count = self.filtered_gallery_indices(ctx.locale).len();
        let content_height = gallery_content_height(visible_count, cols, GALLERY_TILE_H);

        GalleryLayout {
            card,
            search_rect,
            customize_rect,
            pills,
            viewport,
            scrollbar_track,
            cols,
            tile_w,
            tile_h: GALLERY_TILE_H,
            content_height,
        }
    }

    fn supports_animations(&self) -> bool {
        matches!(self.keyboard_canvas.zone_count, 0 | 3 | 4)
    }

    fn effect_kind_for_id(&self, id: &str) -> KeyboardEffectKind {
        if id.eq_ignore_ascii_case("mode") || id.eq_ignore_ascii_case("hw:mode") {
            return KeyboardEffectKind::HardwareNative {
                supports_color: false,
            };
        }
        if id.eq_ignore_ascii_case("static") || id.eq_ignore_ascii_case("custom") {
            return KeyboardEffectKind::StaticColor;
        }
        if id.to_ascii_lowercase().starts_with("hw:") {
            let supports_color = self
                .hardware_effects
                .iter()
                .find(|(hid, _, _)| hid.eq_ignore_ascii_case(id))
                .is_some_and(|&(_, _, sc)| sc);
            return KeyboardEffectKind::HardwareNative { supports_color };
        }
        if self.keyboard_canvas.zone_count > 0
            && let Some(supports_color) = zone_hardware_supports_color(id)
        {
            return KeyboardEffectKind::HardwareNative { supports_color };
        }
        if id.eq_ignore_ascii_case("animation") {
            return KeyboardEffectKind::StandardAnimated {
                manual_color_count: 0,
            };
        }
        if self.keyboard_canvas.zone_count == 0
            && let Some(&(_, _, kind)) = EFFECT_CHOICES
                .iter()
                .find(|&&(cid, _, _)| cid.eq_ignore_ascii_case(id))
        {
            return kind;
        }
        if let Some(fx) = EffectRegistry::create(id) {
            if let Some((_, supports_color)) = fx.built_in_effect() {
                KeyboardEffectKind::HardwareNative { supports_color }
            } else if fx.uses_audio() {
                KeyboardEffectKind::MusicReactive
            } else if fx.uses_keys() {
                KeyboardEffectKind::TypingReactive
            } else {
                KeyboardEffectKind::StandardAnimated {
                    manual_color_count: 1,
                }
            }
        } else {
            KeyboardEffectKind::StaticColor
        }
    }

    /// Returns `true` when direct key/zone painting tools apply on the Lighting tab.
    /// Hidden for `Custom Animation` and non-static animated/reactive/hardware effects.
    pub fn show_paint_tools(&self) -> bool {
        self.active_effect == KeyboardEffectKind::StaticColor
            && (self.selected_effect_id.eq_ignore_ascii_case("static")
                || self.selected_effect_id.eq_ignore_ascii_case("custom"))
    }

    fn sync_canvas_interactivity(&mut self) {
        self.keyboard_canvas.interactive = match self.editor.workspace_tab {
            LightingWorkspaceTab::Animations => !self.editor.frames.is_empty(),
            LightingWorkspaceTab::Lighting => self.show_paint_tools(),
            LightingWorkspaceTab::EffectGallery => false,
        };
    }

    pub fn show_typing_overlay(&self) -> bool {
        let id = self.selected_effect_id.as_str();
        !matches!(
            self.active_effect,
            KeyboardEffectKind::HardwareNative { .. }
                | KeyboardEffectKind::TypingReactive
                | KeyboardEffectKind::RippleAcross
                | KeyboardEffectKind::ZoneFlash
        ) && !self
            .gallery_entries
            .iter()
            .any(|e| e.id.eq_ignore_ascii_case(id) && e.uses_keys)
            && !EffectRegistry::create(id).is_some_and(|fx| fx.uses_keys())
    }

    pub fn active_overlay_color_caps(&self) -> EffectColorCapabilities {
        let Some((id, _)) = self
            .typing_overlay_choices
            .get(self.selected_typing_overlay_index)
        else {
            return effect_color_capabilities("none");
        };
        effect_color_capabilities(id)
    }

    pub fn show_overlay_settings_button(&self) -> bool {
        let caps = self.active_overlay_color_caps();
        self.selected_typing_overlay_index > 0
            && (caps.color_slot_count > 0 || caps.supports_auto_color)
    }

    fn manual_colors_disabled(&self) -> bool {
        let caps = self.effect_color_caps();
        caps.supports_auto_color && (self.auto_color || caps.auto_only)
    }

    fn overlay_manual_colors_disabled(&self) -> bool {
        self.overlay_auto_color || self.active_overlay_color_caps().auto_only
    }

    fn static_alias(&self, id: &str) -> bool {
        ["static", "custom", "hw:0", "hw:-1"]
            .iter()
            .any(|s| id.eq_ignore_ascii_case(s))
            || self
                .hardware_effects
                .iter()
                .any(|(hw, label, _)| hw.eq_ignore_ascii_case(id) && is_static_label(label))
    }

    pub fn effect_color_caps(&self) -> EffectColorCapabilities {
        if matches!(self.active_effect, KeyboardEffectKind::HardwareNative { .. }) {
            return EffectColorCapabilities {
                color_slot_count: 0,
                supports_auto_color: false,
                auto_only: false,
            };
        }
        effect_color_capabilities(&self.selected_effect_id)
    }

    /// Hydrates keyboard, secondary devices, color slots, auto-color, and typing
    /// overlay settings from persisted configuration (defaulting all devices to Mode).
    pub fn sync_from_lighting_config(&mut self, cfg: &preysense_config::schema::LightingSection) {
        let tag = cfg.keyboard.effect_tag.trim();
        let next_id = if tag.is_empty()
            || tag.eq_ignore_ascii_case("MODE")
            || tag.eq_ignore_ascii_case("HW:Mode")
        {
            "mode".to_owned()
        } else if self.static_alias(tag) {
            "static".to_owned()
        } else {
            tag.to_owned()
        };
        self.selected_static_preset_index = if tag.eq_ignore_ascii_case("static") {
            STATIC_PRESET_CHOICES
                .iter()
                .position(|(name, _, _)| name.eq_ignore_ascii_case(&cfg.keyboard.preset_theme))
                .unwrap_or(0)
        } else {
            0
        };
        self.selected_effect_id = next_id.clone();
        self.active_effect = self.effect_kind_for_id(&next_id);
        self.auto_color = cfg.keyboard.auto_color;
        if let Some(dir) = cfg.keyboard.direction {
            self.keyboard_direction = dir.clamp(0, 5) as u8;
        }
        let level = (f64::from(cfg.keyboard.speed) / 10.0)
            .round()
            .clamp(1.0, 10.0);
        if !self.speed_slider.debounce.is_drag_active() {
            self.speed_slider.set_value_from_code(level);
        } else {
            self.speed_slider.committed_value = level;
        }
        self.overlay_auto_color = cfg.keyboard.overlay_auto_color;
        if let Some(c) = Rgba::from_hex(&cfg.keyboard.overlay_color_hex) {
            self.overlay_color = c;
            self.overlay_wheel.selected = c;
            self.overlay_wheel.draft = c;
            self.overlay_hex_input.set_text(c.to_rgb_hex());
        }
        let hexes = [
            &cfg.keyboard.selected_color_hex,
            &cfg.keyboard.secondary_color_hex,
            &cfg.keyboard.third_color_hex,
            &cfg.keyboard.fourth_color_hex,
        ];
        for (slot, hex) in hexes.into_iter().enumerate() {
            if let Some(c) = Rgba::from_hex(hex) {
                self.effect_color_slots[slot] = c;
            }
        }
        self.load_static_frame(cfg);
        let active_slot = self.active_color_slot.min(3);
        self.color_wheel.selected = self.effect_color_slots[active_slot];
        self.color_wheel.draft = self.effect_color_slots[active_slot];
        self.hex_input
            .set_text(self.effect_color_slots[active_slot].to_rgb_hex());
        if !self.show_typing_overlay() {
            self.typing_overlay_popup_open = false;
            self.overlay_settings_popup_open = false;
        }
        self.sync_canvas_interactivity();

        // Secondary devices default to FollowMode (-2 = "Mode").
        let keys = ["turbo_key", "cover", "light_bar"];
        for (dev_idx, key) in keys.into_iter().enumerate() {
            let dev_cfg = cfg.devices.get(key);
            let target_mode = dev_cfg
                .map(|c| c.mode)
                .unwrap_or(SECONDARY_MODE_FOLLOW_VALUE);
            let is_off = dev_cfg.is_some_and(|c| !c.enabled);
            let software_id = dev_cfg
                .and_then(|c| c.software_effect_id.as_deref())
                .map(str::trim)
                .filter(|id| !id.is_empty());
            let opts = &self.secondary_mode_options[dev_idx];
            let sel = if dev_cfg.is_some_and(|c| c.sync_with_keyboard) {
                opts.iter()
                    .position(|o| o.kind == SecondaryLightingModeKind::SyncWithKeyboard)
            } else if let Some(id) = software_id {
                opts.iter().position(|o| {
                    o.software_effect_id
                        .as_deref()
                        .is_some_and(|e| e.eq_ignore_ascii_case(id))
                })
            } else {
                opts.iter()
                    .position(|o| o.software_effect_id.is_none() && o.value == target_mode)
            }
            .or_else(|| {
                opts.iter()
                    .position(|o| o.kind == SecondaryLightingModeKind::FollowMode)
            })
            .unwrap_or(0);
            self.secondary_mode_selected_index[dev_idx] = sel;
            self.secondary_off_by_device[dev_idx] = is_off;
            let (s_min, s_max) = self.secondary_mode_options[dev_idx]
                .get(sel)
                .map_or((1, 5), |o| {
                    if o.kind == SecondaryLightingModeKind::SoftwareEffect {
                        (0, 100)
                    } else if o.speed_max > o.speed_min {
                        (o.speed_min, o.speed_max)
                    } else {
                        (1, 5)
                    }
                });
            let device = &mut self.secondary_devices[dev_idx];
            device.color = dev_cfg
                .and_then(|c| Rgba::from_hex(&c.color_hex))
                .unwrap_or(Rgba::from_rgb(0, 180, 216));
            device.brightness = dev_cfg.map_or(100, |c| c.brightness.min(100) as u8);
            let raw_speed = dev_cfg.map_or(50, |c| c.speed.min(100) as u8);
            device.speed_percent = raw_speed;
            device.speed = secondary_speed_preview_multiplier(raw_speed);
            device.speed_level = dev_cfg
                .and_then(|c| c.animation_speed_level)
                .map(|l| f64::from(l.clamp(s_min, s_max)))
                .unwrap_or_else(|| secondary_speed_from_percent(u32::from(raw_speed), s_min, s_max));
            device.direction = dev_cfg
                .and_then(|c| c.direction)
                .map_or(1, |d| d.clamp(0, 5) as u8);
            device.random_colors = dev_cfg.is_some_and(|c| c.random_colors);
        }
        self.sync_all_bar_leds = cfg.devices.get("light_bar").is_some_and(|c| c.sync_leds);
        self.bar_colors.clear();
        if let Some(bar) = cfg.devices.get("light_bar").filter(|bar|bar.individual_colors && !bar.sync_leds) {
            self.bar_colors.clone_from(&bar.led_colors);
        }
        self.refresh_secondary_preview();
    }

    pub fn typing_overlay_choices(&self) -> &[(String, String)] {
        &self.typing_overlay_choices
    }

    fn typing_overlay_labels(&self, ctx: &HwViewContext) -> Vec<String> {
        self.typing_overlay_choices
            .iter()
            .enumerate()
            .map(|(idx, (_, label))| {
                if idx == 0 {
                    ctx.tr(StringKey::Off).to_string()
                } else {
                    label.clone()
                }
            })
            .collect()
    }

    fn effect_choices(&self) -> Vec<(String, String, KeyboardEffectKind)> {
        self.ensure_effect_choices_cached();
        self.effect_choices_cache
            .borrow()
            .as_ref()
            .cloned()
            .unwrap_or_default()
    }

    fn ensure_effect_choices_cached(&self) {
        if self.effect_choices_cache.borrow().is_some() {
            return;
        }
        let zone_count = self.keyboard_canvas.zone_count as usize;
        let mut out: Vec<(String, String, KeyboardEffectKind)> = vec![
            (
                "mode".to_string(),
                "Mode".to_string(),
                KeyboardEffectKind::HardwareNative {
                    supports_color: false,
                },
            ),
            (
                "static".to_string(),
                "Static Color".to_string(),
                KeyboardEffectKind::StaticColor,
            ),
        ];
        let mut seen: HashSet<String> = out
            .iter()
            .map(|(id, _, _)| id.to_ascii_lowercase())
            .collect();
        for (hw_id, hw_label, supports_color) in &self.hardware_effects {
            if hw_label.trim().eq_ignore_ascii_case("off")
                || is_static_label(hw_label)
                || hw_id.eq_ignore_ascii_case("hw:-1")
                || hw_id.eq_ignore_ascii_case("hw:0")
            {
                continue;
            }
            let key = hw_id.to_ascii_lowercase();
            if seen.insert(key) {
                let display_label = self
                    .zone_gallery_display_name_for_hw_id(hw_id)
                    .map(str::to_owned)
                    .unwrap_or_else(|| hw_label.clone());
                out.push((
                    hw_id.clone(),
                    display_label,
                    KeyboardEffectKind::HardwareNative {
                        supports_color: *supports_color,
                    },
                ));
            }
        }
        if zone_count == 0 {
            for &(id, label, kind) in EFFECT_CHOICES {
                let key = id.to_ascii_lowercase();
                if seen.insert(key) {
                    out.push((id.to_string(), normalize_lighting_display_name(label), kind));
                }
            }
        }
        for id in EffectRegistry::ids_for_zone_count(zone_count) {
            if id.eq_ignore_ascii_case("custom") {
                continue;
            }
            let key = id.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            if let Some(fx) = EffectRegistry::create(id) {
                let kind = self.effect_kind_for_id(fx.id());
                out.push((
                    fx.id().to_string(),
                    normalize_lighting_display_name(fx.name()),
                    kind,
                ));
            }
        }
        *self.effect_choices_cache.borrow_mut() = Some(out);
    }

    pub fn can_edit_effect_as_animation(&self, id: &str) -> bool {
        if !self.supports_animations()
            || id.eq_ignore_ascii_case("mode")
            || id.eq_ignore_ascii_case("static")
            || id.eq_ignore_ascii_case("custom")
            || id.eq_ignore_ascii_case("animation")
        {
            return false;
        }
        if let Some(entry) = self
            .gallery_entries
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(id))
        {
            return !entry.is_hardware
                && !entry.uses_audio
                && !entry.uses_keys
                && entry.category != EffectCategory::SCREEN;
        }
        EffectRegistry::create(id).is_some_and(|fx| {
            fx.built_in_effect().is_none()
                && !fx.uses_audio()
                && !fx.uses_keys()
                && fx.category() != EffectCategory::SCREEN
        })
    }

    fn can_edit_selected_as_animation(&self) -> bool {
        self.can_edit_effect_as_animation(&self.selected_effect_id)
    }

    pub fn edit_effect_as_animation(&mut self, effect_id: &str, duration_secs: f64) -> bool {
        if !self.can_edit_effect_as_animation(effect_id) {
            return false;
        }
        let Some(mut fx) = EffectRegistry::create(effect_id) else {
            return false;
        };
        let duration = if duration_secs.is_finite() {
            duration_secs.clamp(0.5, 30.0)
        } else {
            10.0
        };
        let settings = self.gallery_effect_settings();
        let mut frame = preysense_lighting::effects::Frame::new();
        const SIM_RATE: usize = 60;
        const SAMPLE_EVERY: usize = 6;
        let delta = 1.0 / SIM_RATE as f64;
        let sample_ms = (delta * SAMPLE_EVERY as f64 * 1000.0).round() as u32;
        let sample_count =
            ((duration * SIM_RATE as f64 / SAMPLE_EVERY as f64).round() as usize).clamp(1, 500);
        let mut generated: Vec<AnimationFrameState> = Vec::with_capacity(sample_count);
        for step in 0..(sample_count * SAMPLE_EVERY) {
            let t = step as f64 * delta;
            frame.fill(preysense_lighting::effects::RGB_BLACK);
            let mut ctx = preysense_lighting::effects::EffectContext {
                time: t * settings.speed,
                real_time: t,
                delta_time: delta,
                settings: &settings,
                audio: None,
                presses: &[],
                screen: None,
            };
            fx.render(&mut frame, &mut ctx);
            if step % SAMPLE_EVERY != 0 {
                continue;
            }
            let cells: Vec<[u8; 3]> = frame.cells().iter().map(|c| [c.r, c.g, c.b]).collect();
            if let Some(prev) = generated.last_mut()
                && prev.cells == cells
                && prev.hold_ms.saturating_add(sample_ms) <= 60_000
            {
                prev.hold_ms = prev.hold_ms.saturating_add(sample_ms);
            } else {
                generated.push(AnimationFrameState {
                    hold_ms: 0,
                    fade_ms: sample_ms,
                    cells,
                });
            }
        }
        if generated.is_empty() {
            return false;
        }
        let doc_name = normalize_lighting_display_name(fx.name());
        self.editor.frames = generated.clone();
        self.editor.selected_frame = 0;
        self.anim_playback_elapsed_ms = 0.0;
        self.anim_playhead_frame = Some(0);
        self.last_anim_now_ms = None;
        self.animation_documents.push(AnimationDocumentEntry {
            name: doc_name,
            frames: generated,
            music_sync_index: self.anim_music_sync_index,
            typing_overlay_index: self.anim_typing_overlay_index,
        });
        self.selected_animation_index = self.animation_documents.len() - 1;
        self.select_workspace_tab(LightingWorkspaceTab::Animations);
        self.editor.playing = true;
        self.emit_commit_animation(true);
        true
    }

    pub fn edit_selected_effect_as_animation_with_duration(&mut self, duration_secs: f64) -> bool {
        let id = self.selected_effect_id.clone();
        self.edit_effect_as_animation(&id, duration_secs)
    }

    fn effect_label(&self, ctx: &HwViewContext) -> String {
        if self.selected_effect_id.eq_ignore_ascii_case("mode")
            || self.selected_effect_id.eq_ignore_ascii_case("hw:mode")
        {
            return ctx.tr(StringKey::Mode).to_string();
        }
        self.ensure_effect_choices_cached();
        if let Some((_, label, _)) = self
            .effect_choices_cache
            .borrow()
            .as_ref()
            .and_then(|list| {
                list.iter()
                    .find(|(id, _, _)| id.eq_ignore_ascii_case(&self.selected_effect_id))
            })
        {
            if self.selected_effect_id.eq_ignore_ascii_case("static") {
                return ctx.tr(StringKey::Lighting_Fx_static).to_string();
            }
            return label.clone();
        }
        match self.active_effect {
            KeyboardEffectKind::StaticColor => ctx.tr(StringKey::Lighting_Fx_static).to_string(),
            KeyboardEffectKind::RippleAcross => ctx.tr(StringKey::Ripple).to_string(),
            KeyboardEffectKind::ZoneFlash => "Zone Flash".to_string(),
            KeyboardEffectKind::TypingReactive => {
                ctx.tr(StringKey::Lighting_Tag_Typing).to_string()
            }
            KeyboardEffectKind::MusicReactive => ctx.tr(StringKey::Lighting_Tag_Music).to_string(),
            KeyboardEffectKind::StandardAnimated { .. } => "Animated".to_string(),
            KeyboardEffectKind::HardwareNative { .. } => "Hardware".to_string(),
        }
    }

    fn effect_selected_index(&self) -> usize {
        self.ensure_effect_choices_cached();
        self.effect_choices_cache
            .borrow()
            .as_ref()
            .and_then(|list| {
                list.iter()
                    .position(|(id, _, _)| id.eq_ignore_ascii_case(&self.selected_effect_id))
            })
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
        // Right-aligned header actions: Paint, Erase, then icon-only Off on the rightmost edge.
        let off_btn = DipRect::new(
            header_row.right() - HEADER_OFF_BTN_W,
            header_row.y,
            HEADER_OFF_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let erase_btn = DipRect::new(
            off_btn.x - SpacingTokens::CONTROL_GAP - HEADER_TOOL_BTN_W,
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
        let demo_beat_btn = self.is_selected_effect_audio_reactive().then(|| {
            DipRect::new(
                off_btn.x - SpacingTokens::CONTROL_GAP - DEMO_BEAT_WIDTH,
                header_row.y,
                DEMO_BEAT_WIDTH,
                HEADER_TOOL_BTN_H,
            )
        });
        let canvas_top = header_row.bottom() + 6.0;
        let canvas_rect = DipRect::new(deck.x + deck_pad, canvas_top, canvas_w, canvas_h);

        let vis = self.visibility();
        let show_typing_ov = self.show_typing_overlay();
        let show_presets = self.active_effect == KeyboardEffectKind::StaticColor;
        let show_direction = self.show_keyboard_direction_selector();
        let effect_caps = self.effect_color_caps();
        let col_gap = 10.0_f32;
        let total_w = bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
        let left_w = if vis.show_colors_section {
            (total_w - col_gap) * 0.5
        } else {
            total_w
        };
        let row_y = deck.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        let mut left_body_h = 30.0; // effect row
        if show_presets {
            left_body_h += 10.0 + 30.0;
        }
        left_body_h += 10.0 + 22.0 + 30.0; // brightness header + track
        if show_direction {
            left_body_h += 10.0 + 30.0;
        }
        if vis.show_speed_slider {
            left_body_h += 8.0 + 22.0 + 30.0;
        }
        if show_typing_ov {
            left_body_h += 10.0 + 30.0;
        }
        let min_right_h = if vis.show_colors_section { 196.0 } else { 0.0 };
        let left_card_h = (pad * 2.0 + left_body_h).max(min_right_h);
        let left_base = standard_content_rect(bounds, row_y, left_card_h);
        let left_card = DipRect::new(left_base.x, left_base.y, left_w, left_base.height);
        let rw = left_card.width - pad * 2.0;

        let effect_row = DipRect::new(left_card.x + pad, left_card.y + pad, rw, 30.0);
        let effect_combo = combo_rect_for_row(effect_row, 150.0);
        let (preset_row, preset_combo, after_top_y) = if show_presets {
            let pr = DipRect::new(left_card.x + pad, effect_row.bottom() + 10.0, rw, 30.0);
            let pc = combo_rect_for_row(pr, 150.0);
            (Some(pr), Some(pc), pr.bottom())
        } else {
            (None, None, effect_row.bottom())
        };
        let brightness_header = DipRect::new(left_card.x + pad, after_top_y + 10.0, rw, 22.0);
        let brightness_track =
            DipRect::new(left_card.x + pad, brightness_header.bottom(), rw, 30.0);
        let (direction_row, direction_combo, after_dir_bottom) = if show_direction {
            let dr = DipRect::new(left_card.x + pad, brightness_track.bottom() + 10.0, rw, 30.0);
            let dc = combo_rect_for_row(dr, 175.0);
            (Some(dr), Some(dc), dr.bottom())
        } else {
            (None, None, brightness_track.bottom())
        };
        let (speed_header, speed_track, last_slider_bottom) = if vis.show_speed_slider {
            let sh = DipRect::new(left_card.x + pad, after_dir_bottom + 8.0, rw, 22.0);
            let st = DipRect::new(left_card.x + pad, sh.bottom(), rw, 30.0);
            (Some(sh), Some(st), st.bottom())
        } else {
            (None, None, after_dir_bottom)
        };
        let (typing_row, typing_combo, overlay_settings_btn) = if show_typing_ov {
            let tr = DipRect::new(left_card.x + pad, last_slider_bottom + 10.0, rw, 30.0);
            let gear_w = 30.0_f32;
            let gear = DipRect::new(tr.right() - gear_w, tr.y, gear_w, 30.0);
            let combo_w = (tr.width * 0.44)
                .clamp(130.0, 175.0)
                .min((gear.x - 6.0 - tr.x - 80.0).max(96.0));
            let tc = DipRect::new(gear.x - 6.0 - combo_w, tr.y, combo_w, 30.0);
            (Some(tr), Some(tc), Some(gear))
        } else {
            (None, None, None)
        };
        let (
            overlay_settings_popup,
            overlay_auto_row,
            overlay_wheel_rect,
            overlay_preview_rect,
            overlay_hex_rect,
            overlay_swatch_origin,
            overlay_swatch_width,
        ) = if let Some(gear) = overlay_settings_btn.filter(|_| self.overlay_settings_popup_open) {
            let ov_caps = self.active_overlay_color_caps();
            let show_ov_colors = ov_caps.color_slot_count > 0;
            let pop_w = (if show_ov_colors { 340.0_f32 } else { 248.0_f32 })
                .min((bounds.width - 16.0).max(220.0));
            let mut ph = 12.0_f32;
            if ov_caps.supports_auto_color {
                ph += 28.0 + if show_ov_colors { 10.0 } else { 0.0 };
            }
            if show_ov_colors {
                ph += 128.0;
            }
            ph += 12.0;
            let pop_x = (gear.right() - pop_w).clamp(
                bounds.x + 8.0,
                (bounds.right() - pop_w - 8.0).max(bounds.x + 8.0),
            );
            let pop_y = if gear.bottom() + 4.0 + ph <= bounds.bottom() - 8.0 {
                gear.bottom() + 4.0
            } else {
                (gear.y - 4.0 - ph).max(bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 4.0)
            };
            let pop = DipRect::new(pop_x, pop_y, pop_w, ph);
            let mut cur_y = pop.y + 12.0;
            let auto_r = if ov_caps.supports_auto_color {
                let r = DipRect::new(pop.x + 12.0, cur_y, pop.width - 24.0, 28.0);
                cur_y = r.bottom() + 10.0;
                Some(r)
            } else {
                None
            };
            if show_ov_colors {
                let wheel = DipRect::new(pop.x + 12.0, cur_y + 2.0, 124.0, 124.0);
                let side_x = wheel.right() + 12.0;
                let side_w = (pop.right() - 12.0 - side_x).max(112.0);
                let preview = DipRect::new(side_x, cur_y + 2.0, 28.0, 28.0);
                let hex = DipRect::new(
                    preview.right() + 8.0,
                    cur_y + 2.0,
                    (side_w - 36.0).max(76.0),
                    28.0,
                );
                let sw_origin = DipPoint::new(side_x, cur_y + 54.0);
                (
                    Some(pop),
                    auto_r,
                    Some(wheel),
                    Some(preview),
                    Some(hex),
                    Some(sw_origin),
                    side_w,
                )
            } else {
                (Some(pop), auto_r, None, None, None, None, 0.0)
            }
        } else {
            (None, None, None, None, None, None, 0.0)
        };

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
        let auto_color_row = right_card
            .filter(|_| effect_caps.supports_auto_color)
            .map(|rc| DipRect::new(rc.x + pad, rc.y + pad, rc.width - pad * 2.0, 26.0));
        let wheel_rect = right_card.filter(|_| vis.show_color_wheel).map(|rc| {
            let top_pad = auto_color_row.map_or(pad, |r| r.bottom() - rc.y + 4.0);
            let avail_h = (rc.height - top_pad - pad).max(80.0);
            let wsz = avail_h.clamp(92.0, ColorWheel::SIZE_DIP);
            DipRect::new(
                rc.x + pad + 10.0,
                rc.y + top_pad + (avail_h - wsz) * 0.5,
                wsz,
                wsz,
            )
        });
        let swatch_origin = right_card.zip(wheel_rect).map(|(rc, wr)| {
            let sx = wr.right() + 20.0;
            // Reserve room for two swatch rows (2×22 + gap) so row 2 never clips at card bottom.
            let sy = (wr.center_y() + 18.0).min(rc.bottom() - pad - 56.0);
            DipPoint::new(sx, sy)
        });
        let swatch_width = right_card
            .zip(swatch_origin)
            .map(|(rc, origin)| (rc.right() - pad - 8.0 - origin.x).max(112.0))
            .unwrap_or(140.0);
        let mut effect_slot_rects = [None; 4];
        if effect_caps.color_slot_count >= 1
            && let Some(origin) = swatch_origin
        {
            let count = usize::from(effect_caps.color_slot_count.min(4));
            for (slot, dst) in effect_slot_rects.iter_mut().enumerate().take(count) {
                *dst = Some(DipRect::new(
                    origin.x + slot as f32 * 28.0,
                    origin.y - 82.0,
                    22.0,
                    22.0,
                ));
            }
        }
        let hex_rect = swatch_origin.map(|origin| swatch_hex_rect(origin, swatch_width));

        LightingCardLayout {
            deck,
            header_row,
            demo_beat_btn,
            paint_btn,
            erase_btn,
            off_btn,
            canvas_rect,
            left_card,
            right_card,
            effect_row,
            effect_combo,
            preset_row,
            preset_combo,
            brightness_header,
            brightness_track,
            direction_row,
            direction_combo,
            speed_header,
            speed_track,
            typing_row,
            typing_combo,
            overlay_settings_btn,
            overlay_settings_popup,
            overlay_auto_row,
            overlay_wheel_rect,
            overlay_preview_rect,
            overlay_hex_rect,
            overlay_swatch_origin,
            overlay_swatch_width,
            auto_color_row,
            effect_slot_rects,
            wheel_rect,
            hex_rect,
            swatch_origin,
            swatch_width,
        }
    }

    fn animations_layout(&self, bounds: DipRect, top_y: f32) -> AnimationsLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let doc_card = standard_content_rect(bounds, top_y, 50.0);
        let doc_inner_y = doc_card.y + 9.0;
        let doc_menu_btn = DipRect::new(doc_card.right() - pad - 32.0, doc_inner_y, 32.0, 32.0);
        let doc_new_btn = DipRect::new(doc_menu_btn.x - 6.0 - 82.0, doc_inner_y, 82.0, 32.0);
        let doc_combo = DipRect::new(
            doc_card.x + pad,
            doc_inner_y,
            (doc_new_btn.x - 8.0 - (doc_card.x + pad)).max(120.0),
            32.0,
        );

        let body_y = doc_card.bottom() + 8.0;
        let empty_card = standard_content_rect(bounds, body_y, 360.0);
        let ebtn_w = 136.0_f32;
        let egap = 8.0_f32;
        let estart = empty_card.center_x() - (ebtn_w * 2.0 + egap) * 0.5;
        let ebtn_y = empty_card.center_y() + 28.0;
        let empty_new_btn = DipRect::new(estart, ebtn_y, ebtn_w, 34.0);
        let empty_import_btn = DipRect::new(estart + ebtn_w + egap, ebtn_y, ebtn_w, 34.0);

        let deck_pad = ANIM_DECK_PAD;
        let deck_w = (bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(120.0);
        let canvas_w = (deck_w - deck_pad * 2.0).max(100.0);
        let canvas_h = self
            .keyboard_canvas
            .preferred_height(canvas_w)
            .clamp(160.0, 292.0);
        let deck_h = deck_pad + 32.0 + 8.0 + canvas_h + deck_pad;
        let deck_card = standard_content_rect(bounds, body_y, deck_h);
        let tb_y = deck_card.y + deck_pad;
        let paint_btn = DipRect::new(deck_card.x + deck_pad, tb_y + 1.0, 78.0, 30.0);
        let erase_btn = DipRect::new(paint_btn.right() + 4.0, tb_y + 1.0, 78.0, 30.0);
        let undo_btn = DipRect::new(erase_btn.right() + 12.0, tb_y + 1.0, 30.0, 30.0);
        let redo_btn = DipRect::new(undo_btn.right() + 4.0, tb_y + 1.0, 30.0, 30.0);
        let play_btn = DipRect::new(deck_card.right() - deck_pad - 96.0, tb_y, 96.0, 32.0);
        let canvas_rect = DipRect::new(
            deck_card.x + deck_pad,
            tb_y + 32.0 + 8.0,
            canvas_w,
            canvas_h,
        );

        let strip_y = deck_card.bottom() + 8.0;
        let strip_card = standard_content_rect(bounds, strip_y, 104.0);
        let sh_y = strip_card.y + 10.0;
        let btn_step = 34.0_f32;
        let strip_menu_btn = DipRect::new(strip_card.right() - pad - 30.0, sh_y, 30.0, 30.0);
        let strip_later_btn = DipRect::new(strip_menu_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_earlier_btn = DipRect::new(strip_later_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_del_btn = DipRect::new(strip_earlier_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_paste_btn = DipRect::new(strip_del_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_copy_btn = DipRect::new(strip_paste_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_new_btn = DipRect::new(strip_copy_btn.x - btn_step, sh_y, 30.0, 30.0);
        let strip_header_left = DipRect::new(
            strip_card.x + pad,
            sh_y,
            (strip_new_btn.x - 8.0 - (strip_card.x + pad)).max(80.0),
            30.0,
        );

        let thumb_w = 88.0_f32;
        let thumb_h = 46.0_f32;
        let thumb_gap = 6.0_f32;
        let thumb_y = sh_y + 38.0;
        let strip_viewport = DipRect::new(
            strip_card.x + pad,
            thumb_y,
            (strip_card.width - pad * 2.0).max(40.0),
            thumb_h,
        );
        let strip_scrollbar_track = DipRect::new(
            strip_viewport.x,
            strip_viewport.bottom() + 4.0,
            strip_viewport.width,
            4.0,
        );
        let frame_count = self.editor.frames.len();
        let strip_content_width = if frame_count == 0 {
            0.0
        } else {
            frame_count as f32 * thumb_w + (frame_count - 1) as f32 * thumb_gap
        };
        let strip_max_scroll = (strip_content_width - strip_viewport.width).max(0.0);
        let scroll_x = self.anim_timeline_scroll_x.clamp(0.0, strip_max_scroll);
        let mut thumb_rects = Vec::with_capacity(frame_count);
        for i in 0..frame_count {
            thumb_rects.push(DipRect::new(
                strip_viewport.x - scroll_x + i as f32 * (thumb_w + thumb_gap),
                thumb_y,
                thumb_w,
                thumb_h,
            ));
        }

        let cards_y = strip_card.bottom() + 8.0;
        let total_w = (bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(200.0);
        let col_gap = 10.0_f32;
        let half_w = (total_w - col_gap) * 0.5;
        let card_h = 286.0_f32;
        let left_base = standard_content_rect(bounds, cards_y, card_h);
        let left_card = DipRect::new(left_base.x, left_base.y, half_w, card_h);
        let right_card = DipRect::new(
            left_card.right() + col_gap,
            left_card.y,
            total_w - half_w - col_gap,
            card_h,
        );

        let lrw = left_card.width - pad * 2.0;
        let combo_width = self.anim_selected_frame_combo_width(lrw, self.last_locale.get());
        let hold_y = left_card.y + pad + 32.0;
        let hold_box = DipRect::new(left_card.right() - pad - 84.0, hold_y, 84.0, 30.0);
        let hold_label = DipRect::new(
            left_card.x + pad,
            hold_y,
            (hold_box.x - (left_card.x + pad) - 8.0).max(40.0),
            30.0,
        );
        let fade_y = hold_y + 42.0;
        let fade_box = DipRect::new(left_card.right() - pad - 84.0, fade_y, 84.0, 30.0);
        let fade_label = DipRect::new(
            left_card.x + pad,
            fade_y,
            (fade_box.x - (left_card.x + pad) - 8.0).max(40.0),
            30.0,
        );
        let music_row = DipRect::new(left_card.x + pad, fade_y + 52.0, lrw, 32.0);
        let music_combo = combo_rect_for_row(music_row, combo_width);
        let typing_row = DipRect::new(left_card.x + pad, music_row.bottom() + 12.0, lrw, 32.0);
        let typing_combo = combo_rect_for_row(typing_row, combo_width);

        let rrw = right_card.width - pad * 2.0;
        let brush_wheel = DipRect::new(
            right_card.x + pad + 4.0,
            right_card.y + pad + 36.0,
            148.0,
            148.0,
        );
        let side_x = brush_wheel.right() + 16.0;
        let side_w = (right_card.right() - pad - side_x).max(100.0);
        let brush_preview = DipRect::new(side_x, brush_wheel.y + 8.0, 28.0, 28.0);
        let brush_hex = DipRect::new(
            brush_preview.right() + 8.0,
            brush_preview.y,
            (side_w - 36.0).max(76.0),
            28.0,
        );
        let brush_swatch_origin = DipPoint::new(side_x, brush_preview.bottom() + 26.0);
        let brush_bri_header = DipRect::new(
            right_card.x + pad,
            right_card.bottom() - pad - 50.0,
            rrw,
            20.0,
        );
        let brush_bri_track = DipRect::new(
            right_card.x + pad,
            right_card.bottom() - pad - 30.0,
            rrw,
            30.0,
        );

        AnimationsLayout {
            doc_card,
            doc_combo,
            doc_new_btn,
            doc_menu_btn,
            empty_card,
            empty_new_btn,
            empty_import_btn,
            deck_card,
            paint_btn,
            erase_btn,
            undo_btn,
            redo_btn,
            play_btn,
            canvas_rect,
            strip_card,
            strip_header_left,
            strip_new_btn,
            strip_copy_btn,
            strip_paste_btn,
            strip_del_btn,
            strip_earlier_btn,
            strip_later_btn,
            strip_menu_btn,
            strip_viewport,
            strip_scrollbar_track,
            strip_content_width,
            strip_max_scroll,
            thumb_rects,
            left_card,
            hold_label,
            hold_box,
            fade_label,
            fade_box,
            music_row,
            music_combo,
            typing_row,
            typing_combo,
            combo_width,
            right_card,
            brush_wheel,
            brush_preview,
            brush_hex,
            brush_swatch_origin,
            brush_swatch_width: side_w,
            brush_bri_header,
            brush_bri_track,
        }
    }

    fn show_bar_gradient(&self) -> bool {
        self.editor.device_tab == LightingDeviceTab::LightBar
            && self.has_lightbar_gradient
            && self.secondary_preview.led_colors.len() > 1
            && self
                .selected_secondary_mode(self.editor.device_tab)
                .is_some_and(SecondaryLightingModeOption::supports_per_led)
    }

    fn show_sync_all_leds(&self) -> bool {
        let tab = self.editor.device_tab;
        tab == LightingDeviceTab::LightBar
            && self
                .secondary_device_kind(tab)
                .zip(self.selected_secondary_mode(tab))
                .is_some_and(|(kind, opt)| {
                    secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
                        .show_sync_all_leds
                })
    }

    fn secondary_controls_card_h(&self) -> f32 {
        let pad = SpacingTokens::CARD_PADDING;
        let mut body = 22.0 + 8.0 + 30.0; // device title + gap + Effect row
        if self.current_secondary_show_brightness() {
            body += 10.0 + 22.0 + 30.0; // gap + brightness header + slider track
        }
        if self.show_secondary_speed() {
            body += 10.0 + 22.0 + 30.0; // gap + speed header + slider track
        }
        if self.show_secondary_direction() {
            body += 10.0 + 30.0; // gap + direction dropdown row
        }
        if self.show_secondary_random_colors() {
            body += 10.0 + 26.0; // gap + random colors switch row
        }
        if self.show_sync_all_leds() {
            body += 10.0 + 26.0; // gap + Sync All LEDs switch row
        }
        if self.show_bar_gradient() {
            body += 10.0 + 32.0; // gap + gradient button
        }
        pad * 2.0 + body
    }

    fn secondary_layout(&self, bounds: DipRect, top_y: f32) -> SecondaryLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let deck_pad = SECONDARY_CARD_PAD;
        let preview_card = standard_content_rect(bounds, top_y, SECONDARY_PREVIEW_CARD_H);
        let header_row = DipRect::new(
            preview_card.x + deck_pad,
            preview_card.y + deck_pad,
            (preview_card.width - deck_pad * 2.0).max(0.0),
            SECONDARY_HEADER_H,
        );
        let off_btn = DipRect::new(
            header_row.right() - HEADER_OFF_BTN_W,
            header_row.y,
            HEADER_OFF_BTN_W,
            HEADER_TOOL_BTN_H,
        );
        let well_y = header_row.bottom() + SECONDARY_HEADER_GAP;
        let preview_well = DipRect::new(
            preview_card.x + deck_pad,
            well_y,
            (preview_card.width - deck_pad * 2.0).max(0.0),
            SECONDARY_PREVIEW_HEIGHT_DIP + PREVIEW_WELL_PAD * 2.0,
        );
        let preview_inner = DipRect::new(
            preview_well.x + PREVIEW_WELL_PAD,
            preview_well.y + PREVIEW_WELL_PAD,
            (preview_well.width - PREVIEW_WELL_PAD * 2.0).max(0.0),
            SECONDARY_PREVIEW_HEIGHT_DIP,
        );
        let mut controls_card = standard_content_rect(
            bounds,
            preview_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            self.secondary_controls_card_h(),
        );
        let color_card = self.secondary_has_color().then(|| {
            let gap = SpacingTokens::MAIN_SECTION_MARGIN;
            controls_card.width = (controls_card.width - gap) * 0.5;
            DipRect::new(
                controls_card.right() + gap,
                controls_card.y,
                controls_card.width,
                controls_card.height,
            )
        });
        let wheel = color_card.map(|card| {
            let size = (card.height - 8.0).min(ColorWheel::SIZE_DIP);
            DipRect::new(
                card.x + pad + 10.0,
                card.center_y() - size * 0.5,
                size,
                size,
            )
        });
        let rw = controls_card.width - pad * 2.0;
        let mode_row = DipRect::new(
            controls_card.x + pad,
            controls_card.y + pad + 30.0,
            rw,
            30.0,
        );
        let mode_combo = combo_rect_for_row(mode_row, 180.0);
        let brightness_header =
            DipRect::new(controls_card.x + pad, mode_row.bottom() + 10.0, rw, 22.0);
        let brightness_track =
            DipRect::new(controls_card.x + pad, brightness_header.bottom(), rw, 30.0);
        let mut cursor_bottom = if self.current_secondary_show_brightness() {
            brightness_track.bottom()
        } else {
            mode_row.bottom()
        };
        let (speed_header, speed_track) = if self.show_secondary_speed() {
            let sh = DipRect::new(controls_card.x + pad, cursor_bottom + 10.0, rw, 22.0);
            let st = DipRect::new(controls_card.x + pad, sh.bottom(), rw, 30.0);
            cursor_bottom = st.bottom();
            (Some(sh), Some(st))
        } else {
            (None, None)
        };
        let (direction_row, direction_combo) = if self.show_secondary_direction() {
            let dr = DipRect::new(controls_card.x + pad, cursor_bottom + 10.0, rw, 30.0);
            let dc = combo_rect_for_row(dr, 175.0);
            cursor_bottom = dr.bottom();
            (Some(dr), Some(dc))
        } else {
            (None, None)
        };
        let random_colors_row = self.show_secondary_random_colors().then(|| {
            let rr = DipRect::new(controls_card.x + pad, cursor_bottom + 10.0, rw, 26.0);
            cursor_bottom = rr.bottom();
            rr
        });
        let sync_leds_row = self.show_sync_all_leds().then(|| {
            let sr = DipRect::new(controls_card.x + pad, cursor_bottom + 10.0, rw, 26.0);
            cursor_bottom = sr.bottom();
            sr
        });
        let gradient_btn = if self.show_bar_gradient() {
            Some(DipRect::new(
                controls_card.x + pad,
                cursor_bottom + 10.0,
                rw,
                32.0,
            ))
        } else {
            None
        };
        SecondaryLayout {
            preview_card,
            header_row,
            off_btn,
            preview_well,
            preview_inner,
            controls_card,
            color_card,
            mode_row,
            mode_combo,
            brightness_header,
            brightness_track,
            speed_header,
            speed_track,
            direction_row,
            direction_combo,
            random_colors_row,
            sync_leds_row,
            gradient_btn,
            wheel,
        }
    }

    fn record_static_edit(&mut self) {
        self.static_frame = *self.keyboard_canvas.live_frame();
        self.selected_static_preset_index = 0;
    }

    fn apply_color_to_selection(&mut self, color: Rgba, emit_actions: bool, flood_canvas: bool) {
        let selected: Vec<usize> = self
            .keyboard_canvas
            .selected_keys()
            .iter()
            .copied()
            .collect();
        if !selected.is_empty() {
            if !self.show_paint_tools() {
                return;
            }
            let rgb = LightingRgb {
                r: color.r,
                g: color.g,
                b: color.b,
            };
            self.keyboard_canvas.fill_cells(&selected, rgb);
            self.record_static_edit();
            if emit_actions {
                for cell in selected {
                    self.pending_actions.push(HwViewAction::PaintCell {
                        cell,
                        color: Some(color),
                    });
                }
            }
        } else {
            let slot = self.active_color_slot.min(3);
            if self.active_effect == KeyboardEffectKind::StaticColor {
                self.selected_static_preset_index = 0;
            }
            self.effect_color_slots[slot] = color;
            if flood_canvas && self.show_paint_tools() {
                let rgb = LightingRgb {
                    r: color.r,
                    g: color.g,
                    b: color.b,
                };
                let all_cells: Vec<usize> = (0..128).collect();
                self.keyboard_canvas.fill_cells(&all_cells, rgb);
                self.record_static_edit();
            }
            if emit_actions {
                self.pending_actions
                    .push(HwViewAction::SetLightingColorSlot {
                        device: LightingTargetDevice::Keyboard,
                        slot: slot as u8,
                        color,
                    });
            }
        }
    }

    /// Starts a canvas drag/click with explicit `shift_held` state (useful for deterministic tests).
    pub fn handle_canvas_pointer_down(
        &mut self,
        canvas_rect: DipRect,
        pt: DipPoint,
        shift_held: bool,
    ) {
        let on_lighting = self.editor.workspace_tab == LightingWorkspaceTab::Lighting;
        if on_lighting && !self.show_paint_tools() {
            return;
        }
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let changed = self.keyboard_canvas.begin_drag(canvas_rect, pt, shift_held, paint);
        let action_color = match self.keyboard_canvas.tool {
            KeyboardEditTool::Paint if !shift_held => Some(color),
            KeyboardEditTool::Erase if !shift_held => None,
            _ => return,
        };
        if changed.is_empty() {
            return;
        }
        if !on_lighting {
            if self.editor.workspace_tab == LightingWorkspaceTab::Animations
                && !self.anim_canvas_undo_pushed
            {
                self.editor.snapshot_undo();
                self.anim_canvas_undo_pushed = true;
            }
            return;
        }
        self.record_static_edit();
        for cell in changed {
            self.pending_actions.push(HwViewAction::PaintCell {
                cell,
                color: action_color,
            });
        }
    }

    /// Continues a canvas drag to `pt`.
    pub fn handle_canvas_pointer_move(&mut self, canvas_rect: DipRect, pt: DipPoint) {
        let on_lighting = self.editor.workspace_tab == LightingWorkspaceTab::Lighting;
        if on_lighting && !self.show_paint_tools() {
            return;
        }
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
            if !on_lighting {
                if self.editor.workspace_tab == LightingWorkspaceTab::Animations
                    && !self.anim_canvas_undo_pushed
                {
                    self.editor.snapshot_undo();
                    self.anim_canvas_undo_pushed = true;
                }
                return;
            }
            self.record_static_edit();
            for cell in changed {
                self.pending_actions.push(HwViewAction::PaintCell {
                    cell,
                    color: action_color,
                });
            }
        }
    }

    pub fn select_effect_by_index(&mut self, idx: usize) {
        let choices = self.effect_choices();
        if let Some((id, _, kind)) = choices.get(idx) {
            if *kind == KeyboardEffectKind::StaticColor && self.active_effect != *kind {
                self.selected_static_preset_index = 0;
            }
            self.selected_effect_id = id.clone();
            self.active_effect = *kind;
            self.keyboard_canvas.clear_selection();
            self.restore_keyboard_preview();
            if self.demo_beat_enabled && !self.is_selected_effect_audio_reactive() {
                self.demo_beat_enabled = false;
                self.pending_actions.push(HwViewAction::SetDemoBeat(false));
            }
            self.active_color_slot = 0;
            self.set_wheel_color(self.effect_color_slots[0]);
            if self.effect_popup_open {
                self.popup_motion
                    .trigger_popup_open(0x3300, false, Instant::now());
            }
            self.effect_popup_open = false;
            self.effect_popup_scroll_y = 0.0;
            self.last_anim_now_ms = None;
            self.anim_origin_ms = None;
            if !self.show_typing_overlay() {
                if self.typing_overlay_popup_open {
                    self.popup_motion
                        .trigger_popup_open(0x3301, false, Instant::now());
                }
                self.typing_overlay_popup_open = false;
                self.overlay_settings_popup_open = false;
            }
            if !self.show_keyboard_direction_selector() {
                if self.direction_popup_open {
                    self.popup_motion
                        .trigger_popup_open(0x3303, false, Instant::now());
                }
                self.direction_popup_open = false;
                self.direction_popup_scroll_y = 0.0;
            }
            self.sync_canvas_interactivity();
            self.pending_actions
                .push(HwViewAction::SelectLightingEffect {
                    device: LightingTargetDevice::Keyboard,
                    effect_id: id.clone(),
                });
        }
    }

    pub fn select_static_preset_by_index(&mut self, idx: usize) {
        if let Some(&(tag, _, colors_opt)) = STATIC_PRESET_CHOICES.get(idx) {
            self.selected_static_preset_index = idx;
            if self.preset_popup_open {
                self.popup_motion
                    .trigger_popup_open(0x3302, false, Instant::now());
            }
            self.preset_popup_open = false;
            if let Some([c0, c1, c2, c3]) = colors_opt {
                let zones = [c0, c1, c2, c3].map(quick_swatch_color);
                for (slot, c) in zones.iter().enumerate() {
                    if let Some(sw) = self.swatch_picker.swatches.get_mut(slot) {
                        sw.color = *c;
                    }
                }
                self.effect_color_slots = zones;
                self.set_wheel_color(zones[0]);
                if self.keyboard_canvas.zone_count == 4 || self.keyboard_canvas.zone_count == 3 {
                    let count = self.keyboard_canvas.zone_count;
                    for z in 0..count {
                        let c = zones[usize::from(z).min(3)];
                        let cells = self.keyboard_canvas.affected_cells_for_zone(z);
                        self.keyboard_canvas
                            .fill_cells(&cells, LightingRgb::new(c.r, c.g, c.b));
                    }
                } else {
                    let cells: Vec<usize> = (0..128).collect();
                    let c = zones[0];
                    self.keyboard_canvas
                        .fill_cells(&cells, LightingRgb::new(c.r, c.g, c.b));
                }
            }
            self.static_frame = *self.keyboard_canvas.live_frame();
            self.pending_actions
                .push(HwViewAction::SelectStaticPreset(tag.to_string()));
        }
    }

    pub fn select_typing_overlay_by_index(&mut self, idx: usize) {
        if let Some((id, _)) = self.typing_overlay_choices.get(idx) {
            let id = id.clone();
            self.selected_typing_overlay_index = idx;
            if self.typing_overlay_popup_open {
                self.popup_motion
                    .trigger_popup_open(0x3301, false, Instant::now());
            }
            self.typing_overlay_popup_open = false;
            self.typing_overlay_popup_scroll_y = 0.0;
            self.pending_actions
                .push(HwViewAction::SelectLightingEffect {
                    device: LightingTargetDevice::Keyboard,
                    effect_id: format!("typing_overlay:{id}"),
                });
        }
    }

    pub fn set_preview_active(&mut self, active: bool) {
        let was_active = self.preview_active;
        self.preview_active = active;
        self.last_anim_now_ms = None;
        self.anim_origin_ms = None;
        if !active {
            self.editor.playing = false;
            self.hw_preview_thumb = None;
            self.release_gallery_thumbnails();
            self.secondary_preview.release_preview_state();
        } else if !was_active {
            self.restore_keyboard_preview();
        }
    }

    /// Applies an internal/hardware readback brightness **without** rounding to 5%.
    /// Preserves an active user slider drag by updating only `committed_value`.
    pub fn apply_hardware_brightness_readback(&mut self, percent: u8) {
        let clamped = percent.min(100);
        if self.keyboard_brightness_slider.debounce.is_drag_active()
            && self.keyboard_brightness_slider.debounce.has_pending()
        {
            self.keyboard_brightness_slider.committed_value = f64::from(clamped);
            return;
        }
        self.keyboard_brightness_internal = clamped;
        self.keyboard_brightness_slider
            .set_value_from_code(clamped as f64);
    }

    /// Applies a secondary-device hardware readback brightness without rounding or stomping an active drag.
    pub fn apply_secondary_hardware_brightness_readback(&mut self, percent: u8) {
        let clamped = percent.min(100);
        if let Some(idx) = Self::secondary_device_index(self.editor.device_tab) {
            self.secondary_devices[idx].brightness = clamped;
        }
        if self.secondary_brightness_slider.debounce.is_drag_active()
            && self.secondary_brightness_slider.debounce.has_pending()
        {
            self.secondary_brightness_slider.committed_value = f64::from(clamped);
            return;
        }
        self.secondary_brightness_internal = clamped;
        self.secondary_brightness_slider
            .set_value_from_code(clamped as f64);
        self.secondary_preview.brightness = i32::from(clamped);
        self.secondary_preview.invalidate_cached_frame();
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
        self.secondary_preview.brightness = i32::from(snapped);
        self.secondary_preview.invalidate_cached_frame();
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

    fn secondary_device_kind(&self, tab: LightingDeviceTab) -> Option<SecondaryDeviceKind> {
        match tab {
            LightingDeviceTab::Keyboard => None,
            LightingDeviceTab::TurboKey => Some(SecondaryDeviceKind::TurboKey),
            LightingDeviceTab::CoverLogo => {
                if self.secondary_devices[1].is_base_logo {
                    Some(SecondaryDeviceKind::BaseLogo)
                } else {
                    Some(SecondaryDeviceKind::CoverLogo)
                }
            }
            LightingDeviceTab::LightBar => Some(SecondaryDeviceKind::LightBar),
        }
    }

    pub fn set_secondary_device(
        &mut self,
        tab: LightingDeviceTab,
        info: &preysense_lighting::transports::LightingDeviceInfo,
    ) {
        let Some(idx) = Self::secondary_device_index(tab) else {
            return;
        };
        let allow_software = tab == LightingDeviceTab::LightBar && info.leds.len() > 1;
        self.secondary_mode_options[idx] =
            discovered_secondary_modes_for(&info.modes, allow_software);
        let device = &mut self.secondary_devices[idx];
        let name = info.name.to_ascii_lowercase();
        device.is_neo = name.contains("neo");
        device.is_base_logo = info.is_base_logo();
        device.continuous_bar =
            (info.is_light_bar() && info.leds.len() >= 12) || name.contains("milky");
        device.led_count = info.leds.len().max(1);
        let (s_min, s_max) = self.secondary_speed_bounds(tab);
        let device = &mut self.secondary_devices[idx];
        device.speed_level =
            secondary_speed_from_percent(u32::from(device.speed_percent), s_min, s_max);
        if self.editor.device_tab == tab {
            self.refresh_secondary_preview();
        }
    }

    fn secondary_speed_bounds(&self, tab: LightingDeviceTab) -> (i32, i32) {
        let Some(opt) = self.selected_secondary_mode(tab) else {
            return (1, 5);
        };
        if opt.kind == SecondaryLightingModeKind::SoftwareEffect {
            (0, 100)
        } else if opt.speed_max > opt.speed_min {
            (opt.speed_min, opt.speed_max)
        } else {
            (1, 5)
        }
    }

    pub fn show_secondary_speed(&self) -> bool {
        let tab = self.editor.device_tab;
        self.secondary_device_kind(tab)
            .zip(self.selected_secondary_mode(tab))
            .is_some_and(|(kind, opt)| {
                secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
                    .show_speed
            })
    }

    pub fn secondary_lighting_directions(&self, tab: LightingDeviceTab) -> Vec<(u8, StringKey)> {
        let Some(opt) = self.selected_secondary_mode(tab) else {
            return Vec::new();
        };
        if !matches!(
            opt.kind,
            SecondaryLightingModeKind::DeviceMode | SecondaryLightingModeKind::SoftwareEffect
        ) || !opt.supports_direction
        {
            return Vec::new();
        }
        direction_options_for_flags(opt.direction_flags)
    }

    pub fn show_secondary_direction(&self) -> bool {
        let tab = self.editor.device_tab;
        self.secondary_device_kind(tab)
            .zip(self.selected_secondary_mode(tab))
            .is_some_and(|(kind, opt)| {
                secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
                    .show_direction
            })
            && !self.secondary_lighting_directions(tab).is_empty()
    }

    pub fn show_secondary_random_colors(&self) -> bool {
        let tab = self.editor.device_tab;
        self.secondary_device_kind(tab)
            .zip(self.selected_secondary_mode(tab))
            .is_some_and(|(kind, opt)| {
                secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
                    .show_random_colors
            })
    }

    fn sync_secondary_speed_slider(&mut self) {
        let tab = self.editor.device_tab;
        let Some(idx) = Self::secondary_device_index(tab) else {
            return;
        };
        let (min, max) = self.secondary_speed_bounds(tab);
        let pct = self.secondary_devices[idx].speed_percent;
        let level = secondary_speed_from_percent(u32::from(pct), min, max);
        self.secondary_devices[idx].speed_level = level;
        self.secondary_speed_slider.min = f64::from(min);
        self.secondary_speed_slider.max = f64::from(max);
        self.secondary_speed_slider.large_change = if max - min > 20 { 5.0 } else { 1.0 };
        if self.secondary_speed_slider.debounce.is_drag_active() {
            self.secondary_speed_slider.committed_value = level;
        } else {
            self.secondary_speed_slider.set_value_from_code(level);
        }
    }

    pub fn drag_secondary_speed_to(&mut self, track_rect: DipRect, x: f32, now: Instant) -> f64 {
        let draft = self.secondary_speed_slider.drag_to_x(track_rect, x, now);
        let tab = self.editor.device_tab;
        let (min, max) = self.secondary_speed_bounds(tab);
        let percent = secondary_speed_to_percent(draft, min, max);
        let mult = secondary_speed_preview_multiplier(percent);
        if let Some(idx) = Self::secondary_device_index(tab) {
            self.secondary_devices[idx].speed_level = draft;
            self.secondary_devices[idx].speed_percent = percent;
            self.secondary_devices[idx].speed = mult;
        }
        self.secondary_preview.speed = mult;
        self.secondary_preview.invalidate_cached_frame();
        draft
    }

    pub fn select_secondary_direction_by_index(&mut self, idx: usize) -> bool {
        let tab = self.editor.device_tab;
        let Some(dev_idx) = Self::secondary_device_index(tab) else {
            return false;
        };
        let dirs = self.secondary_lighting_directions(tab);
        let Some(&(direction, _)) = dirs.get(idx) else {
            return false;
        };
        self.secondary_devices[dev_idx].direction = direction;
        self.secondary_preview.direction = direction;
        self.secondary_preview.invalidate_cached_frame();
        self.secondary_direction_popup_open = false;
        self.secondary_direction_popup_scroll_y = 0.0;
        self.pending_actions
            .push(HwViewAction::SelectLightingDirection {
                device: to_lighting_target(tab),
                direction,
            });
        true
    }

    pub fn set_secondary_random_colors(&mut self, enabled: bool) {
        let tab = self.editor.device_tab;
        let Some(dev_idx) = Self::secondary_device_index(tab) else {
            return;
        };
        self.secondary_devices[dev_idx].random_colors = enabled;
        self.popup_motion
            .sync_switch(0x4503, enabled, false, false, None, Instant::now());
        self.pending_actions.push(HwViewAction::SetRandomColors {
            device: to_lighting_target(tab),
            enabled,
        });
    }

    fn refresh_secondary_preview(&mut self) {
        let Some(idx) = Self::secondary_device_index(self.editor.device_tab) else {
            return;
        };
        if self.editor.device_tab == LightingDeviceTab::CoverLogo {
            self.secondary_preview.device_kind = if self.secondary_devices[idx].is_base_logo {
                SecondaryDevicePreviewKind::BaseLogo
            } else {
                SecondaryDevicePreviewKind::CoverLogo
            };
        }
        self.sync_secondary_speed_slider();
        let dev = &self.secondary_devices[idx];
        self.secondary_preview.direction = dev.direction;
        self.secondary_off = self.secondary_off_by_device[idx];
        let (is_follow_mode, software_id, fallback_mode) = match self.selected_secondary_mode(self.editor.device_tab) {
            Some(opt) => (
                opt.kind == SecondaryLightingModeKind::FollowMode,
                (opt.kind == SecondaryLightingModeKind::SoftwareEffect)
                    .then(|| opt.software_effect_id.clone())
                    .flatten(),
                SecondaryPreviewEffectKind::from_mode_name(&opt.label, opt.supports_speed),
            ),
            None => (false, None, SecondaryPreviewEffectKind::Static),
        };
        self.secondary_preview.sync_all_leds =
            self.editor.device_tab == LightingDeviceTab::LightBar && self.sync_all_bar_leds;
        self.secondary_wheel.selected = dev.color;
        self.secondary_wheel.draft = dev.color;
        self.secondary_wheel.dragging = false;
        self.hex_input.focused = false;
        self.hex_input.set_text(dev.color.to_rgb_hex());
        let mode = if is_follow_mode {
            SecondaryPreviewEffectKind::Static
        } else if software_id.is_some() {
            SecondaryPreviewEffectKind::Animated
        } else {
            fallback_mode
        };
        let preview_color = if is_follow_mode {
            self.mode_preview_color
                .map(|c| Rgba::from_rgb(c.r, c.g, c.b))
                .unwrap_or(dev.color)
        } else {
            dev.color
        };
        let preview_brightness = if is_follow_mode {
            self.mode_brightness_internal
        } else {
            dev.brightness
        };
        self.secondary_preview.set_software_effect_id(software_id);
        self.set_secondary_device_metadata(
            dev.is_neo,
            dev.continuous_bar,
            dev.led_count,
            preview_color.to_rgb_hex(),
            preview_brightness,
            mode,
            dev.speed,
        );
        self.secondary_preview.show_interactive_leds = self.show_sync_all_leds() && !self.sync_all_bar_leds;
        if self.secondary_preview.show_interactive_leds {
            for (&index,hex) in &self.bar_colors {
                if let Some(led) = self.secondary_preview.led_colors.get_mut(index as usize) {
                    led.clone_from(hex);
                }
            }
            if let Some(index) = self.secondary_preview.selected_led_index {
                self.select_bar_led(index);
            }
        } else {
            self.secondary_preview.selected_led_index = None;
        }
    }

    fn select_bar_led(&mut self,index:usize) {
        if let Some(color) = self.secondary_preview.led_colors.get(index).and_then(|hex|Rgba::from_hex(hex)) {
            self.secondary_wheel.selected = color;
            self.secondary_wheel.draft = color;
            self.hex_input.set_text(color.to_rgb_hex());
        }
    }

    pub fn secondary_mode_options_for(
        &self,
        tab: LightingDeviceTab,
    ) -> &[SecondaryLightingModeOption] {
        match Self::secondary_device_index(tab) {
            Some(idx) => &self.secondary_mode_options[idx],
            None => &[],
        }
    }

    pub fn selected_secondary_mode(
        &self,
        tab: LightingDeviceTab,
    ) -> Option<&SecondaryLightingModeOption> {
        let idx = Self::secondary_device_index(tab)?;
        let sel = self.secondary_mode_selected_index[idx];
        self.secondary_mode_options[idx]
            .get(sel)
            .or_else(|| self.secondary_mode_options[idx].first())
    }

    fn secondary_has_color(&self) -> bool {
        let tab = self.editor.device_tab;
        self.secondary_device_kind(tab)
            .zip(self.selected_secondary_mode(tab))
            .is_some_and(|(kind, opt)| {
                secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
                    .show_primary_color
            })
    }

    fn current_secondary_show_brightness(&self) -> bool {
        let Some(kind) = self.secondary_device_kind(self.editor.device_tab) else {
            return true;
        };
        let Some(opt) = self.selected_secondary_mode(self.editor.device_tab) else {
            return true;
        };
        secondary_controls_visibility(kind, opt, self.secondary_preview.led_colors.len())
            .show_brightness
    }

    fn pick_secondary_color(&mut self, rect: DipRect, pt: DipPoint, commit: bool) {
        let color = self.secondary_wheel.pick_at(rect, pt, commit);
        self.set_secondary_color(color, commit);
    }

    fn set_secondary_color(&mut self, color: Rgba, commit: bool) {
        let Some(idx) = Self::secondary_device_index(self.editor.device_tab) else {
            return;
        };
        self.secondary_wheel.draft = color;
        self.hex_input.set_text(color.to_rgb_hex());
        if self.secondary_preview.show_interactive_leds
            && let Some(index) = self.secondary_preview.selected_led_index
            && let Some(led) = self.secondary_preview.led_colors.get_mut(index) {
            *led = color.to_rgb_hex();
            if commit && self.bar_colors.get(&(index as i32)) != Some(led) {
                self.secondary_wheel.selected = color;
                self.bar_colors.insert(index as i32,led.clone());
                self.pending_actions.push(HwViewAction::SetLightBarLed{index,color});
            }
            self.secondary_preview.invalidate_cached_frame();
            return;
        }
        self.secondary_preview.color_hex = color.to_rgb_hex();
        self.secondary_preview
            .led_colors
            .fill(self.secondary_preview.color_hex.clone());
        self.secondary_preview.invalidate_cached_frame();
        if commit {
            self.secondary_wheel.selected = color;
            if self.secondary_devices[idx].color == color {
                return;
            }
            self.secondary_devices[idx].color = color;
            if self.editor.device_tab == LightingDeviceTab::LightBar {
                self.bar_colors.clear();
            }
            self.pending_actions
                .push(HwViewAction::SetLightingColorSlot {
                    device: to_lighting_target(self.editor.device_tab),
                    slot: 0,
                    color,
                });
        }
    }

    pub fn select_secondary_mode_by_index(&mut self, idx: usize) -> bool {
        let Some(dev_idx) = Self::secondary_device_index(self.editor.device_tab) else {
            return false;
        };
        let Some(opt) = self.secondary_mode_options[dev_idx].get(idx).cloned() else {
            return false;
        };
        self.secondary_mode_selected_index[dev_idx] = idx;
        self.secondary_mode_popup_open = false;
        self.secondary_mode_popup_scroll_y = 0.0;
        self.secondary_direction_popup_open = false;
        self.secondary_direction_popup_scroll_y = 0.0;
        self.secondary_off_by_device[dev_idx] = false;
        self.refresh_secondary_preview();
        self.pending_actions
            .push(HwViewAction::SetSecondaryLightingMode {
                device: to_lighting_target(self.editor.device_tab),
                mode: opt.value,
                sync_with_keyboard: opt.kind == SecondaryLightingModeKind::SyncWithKeyboard,
                software_effect_id: opt.software_effect_id,
            });
        true
    }

    /// Light Bar `Sync All LEDs`, matching C# `MainViewModel.SyncAllBarLeds`.
    pub fn set_sync_all_bar_leds(&mut self, sync: bool) {
        if !self.show_sync_all_leds() || self.sync_all_bar_leds == sync {
            return;
        }
        self.sync_all_bar_leds = sync;
        self.secondary_preview.sync_all_leds = sync;
        self.secondary_preview.show_interactive_leds = !sync;
        if sync {
            self.bar_colors.clear();
            self.secondary_preview.selected_led_index = None;
            let index = Self::secondary_device_index(LightingDeviceTab::LightBar).unwrap();
            let dev_color = self.secondary_devices[index].color;
            self.secondary_wheel.selected = dev_color;
            self.secondary_wheel.draft = dev_color;
            let color_hex = dev_color.to_rgb_hex();
            self.hex_input.set_text(color_hex.clone());
            self.secondary_preview.color_hex = color_hex.clone();
            self.secondary_preview.led_colors.fill(color_hex);
        }
        self.secondary_preview.invalidate_cached_frame();
        self.pending_actions
            .push(HwViewAction::SetSyncAllBarLeds(sync));
    }

    pub fn is_current_device_off(&self) -> bool {
        match Self::secondary_device_index(self.editor.device_tab) {
            None => self.keyboard_off,
            Some(idx) => {
                let matches_preview = matches!(
                    (self.editor.device_tab, self.secondary_preview.device_kind),
                    (
                        LightingDeviceTab::TurboKey,
                        SecondaryDevicePreviewKind::TurboKey
                    ) | (
                        LightingDeviceTab::CoverLogo,
                        SecondaryDevicePreviewKind::CoverLogo | SecondaryDevicePreviewKind::BaseLogo
                    ) | (
                        LightingDeviceTab::LightBar,
                        SecondaryDevicePreviewKind::LightBar
                    )
                );
                self.secondary_off_by_device[idx]
                    || (matches_preview
                        && self.secondary_preview.effect_mode == SecondaryPreviewEffectKind::Off)
            }
        }
    }

    pub fn is_current_device_power_on(&self) -> bool {
        !self.is_current_device_off()
    }

    pub fn select_device_tab(&mut self, tab: LightingDeviceTab) {
        if !self.available_devices.contains(&tab) {
            return;
        }
        self.editor.device_tab = tab;
        if let Some(bounds) = self.last_bounds.get() {
            let (_, dt_rect_opt, _, _) = self.nav_geometry(bounds);
            if let Some(dt_rect) = dt_rect_opt {
                let mut dt = SegmentedTabs::lighting_device_tabs(vec![
                    String::new();
                    self.available_devices.len()
                ]);
                dt.selected_index = self
                    .available_devices
                    .iter()
                    .position(|&t| t == tab)
                    .unwrap_or(0);
                if let Some(target_x) = dt.underline_x_for(dt_rect, dt.selected_index) {
                    self.popup_motion.sync_tab_selection(
                        NODE_LIGHTING_DEVICE_TABS,
                        dt.selected_index,
                        target_x,
                        Instant::now(),
                    );
                }
            }
        }
        self.close_all_popups();
        self.body_scroll_y = 0.0;
        self.hex_input.focused = false;
        self.anim_rename_index = None;
        self.anim_rename_box.focused = false;
        self.anim_hold_box.focused = false;
        self.anim_fade_box.focused = false;
        self.active_drag = None;
        self.hovered_swatch_index = None;
        self.hovered_add_swatch = false;
        if tab == LightingDeviceTab::Keyboard {
            self.hex_input
                .set_text(self.color_wheel.selected.to_rgb_hex());
        }
        self.last_anim_now_ms = None;
        self.anim_origin_ms = None;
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
                self.release_gallery_thumbnails();
                self.gallery_search.inner.focused = false;
                let next_kind = match tab {
                    LightingDeviceTab::TurboKey => SecondaryDevicePreviewKind::TurboKey,
                    LightingDeviceTab::CoverLogo => {
                        if self.secondary_devices[1].is_base_logo {
                            SecondaryDevicePreviewKind::BaseLogo
                        } else {
                            SecondaryDevicePreviewKind::CoverLogo
                        }
                    }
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
            self.hw_preview_thumb = None;
            self.editor.playing = false;
            self.anim_playhead_frame = None;
            self.refresh_secondary_preview();
        }
    }

    pub fn select_workspace_tab(&mut self, tab: LightingWorkspaceTab) {
        let tab = if tab == LightingWorkspaceTab::Animations && !self.supports_animations() {
            LightingWorkspaceTab::Lighting
        } else {
            tab
        };
        let leaving_gallery = self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
            && tab != LightingWorkspaceTab::EffectGallery;
        self.editor.select_workspace_tab(tab);
        self.restore_keyboard_preview();
        self.close_all_popups();
        self.body_scroll_y = 0.0;
        self.hex_input.focused = false;
        self.anim_rename_index = None;
        self.anim_rename_box.focused = false;
        self.anim_hold_box.focused = false;
        self.anim_fade_box.focused = false;
        self.anim_playhead_frame = None;
        self.last_anim_now_ms = None;
        self.anim_origin_ms = None;
        self.sync_canvas_interactivity();
        if leaving_gallery {
            self.gallery_search.inner.focused = false;
            self.release_gallery_thumbnails();
        }
        if let Some(bounds) = self.last_bounds.get()
            && self.editor.device_tab == LightingDeviceTab::Keyboard
        {
            let (_, _, ws_rect_opt, _) = self.nav_geometry(bounds);
            if let Some(ws_rect) = ws_rect_opt {
                let show_anim = self.supports_animations();
                let count = if show_anim { 3 } else { 2 };
                let selected_index = match self.editor.workspace_tab {
                    LightingWorkspaceTab::Lighting => 0,
                    LightingWorkspaceTab::EffectGallery => 1,
                    LightingWorkspaceTab::Animations if show_anim => 2,
                    LightingWorkspaceTab::Animations => 0,
                };
                if let Some(target_x) =
                    SegmentedTabs::underline_x_at(ws_rect, count, 0.0, selected_index)
                {
                    self.popup_motion.sync_tab_selection(
                        NODE_LIGHTING_WORKSPACE_TABS,
                        selected_index,
                        target_x,
                        Instant::now(),
                    );
                }
            }
        }
        if tab == LightingWorkspaceTab::EffectGallery {
            self.ensure_gallery_initialized();
            self.next_sample_press_ms = 0;
        } else if tab == LightingWorkspaceTab::Animations {
            self.sync_selected_frame_to_canvas_and_boxes();
        }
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
        let on_lighting = self.editor.workspace_tab == LightingWorkspaceTab::Lighting;
        if on_lighting && !self.show_paint_tools() {
            return None;
        }
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let cell = self.keyboard_canvas.apply_tool_at(canvas_rect, pt, paint)?;
        if !on_lighting {
            return Some(cell);
        }
        self.record_static_edit();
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
            self.record_static_edit();
            for cell in selected {
                self.pending_actions.push(HwViewAction::PaintCell {
                    cell,
                    color: Some(c),
                });
            }
        } else {
            let frame = [rgb; 128];
            self.keyboard_canvas.update_live_frame(&frame);
            self.record_static_edit();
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
            self.record_static_edit();
            for cell in selected {
                self.pending_actions
                    .push(HwViewAction::PaintCell { cell, color: None });
            }
        } else {
            let frame = [LightingRgb::BLACK; 128];
            self.keyboard_canvas.update_live_frame(&frame);
            self.record_static_edit();
            self.pending_actions.push(HwViewAction::ClearAllKeys);
        }
    }

    pub fn set_device_off(&mut self, off: bool) {
        let device = to_lighting_target(self.editor.device_tab);
        if let Some(idx) = Self::secondary_device_index(self.editor.device_tab) {
            self.secondary_off_by_device[idx] = off;
            self.secondary_off = off;
            if !off && self.secondary_preview.effect_mode == SecondaryPreviewEffectKind::Off {
                self.secondary_preview.effect_mode = SecondaryPreviewEffectKind::Static;
                self.secondary_preview.invalidate_cached_frame();
            }
        } else {
            self.keyboard_off = off;
            self.restore_keyboard_preview();
        }
        self.pending_actions
            .push(HwViewAction::SetLightingOff { device, off });
    }

    pub fn open_lighting_settings(&mut self) {
        self.pending_actions
            .push(HwViewAction::OpenWindow(WindowSurfaceId::LightingSettings));
    }

    pub fn add_animation_frame(&mut self) {
        self.editor
            .insert_frame_after_selected(AnimationFrameState {
                hold_ms: 250,
                fade_ms: 80,
                cells: vec![[0; 3]; 128],
            });
        self.ensure_active_animation_document("Custom Animation");
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.sync_canvas_interactivity();
        self.ensure_selected_frame_visible();
        self.emit_commit_animation(self.editor.playing);
    }

    fn has_open_popup(&self) -> bool {
        self.effect_popup_open
            || self.preset_popup_open
            || self.typing_overlay_popup_open
            || self.overlay_settings_popup_open
            || self.anim_picker_open
            || self.anim_doc_menu_open
            || self.anim_frame_menu_open
            || self.anim_music_popup_open
            || self.anim_typing_popup_open
            || self.gallery_anim_menu_open
            || self.secondary_mode_popup_open
            || self.secondary_direction_popup_open
            || self.direction_popup_open
    }

    pub fn close_all_popups(&mut self) {
        let now = Instant::now();
        for (open, node_id) in [
            (self.effect_popup_open, 0x3300),
            (self.typing_overlay_popup_open, 0x3301),
            (self.preset_popup_open, 0x3302),
            (self.direction_popup_open, 0x3303),
            (self.anim_picker_open, 0x3310),
            (self.anim_doc_menu_open, 0x3312),
            (self.anim_frame_menu_open, 0x3313),
            (self.anim_music_popup_open, 0x3314),
            (self.anim_typing_popup_open, 0x3315),
            (self.gallery_anim_menu_open, 0x3320),
            (self.secondary_mode_popup_open, 0x3321),
            (self.secondary_direction_popup_open, 0x3322),
        ] {
            if open {
                self.popup_motion.trigger_popup_open(node_id, false, now);
            }
        }
        self.effect_popup_open = false;
        self.effect_popup_scroll_y = 0.0;
        self.preset_popup_open = false;
        self.typing_overlay_popup_open = false;
        self.typing_overlay_popup_scroll_y = 0.0;
        self.overlay_settings_popup_open = false;
        self.overlay_hex_input.focused = false;
        self.hovered_overlay_swatch_index = None;
        self.hovered_overlay_add_swatch = false;
        self.anim_picker_open = false;
        self.anim_doc_menu_open = false;
        self.anim_frame_menu_open = false;
        self.anim_music_popup_open = false;
        self.anim_typing_popup_open = false;
        self.anim_typing_popup_scroll_y = 0.0;
        self.gallery_anim_menu_open = false;
        self.gallery_anim_menu_effect_id = None;
        self.gallery_anim_menu_anchor = None;
        self.gallery_anim_menu_from_context = false;
        self.gallery_anim_custom_ms_box.focused = false;
        self.secondary_mode_popup_open = false;
        self.secondary_mode_popup_scroll_y = 0.0;
        self.secondary_direction_popup_open = false;
        self.secondary_direction_popup_scroll_y = 0.0;
        self.direction_popup_open = false;
        self.direction_popup_scroll_y = 0.0;
        self.hovered_popup_index = None;
    }

    pub fn set_custom_swatches(&mut self, swatches: Vec<u32>) {
        let mut dedup = Vec::with_capacity(swatches.len().min(CustomSwatches::DEFAULT_MAX));
        for rgb in swatches {
            let masked = rgb & 0x00FF_FFFF;
            if !dedup.contains(&masked) && dedup.len() < CustomSwatches::DEFAULT_MAX {
                dedup.push(masked);
            }
        }
        self.custom_swatches = dedup;
    }

    /// Adds `color` to `custom_swatches` (deduplicated, bounded to 32) and emits `SaveCustomSwatches`.
    pub fn add_custom_swatch(&mut self, color: Rgba) -> bool {
        let rgb = rgba_to_rgb_u32(color);
        if self.custom_swatches.contains(&rgb) {
            return false;
        }
        if self.custom_swatches.len() >= CustomSwatches::DEFAULT_MAX {
            self.custom_swatches.remove(0);
        }
        self.custom_swatches.push(rgb);
        self.pending_actions.push(HwViewAction::SaveCustomSwatches(
            self.custom_swatches.clone(),
        ));
        true
    }

    /// Removes the swatch at `index` and emits `SaveCustomSwatches`.
    pub fn remove_custom_swatch(&mut self, index: usize) -> bool {
        if index >= self.custom_swatches.len() {
            return false;
        }
        self.custom_swatches.remove(index);
        self.pending_actions.push(HwViewAction::SaveCustomSwatches(
            self.custom_swatches.clone(),
        ));
        true
    }

    fn draw_color_inputs(
        &self,
        canvas: &mut Canvas<'_>,
        ctx: &HwViewContext,
        origin: DipPoint,
        panel_w: f32,
        wheel: &ColorWheel,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let preview_color = if wheel.dragging {
            wheel.draft
        } else {
            wheel.selected
        };
        let preview_rect = DipRect::new(origin.x, origin.y - 52.0, 28.0, 28.0);
        canvas.fill_rounded_rect(preview_rect, RadiiTokens::CONTROL, preview_color)?;
        canvas.stroke_rounded_rect(preview_rect, RadiiTokens::CONTROL, theme.border_main, 1.0)?;
        self.hex_input
            .draw(canvas, swatch_hex_rect(origin, panel_w), theme, loc)?;

        let cap_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Medium,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        canvas.draw_text(
            ctx.tr(StringKey::Lighting_Saved_Swatches),
            DipRect::new(origin.x, origin.y - 19.0, panel_w, 16.0),
            &cap_fmt,
            theme.text_secondary,
            None,
        )?;
        draw_saved_swatches_with_add(
            canvas,
            origin,
            panel_w,
            self.visible_custom_swatches(),
            wheel.selected,
            if self.manual_colors_disabled() {
                None
            } else {
                self.hovered_swatch_index
            },
            !self.manual_colors_disabled() && self.hovered_add_swatch,
            theme,
        )
    }

    fn set_wheel_color(&mut self, color: Rgba) {
        self.color_wheel.selected = color;
        self.color_wheel.draft = color;
        self.hex_input.set_text(color.to_rgb_hex());
    }

    fn current_wheel_color(&self) -> Rgba {
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            self.color_wheel.selected
        } else {
            self.secondary_wheel.selected
        }
    }

    pub fn commit_hex_input(&mut self) -> bool {
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            if !self.secondary_has_color() {
                return false;
            }
            if let Some(color) = Rgba::from_hex(self.hex_input.text()) {
                if color == self.secondary_wheel.selected {
                    self.hex_input.set_text(color.to_rgb_hex());
                    return true;
                }
                self.set_secondary_color(color, true);
                return true;
            }
            self.hex_input
                .set_text(self.secondary_wheel.selected.to_rgb_hex());
            return false;
        }
        if self.editor.workspace_tab == LightingWorkspaceTab::Lighting
            && self.manual_colors_disabled()
        {
            return false;
        }
        let Some(color) = Rgba::from_hex(self.hex_input.text()) else {
            self.hex_input
                .set_text(self.color_wheel.selected.to_rgb_hex());
            return false;
        };
        if color == self.color_wheel.selected {
            self.hex_input.set_text(color.to_rgb_hex());
            return true;
        }
        self.set_wheel_color(color);
        if self.editor.workspace_tab == LightingWorkspaceTab::Lighting {
            self.apply_color_to_selection(color, true, false);
        }
        true
    }

    fn set_overlay_color(&mut self, color: Rgba, emit: bool) {
        self.overlay_color = color;
        self.overlay_wheel.selected = color;
        self.overlay_wheel.draft = color;
        self.overlay_hex_input.set_text(color.to_rgb_hex());
        if emit {
            self.pending_actions
                .push(HwViewAction::SetTypingOverlayColor(color));
        }
    }

    pub fn commit_overlay_hex_input(&mut self) -> bool {
        if self.overlay_manual_colors_disabled() {
            return false;
        }
        let Some(color) = Rgba::from_hex(self.overlay_hex_input.text()) else {
            self.overlay_hex_input
                .set_text(self.overlay_color.to_rgb_hex());
            return false;
        };
        if color == self.overlay_color {
            self.overlay_hex_input.set_text(color.to_rgb_hex());
            return true;
        }
        self.set_overlay_color(color, true);
        true
    }

    fn is_clicking_add_swatch(&self, pt: DipPoint, bounds: DipRect, content_top: f32) -> bool {
        let vis_len = self.visible_custom_swatches().len();
        if self.overlay_settings_popup_open {
            let layout = self.lighting_card_layout(bounds, content_top);
            return !self.overlay_manual_colors_disabled()
                && layout.overlay_swatch_origin.is_some_and(|origin| {
                    swatch_slot_rect(origin, layout.overlay_swatch_width, vis_len).contains(pt)
                });
        }
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            return self
                .secondary_layout(bounds, content_top)
                .swatch_area()
                .is_some_and(|(origin, width)| {
                    swatch_slot_rect(origin, width, vis_len).contains(pt)
                });
        }
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting => {
                if self.manual_colors_disabled() {
                    return false;
                }
                let layout = self.lighting_card_layout(bounds, content_top);
                layout.swatch_origin.is_some_and(|origin| {
                    swatch_slot_rect(origin, layout.swatch_width, vis_len).contains(pt)
                })
            }
            LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                let al = self.animations_layout(bounds, content_top);
                swatch_slot_rect(al.brush_swatch_origin, al.brush_swatch_width, vis_len)
                    .contains(pt)
            }
            _ => false,
        }
    }

    fn anim_selected_frame_combo_width(&self, lrw: f32, locale: Locale) -> f32 {
        let mut max_chars = 0usize;
        for &(_, key) in ANIM_MUSIC_SYNC_CHOICES {
            max_chars = max_chars.max(preysense_i18n::get(locale, key).chars().count());
        }
        for (id, name) in &self.typing_overlay_choices {
            let label = if id == "off" {
                preysense_i18n::get(locale, StringKey::Off)
            } else {
                name.as_str()
            };
            max_chars = max_chars.max(label.chars().count());
        }
        let estimated = (max_chars as f32) * 7.2 + 44.0;
        let max_allowed = (lrw - 110.0).max(150.0).min((lrw * 0.62).max(180.0));
        estimated.clamp(180.0_f32.min(max_allowed), max_allowed)
    }

    fn ensure_selected_frame_visible(&mut self) {
        self.ensure_frame_visible(self.editor.selected_frame);
    }

    fn ensure_frame_visible(&mut self, frame_idx: usize) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };
        if self.editor.frames.is_empty() {
            self.anim_timeline_scroll_x = 0.0;
            return;
        }
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let (_, body_top) = self.body_top_y(bounds, content_top);
        let al = self.animations_layout(bounds, body_top);
        let sel = frame_idx.min(self.editor.frames.len() - 1);
        let thumb_w = 88.0_f32;
        let thumb_gap = 6.0_f32;
        let frame_left = sel as f32 * (thumb_w + thumb_gap);
        let frame_right = frame_left + thumb_w;
        let cur = self.anim_timeline_scroll_x.clamp(0.0, al.strip_max_scroll);
        let next = if frame_left < cur {
            frame_left
        } else if frame_right > cur + al.strip_viewport.width {
            frame_right - al.strip_viewport.width
        } else {
            cur
        };
        self.anim_timeline_scroll_x = next.clamp(0.0, al.strip_max_scroll);
    }

    fn anim_strip_thumb_rect(&self, al: &AnimationsLayout) -> Option<DipRect> {
        if al.strip_max_scroll <= 0.5 || al.strip_content_width <= 1.0 {
            return None;
        }
        let track = al.strip_scrollbar_track;
        let thumb_ratio = (al.strip_viewport.width / al.strip_content_width).clamp(0.12, 1.0);
        let thumb_w = (track.width * thumb_ratio).max(28.0).min(track.width);
        let scroll_ratio = (self.anim_timeline_scroll_x / al.strip_max_scroll).clamp(0.0, 1.0);
        let thumb_x = track.x + (track.width - thumb_w) * scroll_ratio;
        Some(DipRect::new(thumb_x, track.y, thumb_w, track.height))
    }

    fn anim_strip_scrollbar_hit_rect(al: &AnimationsLayout) -> DipRect {
        DipRect::new(
            al.strip_scrollbar_track.x,
            al.strip_scrollbar_track.y - 3.0,
            al.strip_scrollbar_track.width,
            al.strip_scrollbar_track.height + 6.0,
        )
    }

    fn scroll_anim_strip_to_pointer_x(&mut self, al: &AnimationsLayout, ptr_x: f32) -> bool {
        let Some(thumb) = self.anim_strip_thumb_rect(al) else {
            return false;
        };
        let track = al.strip_scrollbar_track;
        let usable = (track.width - thumb.width).max(1.0);
        let ratio = ((ptr_x - thumb.width * 0.5 - track.x) / usable).clamp(0.0, 1.0);
        let next = (ratio * al.strip_max_scroll).clamp(0.0, al.strip_max_scroll);
        let changed = (next - self.anim_timeline_scroll_x).abs() > 0.1;
        self.anim_timeline_scroll_x = next;
        changed
    }

    fn create_new_animation_document(&mut self) {
        self.sync_active_document_from_editor();
        let mut num = 1u32;
        let name = loop {
            let candidate = format!("Animation {num}");
            if !self
                .animation_documents
                .iter()
                .any(|d| d.name.eq_ignore_ascii_case(&candidate))
            {
                break candidate;
            }
            num += 1;
        };
        let blank = AnimationFrameState {
            hold_ms: 250,
            fade_ms: 80,
            cells: vec![[0; 3]; FRAME_CELL_COUNT],
        };
        self.editor.playing = false;
        self.anim_playhead_frame = None;
        self.editor.clear_history();
        self.editor.frames = vec![blank.clone()];
        self.editor.selected_frame = 0;
        self.anim_playback_elapsed_ms = 0.0;
        self.anim_timeline_scroll_x = 0.0;
        self.animation_documents.push(AnimationDocumentEntry {
            name,
            frames: vec![blank],
            music_sync_index: 0,
            typing_overlay_index: 0,
        });
        self.selected_animation_index = self.animation_documents.len() - 1;
        self.anim_music_sync_index = 0;
        self.anim_typing_overlay_index = 0;
        self.sync_selected_frame_to_canvas_and_boxes();
        self.sync_canvas_interactivity();
        self.ensure_selected_frame_visible();
        self.emit_commit_animation(false);
    }

    fn anim_doc_menu_disabled(&self) -> [bool; 5] {
        let empty = self.editor.frames.is_empty();
        [
            self.animation_documents.is_empty(),
            empty,
            false,
            empty,
            empty,
        ]
    }

    fn estimated_gallery_pill_rows(&self) -> f32 {
        if !self.gallery_categories.is_empty() {
            return if self.gallery_categories.len() > 7 {
                2.0
            } else {
                1.0
            };
        }
        if let Some(cached) = self.estimated_pill_rows_cache.get() {
            return cached;
        }
        let mut categories: HashSet<String> = HashSet::new();
        for id in EffectRegistry::ids_for_zone_count(self.keyboard_canvas.zone_count as usize) {
            if id.eq_ignore_ascii_case("custom") {
                continue;
            }
            if let Some(fx) = EffectRegistry::create(id) {
                categories.insert(fx.category().to_owned());
            }
        }
        if self.keyboard_canvas.zone_count > 0 && !ZONE_HARDWARE_GALLERY_EFFECTS.is_empty() {
            categories.insert(EffectCategory::KEYBOARD.to_owned());
        }
        // `All` + `Favorites` + distinct effect categories.
        let rows = if categories.len() + 2 > 7 { 2.0 } else { 1.0 };
        self.estimated_pill_rows_cache.set(Some(rows));
        rows
    }

    fn click_saved_swatch(&mut self, origin: DipPoint, width: f32, pt: DipPoint) -> bool {
        let visible = self.visible_custom_swatches();
        for (idx, &hex) in visible.iter().enumerate() {
            if swatch_slot_rect(origin, width, idx).contains(pt) {
                let color = quick_swatch_color(hex);
                if self.editor.device_tab == LightingDeviceTab::Keyboard {
                    self.set_wheel_color(color);
                } else {
                    self.set_secondary_color(color, true);
                }
                return true;
            }
        }
        if swatch_slot_rect(origin, width, visible.len()).contains(pt) {
            self.add_custom_swatch(self.current_wheel_color());
            return true;
        }
        false
    }

    fn visible_custom_swatches(&self) -> &[u32] {
        let len = self.custom_swatches.len();
        if len <= QUICK_SWATCH_MAX_VISIBLE {
            &self.custom_swatches
        } else {
            &self.custom_swatches[len - QUICK_SWATCH_MAX_VISIBLE..]
        }
    }

    fn visible_swatch_offset(&self) -> usize {
        self.custom_swatches
            .len()
            .saturating_sub(QUICK_SWATCH_MAX_VISIBLE)
    }

    fn ensure_active_animation_document(&mut self, default_name: &str) {
        if self.animation_documents.is_empty() {
            self.animation_documents.push(AnimationDocumentEntry {
                name: default_name.to_string(),
                frames: self.editor.frames.clone(),
                music_sync_index: self.anim_music_sync_index,
                typing_overlay_index: self.anim_typing_overlay_index,
            });
            self.selected_animation_index = 0;
        } else if self.selected_animation_index >= self.animation_documents.len() {
            self.selected_animation_index = self.animation_documents.len() - 1;
        }
    }

    fn sync_active_document_from_editor(&mut self) {
        if let Some(doc) = self
            .animation_documents
            .get_mut(self.selected_animation_index)
        {
            doc.frames = self.editor.frames.clone();
            doc.music_sync_index = self.anim_music_sync_index;
            doc.typing_overlay_index = self.anim_typing_overlay_index;
        }
    }

    pub fn active_animation_name(&self) -> &str {
        self.animation_documents
            .get(self.selected_animation_index)
            .map(|d| d.name.as_str())
            .unwrap_or("Custom Animation")
    }

    pub fn set_animation_documents(&mut self, docs: Vec<AnimationDocumentEntry>) {
        if docs.is_empty() {
            return;
        }
        self.animation_documents = docs;
        if self.selected_animation_index >= self.animation_documents.len() {
            self.selected_animation_index = 0;
        }
        if self.editor.frames.is_empty()
            && let Some(doc) = self.animation_documents.get(self.selected_animation_index)
        {
            self.editor.frames = doc.frames.clone();
            self.editor.selected_frame = 0;
            self.anim_music_sync_index = doc.music_sync_index;
            self.anim_typing_overlay_index = doc.typing_overlay_index;
            if self.editor.workspace_tab == LightingWorkspaceTab::Animations {
                self.sync_selected_frame_to_canvas_and_boxes();
            }
        }
    }

    fn emit_commit_animation(&mut self, play: bool) {
        let name = self.active_animation_name().to_string();
        let frames = self
            .editor
            .frames
            .iter()
            .map(|f| crate::views_hw::common::AnimationCommitFrame {
                hold_ms: f.hold_ms,
                fade_ms: f.fade_ms,
                cells: f.cells.clone(),
            })
            .collect();
        self.pending_actions
            .push(HwViewAction::CommitAnimation { name, frames, play });
    }

    fn sync_selected_frame_to_canvas_and_boxes(&mut self) {
        if self.editor.frames.is_empty() {
            self.keyboard_canvas
                .update_live_frame(&[LightingRgb::BLACK; 128]);
            self.anim_hold_box.set_text("250");
            self.anim_fade_box.set_text("80");
            return;
        }
        let idx = self.editor.selected_frame.min(self.editor.frames.len() - 1);
        self.editor.selected_frame = idx;
        let frame = &self.editor.frames[idx];
        let mut cells = [LightingRgb::BLACK; 128];
        for (slot, rgb) in cells.iter_mut().zip(frame.cells.iter()) {
            *slot = LightingRgb::new(rgb[0], rgb[1], rgb[2]);
        }
        self.keyboard_canvas.update_live_frame(&cells);
        self.anim_hold_box.set_text(format!("{}", frame.hold_ms));
        self.anim_fade_box.set_text(format!("{}", frame.fade_ms));
    }

    fn sync_canvas_to_selected_frame(&mut self) {
        if let Some(frame) = self.editor.frames.get_mut(self.editor.selected_frame) {
            frame.cells = self
                .keyboard_canvas
                .live_frame()
                .iter()
                .map(|c| [c.r, c.g, c.b])
                .collect();
            self.sync_active_document_from_editor();
        }
    }

    pub fn select_animation_frame(&mut self, index: usize) {
        if index >= self.editor.frames.len() {
            return;
        }
        self.editor.selected_frame = index;
        self.sync_selected_frame_to_canvas_and_boxes();
    }

    pub fn select_animation_document(&mut self, index: usize) -> bool {
        if index >= self.animation_documents.len() {
            return false;
        }
        self.sync_active_document_from_editor();
        self.selected_animation_index = index;
        let doc = self.animation_documents[index].clone();
        self.editor.playing = false;
        self.anim_playhead_frame = None;
        self.editor.frames = doc.frames;
        self.editor.selected_frame = 0;
        self.editor.clear_history();
        self.anim_music_sync_index = doc.music_sync_index;
        self.anim_typing_overlay_index = doc.typing_overlay_index;
        self.anim_playback_elapsed_ms = 0.0;
        self.anim_timeline_scroll_x = 0.0;
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(false);
        true
    }

    /// Loads any of the 8 bundled RaptorSense starter animations into the Animations tab.
    pub fn load_bundled_starter(&mut self, name_or_slug: &str) -> bool {
        let tint = LightingRgb::new(
            self.color_wheel.selected.r,
            self.color_wheel.selected.g,
            self.color_wheel.selected.b,
        );
        let Some(anim) = create_bundled_animation(name_or_slug, tint) else {
            return false;
        };
        let frames: Vec<AnimationFrameState> = anim
            .frames
            .iter()
            .map(|f| {
                let cells = f.to_cells();
                AnimationFrameState {
                    hold_ms: (f.hold * 1000.0).round().clamp(0.0, 60_000.0) as u32,
                    fade_ms: (f.fade * 1000.0).round().clamp(0.0, 30_000.0) as u32,
                    cells: cells.iter().map(|c| [c.r, c.g, c.b]).collect(),
                }
            })
            .collect();
        if frames.is_empty() {
            return false;
        }
        let doc_name = normalize_lighting_display_name(&anim.name);
        self.editor.playing = false;
        self.anim_playhead_frame = None;
        self.editor.clear_history();
        self.editor.frames = frames.clone();
        self.editor.selected_frame = 0;
        self.anim_playback_elapsed_ms = 0.0;
        self.animation_documents.push(AnimationDocumentEntry {
            name: doc_name,
            frames,
            music_sync_index: self.anim_music_sync_index,
            typing_overlay_index: self.anim_typing_overlay_index,
        });
        self.selected_animation_index = self.animation_documents.len() - 1;
        self.sync_selected_frame_to_canvas_and_boxes();
        self.sync_canvas_interactivity();
        self.emit_commit_animation(true);
        true
    }

    pub fn duplicate_frame_shifted(&mut self, dir: ShiftDirection) -> bool {
        if self.editor.selected_frame >= self.editor.frames.len() {
            return false;
        }
        let lighting_dir = match dir {
            ShiftDirection::Left => LightingShiftDirection::Left,
            ShiftDirection::Right => LightingShiftDirection::Right,
            ShiftDirection::Up => LightingShiftDirection::Up,
            ShiftDirection::Down => LightingShiftDirection::Down,
        };
        let src = &self.editor.frames[self.editor.selected_frame];
        let mut input = [Rgb::new(0, 0, 0); FRAME_CELL_COUNT];
        for (slot, rgb) in input.iter_mut().zip(src.cells.iter()) {
            *slot = Rgb::new(rgb[0], rgb[1], rgb[2]);
        }
        let shifted = KeyShift::shift(&input, lighting_dir);
        let next_cells: Vec<[u8; 3]> = shifted.iter().map(|c| [c.r, c.g, c.b]).collect();
        self.editor.duplicate_selected_frame(false, KeyMap::COLUMNS);
        if let Some(inserted) = self.editor.frames.get_mut(self.editor.selected_frame) {
            inserted.cells = next_cells;
        }
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(self.editor.playing);
        true
    }

    pub fn move_selected_frame_earlier(&mut self) -> bool {
        let idx = self.editor.selected_frame;
        if idx == 0 || idx >= self.editor.frames.len() {
            return false;
        }
        self.editor.move_frame(idx, idx - 1);
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(self.editor.playing);
        true
    }

    pub fn move_selected_frame_later(&mut self) -> bool {
        let idx = self.editor.selected_frame;
        if idx + 1 >= self.editor.frames.len() {
            return false;
        }
        self.editor.move_frame(idx, idx + 1);
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(self.editor.playing);
        true
    }

    pub fn apply_selected_times_to_all(&mut self) -> bool {
        if self.editor.frames.len() <= 1 {
            return false;
        }
        let Some(sel) = self.editor.frames.get(self.editor.selected_frame) else {
            return false;
        };
        let hold_ms = self
            .anim_hold_box
            .text()
            .trim()
            .parse::<u32>()
            .map(|v| v.min(60_000))
            .unwrap_or(sel.hold_ms);
        let fade_ms = self
            .anim_fade_box
            .text()
            .trim()
            .parse::<u32>()
            .map(|v| v.min(30_000))
            .unwrap_or(sel.fade_ms);
        self.anim_hold_box.set_text(format!("{hold_ms}"));
        self.anim_fade_box.set_text(format!("{fade_ms}"));
        if self
            .editor
            .frames
            .iter()
            .all(|f| f.hold_ms == hold_ms && f.fade_ms == fade_ms)
        {
            return false;
        }
        self.editor.apply_times_to_all_frames(hold_ms, fade_ms);
        self.sync_active_document_from_editor();
        self.emit_commit_animation(self.editor.playing);
        true
    }

    pub fn commit_anim_timing_boxes(&mut self) -> bool {
        let Some(current) = self.editor.frames.get(self.editor.selected_frame) else {
            return false;
        };
        let mut next_hold = current.hold_ms;
        let mut next_fade = current.fade_ms;
        if let Ok(ms_val) = self.anim_hold_box.text().trim().parse::<u32>() {
            next_hold = ms_val.min(60_000);
        }
        if let Ok(ms_val) = self.anim_fade_box.text().trim().parse::<u32>() {
            next_fade = ms_val.min(30_000);
        }
        let changed = next_hold != current.hold_ms || next_fade != current.fade_ms;
        if changed {
            self.editor.snapshot_undo();
            if let Some(frame) = self.editor.frames.get_mut(self.editor.selected_frame) {
                frame.hold_ms = next_hold;
                frame.fade_ms = next_fade;
            }
        }
        self.anim_hold_box.set_text(format!("{next_hold}"));
        self.anim_fade_box.set_text(format!("{next_fade}"));
        if changed {
            self.sync_active_document_from_editor();
            self.emit_commit_animation(self.editor.playing);
        }
        changed
    }

    pub fn set_anim_music_sync(&mut self, idx: usize) {
        if idx >= ANIM_MUSIC_SYNC_CHOICES.len() {
            return;
        }
        self.anim_music_sync_index = idx;
        self.anim_music_popup_open = false;
        self.sync_active_document_from_editor();
        self.emit_commit_animation(self.editor.playing);
    }

    pub fn set_anim_typing_overlay(&mut self, idx: usize) {
        let Some((id, _)) = self.typing_overlay_choices.get(idx) else {
            return;
        };
        let id = id.clone();
        self.anim_typing_overlay_index = idx;
        self.anim_typing_popup_open = false;
        self.anim_typing_popup_scroll_y = 0.0;
        self.sync_active_document_from_editor();
        self.pending_actions
            .push(HwViewAction::SelectLightingEffect {
                device: LightingTargetDevice::Keyboard,
                effect_id: format!("typing_overlay:{id}"),
            });
    }

    pub fn can_undo_animation(&self) -> bool {
        self.editor.can_undo()
    }

    pub fn can_redo_animation(&self) -> bool {
        self.editor.can_redo()
    }

    pub fn undo_animation(&mut self) -> bool {
        if !self.editor.undo() {
            return false;
        }
        self.editor.playing = false;
        self.anim_playhead_frame = None;
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(false);
        true
    }

    pub fn redo_animation(&mut self) -> bool {
        if !self.editor.redo() {
            return false;
        }
        self.editor.playing = false;
        self.anim_playhead_frame = None;
        self.sync_active_document_from_editor();
        self.sync_selected_frame_to_canvas_and_boxes();
        self.emit_commit_animation(false);
        true
    }

    pub fn begin_inline_rename_animation(&mut self) -> bool {
        let Some(doc) = self.animation_documents.get(self.selected_animation_index) else {
            return false;
        };
        let current = doc.name.clone();
        self.anim_rename_index = Some(self.selected_animation_index);
        self.anim_rename_box.set_text(current);
        self.anim_rename_box.focused = true;
        self.anim_rename_box.select_all();
        true
    }

    pub fn commit_inline_rename_animation(&mut self) -> bool {
        let Some(index) = self.anim_rename_index.take() else {
            self.anim_rename_box.focused = false;
            return false;
        };
        self.anim_rename_box.focused = false;
        let next_name = self.anim_rename_box.text().trim().to_owned();
        if next_name.is_empty() {
            return false;
        }
        self.rename_animation_document(index, &next_name)
    }

    pub fn rename_animation_document(&mut self, index: usize, new_name: &str) -> bool {
        let normalized = normalize_lighting_display_name(new_name);
        if normalized.is_empty() {
            return false;
        }
        if self.animation_documents.iter().enumerate().any(|(i, d)| {
            i != index && d.name.eq_ignore_ascii_case(&normalized)
        }) {
            return false;
        }
        let Some(doc) = self.animation_documents.get_mut(index) else {
            return false;
        };
        if doc.name == normalized {
            return false;
        }
        let old_name = std::mem::replace(&mut doc.name, normalized.clone());
        self.pending_actions.push(HwViewAction::RenameAnimation {
            old_name,
            new_name: normalized,
        });
        self.emit_commit_animation(self.editor.playing);
        true
    }

    pub fn import_animation_document(&mut self) {
        self.pending_actions.push(HwViewAction::ImportAnimation);
    }

    pub fn export_active_animation(&mut self) {
        if self.editor.frames.is_empty() {
            return;
        }
        let name = self.active_animation_name().to_string();
        self.pending_actions
            .push(HwViewAction::ExportAnimation(name));
    }

    fn tick_animation_editor_playback(&mut self, delta_ms: f64) -> bool {
        if !self.editor.playing || self.editor.frames.is_empty() {
            return false;
        }
        let frame_span = |f: &AnimationFrameState| -> (f64, f64) {
            let fade = f.fade_ms as f64;
            let hold = (f.hold_ms as f64).max(17.0 - fade).max(0.0);
            (hold, fade)
        };
        let total_ms: f64 = self.editor.frames.iter().map(|f| {
            let (h, fa) = frame_span(f);
            h + fa
        }).sum();
        if total_ms <= 0.0 {
            return false;
        }
        self.anim_playback_elapsed_ms = (self.anim_playback_elapsed_ms + delta_ms) % total_ms;
        let mut cursor = self.anim_playback_elapsed_ms;
        let mut frame_idx = 0usize;
        let mut hold = 0.0;
        let mut fade = 0.0;
        let len = self.editor.frames.len();
        for (i, f) in self.editor.frames.iter().enumerate() {
            let (h, fa) = frame_span(f);
            let span = h + fa;
            if cursor < span || i + 1 == len {
                frame_idx = i;
                hold = h;
                fade = fa;
                break;
            }
            cursor -= span;
        }
        let from = &self.editor.frames[frame_idx];
        let mut out = [LightingRgb::BLACK; FRAME_CELL_COUNT];
        if cursor <= hold || fade <= 0.0 {
            for (slot, rgb) in out.iter_mut().zip(from.cells.iter()) {
                *slot = LightingRgb::new(rgb[0], rgb[1], rgb[2]);
            }
        } else {
            let to = &self.editor.frames[(frame_idx + 1) % self.editor.frames.len()];
            let t = ((cursor - hold) / fade).clamp(0.0, 1.0);
            for (c, slot) in out.iter_mut().enumerate().take(FRAME_CELL_COUNT) {
                let a = from.cells.get(c).copied().unwrap_or([0, 0, 0]);
                let b = to.cells.get(c).copied().unwrap_or([0, 0, 0]);
                let lerp = |u: u8, v: u8| -> u8 {
                    (u as f64 + (v as f64 - u as f64) * t)
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                *slot = LightingRgb::new(lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2]));
            }
        }
        let frame_changed = self.anim_playhead_frame != Some(frame_idx);
        self.anim_playhead_frame = Some(frame_idx);
        let cells_changed = self.keyboard_canvas.update_live_frame(&out);
        if frame_changed {
            self.ensure_frame_visible(frame_idx);
        }
        frame_changed || cells_changed
    }

    pub fn visibility(&self) -> crate::lighting_device_state::LightingControlsVisibility {
        let mut vis =
            keyboard_controls_visibility(self.active_effect, self.sync_all_zones, self.auto_color);
        let caps = self.effect_color_caps();
        vis.show_auto_color_rainbow = caps.supports_auto_color;
        vis.manual_color_inputs = if self.manual_colors_disabled() {
            0
        } else {
            caps.color_slot_count
        };
        vis.show_color_wheel = caps.color_slot_count > 0 || caps.auto_only;
        vis.show_colors_section = vis.show_color_wheel || caps.supports_auto_color;
        let is_animation = self.selected_effect_id.eq_ignore_ascii_case("animation");
        let is_screen = EffectRegistry::create(&self.selected_effect_id)
            .is_some_and(|fx| fx.category() == EffectCategory::SCREEN);
        if self.is_mode_effect() || is_animation || is_screen {
            vis.show_speed_slider = false;
        } else if matches!(self.active_effect, KeyboardEffectKind::HardwareNative { .. }) {
            vis.show_speed_slider = self.hardware_effect_supports_speed(&self.selected_effect_id);
        }
        vis
    }

    fn sync_tab_motions(&mut self, bounds: DipRect, ctx: &HwViewContext) {
        let now = Instant::now();
        let (_, dt_rect_opt, ws_rect_opt, _) = self.nav_geometry(bounds);
        if let Some(dt_rect) = dt_rect_opt {
            let mut dt =
                SegmentedTabs::lighting_device_tabs(vec![String::new(); self.available_devices.len()]);
            dt.selected_index = self
                .available_devices
                .iter()
                .position(|&tab| tab == self.editor.device_tab)
                .unwrap_or(0);
            for (i, &tab) in self.available_devices.iter().enumerate() {
                let id = device_tab_id(tab);
                dt.states[i].hovered = self.hovered_id == Some(id);
                dt.states[i].pressed = self.pressed_id == Some(id);
            }
            dt.sync_motion(
                &mut self.popup_motion,
                dt_rect,
                NODE_LIGHTING_DEVICE_TABS,
                ctx.theme.button_main,
                &ctx.theme,
                now,
            );
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && let Some(ws_rect) = ws_rect_opt
        {
            let show_anim = self.supports_animations();
            let ws_ids: &[&'static str] = if show_anim {
                &[
                    "Lighting.TabLighting",
                    "Lighting.TabGallery",
                    "Lighting.TabAnimations",
                ]
            } else {
                &["Lighting.TabLighting", "Lighting.TabGallery"]
            };
            let mut states = [InteractionState::default(); 3];
            for (slot, id) in states.iter_mut().zip(ws_ids.iter()) {
                slot.hovered = self.hovered_id == Some(id);
                slot.pressed = self.pressed_id == Some(id);
            }
            let selected_index = match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => 0,
                LightingWorkspaceTab::EffectGallery => 1,
                LightingWorkspaceTab::Animations if show_anim => 2,
                LightingWorkspaceTab::Animations => 0,
            };
            SegmentedTabs::sync_motion_states(
                &mut self.popup_motion,
                ws_rect,
                0.0,
                NODE_LIGHTING_WORKSPACE_TABS,
                selected_index,
                &states[..ws_ids.len()],
                Rgba::TRANSPARENT,
                &ctx.theme,
                now,
            );
        }
    }
}

impl HwViewSurface for KeyboardLightingView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Keyboard
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Lighting).to_string()
    }

    fn hit_test_title_bar_control(&self, pt: DipPoint, bounds: DipRect) -> bool {
        settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt)
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let mut h = SpacingTokens::TITLE_BAR_HEIGHT + 6.0;
        if self.show_device_tabs() {
            h += SpacingTokens::COMPACT_SELECTION_HEIGHT + 8.0; // primary device tabs
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            h += SpacingTokens::COMPACT_SELECTION_HEIGHT + 8.0; // secondary workspace tabs
            h += match self.editor.workspace_tab {
                LightingWorkspaceTab::EffectGallery => {
                    let pad = SpacingTokens::CARD_PADDING;
                    let pill_rows = self.estimated_gallery_pill_rows();
                    let pills_h =
                        GALLERY_CHIP_HEIGHT * pill_rows + GALLERY_PILL_GAP * (pill_rows - 1.0);
                    pad * 2.0
                        + SpacingTokens::STANDARD_ACTION_HEIGHT
                        + SpacingTokens::MAIN_SECTION_MARGIN
                        + pills_h
                        + SpacingTokens::CONTROL_GAP
                        + GALLERY_VIEWPORT_TARGET_H
                        + SpacingTokens::WINDOW_CONTENT_MARGIN.bottom
                }
                LightingWorkspaceTab::Lighting | LightingWorkspaceTab::Animations => {
                    let spec_w = spec_for(WindowSurfaceId::Keyboard).width_dip as f32;
                    self.body_content_height_dip(spec_w) + 18.0
                }
            };
        } else {
            let spec_w = spec_for(WindowSurfaceId::Keyboard).width_dip as f32;
            h += self.body_content_height_dip(spec_w) + 18.0;
        }
        h.min(ctx.max_work_height_dip())
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.popup_motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.popup_motion.next_deadline(Instant::now())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.popup_motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        match self.active_drag.take() {
            Some(ActiveDrag::KeyboardBrightness | ActiveDrag::AnimBrightness) => {
                self.keyboard_brightness_slider.cancel_drag();
                self.keyboard_brightness_internal =
                    self.keyboard_brightness_slider.committed_value.round() as u8;
            }
            Some(ActiveDrag::SecondaryWheel) => self.refresh_secondary_preview(),
            Some(ActiveDrag::SecondaryBrightness) => {
                self.secondary_brightness_slider.cancel_drag();
                self.secondary_brightness_internal =
                    self.secondary_brightness_slider.committed_value.round() as u8;
                self.secondary_preview.brightness = i32::from(self.secondary_brightness_internal);
                self.secondary_preview.invalidate_cached_frame();
            }
            Some(ActiveDrag::SecondarySpeed) => {
                self.secondary_speed_slider.cancel_drag();
                let tab = self.editor.device_tab;
                if let Some(idx) = Self::secondary_device_index(tab) {
                    let (min, max) = self.secondary_speed_bounds(tab);
                    let committed = self.secondary_speed_slider.committed_value;
                    let pct = secondary_speed_to_percent(committed, min, max);
                    let mult = secondary_speed_preview_multiplier(pct);
                    self.secondary_devices[idx].speed_level = committed;
                    self.secondary_devices[idx].speed_percent = pct;
                    self.secondary_devices[idx].speed = mult;
                    self.secondary_preview.speed = mult;
                    self.secondary_preview.invalidate_cached_frame();
                }
            }
            Some(ActiveDrag::Speed) => self.speed_slider.cancel_drag(),
            Some(ActiveDrag::ColorWheel | ActiveDrag::AnimColorWheel) => {
                self.set_wheel_color(self.color_wheel.selected);
            }
            _ => {}
        }
        self.color_wheel.dragging = false;
        self.pressed_id = None;
        self.hovered_id = None;
        self.hovered_popup_index = None;
        self.hovered_gallery_index = None;
        self.hovered_gallery_star_index = None;
        self.hovered_gallery_pill_index = None;
        self.gallery_scrollbar_hovered = false;
        self.gallery_scrollbar_dragging = false;
        self.anim_strip_scrollbar_hovered = false;
        self.anim_strip_scrollbar_dragging = false;
        self.anim_strip_scrollbar_drag_offset = 0.0;
        self.anim_canvas_undo_pushed = false;
        self.gallery_search.inner.focused = false;
        self.gallery_search.clear_hovered = false;
        self.hex_input.focused = false;
        self.anim_rename_index = None;
        self.anim_rename_box.focused = false;
        self.anim_hold_box.focused = false;
        self.anim_fade_box.focused = false;
        self.hovered_swatch_index = None;
        self.hovered_add_swatch = false;
        self.close_all_popups();
        self.keyboard_canvas.end_drag();
    }

    fn on_hidden(&mut self) {
        self.cancel_pointer();
        self.popup_motion.clear_all();
        self.set_preview_active(false);
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1501;
        let mut children = Vec::new();
        let bounds = ctx.client_bounds(origin_px);
        let (bar, dt_rect_opt, ws_rect_opt, content_y) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_y);
        let to_px = |r: DipRect| dip_rect_to_screen_px(r, origin_px, ctx.dpi);
        let to_body_px = |r: DipRect| {
            let clipped = vp_opt
                .as_ref()
                .map_or(r, |vp| r.intersect(vp.rect).unwrap_or(DipRect::ZERO));
            to_px(clipped)
        };
        let tab_rect = |row: DipRect, idx: usize, count: usize| {
            let n = count.max(1) as f32;
            let gap = SpacingTokens::CONTROL_GAP;
            let w = ((row.width - gap * (n - 1.0)) / n).max(0.0);
            DipRect::new(row.x + idx as f32 * (w + gap), row.y, w, row.height)
        };

        push_uia_node(
            store,
            root_id,
            &mut children,
            1502,
            "Lighting.BtnSettings",
            ctx.tr(StringKey::Lighting_Settings),
            UiaControlKind::Button,
            to_px(settings_gear_hit_rect(bar)),
            true,
            None,
            None,
            None,
            None,
        );
        if let Some(dt_rect) = dt_rect_opt {
            let count = self.available_devices.len();
            for (idx, &dev_tab) in self.available_devices.iter().enumerate() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1503 + idx as u64,
                    device_tab_id(dev_tab),
                    self.resolved_device_tab_label(dev_tab, ctx),
                    UiaControlKind::TabItem,
                    to_px(tab_rect(dt_rect, idx, count)),
                    true,
                    None,
                    None,
                    None,
                    Some(self.editor.device_tab == dev_tab),
                );
            }
        }
        if let Some(ws_rect) = ws_rect_opt {
            let show_anim = self.supports_animations();
            let mut tab_defs: Vec<(&'static str, StringKey, LightingWorkspaceTab)> = vec![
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
            ];
            if show_anim {
                tab_defs.push((
                    "Lighting.TabAnimations",
                    StringKey::Lighting_Tab_Animations,
                    LightingWorkspaceTab::Animations,
                ));
            }
            let total = tab_defs.len();
            for (idx, (id, key, tab)) in tab_defs.into_iter().enumerate() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1510 + idx as u64,
                    id,
                    ctx.tr(key),
                    UiaControlKind::TabItem,
                    to_px(tab_rect(ws_rect, idx, total)),
                    self.editor.device_tab == LightingDeviceTab::Keyboard,
                    None,
                    None,
                    None,
                    Some(self.editor.workspace_tab == tab),
                );
            }
        }
        let (paint_px, erase_px, off_px, slider_px) =
            if self.editor.device_tab == LightingDeviceTab::Keyboard {
                let kl = self.lighting_card_layout(bounds, body_top);
                (
                    to_body_px(kl.paint_btn),
                    to_body_px(kl.erase_btn),
                    to_body_px(kl.off_btn),
                    to_body_px(kl.brightness_track),
                )
            } else {
                let sl = self.secondary_layout(bounds, body_top);
                (
                    origin_px,
                    origin_px,
                    to_body_px(sl.off_btn),
                    to_body_px(sl.brightness_track),
                )
            };
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::Lighting
            && self.show_paint_tools()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1520,
                "Lighting.BtnPaint",
                ctx.tr(StringKey::Lighting_Paint),
                UiaControlKind::Button,
                paint_px,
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
                erase_px,
                true,
                None,
                Some(self.editor.tool == LightingTool::Erase),
                None,
                None,
            );
        }
        let off_id = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            "Lighting.BtnKeyboardOff"
        } else {
            "Lighting.BtnSecondaryOff"
        };
        let is_on = self.is_current_device_power_on();
        let power_name = format!(
            "{} ({})",
            if self.editor.device_tab == LightingDeviceTab::Keyboard {
                ctx.tr(StringKey::Lighting)
            } else {
                self.resolved_device_tab_label(self.editor.device_tab, ctx)
            },
            ctx.tr(if is_on {
                StringKey::Enabled
            } else {
                StringKey::Disabled
            })
        );
        if self.editor.device_tab != LightingDeviceTab::Keyboard
            || self.editor.workspace_tab == LightingWorkspaceTab::Lighting
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1522,
                off_id,
                &power_name,
                UiaControlKind::CheckBox,
                off_px,
                true,
                None,
                Some(is_on),
                None,
                None,
            );
            let is_secondary = self.editor.device_tab != LightingDeviceTab::Keyboard;
            if !is_secondary || self.current_secondary_show_brightness() {
                let (bri_display, bri_draft) = if is_secondary {
                    (
                        self.secondary_brightness_slider.draft_value.round() as u8,
                        self.secondary_brightness_slider.draft_value,
                    )
                } else {
                    (
                        self.keyboard_brightness_slider.draft_value.round() as u8,
                        self.keyboard_brightness_slider.draft_value,
                    )
                };
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1523,
                    if is_secondary {
                        "Lighting.SliderSecondaryBrightness"
                    } else {
                        "Lighting.SliderRgbBrightness"
                    },
                    ctx.tr(StringKey::Brightness),
                    UiaControlKind::Slider,
                    slider_px,
                    true,
                    Some(format!("{bri_display}%")),
                    None,
                    Some(UiaRangeState {
                        value: bri_draft,
                        min: 0.0,
                        max: 100.0,
                        small_change: 5.0,
                        large_change: 5.0,
                    }),
                    None,
                );
            }
            if !is_secondary {
                let kl = self.lighting_card_layout(bounds, body_top);
                if let Some(demo_rect) = kl.demo_beat_btn {
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1524,
                        "Lighting.BtnDemoAudio",
                        ctx.tr(StringKey::Lighting_Demo_Audio),
                        UiaControlKind::Button,
                        to_body_px(demo_rect),
                        true,
                        None,
                        Some(self.demo_beat_enabled),
                        None,
                        None,
                    );
                }
                if let Some(dir_combo) = kl.direction_combo {
                    let dirs = self.keyboard_lighting_directions();
                    let cur_label = dirs
                        .iter()
                        .find(|(d, _)| *d == self.keyboard_direction)
                        .or_else(|| dirs.first())
                        .map(|&(_, k)| ctx.tr(k).to_string());
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1525,
                        self.keyboard_direction_automation_id(),
                        ctx.tr(StringKey::Direction),
                        UiaControlKind::ComboBox,
                        to_body_px(dir_combo),
                        true,
                        cur_label,
                        None,
                        None,
                        None,
                    );
                }
            } else {
                let sl = self.secondary_layout(bounds, body_top);
                if let Some(st) = sl.speed_track {
                    let (min, max) = self.secondary_speed_bounds(self.editor.device_tab);
                    let draft = self.secondary_speed_slider.draft_value;
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1526,
                        "Lighting.SliderSecondarySpeed",
                        ctx.tr(StringKey::Animation_Speed),
                        UiaControlKind::Slider,
                        to_body_px(st),
                        true,
                        Some(format!("{draft:.0}")),
                        None,
                        Some(UiaRangeState {
                            value: draft,
                            min: f64::from(min),
                            max: f64::from(max),
                            small_change: 1.0,
                            large_change: 1.0,
                        }),
                        None,
                    );
                }
                if let Some(dc) = sl.direction_combo {
                    let dirs = self.secondary_lighting_directions(self.editor.device_tab);
                    let cur_dir = Self::secondary_device_index(self.editor.device_tab)
                        .map(|idx| self.secondary_devices[idx].direction)
                        .unwrap_or(1);
                    let cur_label = dirs
                        .iter()
                        .find(|(d, _)| *d == cur_dir)
                        .or_else(|| dirs.first())
                        .map(|&(_, k)| ctx.tr(k).to_string());
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1527,
                        "Lighting.ComboSecondaryDirection",
                        ctx.tr(StringKey::Direction),
                        UiaControlKind::ComboBox,
                        to_body_px(dc),
                        true,
                        cur_label,
                        None,
                        None,
                        None,
                    );
                }
                if let Some(rr) = sl.random_colors_row {
                    let checked = Self::secondary_device_index(self.editor.device_tab)
                        .is_some_and(|idx| self.secondary_devices[idx].random_colors);
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1528,
                        "Lighting.SwitchSecondaryRandomColors",
                        ctx.tr(StringKey::Random_colors),
                        UiaControlKind::CheckBox,
                        to_body_px(rr),
                        true,
                        None,
                        Some(checked),
                        None,
                        None,
                    );
                }
            }
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
        {
            let gl = self.gallery_layout(bounds, content_y, ctx);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1550,
                "Lighting.GallerySearchBox",
                ctx.tr(StringKey::Lighting_Search_Effects),
                UiaControlKind::Edit,
                to_px(gl.search_rect),
                true,
                Some(self.gallery_search.inner.text().to_owned()),
                None,
                None,
                None,
            );
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::Animations
        {
            let al = self.animations_layout(bounds, body_top);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1530,
                "Lighting.AnimPicker",
                self.active_animation_name(),
                UiaControlKind::ComboBox,
                to_body_px(al.doc_combo),
                !self.animation_documents.is_empty(),
                Some(self.active_animation_name().to_owned()),
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1531,
                "Lighting.AnimNew",
                ctx.tr(StringKey::Lighting_Anim_New),
                UiaControlKind::Button,
                to_body_px(al.doc_new_btn),
                true,
                None,
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1532,
                "Lighting.AnimMenu",
                "Animation actions",
                UiaControlKind::Button,
                to_body_px(al.doc_menu_btn),
                true,
                None,
                None,
                None,
                None,
            );
            if self.editor.frames.is_empty() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1533,
                    "Lighting.AnimEmptyNew",
                    ctx.tr(StringKey::Lighting_Anim_New),
                    UiaControlKind::Button,
                    to_body_px(al.empty_new_btn),
                    true,
                    None,
                    None,
                    None,
                    None,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1534,
                    "Lighting.AnimEmptyImport",
                    ctx.tr(StringKey::Import),
                    UiaControlKind::Button,
                    to_body_px(al.empty_import_btn),
                    true,
                    None,
                    None,
                    None,
                    None,
                );
            } else {
                let sel_idx = self.editor.selected_frame;
                let anim_btns: [(u64, &'static str, &str, DipRect, bool); 12] = [
                    (
                        1535,
                        "Lighting.AnimBrushTool",
                        ctx.tr(StringKey::Lighting_Paint),
                        al.paint_btn,
                        true,
                    ),
                    (
                        1536,
                        "Lighting.AnimEraseTool",
                        ctx.tr(StringKey::Lighting_Erase),
                        al.erase_btn,
                        true,
                    ),
                    (
                        1537,
                        "Lighting.AnimUndo",
                        "Undo",
                        al.undo_btn,
                        self.can_undo_animation(),
                    ),
                    (
                        1538,
                        "Lighting.AnimRedo",
                        "Redo",
                        al.redo_btn,
                        self.can_redo_animation(),
                    ),
                    (
                        1539,
                        "Lighting.AnimPlay",
                        if self.editor.playing { "Stop" } else { "Play" },
                        al.play_btn,
                        true,
                    ),
                    (
                        1540,
                        "Lighting.AnimNewFrame",
                        "Add frame",
                        al.strip_new_btn,
                        true,
                    ),
                    (
                        1541,
                        "Lighting.AnimDupFrame",
                        ctx.tr(StringKey::Lighting_Anim_Duplicate),
                        al.strip_copy_btn,
                        true,
                    ),
                    (
                        1542,
                        "Lighting.AnimPasteFrame",
                        "Paste frame",
                        al.strip_paste_btn,
                        self.anim_copied_frame.is_some(),
                    ),
                    (
                        1543,
                        "Lighting.AnimDelFrame",
                        ctx.tr(StringKey::Delete),
                        al.strip_del_btn,
                        !self.editor.frames.is_empty(),
                    ),
                    (
                        1544,
                        "Lighting.AnimMoveEarlier",
                        "Move frame earlier",
                        al.strip_earlier_btn,
                        sel_idx > 0,
                    ),
                    (
                        1545,
                        "Lighting.AnimMoveLater",
                        "Move frame later",
                        al.strip_later_btn,
                        sel_idx + 1 < self.editor.frames.len(),
                    ),
                    (
                        1546,
                        "Lighting.AnimFrameMenu",
                        "Frame actions",
                        al.strip_menu_btn,
                        true,
                    ),
                ];
                for (id, aid, name, rect, enabled) in anim_btns {
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        id,
                        aid,
                        name,
                        UiaControlKind::Button,
                        to_body_px(rect),
                        enabled,
                        None,
                        None,
                        None,
                        None,
                    );
                }
            }
        }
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
        self.last_bounds.set(Some(bounds));
        self.last_locale.set(ctx.locale);
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let pad = SpacingTokens::CARD_PADDING;
        let (bar, dt_rect_opt, ws_rect_opt, y) = self.nav_geometry(bounds);
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Lighting),
        )?;
        // Compact Lighting Settings gear button matching WindowTitleBar close button geometry.
        let _ = super::common::draw_title_bar_settings_gear(
            canvas,
            bar,
            self.hovered_id == Some("Lighting.BtnSettings"),
            self.pressed_id == Some("Lighting.BtnSettings"),
            theme,
        )?;

        // Primary device tabs (6 DIP gap) — hidden when only one device is available.
        if let Some(dt_rect) = dt_rect_opt {
            let labels: Vec<String> = self
                .available_devices
                .iter()
                .map(|&tab| self.resolved_device_tab_label(tab, ctx).to_string())
                .collect();
            let mut dt = SegmentedTabs::lighting_device_tabs(labels);
            dt.selected_index = self
                .available_devices
                .iter()
                .position(|&tab| tab == self.editor.device_tab)
                .unwrap_or(0);
            for (i, &tab) in self.available_devices.iter().enumerate() {
                let id = device_tab_id(tab);
                dt.states[i].hovered = self.hovered_id == Some(id);
                dt.states[i].pressed = self.pressed_id == Some(id);
            }
            dt.draw_with_motion(
                canvas,
                dt_rect,
                theme,
                loc,
                &self.popup_motion,
                NODE_LIGHTING_DEVICE_TABS,
            )?;
        }

        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            let show_anim = self.supports_animations();
            let mut ws_labels = vec![
                ctx.tr(StringKey::Lighting).to_string(),
                ctx.tr(StringKey::Lighting_Tab_Gallery).to_string(),
            ];
            let mut ws_ids = vec!["Lighting.TabLighting", "Lighting.TabGallery"];
            let mut ws_icons: Vec<Option<&'static str>> =
                vec![Some("Lucide.Keyboard"), Some("Lucide.Sparkles")];
            if show_anim {
                ws_labels.push(ctx.tr(StringKey::Lighting_Tab_Animations).to_string());
                ws_ids.push("Lighting.TabAnimations");
                ws_icons.push(Some("Lucide.Play"));
            }
            let mut ws_tabs = SegmentedTabs {
                labels: ws_labels,
                selected_index: match self.editor.workspace_tab {
                    LightingWorkspaceTab::Lighting => 0,
                    LightingWorkspaceTab::EffectGallery => 1,
                    LightingWorkspaceTab::Animations if show_anim => 2,
                    LightingWorkspaceTab::Animations => 0,
                },
                gap_dip: 0.0,
                states: vec![Default::default(); ws_ids.len()],
            };
            for (i, id) in ws_ids.into_iter().enumerate() {
                ws_tabs.states[i].hovered = self.hovered_id == Some(id);
                ws_tabs.states[i].pressed = self.pressed_id == Some(id);
            }
            if let Some(ws_rect) = ws_rect_opt {
                ws_tabs.draw_track_with_icons_with_motion(
                    canvas,
                    ws_rect,
                    theme,
                    loc,
                    &ws_icons,
                    &self.popup_motion,
                    NODE_LIGHTING_WORKSPACE_TABS,
                )?;
            }

            let (vp_opt, body_y) = self.body_top_y(bounds, y);
            match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => {
                    let layout = self.lighting_card_layout(bounds, body_y);
                    let effect_label = self.effect_label(ctx);
                    let effect_choices = self.effect_choices();
                    let effect_items: Vec<String> = effect_choices
                        .iter()
                        .map(|(id, label, _)| {
                            if id.eq_ignore_ascii_case("static") {
                                ctx.tr(StringKey::Lighting_Fx_static).to_string()
                            } else {
                                label.clone()
                            }
                        })
                        .collect();
                    let effect_selected = effect_choices
                        .iter()
                        .position(|(id, _, _)| id.eq_ignore_ascii_case(&self.selected_effect_id))
                        .unwrap_or(0);
                    let preset_items: Vec<String> = STATIC_PRESET_CHOICES
                        .iter()
                        .map(|&(_, label, _)| label.to_string())
                        .collect();
                    let kbd_dirs = self.keyboard_lighting_directions();
                    let kbd_dir_items: Vec<String> = kbd_dirs
                        .iter()
                        .map(|&(_, k)| ctx.tr(k).to_string())
                        .collect();
                    let kbd_dir_sel = kbd_dirs
                        .iter()
                        .position(|(d, _)| *d == self.keyboard_direction)
                        .unwrap_or(0);
                    let kbd_dir_id = self.keyboard_direction_automation_id();

                    if let Some(vp) = &vp_opt {
                        canvas.push_clip(vp.rect);
                    }
                    let body_res = (|| -> Result<(), RenderError> {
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
                    let header_title_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_SECTION,
                        TextWeight::SemiBold,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center);
                    let title_w = canvas
                        .text_cache_mut()
                        .measure_text(&effect_label, &header_title_fmt, 260.0, HEADER_HEIGHT, None)?
                        .width
                        .ceil();
                    canvas.draw_text(
                        &effect_label,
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
                    canvas.fill_rounded_rect(badge_rect, RadiiTokens::TELEMETRY_PILL, theme.elevated_card_bg)?;
                    canvas.stroke_rounded_rect(badge_rect, RadiiTokens::TELEMETRY_PILL, theme.border_subtle, 1.0)?;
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
                        !self.keyboard_off,
                        self.hovered_id == Some("Lighting.BtnKeyboardOff"),
                        self.pressed_id == Some("Lighting.BtnKeyboardOff"),
                        theme,
                    )?;
                    if let Some(demo_rect) = layout.demo_beat_btn {
                        let mut demo_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Demo_Audio),
                            if self.demo_beat_enabled {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Standard
                            },
                        );
                        demo_btn.icon_key = Some("Lucide.Music");
                        demo_btn.automation_id = "Lighting.BtnDemoAudio".to_string();
                        demo_btn.state.hovered = self.hovered_id == Some("Lighting.BtnDemoAudio");
                        demo_btn.state.pressed = self.pressed_id == Some("Lighting.BtnDemoAudio");
                        demo_btn.draw(canvas, demo_rect, theme, loc)?;
                    }
                    if self.show_paint_tools() {
                        draw_tool_toggle_button(
                            canvas,
                            layout.paint_btn,
                            "Lucide.Paintbrush",
                            paint_active,
                            self.hovered_id == Some("Lighting.BtnPaint"),
                            self.pressed_id == Some("Lighting.BtnPaint"),
                            theme,
                        )?;
                        draw_tool_toggle_button(
                            canvas,
                            layout.erase_btn,
                            "Lucide.Eraser",
                            erase_active,
                            self.hovered_id == Some("Lighting.BtnErase"),
                            self.pressed_id == Some("Lighting.BtnErase"),
                            theme,
                        )?;
                    }

                    self.keyboard_canvas
                        .draw(canvas, layout.canvas_rect, theme, loc)?;

                    let left_card = layout.left_card;
                    canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
                    let mut effect_dd = SettingDropdownRow {
                        title: ctx.tr(StringKey::Effect).to_string(),
                        state_text: effect_label.to_string(),
                        is_overridden: false,
                        items: effect_items.clone(),
                        selected_index: effect_selected,
                        min_dropdown_width: 150.0,
                        popup_open: self.effect_popup_open,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "Lighting.ComboEffect".to_string(),
                    };
                    effect_dd.state.hovered = self.hovered_id == Some("Lighting.ComboEffect");
                    effect_dd.draw(canvas, layout.effect_row, theme, loc)?;

                    if let Some(pr) = layout.preset_row {
                        let mut preset_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::Preset_Themes).to_string(),
                            state_text: preset_items
                                .get(self.selected_static_preset_index)
                                .cloned()
                                .unwrap_or_else(|| "Custom".to_string()),
                            is_overridden: false,
                            items: preset_items.clone(),
                            selected_index: self.selected_static_preset_index,
                            min_dropdown_width: 150.0,
                            popup_open: self.preset_popup_open,
                            can_reset: false,
                            state: Default::default(),
                            automation_id: "Lighting.ComboPresetStatic".to_string(),
                        };
                        preset_dd.state.hovered =
                            self.hovered_id == Some("Lighting.ComboPresetStatic");
                        preset_dd.draw(canvas, pr, theme, loc)?;
                    }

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
                    if let (Some(dr), Some(dc)) = (layout.direction_row, layout.direction_combo) {
                        let mut dir_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::Direction).to_string(),
                            state_text: kbd_dir_items
                                .get(kbd_dir_sel)
                                .cloned()
                                .unwrap_or_else(|| ctx.tr(StringKey::Right).to_string()),
                            is_overridden: false,
                            items: kbd_dir_items.clone(),
                            selected_index: kbd_dir_sel,
                            min_dropdown_width: dc.width,
                            popup_open: self.direction_popup_open,
                            can_reset: false,
                            state: Default::default(),
                            automation_id: kbd_dir_id.to_string(),
                        };
                        dir_dd.state.hovered = self.hovered_id == Some(kbd_dir_id);
                        dir_dd.draw(canvas, dr, theme, loc)?;
                    }
                    if let (Some(sh), Some(st)) = (layout.speed_header, layout.speed_track) {
                        let mut s_slider = self.speed_slider.clone();
                        s_slider.title = ctx.tr(StringKey::Animation_Speed).to_string();
                        s_slider.state.hovered =
                            self.hovered_id == Some("Lighting.SliderKbdAnimSpeed");
                        s_slider.state.pressed = self.active_drag == Some(ActiveDrag::Speed);
                        s_slider.draw(canvas, sh, st, theme, loc)?;
                    }
                    if let (Some(typing_row), Some(typing_combo), Some(gear)) = (
                        layout.typing_row,
                        layout.typing_combo,
                        layout.overlay_settings_btn,
                    ) {
                        let typing_items = self.typing_overlay_labels(ctx);
                        let row_without_gear = DipRect::new(
                            typing_row.x,
                            typing_row.y,
                            (gear.x - 6.0 - typing_row.x).max(0.0),
                            typing_row.height,
                        );
                        let mut typing_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::Lighting_Typing_Overlay).to_string(),
                            state_text: typing_items
                                .get(self.selected_typing_overlay_index)
                                .cloned()
                                .unwrap_or_else(|| ctx.tr(StringKey::Off).to_string()),
                            is_overridden: false,
                            items: typing_items.clone(),
                            selected_index: self.selected_typing_overlay_index,
                            min_dropdown_width: typing_combo.width,
                            popup_open: self.typing_overlay_popup_open,
                            can_reset: false,
                            state: Default::default(),
                            automation_id: "Lighting.ComboTypingOverlay".to_string(),
                        };
                        typing_dd.state.hovered =
                            self.hovered_id == Some("Lighting.ComboTypingOverlay");
                        typing_dd.draw(canvas, row_without_gear, theme, loc)?;

                        let gear_enabled = self.show_overlay_settings_button();
                        let mut gear_btn = Button::new("", ButtonVariant::IconOnly);
                        gear_btn.icon_key = Some("Lucide.Settings");
                        gear_btn.automation_id = "Lighting.BtnOverlaySettings".to_string();
                        gear_btn.state = InteractionState {
                            hovered: gear_enabled
                                && self.hovered_id == Some("Lighting.BtnOverlaySettings"),
                            pressed: gear_enabled
                                && self.pressed_id == Some("Lighting.BtnOverlaySettings"),
                            disabled: !gear_enabled,
                            ..Default::default()
                        };
                        gear_btn.draw(canvas, gear, theme, loc)?;
                    }

                    if let Some(right_card) = layout.right_card {
                        canvas.fill_rounded_rect(right_card, RadiiTokens::CARD, theme.card_bg)?;
                        if let Some(auto_rect) = layout.auto_color_row {
                            let auto_only = self.effect_color_caps().auto_only;
                            let auto_sw = SettingSwitchRow {
                                title: ctx.tr(StringKey::Lighting_Auto_Color).to_string(),
                                icon_key: None,
                                warning_tooltip: None,
                                switch: RectangularSwitch {
                                    checked: auto_only || self.auto_color,
                                    on_text: None,
                                    off_text: None,
                                    state: InteractionState {
                                        hovered: !auto_only
                                            && self.hovered_id
                                                == Some("Lighting.SwitchAutoColor"),
                                        disabled: auto_only,
                                        ..Default::default()
                                    },
                                    automation_id: "Lighting.SwitchAutoColor".to_string(),
                                },
                            };
                            auto_sw.draw_with_motion(
                                canvas,
                                auto_rect,
                                theme,
                                loc,
                                &self.popup_motion,
                                0x4500,
                            )?;
                        }
                        let controls_disabled = self.manual_colors_disabled();
                        let controls_layer = if controls_disabled
                            && let Some(toggle) = layout.auto_color_row
                        {
                            let y = toggle.bottom();
                            let dim_rect = DipRect::new(
                                right_card.x,
                                y,
                                right_card.width,
                                (right_card.bottom() - y).max(0.0),
                            );
                            canvas.push_opacity_layer(dim_rect, 0.36)
                        } else {
                            false
                        };
                        if let Some(wr) = layout.wheel_rect {
                            self.color_wheel.draw(canvas, wr, theme)?;
                        }
                        for (slot_idx, slot_rect_opt) in layout.effect_slot_rects.iter().enumerate()
                        {
                            let Some(sr) = *slot_rect_opt else {
                                continue;
                            };
                            let active = self.active_color_slot == slot_idx;
                            canvas.fill_rounded_rect(
                                sr,
                                RadiiTokens::CONTROL,
                                self.effect_color_slots[slot_idx],
                            )?;
                            canvas.stroke_rounded_rect(
                                sr,
                                RadiiTokens::CONTROL,
                                if active {
                                    theme.accent
                                } else {
                                    theme.border_main
                                },
                                if active { 2.0 } else { 1.0 },
                            )?;
                        }
                        if let Some(origin) = layout.swatch_origin {
                            self.draw_color_inputs(
                                canvas,
                                ctx,
                                origin,
                                layout.swatch_width,
                                &self.color_wheel,
                            )?;
                        }
                        if controls_layer {
                            canvas.pop_opacity_layer();
                        }
                    }
                    Ok(())
                    })();
                    if let Some(vp) = &vp_opt {
                        canvas.pop_clip();
                        body_res?;
                        vp.draw_scrollbar(canvas, theme)?;
                    } else {
                        body_res?;
                    }

                    // Draw open dropdown popups LAST so they layer cleanly above all cards.
                    let eff_p = self
                        .popup_motion
                        .popup_progress(0x3300, self.effect_popup_open);
                    let pre_p = self
                        .popup_motion
                        .popup_progress(0x3302, self.preset_popup_open);
                    let dir_p = self
                        .popup_motion
                        .popup_progress(0x3303, self.direction_popup_open);
                    let typ_p = self
                        .popup_motion
                        .popup_progress(0x3301, self.typing_overlay_popup_open);
                    if self.effect_popup_open || eff_p > 0.001 {
                        let popup = self.effect_popup(&layout, bounds, &effect_items);
                        popup.draw_animated(
                            canvas,
                            theme,
                            loc,
                            &effect_items,
                            Some(self.effect_selected_index()),
                            self.effect_popup_open.then_some(self.hovered_popup_index).flatten(),
                            eff_p,
                        )?;
                    } else if (self.preset_popup_open || pre_p > 0.001)
                        && let Some(pc) = layout.preset_combo
                    {
                        let popup = dropdown_popup_rect(pc, preset_items.len(), bounds.bottom());
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &preset_items,
                            self.selected_static_preset_index,
                            self.preset_popup_open.then_some(self.hovered_popup_index).flatten(),
                            theme,
                            loc,
                            pre_p,
                        )?;
                    } else if (self.direction_popup_open || dir_p > 0.001)
                        && let Some(dc) = layout.direction_combo
                    {
                        let popup = preysense_ui::controls::DropdownPopup::compute(
                            dc,
                            bounds,
                            SpacingTokens::TITLE_BAR_HEIGHT,
                            dc.width.max(175.0),
                            kbd_dir_items.len(),
                            self.direction_popup_scroll_y,
                        );
                        popup.draw_animated(
                            canvas,
                            theme,
                            loc,
                            &kbd_dir_items,
                            Some(kbd_dir_sel),
                            self.direction_popup_open.then_some(self.hovered_popup_index).flatten(),
                            dir_p,
                        )?;
                    } else if (self.typing_overlay_popup_open || typ_p > 0.001)
                        && let Some(typing_combo) = layout.typing_combo
                    {
                        let typing_items = self.typing_overlay_labels(ctx);
                        let popup = preysense_ui::controls::DropdownPopup::compute(
                            typing_combo,
                            bounds,
                            SpacingTokens::TITLE_BAR_HEIGHT,
                            typing_combo.width.max(190.0),
                            typing_items.len(),
                            self.typing_overlay_popup_scroll_y,
                        );
                        popup.draw_animated(
                            canvas,
                            theme,
                            loc,
                            &typing_items,
                            Some(self.selected_typing_overlay_index),
                            self.typing_overlay_popup_open
                                .then_some(self.hovered_popup_index)
                                .flatten(),
                            typ_p,
                        )?;
                    } else if self.overlay_settings_popup_open
                        && let Some(pop) = layout.overlay_settings_popup
                    {
                        preysense_ui::controls::DropdownPopup::draw_shadow(
                            canvas, pop, theme, 1.0,
                        )?;
                        preysense_ui::controls::DropdownPopup::draw_surface(
                            canvas,
                            pop,
                            theme.popup_bg,
                            theme.popup_border,
                        )?;
                        if let Some(auto_r) = layout.overlay_auto_row {
                            let ov_auto_only = self.active_overlay_color_caps().auto_only;
                            let sw = SettingSwitchRow {
                                title: ctx.tr(StringKey::Lighting_Auto_Color).to_string(),
                                icon_key: None,
                                warning_tooltip: None,
                                switch: RectangularSwitch {
                                    checked: ov_auto_only || self.overlay_auto_color,
                                    on_text: None,
                                    off_text: None,
                                    state: InteractionState {
                                        hovered: !ov_auto_only
                                            && self.hovered_id
                                                == Some("Lighting.OverlaySwitchAutoColor"),
                                        disabled: ov_auto_only,
                                        ..Default::default()
                                    },
                                    automation_id: "Lighting.OverlaySwitchAutoColor".to_string(),
                                },
                            };
                            sw.draw_with_motion(
                                canvas,
                                auto_r,
                                theme,
                                loc,
                                &self.popup_motion,
                                0x4501,
                            )?;
                        }
                        if let (Some(wheel_r), Some(preview_r), Some(hex_r), Some(sw_origin)) = (
                            layout.overlay_wheel_rect,
                            layout.overlay_preview_rect,
                            layout.overlay_hex_rect,
                            layout.overlay_swatch_origin,
                        ) {
                            let sw_w = layout.overlay_swatch_width;
                            let preview_color = if self.overlay_wheel.dragging {
                                self.overlay_wheel.draft
                            } else {
                                self.overlay_color
                            };
                            self.overlay_wheel.draw(canvas, wheel_r, theme)?;
                            preysense_ui::controls::draw_color_swatch(
                                canvas,
                                preview_r,
                                preview_color,
                                RadiiTokens::CONTROL,
                                theme,
                            )?;
                            self.overlay_hex_input.draw(canvas, hex_r, theme, loc)?;
                            let cap_fmt = TextFormatKey::new(
                                TypographyTokens::FONT_FAMILY,
                                TypographyTokens::FONT_SIZE_CAPTION,
                                TextWeight::Medium,
                                loc,
                            )
                            .with_align(TextAlign::Leading, VerticalAlign::Center);
                            canvas.draw_text(
                                ctx.tr(StringKey::Lighting_Saved_Swatches),
                                DipRect::new(sw_origin.x, sw_origin.y - 19.0, sw_w, 16.0),
                                &cap_fmt,
                                theme.text_secondary,
                                None,
                            )?;
                            let ov_disabled = self.overlay_manual_colors_disabled();
                            draw_saved_swatches_with_add(
                                canvas,
                                sw_origin,
                                sw_w,
                                self.visible_custom_swatches(),
                                self.overlay_color,
                                if ov_disabled {
                                    None
                                } else {
                                    self.hovered_overlay_swatch_index
                                },
                                !ov_disabled && self.hovered_overlay_add_swatch,
                                theme,
                            )?;
                            if ov_disabled {
                                let veil_top = layout
                                    .overlay_auto_row
                                    .map_or(pop.y + 8.0, |r| r.bottom() + 4.0);
                                let veil = DipRect::new(
                                    pop.x + 4.0,
                                    veil_top,
                                    (pop.width - 8.0).max(0.0),
                                    (pop.bottom() - veil_top - 4.0).max(0.0),
                                );
                                canvas.fill_rounded_rect(
                                    veil,
                                    (RadiiTokens::POPUP - 4.0).max(2.0),
                                    theme.popup_bg.with_alpha(0x96),
                                )?;
                            }
                        }
                    }
                }
                LightingWorkspaceTab::EffectGallery => {
                    let gl = self.gallery_layout(bounds, y, ctx);
                    canvas.fill_rounded_rect(gl.card, RadiiTokens::CARD, theme.card_bg)?;

                    // Row 0: Full-width SearchBox with inline clear button.
                    self.gallery_search.draw_with_placeholder(
                        canvas,
                        gl.search_rect,
                        theme,
                        loc,
                        Some(ctx.tr(StringKey::Lighting_Search_Effects)),
                    )?;

                    // Row 1: Single-row compact category pills + top-right Edit as Animation button.
                    let pill_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Medium,
                        loc,
                    )
                    .with_align(TextAlign::Center, VerticalAlign::Center)
                    .with_ellipsis(true);
                    for &(pill_idx, rect) in &gl.pills {
                        let Some(pill) = self.gallery_categories.get(pill_idx) else {
                            continue;
                        };
                        let selected = self.active_gallery_category == pill.id;
                        let hovered = self.hovered_gallery_pill_index == Some(pill_idx);
                        let bg = if selected {
                            theme.card_bg
                        } else if hovered {
                            theme.button_hover
                        } else {
                            theme.elevated_card_bg
                        };
                        canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                        if selected {
                            canvas.stroke_rounded_rect(
                                rect,
                                RadiiTokens::CONTROL,
                                theme.border_main,
                                1.0,
                            )?;
                            let underline =
                                DipRect::new(rect.center_x() - 7.0, rect.bottom() - 3.5, 14.0, 2.0);
                            canvas.fill_rounded_rect(underline, 1.0, theme.accent)?;
                        }
                        let fg = if selected || hovered {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        };
                        canvas.draw_text(
                            ctx.tr(pill.label_key),
                            DipRect::new(
                                rect.x + 4.0,
                                rect.y,
                                (rect.width - 8.0).max(0.0),
                                rect.height - 2.0,
                            ),
                            &pill_fmt,
                            fg,
                            None,
                        )?;
                    }

                    let mut edit_anim = Button::new(
                        normalize_lighting_display_name(
                            ctx.tr(StringKey::Lighting_Edit_As_Animation),
                        ),
                        ButtonVariant::Primary,
                    );
                    edit_anim.icon_key = Some("Lucide.Play");
                    edit_anim.automation_id = "Lighting.BtnCustomize".to_string();
                    edit_anim.state.disabled = !self.can_edit_selected_as_animation();
                    edit_anim.state.hovered = !edit_anim.state.disabled
                        && self.hovered_id == Some("Lighting.BtnCustomize");
                    edit_anim.state.pressed = !edit_anim.state.disabled
                        && self.pressed_id == Some("Lighting.BtnCustomize");
                    edit_anim.draw(canvas, gl.customize_rect, theme, loc)?;

                    // Row 2: Clipped, viewport-culled Effect Gallery grid + ScrollViewState scrollbar.
                    let filtered = self.filtered_gallery_indices(ctx.locale);
                    let scroll = ScrollViewState {
                        scroll_y: self
                            .gallery_scroll
                            .scroll_y
                            .clamp(0.0, (gl.content_height - gl.viewport.height).max(0.0)),
                        viewport_height: gl.viewport.height,
                        content_height: gl.content_height,
                    };

                    canvas.push_clip(gl.viewport);
                    if filtered.is_empty() {
                        let empty_key = if self.active_gallery_category == GALLERY_FILTER_FAVORITES
                            && self.gallery_search.inner.text().trim().is_empty()
                        {
                            StringKey::Lighting_No_Favorites
                        } else {
                            StringKey::Lighting_No_Matching_Effects
                        };
                        let empty_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_BODY,
                            TextWeight::Normal,
                            loc,
                        )
                        .with_align(TextAlign::Center, VerticalAlign::Center);
                        canvas.draw_text(
                            ctx.tr(empty_key),
                            gl.viewport,
                            &empty_fmt,
                            theme.text_muted,
                            None,
                        )?;
                    } else {
                        let title_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CONTROL,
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
                        let row_stride = gl.tile_h + GALLERY_TILE_GAP;
                        let total_rows = filtered.len().div_ceil(gl.cols.max(1));
                        let first_row = (scroll.scroll_y / row_stride).floor().max(0.0) as usize;
                        let last_row = ((scroll.scroll_y + gl.viewport.height) / row_stride)
                            .ceil()
                            .max(0.0) as usize;
                        let end_row = last_row.min(total_rows);
                        let start_idx = first_row * gl.cols;
                        let end_idx = (end_row * gl.cols).min(filtered.len());

                        for (vis_idx, &entry_idx) in
                            filtered.iter().enumerate().take(end_idx).skip(start_idx)
                        {
                            let entry = &self.gallery_entries[entry_idx];
                            let tile = gallery_tile_rect(&gl, vis_idx, scroll.scroll_y);
                            if tile.bottom() < gl.viewport.y || tile.y > gl.viewport.bottom() {
                                continue;
                            }
                            let is_selected = self
                                .selected_effect_id
                                .eq_ignore_ascii_case(&entry.id)
                                || (self.keyboard_canvas.zone_count > 0
                                    && self
                                        .resolve_zone_gallery_hw_id(&entry.id)
                                        .is_some_and(|hw| {
                                            self.selected_effect_id.eq_ignore_ascii_case(&hw)
                                        }));
                            let is_hovered = self.hovered_gallery_index == Some(entry_idx);
                            let tile_bg = if is_hovered {
                                theme.button_hover
                            } else {
                                theme.elevated_card_bg
                            };
                            canvas.fill_rounded_rect(tile, RadiiTokens::CARD, tile_bg)?;
                            if is_selected {
                                canvas.stroke_rounded_rect(
                                    tile,
                                    RadiiTokens::CARD,
                                    theme.accent,
                                    2.0,
                                )?;
                            }

                            let thumb_rect = DipRect::new(
                                tile.x + 8.0,
                                tile.y + 8.0,
                                (tile.width - 16.0).max(0.0),
                                GALLERY_THUMB_H,
                            );
                            entry.thumbnail.draw(canvas, thumb_rect)?;

                            if is_selected {
                                let badge = DipRect::new(
                                    thumb_rect.right() - 25.0,
                                    thumb_rect.y + 5.0,
                                    20.0,
                                    20.0,
                                );
                                canvas.fill_rounded_rect(badge, 10.0, theme.accent)?;
                                ThemedIcon::stroke("Lucide.Check").draw(
                                    canvas,
                                    DipRect::new(
                                        badge.center_x() - 5.5,
                                        badge.center_y() - 5.5,
                                        11.0,
                                        11.0,
                                    ),
                                    theme.text_on_accent,
                                )?;
                            }

                            let star_rect = gallery_star_rect(tile);
                            if self.hovered_gallery_star_index == Some(entry_idx) {
                                canvas.fill_rounded_rect(star_rect, 6.0, theme.button_hover)?;
                            }
                            let star_icon_rect = DipRect::new(
                                star_rect.center_x() - 7.0,
                                star_rect.center_y() - 7.0,
                                14.0,
                                14.0,
                            );
                            if entry.favorite {
                                ThemedIcon::filled("Lucide.Star").draw(
                                    canvas,
                                    star_icon_rect,
                                    theme.accent,
                                )?;
                            } else {
                                let star_fg = if self.hovered_gallery_star_index == Some(entry_idx)
                                {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                };
                                ThemedIcon::stroke("Lucide.Star").draw(
                                    canvas,
                                    star_icon_rect,
                                    star_fg,
                                )?;
                            }

                            let text_w = (star_rect.x - (tile.x + 10.0) - 6.0).max(0.0);
                            canvas.draw_text(
                                &entry.name,
                                DipRect::new(
                                    tile.x + 10.0,
                                    thumb_rect.bottom() + 8.0,
                                    text_w,
                                    19.0,
                                ),
                                &title_fmt,
                                theme.text_primary,
                                None,
                            )?;
                            canvas.draw_text(
                                describe_effect_tag(entry, ctx),
                                DipRect::new(
                                    tile.x + 10.0,
                                    thumb_rect.bottom() + 28.0,
                                    text_w,
                                    16.0,
                                ),
                                &tag_fmt,
                                theme.text_muted,
                                None,
                            )?;
                        }
                    }
                    canvas.pop_clip();

                    scroll.draw_scrollbar_with_motion(
                        canvas,
                        gl.scrollbar_track,
                        theme,
                        self.gallery_scrollbar_dragging,
                        self.gallery_scrollbar_hovered,
                        &self.popup_motion,
                        0x3330,
                    )?;

                    let gal_p = self
                        .popup_motion
                        .popup_progress(0x3320, self.gallery_anim_menu_open)
                        .clamp(0.0, 1.0);
                    if self.gallery_anim_menu_open || gal_p > 0.001 {
                        let menu = self.gallery_anim_menu_layout(bounds);
                        let progress = gal_p;
                        let slide_y = (1.0 - progress) * -6.0;
                        let panel = DipRect::new(
                            menu.panel.x,
                            menu.panel.y + slide_y,
                            menu.panel.width,
                            menu.panel.height,
                        );
                        let custom_box = DipRect::new(
                            menu.custom_box.x,
                            menu.custom_box.y + slide_y,
                            menu.custom_box.width,
                            menu.custom_box.height,
                        );
                        let unit_rect = DipRect::new(
                            menu.unit_rect.x,
                            menu.unit_rect.y + slide_y,
                            menu.unit_rect.width,
                            menu.unit_rect.height,
                        );
                        let apply_btn_rect = DipRect::new(
                            menu.apply_btn.x,
                            menu.apply_btn.y + slide_y,
                            menu.apply_btn.width,
                            menu.apply_btn.height,
                        );
                        let animated = progress < 0.999;
                        let layered = if animated {
                            let layer_r = DipRect::new(
                                panel.x - 8.0,
                                panel.y - 6.0,
                                panel.width + 16.0,
                                panel.height + 18.0,
                            );
                            canvas.push_opacity_layer(layer_r, progress)
                        } else {
                            false
                        };
                        let alpha = if layered || !animated {
                            255
                        } else {
                            (progress * 255.0).round().clamp(0.0, 255.0) as u8
                        };
                        let res = (|| -> Result<(), RenderError> {
                            preysense_ui::controls::DropdownPopup::draw_shadow(
                                canvas,
                                panel,
                                theme,
                                if layered || !animated { 1.0 } else { progress },
                            )?;
                            preysense_ui::controls::DropdownPopup::draw_surface(
                                canvas,
                                panel,
                                theme.popup_bg.with_alpha(((theme.popup_bg.a as u16 * alpha as u16) / 255) as u8),
                                theme.popup_border.with_alpha(((theme.popup_border.a as u16 * alpha as u16) / 255) as u8),
                            )?;
                            let cap_fmt = TextFormatKey::new(
                                TypographyTokens::FONT_FAMILY,
                                TypographyTokens::FONT_SIZE_CAPTION,
                                TextWeight::Medium,
                                loc,
                            )
                            .with_align(TextAlign::Leading, VerticalAlign::Center)
                            .with_ellipsis(true);
                            self.gallery_anim_custom_ms_box.draw(
                                canvas,
                                custom_box,
                                theme,
                                loc,
                            )?;
                            canvas.draw_text("ms", unit_rect, &cap_fmt, theme.text_muted.with_alpha(alpha), None)?;
                            let mut apply_btn = Button::primary("");
                            apply_btn.icon_key = Some("Lucide.Check");
                            apply_btn.automation_id = "Lighting.GalleryAnimApply".to_string();
                            apply_btn.state.hovered = self.hovered_id == Some("Lighting.GalleryAnimApply");
                            apply_btn.state.pressed = self.pressed_id == Some("Lighting.GalleryAnimApply");
                            apply_btn.draw(canvas, apply_btn_rect, theme, loc)
                        })();
                        if layered {
                            canvas.pop_opacity_layer();
                        }
                        res?;
                    }
                }
                LightingWorkspaceTab::Animations => {
                    let al = self.animations_layout(bounds, body_y);
                    if let Some(vp) = &vp_opt {
                        canvas.push_clip(vp.rect);
                    }
                    let body_res = (|| -> Result<(), RenderError> {

                    // (1) Document toolbar card (Document selector, + New, ...)
                    canvas.fill_rounded_rect(al.doc_card, RadiiTokens::CARD, theme.card_bg)?;
                    if self.anim_rename_index.is_some() {
                        self.anim_rename_box.draw(canvas, al.doc_combo, theme, loc)?;
                    } else {
                        let doc_label =
                            if self.editor.frames.is_empty() && self.animation_documents.is_empty() {
                                "Custom Animation"
                            } else {
                                self.active_animation_name()
                            };
                        preysense_ui::controls::draw_dropdown_trigger(
                            canvas,
                            al.doc_combo,
                            doc_label,
                            self.anim_picker_open,
                            InteractionState {
                                hovered: self.hovered_id == Some("Lighting.AnimPicker"),
                                ..Default::default()
                            },
                            theme,
                            loc,
                            None,
                        )?;
                    }

                    let mut doc_new = Button::primary(ctx.tr(StringKey::Lighting_Anim_New));
                    doc_new.icon_key = Some("Lucide.Plus");
                    doc_new.automation_id = "Lighting.AnimNew".to_string();
                    doc_new.state.hovered = self.hovered_id == Some("Lighting.AnimNew");
                    doc_new.state.pressed = self.pressed_id == Some("Lighting.AnimNew");
                    doc_new.draw(canvas, al.doc_new_btn, theme, loc)?;

                    let mut doc_menu = Button::new("", ButtonVariant::IconOnly);
                    doc_menu.icon_key = Some("Lucide.Ellipsis");
                    doc_menu.automation_id = "Lighting.AnimMenu".to_string();
                    doc_menu.state.hovered = self.hovered_id == Some("Lighting.AnimMenu");
                    doc_menu.state.pressed = self.pressed_id == Some("Lighting.AnimMenu");
                    doc_menu.draw(canvas, al.doc_menu_btn, theme, loc)?;

                    if self.editor.frames.is_empty() {
                        canvas.fill_rounded_rect(
                            al.empty_card,
                            RadiiTokens::CARD,
                            theme.card_bg,
                        )?;
                        ThemedIcon::stroke("Lucide.Sparkles").draw(
                            canvas,
                            DipRect::new(
                                al.empty_card.center_x() - 18.0,
                                al.empty_card.center_y() - 56.0,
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
                                al.empty_card.x + 24.0,
                                al.empty_card.center_y() - 10.0,
                                al.empty_card.width - 48.0,
                                28.0,
                            ),
                            &empty_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let mut new_btn = Button::primary(ctx.tr(StringKey::Lighting_Anim_New));
                        new_btn.icon_key = Some("Lucide.Plus");
                        new_btn.automation_id = "Lighting.AnimEmptyNew".to_string();
                        new_btn.state.hovered = self.hovered_id == Some("Lighting.AnimEmptyNew");
                        new_btn.state.pressed = self.pressed_id == Some("Lighting.AnimEmptyNew");
                        new_btn.draw(canvas, al.empty_new_btn, theme, loc)?;

                        let mut import_btn =
                            Button::new(ctx.tr(StringKey::Import), ButtonVariant::Standard);
                        import_btn.automation_id = "Lighting.AnimEmptyImport".to_string();
                        import_btn.state.hovered =
                            self.hovered_id == Some("Lighting.AnimEmptyImport");
                        import_btn.state.pressed =
                            self.pressed_id == Some("Lighting.AnimEmptyImport");
                        import_btn.draw(canvas, al.empty_import_btn, theme, loc)?;
                    } else {
                        // (2) Wide Keyboard Canvas + Compact Canvas Toolbar
                        canvas.fill_rounded_rect(al.deck_card, RadiiTokens::CARD, theme.card_bg)?;
                        let paint_active = self.keyboard_canvas.tool == KeyboardEditTool::Paint;
                        let erase_active = self.keyboard_canvas.tool == KeyboardEditTool::Erase;
                        let mut paint_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Paint),
                            if paint_active {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Standard
                            },
                        );
                        paint_btn.icon_key = Some("Lucide.Paintbrush");
                        paint_btn.automation_id = "Lighting.AnimBrushTool".to_string();
                        paint_btn.state.hovered = self.hovered_id == Some("Lighting.AnimBrushTool");
                        paint_btn.state.pressed = self.pressed_id == Some("Lighting.AnimBrushTool");
                        paint_btn.draw(canvas, al.paint_btn, theme, loc)?;

                        let mut erase_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Erase),
                            if erase_active {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Standard
                            },
                        );
                        erase_btn.icon_key = Some("Lucide.Eraser");
                        erase_btn.automation_id = "Lighting.AnimEraseTool".to_string();
                        erase_btn.state.hovered = self.hovered_id == Some("Lighting.AnimEraseTool");
                        erase_btn.state.pressed = self.pressed_id == Some("Lighting.AnimEraseTool");
                        erase_btn.draw(canvas, al.erase_btn, theme, loc)?;

                        let mut undo_btn = Button::new("", ButtonVariant::IconOnly);
                        undo_btn.icon_key = Some("Lucide.Undo2");
                        undo_btn.automation_id = "Lighting.AnimUndo".to_string();
                        undo_btn.state.disabled = !self.can_undo_animation();
                        undo_btn.state.hovered = !undo_btn.state.disabled
                            && self.hovered_id == Some("Lighting.AnimUndo");
                        undo_btn.state.pressed = !undo_btn.state.disabled
                            && self.pressed_id == Some("Lighting.AnimUndo");
                        undo_btn.draw(canvas, al.undo_btn, theme, loc)?;

                        let mut redo_btn = Button::new("", ButtonVariant::IconOnly);
                        redo_btn.icon_key = Some("Lucide.Redo2");
                        redo_btn.automation_id = "Lighting.AnimRedo".to_string();
                        redo_btn.state.disabled = !self.can_redo_animation();
                        redo_btn.state.hovered = !redo_btn.state.disabled
                            && self.hovered_id == Some("Lighting.AnimRedo");
                        redo_btn.state.pressed = !redo_btn.state.disabled
                            && self.pressed_id == Some("Lighting.AnimRedo");
                        redo_btn.draw(canvas, al.redo_btn, theme, loc)?;

                        let mut play_btn = Button::primary(if self.editor.playing {
                            ctx.tr(StringKey::Lighting_Pause)
                        } else {
                            ctx.tr(StringKey::Lighting_Anim_Play)
                        });
                        play_btn.icon_key = Some(if self.editor.playing {
                            "Lucide.Pause"
                        } else {
                            "Lucide.Play"
                        });
                        play_btn.automation_id = "Lighting.AnimPlay".to_string();
                        play_btn.state.hovered = self.hovered_id == Some("Lighting.AnimPlay");
                        play_btn.state.pressed = self.pressed_id == Some("Lighting.AnimPlay");
                        play_btn.draw(canvas, al.play_btn, theme, loc)?;

                        self.keyboard_canvas
                            .draw(canvas, al.canvas_rect, theme, loc)?;

                        // (3) Frame Timeline Card with real mini-keyboard thumbnails + ... menu
                        canvas.fill_rounded_rect(
                            al.strip_card,
                            RadiiTokens::CARD,
                            theme.card_bg,
                        )?;
                        let sec_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_SECTION,
                            TextWeight::SemiBold,
                            loc,
                        )
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);
                        let sel_idx = self.editor.selected_frame.min(self.editor.frames.len() - 1);
                        let total_ms: u32 = self
                            .editor
                            .frames
                            .iter()
                            .map(|f| f.hold_ms.saturating_add(f.fade_ms))
                            .sum();
                        let strip_title = format!(
                            "{} · {} ({:.2}s)",
                            ctx.tr(StringKey::Lighting_Frames_Header),
                            preysense_i18n::format_key(
                                ctx.locale,
                                StringKey::Lighting_Anim_Frame_0_of_1,
                                &[
                                    &(sel_idx + 1).to_string(),
                                    &self.editor.frames.len().to_string(),
                                ],
                            ),
                            total_ms as f64 / 1000.0,
                        );
                        canvas.draw_text(
                            &strip_title,
                            al.strip_header_left,
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;

                        let strip_btns: [(&'static str, DipRect, &'static str, bool, ButtonVariant);
                            7] = [
                            (
                                "Lighting.AnimNewFrame",
                                al.strip_new_btn,
                                "Lucide.Plus",
                                false,
                                ButtonVariant::IconOnly,
                            ),
                            (
                                "Lighting.AnimDupFrame",
                                al.strip_copy_btn,
                                "Lucide.Copy",
                                false,
                                ButtonVariant::IconOnly,
                            ),
                            (
                                "Lighting.AnimPasteFrame",
                                al.strip_paste_btn,
                                "Lucide.ClipboardPaste",
                                self.anim_copied_frame.is_none(),
                                ButtonVariant::IconOnly,
                            ),
                            (
                                "Lighting.AnimDelFrame",
                                al.strip_del_btn,
                                "Lucide.Trash2",
                                self.editor.frames.is_empty(),
                                ButtonVariant::SubtleDanger,
                            ),
                            (
                                "Lighting.AnimMoveEarlier",
                                al.strip_earlier_btn,
                                "Lucide.ChevronLeft",
                                sel_idx == 0,
                                ButtonVariant::IconOnly,
                            ),
                            (
                                "Lighting.AnimMoveLater",
                                al.strip_later_btn,
                                "Lucide.ChevronRight",
                                sel_idx + 1 >= self.editor.frames.len(),
                                ButtonVariant::IconOnly,
                            ),
                            (
                                "Lighting.AnimFrameMenu",
                                al.strip_menu_btn,
                                "Lucide.Ellipsis",
                                false,
                                ButtonVariant::IconOnly,
                            ),
                        ];
                        for (id, rect, icon_key, disabled, variant) in strip_btns {
                            let mut btn = Button::new("", variant);
                            btn.icon_key = Some(icon_key);
                            btn.automation_id = id.to_string();
                            btn.state.disabled = disabled;
                            btn.state.hovered = !disabled && self.hovered_id == Some(id);
                            btn.state.pressed = !disabled && self.pressed_id == Some(id);
                            btn.draw(canvas, rect, theme, loc)?;
                        }

                        canvas.push_clip(al.strip_viewport);
                        for (i, &tr) in al.thumb_rects.iter().enumerate() {
                            if tr.right() < al.strip_viewport.x - 2.0
                                || tr.x > al.strip_viewport.right() + 2.0
                            {
                                continue;
                            }
                            let frame = &self.editor.frames[i];
                            canvas.fill_rounded_rect(
                                tr,
                                RadiiTokens::CONTROL,
                                theme.elevated_card_bg,
                            )?;
                            let mut preview_cells = [LightingRgb::BLACK; FRAME_CELL_COUNT];
                            for (slot, rgb) in preview_cells.iter_mut().zip(frame.cells.iter()) {
                                *slot = LightingRgb::new(rgb[0], rgb[1], rgb[2]);
                            }
                            let mini = DipRect::new(tr.x + 4.0, tr.y + 4.0, tr.width - 8.0, 38.0);
                            draw_mini_keyboard_cells(canvas, mini, &preview_cells)?;
                            if i == sel_idx {
                                canvas.stroke_rounded_rect(
                                    tr,
                                    RadiiTokens::CONTROL,
                                    theme.accent,
                                    2.0,
                                )?;
                            } else if self.editor.playing && self.anim_playhead_frame == Some(i) {
                                canvas.stroke_rounded_rect(
                                    tr,
                                    RadiiTokens::CONTROL,
                                    theme.text_primary.with_alpha(0xD8),
                                    2.0,
                                )?;
                            } else {
                                canvas.stroke_rounded_rect(
                                    tr,
                                    RadiiTokens::CONTROL,
                                    theme.border_subtle,
                                    1.0,
                                )?;
                            }
                            if self.editor.playing && self.anim_playhead_frame == Some(i) {
                                canvas.fill_rounded_rect(
                                    DipRect::new(tr.x + 6.0, tr.y + 1.0, tr.width - 12.0, 2.5),
                                    1.25,
                                    theme.accent,
                                )?;
                            }
                        }
                        canvas.pop_clip();
                        if let Some(thumb) = self.anim_strip_thumb_rect(&al) {
                            let track = al.strip_scrollbar_track;
                            canvas.fill_rounded_rect(
                                track,
                                2.0,
                                theme.border_subtle.with_alpha(0x55),
                            )?;
                            let thumb_alpha = if self.anim_strip_scrollbar_dragging {
                                0xEE
                            } else if self.anim_strip_scrollbar_hovered {
                                0xCC
                            } else {
                                0x99
                            };
                            canvas.fill_rounded_rect(
                                thumb,
                                2.0,
                                theme.text_secondary.with_alpha(thumb_alpha),
                            )?;
                        }

                        // (4) Bottom Two Balanced Cards: Selected Frame (Left) | Brush (Right)
                        canvas.fill_rounded_rect(al.left_card, RadiiTokens::CARD, theme.card_bg)?;
                        canvas.fill_rounded_rect(
                            al.right_card,
                            RadiiTokens::CARD,
                            theme.card_bg,
                        )?;

                        let body_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CONTROL,
                            TextWeight::Normal,
                            loc,
                        )
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);

                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Selected_Frame),
                            DipRect::new(
                                al.left_card.x + pad,
                                al.left_card.y + pad,
                                al.left_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        canvas.draw_text(
                            "Hold (ms)",
                            al.hold_label,
                            &body_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                        self.anim_hold_box.draw(canvas, al.hold_box, theme, loc)?;

                        canvas.draw_text(
                            "Fade (ms)",
                            al.fade_label,
                            &body_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                        self.anim_fade_box.draw(canvas, al.fade_box, theme, loc)?;

                        super::common::draw_separator(
                            canvas,
                            al.left_card.x + pad,
                            al.music_row.y - 10.0,
                            al.left_card.width - pad * 2.0,
                            theme,
                        )?;

                        let music_items: Vec<String> = ANIM_MUSIC_SYNC_CHOICES
                            .iter()
                            .map(|&(_, key)| ctx.tr(key).to_string())
                            .collect();
                        let mut music_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::Lighting_Anim_Music_Sync).to_string(),
                            state_text: music_items
                                .get(self.anim_music_sync_index)
                                .cloned()
                                .unwrap_or_default(),
                            is_overridden: false,
                            items: music_items.clone(),
                            selected_index: self.anim_music_sync_index,
                            min_dropdown_width: al.combo_width,
                            popup_open: self.anim_music_popup_open,
                            can_reset: false,
                            state: Default::default(),
                            automation_id: "Lighting.AnimMusicSync".to_string(),
                        };
                        music_dd.state.hovered = self.hovered_id == Some("Lighting.AnimMusicSync");
                        music_dd.draw(canvas, al.music_row, theme, loc)?;

                        let anim_typing_items = self.typing_overlay_labels(ctx);
                        let mut anim_typing_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::Lighting_Typing_Overlay).to_string(),
                            state_text: anim_typing_items
                                .get(self.anim_typing_overlay_index)
                                .cloned()
                                .unwrap_or_else(|| ctx.tr(StringKey::Off).to_string()),
                            is_overridden: false,
                            items: anim_typing_items.clone(),
                            selected_index: self.anim_typing_overlay_index,
                            min_dropdown_width: al.combo_width,
                            popup_open: self.anim_typing_popup_open,
                            can_reset: false,
                            state: Default::default(),
                            automation_id: "Lighting.AnimTypingOverlay".to_string(),
                        };
                        anim_typing_dd.state.hovered =
                            self.hovered_id == Some("Lighting.AnimTypingOverlay");
                        anim_typing_dd.draw(canvas, al.typing_row, theme, loc)?;

                        // Right Card: Brush (HSV ColorWheel + Hex + Saved Swatches/+ + SwatchPicker + Brightness)
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Brush),
                            DipRect::new(
                                al.right_card.x + pad,
                                al.right_card.y + pad,
                                al.right_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        self.color_wheel.draw(canvas, al.brush_wheel, theme)?;
                        preysense_ui::controls::draw_color_swatch(
                            canvas,
                            al.brush_preview,
                            if self.color_wheel.dragging {
                                self.color_wheel.draft
                            } else {
                                self.color_wheel.selected
                            },
                            RadiiTokens::CONTROL,
                            theme,
                        )?;
                        self.hex_input.draw(canvas, al.brush_hex, theme, loc)?;
                        let cap_left = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CAPTION,
                            TextWeight::Medium,
                            loc,
                        )
                        .with_align(TextAlign::Leading, VerticalAlign::Center);
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Saved_Swatches),
                            DipRect::new(
                                al.brush_swatch_origin.x,
                                al.brush_swatch_origin.y - 18.0,
                                al.brush_swatch_width,
                                16.0,
                            ),
                            &cap_left,
                            theme.text_secondary,
                            None,
                        )?;
                        draw_saved_swatches_with_add(
                            canvas,
                            al.brush_swatch_origin,
                            al.brush_swatch_width,
                            self.visible_custom_swatches(),
                            self.color_wheel.selected,
                            self.hovered_swatch_index,
                            self.hovered_add_swatch,
                            theme,
                        )?;

                        super::common::draw_separator(
                            canvas,
                            al.right_card.x + pad,
                            al.brush_bri_header.y - 10.0,
                            al.right_card.width - pad * 2.0,
                            theme,
                        )?;

                        let mut ab_slider = self.keyboard_brightness_slider.clone();
                        ab_slider.title = ctx.tr(StringKey::Brightness).to_string();
                        ab_slider.state.hovered =
                            self.hovered_id == Some("Lighting.SliderAnimBrightness");
                        ab_slider.state.pressed =
                            self.active_drag == Some(ActiveDrag::AnimBrightness);
                        ab_slider.draw(
                            canvas,
                            al.brush_bri_header,
                            al.brush_bri_track,
                            theme,
                            loc,
                        )?;
                    }
                    Ok(())
                    })();
                    if let Some(vp) = &vp_opt {
                        canvas.pop_clip();
                        body_res?;
                        vp.draw_scrollbar(canvas, theme)?;
                    } else {
                        body_res?;
                    }

                    // Draw open Animations tab popups LAST so they layer above cards cleanly.
                    let ap_p = self
                        .popup_motion
                        .popup_progress(0x3310, self.anim_picker_open);
                    let adm_p = self
                        .popup_motion
                        .popup_progress(0x3312, self.anim_doc_menu_open);
                    let afm_p = self
                        .popup_motion
                        .popup_progress(0x3313, self.anim_frame_menu_open);
                    let amp_p = self
                        .popup_motion
                        .popup_progress(0x3314, self.anim_music_popup_open);
                    let atp_p = self
                        .popup_motion
                        .popup_progress(0x3315, self.anim_typing_popup_open);
                    if self.anim_picker_open || ap_p > 0.001 {
                        let items: Vec<String> = if self.animation_documents.is_empty() {
                            vec!["Custom Animation".to_string()]
                        } else {
                            self.animation_documents
                                .iter()
                                .map(|d| d.name.clone())
                                .collect()
                        };
                        let popup = dropdown_popup_rect(al.doc_combo, items.len(), bounds.bottom());
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &items,
                            self.selected_animation_index
                                .min(items.len().saturating_sub(1)),
                            self.anim_picker_open.then_some(self.hovered_popup_index).flatten(),
                            theme,
                            loc,
                            ap_p,
                        )?;
                    } else if self.anim_doc_menu_open || adm_p > 0.001 {
                        let items = vec![
                            ctx.tr(StringKey::Lighting_Anim_Rename).to_string(),
                            ctx.tr(StringKey::Lighting_Anim_Duplicate).to_string(),
                            ctx.tr(StringKey::Import).to_string(),
                            ctx.tr(StringKey::Export).to_string(),
                            ctx.tr(StringKey::Delete).to_string(),
                        ];
                        let anchor = DipRect::new(
                            al.doc_menu_btn.right() - 168.0,
                            al.doc_menu_btn.y,
                            168.0,
                            al.doc_menu_btn.height,
                        );
                        let disabled = self.anim_doc_menu_disabled();
                        let popup = dropdown_popup_rect(anchor, items.len(), bounds.bottom());
                        draw_dropdown_popup_with_disabled(
                            canvas,
                            popup,
                            &items,
                            &disabled,
                            self.anim_doc_menu_open.then_some(self.hovered_popup_index).flatten(),
                            theme,
                            loc,
                            adm_p,
                        )?;
                    } else if self.anim_frame_menu_open || afm_p > 0.001 {
                        let (popup, items) = self.anim_frame_menu_popup(&al, bounds, ctx.locale);
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &items,
                            usize::MAX,
                            self.anim_frame_menu_open.then_some(self.hovered_popup_index).flatten(),
                            theme,
                            loc,
                            afm_p,
                        )?;
                    } else if self.anim_music_popup_open || amp_p > 0.001 {
                        let items: Vec<String> = ANIM_MUSIC_SYNC_CHOICES
                            .iter()
                            .map(|&(_, key)| ctx.tr(key).to_string())
                            .collect();
                        let popup =
                            dropdown_popup_rect(al.music_combo, items.len(), bounds.bottom());
                        draw_dropdown_popup(
                            canvas,
                            popup,
                            &items,
                            self.anim_music_sync_index,
                            self.anim_music_popup_open
                                .then_some(self.hovered_popup_index)
                                .flatten(),
                            theme,
                            loc,
                            amp_p,
                        )?;
                    } else if self.anim_typing_popup_open || atp_p > 0.001 {
                        let items = self.typing_overlay_labels(ctx);
                        let popup = preysense_ui::controls::DropdownPopup::compute(
                            al.typing_combo,
                            bounds,
                            SpacingTokens::TITLE_BAR_HEIGHT,
                            al.typing_combo.width,
                            items.len(),
                            self.anim_typing_popup_scroll_y,
                        );
                        popup.draw_animated(
                            canvas,
                            theme,
                            loc,
                            &items,
                            Some(self.anim_typing_overlay_index),
                            self.anim_typing_popup_open
                                .then_some(self.hovered_popup_index)
                                .flatten(),
                            atp_p,
                        )?;
                    }
                }
            }
        } else {
            let (vp_opt, body_y) = self.body_top_y(bounds, y);
            let sec_layout = self.secondary_layout(bounds, body_y);
            let sec_items: Vec<String> = self
                .secondary_mode_options_for(self.editor.device_tab)
                .iter()
                .map(|o| o.label.clone())
                .collect();
            let sec_sel = Self::secondary_device_index(self.editor.device_tab)
                .map(|idx| self.secondary_mode_selected_index[idx])
                .unwrap_or(0)
                .min(sec_items.len().saturating_sub(1));
            let sec_dirs = self.secondary_lighting_directions(self.editor.device_tab);
            let sec_dir_items: Vec<String> = sec_dirs
                .iter()
                .map(|&(_, k)| ctx.tr(k).to_string())
                .collect();
            let sec_dir_cur = Self::secondary_device_index(self.editor.device_tab)
                .map(|idx| self.secondary_devices[idx].direction)
                .unwrap_or(1);
            let sec_dir_sel = sec_dirs
                .iter()
                .position(|(d, _)| *d == sec_dir_cur)
                .unwrap_or(0);

            if let Some(vp) = &vp_opt {
                canvas.push_clip(vp.rect);
            }
            let body_res = (|| -> Result<(), RenderError> {
            let preview_card = sec_layout.preview_card;
            canvas.fill_rounded_rect(preview_card, RadiiTokens::CARD, theme.card_bg)?;

            let device_title = self.resolved_device_tab_label(self.editor.device_tab, ctx);
            let header_icon_rect = DipRect::new(
                sec_layout.header_row.x,
                sec_layout.header_row.center_y() - 7.5,
                15.0,
                15.0,
            );
            match self.secondary_preview.device_kind {
                SecondaryDevicePreviewKind::CoverLogo => {
                    canvas.draw_icon(
                        "Brand.PredatorNeoLogo",
                        header_icon_rect,
                        theme.text_primary,
                        0.0,
                        true,
                    )?;
                }
                SecondaryDevicePreviewKind::BaseLogo => {
                    canvas.draw_icon(
                        "Brand.PredatorLogo",
                        header_icon_rect,
                        theme.text_primary,
                        0.0,
                        true,
                    )?;
                }
                SecondaryDevicePreviewKind::TurboKey => {
                    ThemedIcon::stroke("Lucide.Zap").draw(
                        canvas,
                        header_icon_rect,
                        theme.text_primary,
                    )?;
                }
                SecondaryDevicePreviewKind::LightBar => {
                    ThemedIcon::stroke("Lucide.SlidersHorizontal").draw(
                        canvas,
                        header_icon_rect,
                        theme.text_primary,
                    )?;
                }
            }
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            canvas.draw_text(
                device_title,
                DipRect::new(
                    header_icon_rect.right() + 8.0,
                    sec_layout.header_row.y,
                    (sec_layout.off_btn.x - header_icon_rect.right() - 16.0).max(0.0),
                    sec_layout.header_row.height,
                ),
                &fmt,
                theme.text_primary,
                None,
            )?;
            let is_off = self.is_current_device_off();
            draw_header_off_button(
                canvas,
                sec_layout.off_btn,
                !is_off,
                self.hovered_id == Some("Lighting.BtnSecondaryOff"),
                self.pressed_id == Some("Lighting.BtnSecondaryOff"),
                theme,
            )?;

            if self.secondary_preview.device_kind != SecondaryDevicePreviewKind::BaseLogo {
                canvas.fill_rounded_rect(
                    sec_layout.preview_well,
                    RadiiTokens::CARD,
                    PREVIEW_WELL_BG,
                )?;
                canvas.stroke_rounded_rect(
                    sec_layout.preview_well,
                    RadiiTokens::CARD,
                    PREVIEW_WELL_BORDER,
                    1.0,
                )?;
            }
            canvas.push_clip(sec_layout.preview_inner);
            let draw_res =
                self.secondary_preview
                    .draw_with_off(canvas, sec_layout.preview_inner, loc, is_off);
            canvas.pop_clip();
            draw_res?;

            let card = sec_layout.controls_card;
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            canvas.draw_text(
                device_title,
                DipRect::new(card.x + pad, card.y + pad, card.width - pad * 2.0, 22.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
            let mut mode_dd = SettingDropdownRow {
                title: ctx.tr(StringKey::Effect).to_string(),
                state_text: sec_items
                    .get(sec_sel)
                    .cloned()
                    .unwrap_or_else(|| ctx.tr(StringKey::Mode).to_string()),
                is_overridden: false,
                items: sec_items.clone(),
                selected_index: sec_sel,
                min_dropdown_width: 180.0,
                popup_open: self.secondary_mode_popup_open,
                can_reset: false,
                state: Default::default(),
                automation_id: "Lighting.ComboSecondaryMode".to_string(),
            };
            mode_dd.state.hovered = self.hovered_id == Some("Lighting.ComboSecondaryMode");
            mode_dd.draw(canvas, sec_layout.mode_row, theme, loc)?;

            if self.current_secondary_show_brightness() {
                let mut sec_slider = self.secondary_brightness_slider.clone();
                sec_slider.title = ctx.tr(StringKey::Brightness).to_string();
                sec_slider.state.hovered =
                    self.hovered_id == Some("Lighting.SliderSecondaryBrightness");
                sec_slider.state.pressed =
                    self.active_drag == Some(ActiveDrag::SecondaryBrightness);
                sec_slider.draw(
                    canvas,
                    sec_layout.brightness_header,
                    sec_layout.brightness_track,
                    theme,
                    loc,
                )?;
            }
            if let (Some(sh), Some(st)) = (sec_layout.speed_header, sec_layout.speed_track) {
                let mut spd_slider = self.secondary_speed_slider.clone();
                spd_slider.title = ctx.tr(StringKey::Animation_Speed).to_string();
                spd_slider.state.hovered = self.hovered_id == Some("Lighting.SliderSecondarySpeed");
                spd_slider.state.pressed = self.active_drag == Some(ActiveDrag::SecondarySpeed);
                spd_slider.draw(canvas, sh, st, theme, loc)?;
            }
            if let (Some(dr), Some(dc)) = (sec_layout.direction_row, sec_layout.direction_combo) {
                let mut dir_dd = SettingDropdownRow {
                    title: ctx.tr(StringKey::Direction).to_string(),
                    state_text: sec_dir_items
                        .get(sec_dir_sel)
                        .cloned()
                        .unwrap_or_else(|| ctx.tr(StringKey::Right).to_string()),
                    is_overridden: false,
                    items: sec_dir_items.clone(),
                    selected_index: sec_dir_sel,
                    min_dropdown_width: dc.width,
                    popup_open: self.secondary_direction_popup_open,
                    can_reset: false,
                    state: Default::default(),
                    automation_id: "Lighting.ComboSecondaryDirection".to_string(),
                };
                dir_dd.state.hovered = self.hovered_id == Some("Lighting.ComboSecondaryDirection");
                dir_dd.draw(canvas, dr, theme, loc)?;
            }
            if let Some(rand_rect) = sec_layout.random_colors_row {
                let checked = Self::secondary_device_index(self.editor.device_tab)
                    .is_some_and(|idx| self.secondary_devices[idx].random_colors);
                let rand_sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::Random_colors).to_string(),
                    icon_key: None,
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked,
                        on_text: None,
                        off_text: None,
                        state: InteractionState {
                            hovered: self.hovered_id == Some("Lighting.SwitchSecondaryRandomColors"),
                            ..Default::default()
                        },
                        automation_id: "Lighting.SwitchSecondaryRandomColors".to_string(),
                    },
                };
                rand_sw.draw_with_motion(
                    canvas,
                    rand_rect,
                    theme,
                    loc,
                    &self.popup_motion,
                    0x4503,
                )?;
            }
            if let Some(sync_rect) = sec_layout.sync_leds_row {
                let sync_sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::Sync_All_LEDs).to_string(),
                    icon_key: None,
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.sync_all_bar_leds,
                        on_text: None,
                        off_text: None,
                        state: InteractionState {
                            hovered: self.hovered_id == Some("Lighting.SwitchSyncAllLeds"),
                            ..Default::default()
                        },
                        automation_id: "Lighting.SwitchSyncAllLeds".to_string(),
                    },
                };
                sync_sw.draw_with_motion(
                    canvas,
                    sync_rect,
                    theme,
                    loc,
                    &self.popup_motion,
                    0x4502,
                )?;
            }
            if let (Some(card), Some(wr)) = (sec_layout.color_card, sec_layout.wheel) {
                canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
                self.secondary_wheel.draw(canvas, wr, theme)?;
                if let Some((origin, width)) = sec_layout.swatch_area() {
                    self.draw_color_inputs(canvas, ctx, origin, width, &self.secondary_wheel)?;
                }
            }
            if let Some(grect) = sec_layout.gradient_btn {
                let mut gbtn = Button::new(
                    ctx.tr(StringKey::Lighting_Fill_Gradient),
                    ButtonVariant::Standard,
                );
                gbtn.automation_id = "Lighting.BtnGradient".to_string();
                gbtn.state.hovered = self.hovered_id == Some("Lighting.BtnGradient");
                gbtn.state.pressed = self.pressed_id == Some("Lighting.BtnGradient");
                gbtn.draw(canvas, grect, theme, loc)?;
            }
            Ok(())
            })();
            if let Some(vp) = &vp_opt {
                canvas.pop_clip();
                body_res?;
                vp.draw_scrollbar(canvas, theme)?;
            } else {
                body_res?;
            }

            let sm_p = self
                .popup_motion
                .popup_progress(0x3321, self.secondary_mode_popup_open);
            let sd_p = self
                .popup_motion
                .popup_progress(0x3322, self.secondary_direction_popup_open);
            if (self.secondary_mode_popup_open || sm_p > 0.001) && !sec_items.is_empty() {
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    sec_layout.mode_combo,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    sec_layout.mode_combo.width.max(200.0),
                    sec_items.len(),
                    self.secondary_mode_popup_scroll_y,
                );
                popup.draw_animated(
                    canvas,
                    theme,
                    loc,
                    &sec_items,
                    Some(sec_sel),
                    self.secondary_mode_popup_open
                        .then_some(self.hovered_popup_index)
                        .flatten(),
                    sm_p,
                )?;
            } else if (self.secondary_direction_popup_open || sd_p > 0.001)
                && !sec_dir_items.is_empty()
                && let Some(dc) = sec_layout.direction_combo
            {
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    dc,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    dc.width.max(175.0),
                    sec_dir_items.len(),
                    self.secondary_direction_popup_scroll_y,
                );
                popup.draw_animated(
                    canvas,
                    theme,
                    loc,
                    &sec_dir_items,
                    Some(sec_dir_sel),
                    self.secondary_direction_popup_open
                        .then_some(self.hovered_popup_index)
                        .flatten(),
                    sd_p,
                )?;
            }
        }
        Ok(())
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        if self.gallery_anim_menu_open {
            return self
                .gallery_anim_menu_layout(bounds)
                .custom_box
                .contains(pt);
        }
        let popup_open = self.effect_popup_open
            || self.preset_popup_open
            || self.direction_popup_open
            || self.typing_overlay_popup_open
            || self.anim_picker_open
            || self.anim_doc_menu_open
            || self.anim_frame_menu_open
            || self.anim_music_popup_open
            || self.anim_typing_popup_open
            || self.secondary_mode_popup_open
            || self.secondary_direction_popup_open;
        if popup_open {
            return false;
        }
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_top);
        if self.overlay_settings_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            return !self.overlay_manual_colors_disabled()
                && layout.overlay_hex_rect.is_some_and(|r| r.contains(pt));
        }
        if vp_opt.as_ref().is_some_and(|vp| !vp.rect.contains(pt)) {
            return false;
        }
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            return self
                .secondary_layout(bounds, body_top)
                .swatch_area()
                .is_some_and(|(origin, width)| swatch_hex_rect(origin, width).contains(pt));
        }
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting => {
                !self.manual_colors_disabled()
                    && self
                        .lighting_card_layout(bounds, body_top)
                        .hex_rect
                        .is_some_and(|r| r.contains(pt))
            }
            LightingWorkspaceTab::EffectGallery => self
                .gallery_layout(bounds, content_top, ctx)
                .search_rect
                .contains(pt),
            LightingWorkspaceTab::Animations => {
                let al = self.animations_layout(bounds, body_top);
                (self.anim_rename_index.is_some() && al.doc_combo.contains(pt))
                    || (!self.editor.frames.is_empty()
                        && (al.hold_box.contains(pt)
                            || al.fade_box.contains(pt)
                            || al.brush_hex.contains(pt)))
            }
        }
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        use preysense_ui::window::CursorKind;
        if self.active_drag.is_some()
            || self.hovered_id.is_some()
            || self.hovered_popup_index.is_some()
            || self.hovered_swatch_index.is_some()
            || self.hovered_add_swatch
            || self.hovered_overlay_swatch_index.is_some()
            || self.hovered_overlay_add_swatch
            || self.hovered_gallery_index.is_some()
            || self.hovered_gallery_star_index.is_some()
            || self.hovered_gallery_pill_index.is_some()
            || self.gallery_scrollbar_hovered
            || self.gallery_scrollbar_dragging
            || self.anim_strip_scrollbar_hovered
            || self.anim_strip_scrollbar_dragging
        {
            return Some(CursorKind::Hand);
        }
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_top);
        if self.overlay_settings_popup_open {
            if !self.overlay_manual_colors_disabled()
                && self
                    .lighting_card_layout(bounds, body_top)
                    .overlay_wheel_rect
                    .is_some_and(|r| r.contains(pt))
            {
                return Some(CursorKind::Hand);
            }
            return Some(CursorKind::Arrow);
        }
        if self.effect_popup_open
            || self.preset_popup_open
            || self.direction_popup_open
            || self.typing_overlay_popup_open
            || self.anim_picker_open
            || self.anim_doc_menu_open
            || self.anim_frame_menu_open
            || self.anim_music_popup_open
            || self.anim_typing_popup_open
            || self.secondary_mode_popup_open
            || self.secondary_direction_popup_open
            || self.gallery_anim_menu_open
        {
            return Some(CursorKind::Arrow);
        }
        if vp_opt.as_ref().is_some_and(|vp| !vp.rect.contains(pt)) {
            return None;
        }
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            let sec = self.secondary_layout(bounds, body_top);
            if sec.wheel.is_some_and(|r| r.contains(pt)) {
                return Some(CursorKind::Hand);
            }
            return None;
        }
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting => {
                let layout = self.lighting_card_layout(bounds, body_top);
                if !self.manual_colors_disabled()
                    && layout.wheel_rect.is_some_and(|r| r.contains(pt))
                {
                    return Some(CursorKind::Hand);
                }
                if self.editor.device_tab == LightingDeviceTab::Keyboard {
                    return self.keyboard_canvas.cursor_at(pt, layout.canvas_rect);
                }
                None
            }
            LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                let al = self.animations_layout(bounds, body_top);
                if al.brush_wheel.contains(pt)
                    || (al.strip_viewport.contains(pt)
                        && al.thumb_rects.iter().any(|r| r.contains(pt)))
                {
                    return Some(CursorKind::Hand);
                }
                self.keyboard_canvas.cursor_at(pt, al.canvas_rect)
            }
            _ => None,
        }
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let (bar, dt_rect_opt, ws_rect_opt, content_top) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_top);

        if let Some(drag) = self.active_drag {
            let now = Instant::now();
            match drag {
                ActiveDrag::KeyboardCanvas => {
                    let canvas_rect = match self.editor.workspace_tab {
                        LightingWorkspaceTab::Lighting => {
                            self.lighting_card_layout(bounds, body_top).canvas_rect
                        }
                        LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                            self.animations_layout(bounds, body_top).canvas_rect
                        }
                        _ => return false,
                    };
                    self.handle_canvas_pointer_move(canvas_rect, pt);
                    if self.editor.workspace_tab == LightingWorkspaceTab::Animations {
                        self.sync_canvas_to_selected_frame();
                    }
                    return true;
                }
                ActiveDrag::ColorWheel => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(wr) = layout.wheel_rect.filter(|_| !self.manual_colors_disabled()) {
                        let picked = self.color_wheel.pick_at(wr, pt, false);
                        self.hex_input.set_text(picked.to_rgb_hex());
                        return true;
                    }
                    return false;
                }
                ActiveDrag::OverlayColorWheel => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(wr) = layout
                        .overlay_wheel_rect
                        .filter(|_| !self.overlay_manual_colors_disabled())
                    {
                        let picked = self.overlay_wheel.pick_at(wr, pt, false);
                        self.overlay_color = picked;
                        self.overlay_hex_input.set_text(picked.to_rgb_hex());
                        return true;
                    }
                    return false;
                }
                ActiveDrag::AnimColorWheel => {
                    let al = self.animations_layout(bounds, body_top);
                    let picked = self.color_wheel.pick_at(al.brush_wheel, pt, false);
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                ActiveDrag::HexInput => {
                    if let Some(hr) = self.active_hex_rect(bounds, body_top) {
                        return self.hex_input.handle_pointer_drag(hr, pt);
                    }
                    return false;
                }
                ActiveDrag::OverlayHexInput => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(hr) = layout.overlay_hex_rect {
                        return self.overlay_hex_input.handle_pointer_drag(hr, pt);
                    }
                    return false;
                }
                ActiveDrag::AnimHoldBox => {
                    let al = self.animations_layout(bounds, body_top);
                    return self.anim_hold_box.handle_pointer_drag(al.hold_box, pt);
                }
                ActiveDrag::AnimFadeBox => {
                    let al = self.animations_layout(bounds, body_top);
                    return self.anim_fade_box.handle_pointer_drag(al.fade_box, pt);
                }
                ActiveDrag::GallerySearch => {
                    let gl = self.gallery_layout(bounds, content_top, ctx);
                    return self
                        .gallery_search
                        .inner
                        .handle_pointer_drag(gl.search_rect, pt);
                }
                ActiveDrag::GalleryAnimCustomMs => {
                    let menu = self.gallery_anim_menu_layout(bounds);
                    return self
                        .gallery_anim_custom_ms_box
                        .handle_pointer_drag(menu.custom_box, pt);
                }
                ActiveDrag::KeyboardBrightness => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    self.drag_keyboard_brightness_to(layout.brightness_track, pt.x, now);
                    return true;
                }
                ActiveDrag::AnimBrightness => {
                    let al = self.animations_layout(bounds, body_top);
                    self.drag_keyboard_brightness_to(al.brush_bri_track, pt.x, now);
                    return true;
                }
                ActiveDrag::Speed => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(st) = layout.speed_track {
                        self.speed_slider.drag_to_x(st, pt.x, now);
                        return true;
                    }
                    return false;
                }
                ActiveDrag::SecondaryWheel => {
                    if let Some(wr) = self.secondary_layout(bounds, body_top).wheel {
                        self.pick_secondary_color(wr, pt, false);
                    }
                    return true;
                }
                ActiveDrag::SecondaryBrightness => {
                    let sec = self.secondary_layout(bounds, body_top);
                    self.drag_secondary_brightness_to(sec.brightness_track, pt.x, now);
                    return true;
                }
                ActiveDrag::SecondarySpeed => {
                    let sec = self.secondary_layout(bounds, body_top);
                    if let Some(st) = sec.speed_track {
                        self.drag_secondary_speed_to(st, pt.x, now);
                        return true;
                    }
                    return false;
                }
                ActiveDrag::GalleryScrollbar => {
                    let gl = self.gallery_layout(bounds, content_top, ctx);
                    self.gallery_scroll.viewport_height = gl.viewport.height;
                    self.gallery_scroll.content_height = gl.content_height;
                    return self.gallery_scroll.scroll_to_pointer_y(
                        gl.scrollbar_track,
                        pt.y - self.gallery_scrollbar_drag_offset,
                    );
                }
                ActiveDrag::AnimStripScrollbar => {
                    let al = self.animations_layout(bounds, body_top);
                    return self.scroll_anim_strip_to_pointer_x(
                        &al,
                        pt.x - self.anim_strip_scrollbar_drag_offset,
                    );
                }
            }
        }

        // Open dropdown popup hover takes precedence.
        if self.effect_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let labels: Vec<String> = self
                .effect_choices()
                .iter()
                .map(|(_, label, _)| label.clone())
                .collect();
            let popup = self.effect_popup(&layout, bounds, &labels);
            let next_idx = popup.hit(pt);
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }
        if self.preset_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let Some(pc) = layout.preset_combo else {
                return false;
            };
            let popup = dropdown_popup_rect(pc, STATIC_PRESET_CHOICES.len(), bounds.bottom());
            let next_idx = if popup.contains(pt) {
                (0..STATIC_PRESET_CHOICES.len())
                    .find(|&i| dropdown_item_rect(popup, i).contains(pt))
            } else {
                None
            };
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }
        if self.typing_overlay_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(typing_combo) = layout.typing_combo {
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    typing_combo,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    typing_combo.width.max(190.0),
                    self.typing_overlay_choices.len(),
                    self.typing_overlay_popup_scroll_y,
                );
                let next_idx = popup.hit(pt);
                if next_idx != self.hovered_popup_index {
                    self.hovered_popup_index = next_idx;
                    return true;
                }
            }
            return false;
        }
        if self.gallery_anim_menu_open {
            let menu = self.gallery_anim_menu_layout(bounds);
            let next_id = if menu.apply_btn.contains(pt) {
                Some("Lighting.GalleryAnimApply")
            } else {
                None
            };
            let changed = self.hovered_popup_index.is_some() || next_id != self.hovered_id;
            self.hovered_popup_index = None;
            self.hovered_id = next_id;
            return changed;
        }
        if self.secondary_mode_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            let count = self
                .secondary_mode_options_for(self.editor.device_tab)
                .len();
            let popup = preysense_ui::controls::DropdownPopup::compute(
                sec.mode_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                sec.mode_combo.width.max(200.0),
                count,
                self.secondary_mode_popup_scroll_y,
            );
            let next_idx = popup.hit(pt);
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }
        if self.direction_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let Some(dc) = layout.direction_combo else {
                return false;
            };
            let count = self.keyboard_lighting_directions().len();
            let popup = preysense_ui::controls::DropdownPopup::compute(
                dc,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                dc.width.max(175.0),
                count,
                self.direction_popup_scroll_y,
            );
            let next_idx = popup.hit(pt);
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }
        if self.secondary_direction_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            let Some(dc) = sec.direction_combo else {
                return false;
            };
            let count = self
                .secondary_lighting_directions(self.editor.device_tab)
                .len();
            let popup = preysense_ui::controls::DropdownPopup::compute(
                dc,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                dc.width.max(175.0),
                count,
                self.secondary_direction_popup_scroll_y,
            );
            let next_idx = popup.hit(pt);
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }

        if self.overlay_settings_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let prev_id = self.hovered_id;
            let prev_sw = self.hovered_overlay_swatch_index;
            let prev_add = self.hovered_overlay_add_swatch;
            let prev_hex = self.overlay_hex_input.state.hovered;
            self.hovered_id = None;
            self.hovered_overlay_swatch_index = None;
            self.hovered_overlay_add_swatch = false;
            self.overlay_hex_input.state.hovered = false;
            if let Some(pop) = layout.overlay_settings_popup
                && pop.contains(pt)
            {
                if layout.overlay_auto_row.is_some_and(|r| r.contains(pt)) {
                    self.hovered_id = Some("Lighting.OverlaySwitchAutoColor");
                } else if !self.overlay_manual_colors_disabled() {
                    if layout.overlay_hex_rect.is_some_and(|r| r.contains(pt)) {
                        self.overlay_hex_input.state.hovered = true;
                    } else if let Some(origin) = layout.overlay_swatch_origin {
                        let vis_len = self.visible_custom_swatches().len();
                        for i in 0..vis_len {
                            if swatch_slot_rect(origin, layout.overlay_swatch_width, i).contains(pt)
                            {
                                self.hovered_overlay_swatch_index = Some(i);
                                break;
                            }
                        }
                        if self.hovered_overlay_swatch_index.is_none()
                            && swatch_slot_rect(origin, layout.overlay_swatch_width, vis_len)
                                .contains(pt)
                        {
                            self.hovered_overlay_add_swatch = true;
                        }
                    }
                }
            }
            return self.hovered_id != prev_id
                || self.hovered_overlay_swatch_index != prev_sw
                || self.hovered_overlay_add_swatch != prev_add
                || self.overlay_hex_input.state.hovered != prev_hex;
        }

        if self.anim_typing_popup_open {
            let al = self.animations_layout(bounds, body_top);
            let popup = preysense_ui::controls::DropdownPopup::compute(
                al.typing_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                al.typing_combo.width,
                self.typing_overlay_choices.len(),
                self.anim_typing_popup_scroll_y,
            );
            let next_idx = popup.hit(pt);
            if next_idx != self.hovered_popup_index {
                self.hovered_popup_index = next_idx;
                return true;
            }
            return false;
        }

        if self.anim_picker_open
            || self.anim_doc_menu_open
            || self.anim_frame_menu_open
            || self.anim_music_popup_open
        {
            let al = self.animations_layout(bounds, body_top);
            let (popup, count) = self.active_anim_popup_rect(&al, bounds, ctx.locale);
            let next_idx = if popup.contains(pt) {
                let disabled = self.anim_doc_menu_open.then(|| self.anim_doc_menu_disabled());
                (0..count).find(|&i| {
                    dropdown_item_rect_for_count(popup, count, i).contains(pt)
                        && disabled.is_none_or(|d| !d[i])
                })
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
        let prev_search_hover = self.gallery_search.inner.state.hovered;
        let prev_clear_hover = self.gallery_search.clear_hovered;
        let prev_sb_active = self.gallery_scrollbar_dragging || self.gallery_scrollbar_hovered;
        let prev_sb_hover = self.gallery_scrollbar_hovered;
        let prev_anim_sb_hover = self.anim_strip_scrollbar_hovered;
        let prev_gal_hover = self.hovered_gallery_index;
        let prev_star_hover = self.hovered_gallery_star_index;
        let prev_pill_hover = self.hovered_gallery_pill_index;
        let prev_sw_hover = self.hovered_swatch_index;
        let prev_add_sw_hover = self.hovered_add_swatch;
        let mut sec_preview_changed = false;

        self.keyboard_canvas.hovered_cell = None;
        self.keyboard_canvas.hovered_zone = None;
        self.gallery_search.inner.state.hovered = false;
        self.gallery_search.clear_hovered = false;
        self.gallery_scrollbar_hovered = false;
        self.anim_strip_scrollbar_hovered = false;
        self.hovered_gallery_index = None;
        self.hovered_gallery_star_index = None;
        self.hovered_gallery_pill_index = None;
        self.hovered_swatch_index = None;
        self.hovered_add_swatch = false;

        if settings_gear_hit_rect(bar).contains(pt) {
            next_hover = Some("Lighting.BtnSettings");
        } else {
            if let Some(dt_rect) = dt_rect_opt {
                let dev_tabs = SegmentedTabs::lighting_device_tabs(
                    self.available_devices
                        .iter()
                        .map(|_| String::new())
                        .collect(),
                );
                for (rect, &tab) in dev_tabs
                    .segment_rects(dt_rect)
                    .into_iter()
                    .zip(self.available_devices.iter())
                {
                    if rect.contains(pt) {
                        next_hover = Some(device_tab_id(tab));
                    }
                }
            }
            if next_hover.is_none() && self.editor.device_tab == LightingDeviceTab::Keyboard {
                if let Some(ws_rect) = ws_rect_opt {
                    let show_anim = self.supports_animations();
                    let ws_ids: &[&'static str] = if show_anim {
                        &[
                            "Lighting.TabLighting",
                            "Lighting.TabGallery",
                            "Lighting.TabAnimations",
                        ]
                    } else {
                        &["Lighting.TabLighting", "Lighting.TabGallery"]
                    };
                    if let Some(idx) = SegmentedTabs::segment_at(ws_rect, ws_ids.len(), 0.0, pt) {
                        next_hover = Some(ws_ids[idx]);
                    }
                }
                let in_body = vp_opt.as_ref().is_none_or(|vp| vp.rect.contains(pt));
                if next_hover.is_none() && in_body {
                    match self.editor.workspace_tab {
                        LightingWorkspaceTab::Lighting => {
                            let layout = self.lighting_card_layout(bounds, body_top);
                            let can_paint = self.show_paint_tools();
                            if layout.off_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnKeyboardOff");
                            } else if layout.demo_beat_btn.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.BtnDemoAudio");
                            } else if can_paint && layout.paint_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnPaint");
                            } else if can_paint && layout.erase_btn.contains(pt) {
                                next_hover = Some("Lighting.BtnErase");
                            } else if can_paint && layout.canvas_rect.contains(pt) {
                                self.keyboard_canvas.update_hover(layout.canvas_rect, pt);
                            } else if layout.effect_combo.contains(pt) {
                                next_hover = Some("Lighting.ComboEffect");
                            } else if layout.preset_combo.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.ComboPresetStatic");
                            } else if layout.brightness_track.contains(pt) {
                                next_hover = Some("Lighting.SliderRgbBrightness");
                            } else if layout.direction_combo.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some(self.keyboard_direction_automation_id());
                            } else if layout.speed_track.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.SliderKbdAnimSpeed");
                            } else if layout.typing_combo.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.ComboTypingOverlay");
                            } else if layout.overlay_settings_btn.is_some_and(|r| r.contains(pt))
                                && self.show_overlay_settings_button()
                            {
                                next_hover = Some("Lighting.BtnOverlaySettings");
                            } else if layout.overlay_auto_row.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.OverlaySwitchAutoColor");
                            } else if layout.auto_color_row.is_some_and(|r| r.contains(pt)) {
                                next_hover = Some("Lighting.SwitchAutoColor");
                            } else if let Some(origin) = layout
                                .swatch_origin
                                .filter(|_| !self.manual_colors_disabled())
                            {
                                let vis_len = self.visible_custom_swatches().len();
                                for i in 0..vis_len {
                                    if swatch_slot_rect(origin, layout.swatch_width, i).contains(pt)
                                    {
                                        self.hovered_swatch_index = Some(i);
                                        break;
                                    }
                                }
                                if self.hovered_swatch_index.is_none()
                                    && swatch_slot_rect(origin, layout.swatch_width, vis_len)
                                        .contains(pt)
                                {
                                    self.hovered_add_swatch = true;
                                }
                            }
                        }
                        LightingWorkspaceTab::EffectGallery => {
                            let gl = self.gallery_layout(bounds, content_top, ctx);
                            if gl.search_rect.contains(pt) {
                                self.gallery_search.inner.state.hovered = true;
                                if self
                                    .gallery_search
                                    .clear_button_rect(gl.search_rect)
                                    .is_some_and(|cr| cr.contains(pt))
                                {
                                    self.gallery_search.clear_hovered = true;
                                }
                            } else if gl.customize_rect.contains(pt)
                                && self.can_edit_selected_as_animation()
                            {
                                next_hover = Some("Lighting.BtnCustomize");
                            } else if gl.scrollbar_track.contains(pt)
                                && gl.content_height > gl.viewport.height + 0.5
                            {
                                self.gallery_scrollbar_hovered = true;
                            } else if let Some(&(pill_idx, _)) =
                                gl.pills.iter().find(|(_, r)| r.contains(pt))
                            {
                                self.hovered_gallery_pill_index = Some(pill_idx);
                            } else if gl.viewport.contains(pt) {
                                let scroll_y = self
                                    .gallery_scroll
                                    .scroll_y
                                    .clamp(0.0, (gl.content_height - gl.viewport.height).max(0.0));
                                let filtered = self.filtered_gallery_indices(ctx.locale);
                                for (vis_idx, &entry_idx) in filtered.iter().enumerate() {
                                    let tile = gallery_tile_rect(&gl, vis_idx, scroll_y);
                                    if tile.contains(pt) {
                                        self.hovered_gallery_index = Some(entry_idx);
                                        if gallery_star_rect(tile).contains(pt) {
                                            self.hovered_gallery_star_index = Some(entry_idx);
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                        LightingWorkspaceTab::Animations => {
                            let al = self.animations_layout(bounds, body_top);
                            if al.doc_combo.contains(pt) {
                                next_hover = Some("Lighting.AnimPicker");
                            } else if al.doc_new_btn.contains(pt) {
                                next_hover = Some("Lighting.AnimNew");
                            } else if al.doc_menu_btn.contains(pt) {
                                next_hover = Some("Lighting.AnimMenu");
                            } else if self.editor.frames.is_empty() {
                                if al.empty_new_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimEmptyNew");
                                } else if al.empty_import_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimEmptyImport");
                                }
                            } else {
                                let sel_idx =
                                    self.editor.selected_frame.min(self.editor.frames.len() - 1);
                                if al.paint_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimBrushTool");
                                } else if al.erase_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimEraseTool");
                                } else if al.undo_btn.contains(pt) && self.can_undo_animation() {
                                    next_hover = Some("Lighting.AnimUndo");
                                } else if al.redo_btn.contains(pt) && self.can_redo_animation() {
                                    next_hover = Some("Lighting.AnimRedo");
                                } else if al.play_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimPlay");
                                } else if al.canvas_rect.contains(pt) {
                                    self.keyboard_canvas.update_hover(al.canvas_rect, pt);
                                } else if al.strip_max_scroll > 0.5
                                    && Self::anim_strip_scrollbar_hit_rect(&al).contains(pt)
                                {
                                    self.anim_strip_scrollbar_hovered = true;
                                } else if al.strip_new_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimNewFrame");
                                } else if al.strip_copy_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimDupFrame");
                                } else if al.strip_paste_btn.contains(pt)
                                    && self.anim_copied_frame.is_some()
                                {
                                    next_hover = Some("Lighting.AnimPasteFrame");
                                } else if al.strip_del_btn.contains(pt)
                                    && !self.editor.frames.is_empty()
                                {
                                    next_hover = Some("Lighting.AnimDelFrame");
                                } else if al.strip_earlier_btn.contains(pt) && sel_idx > 0 {
                                    next_hover = Some("Lighting.AnimMoveEarlier");
                                } else if al.strip_later_btn.contains(pt)
                                    && sel_idx + 1 < self.editor.frames.len()
                                {
                                    next_hover = Some("Lighting.AnimMoveLater");
                                } else if al.strip_menu_btn.contains(pt) {
                                    next_hover = Some("Lighting.AnimFrameMenu");
                                } else if al.music_combo.contains(pt) {
                                    next_hover = Some("Lighting.AnimMusicSync");
                                } else if al.typing_combo.contains(pt) {
                                    next_hover = Some("Lighting.AnimTypingOverlay");
                                } else if al.brush_bri_track.contains(pt) {
                                    next_hover = Some("Lighting.SliderAnimBrightness");
                                } else {
                                    let vis_len = self.visible_custom_swatches().len();
                                    for i in 0..vis_len {
                                        if swatch_slot_rect(
                                            al.brush_swatch_origin,
                                            al.brush_swatch_width,
                                            i,
                                        )
                                        .contains(pt)
                                        {
                                            self.hovered_swatch_index = Some(i);
                                            break;
                                        }
                                    }
                                    if self.hovered_swatch_index.is_none()
                                        && swatch_slot_rect(
                                            al.brush_swatch_origin,
                                            al.brush_swatch_width,
                                            vis_len,
                                        )
                                        .contains(pt)
                                    {
                                        self.hovered_add_swatch = true;
                                    }
                                }
                            }
                        }
                    }
                }
            } else if next_hover.is_none()
                && vp_opt.as_ref().is_none_or(|vp| vp.rect.contains(pt))
            {
                let sec = self.secondary_layout(bounds, body_top);
                if sec.off_btn.contains(pt) {
                    next_hover = Some("Lighting.BtnSecondaryOff");
                } else if sec.mode_combo.contains(pt) {
                    next_hover = Some("Lighting.ComboSecondaryMode");
                } else if self.current_secondary_show_brightness()
                    && sec.brightness_track.contains(pt)
                {
                    next_hover = Some("Lighting.SliderSecondaryBrightness");
                } else if sec.speed_track.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.SliderSecondarySpeed");
                } else if sec.direction_combo.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.ComboSecondaryDirection");
                } else if sec.random_colors_row.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.SwitchSecondaryRandomColors");
                } else if sec.sync_leds_row.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.SwitchSyncAllLeds");
                } else if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                    next_hover = Some("Lighting.BtnGradient");
                } else if let Some((origin, width)) = sec.swatch_area()
                    && let Some(index) = (0..=self.visible_custom_swatches().len())
                        .find(|&i| swatch_slot_rect(origin, width, i).contains(pt))
                {
                    if index == self.visible_custom_swatches().len() {
                        self.hovered_add_swatch = true;
                    } else {
                        self.hovered_swatch_index = Some(index);
                    }
                } else if sec.preview_inner.contains(pt) {
                    sec_preview_changed =
                        self.secondary_preview.on_mouse_move(sec.preview_inner, pt);
                } else {
                    sec_preview_changed = self.secondary_preview.on_mouse_leave();
                }
            }
        }

        let next_sb_active = self.gallery_scrollbar_dragging || self.gallery_scrollbar_hovered;
        if prev_sb_active != next_sb_active {
            preysense_ui::controls::ScrollViewState::sync_scrollbar_expand(
                &mut self.popup_motion,
                0x3330,
                next_sb_active,
                Instant::now(),
            );
        }
        let changed = next_hover != self.hovered_id
            || prev_key_hover != self.keyboard_canvas.hovered_cell
            || prev_zone_hover != self.keyboard_canvas.hovered_zone
            || prev_search_hover != self.gallery_search.inner.state.hovered
            || prev_clear_hover != self.gallery_search.clear_hovered
            || prev_sb_hover != self.gallery_scrollbar_hovered
            || prev_anim_sb_hover != self.anim_strip_scrollbar_hovered
            || prev_gal_hover != self.hovered_gallery_index
            || prev_star_hover != self.hovered_gallery_star_index
            || prev_pill_hover != self.hovered_gallery_pill_index
            || prev_sw_hover != self.hovered_swatch_index
            || prev_add_sw_hover != self.hovered_add_swatch
            || sec_preview_changed;
        self.hovered_id = next_hover;
        self.sync_tab_motions(bounds, ctx);
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let (bar, dt_rect_opt, ws_rect_opt, content_top) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_top);

        // Right-click opens Edit as Animation on compatible gallery cards,
        // or removes custom swatches on Lighting / Animations tabs.
        if button == MouseButton::Right {
            if self.editor.device_tab == LightingDeviceTab::Keyboard
                && self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
            {
                let gl = self.gallery_layout(bounds, content_top, ctx);
                if gl.viewport.contains(pt) {
                    let scroll_y = self
                        .gallery_scroll
                        .scroll_y
                        .clamp(0.0, (gl.content_height - gl.viewport.height).max(0.0));
                    let filtered = self.filtered_gallery_indices(ctx.locale);
                    for (vis_idx, &entry_idx) in filtered.iter().enumerate() {
                        let tile = gallery_tile_rect(&gl, vis_idx, scroll_y);
                        if !tile.contains(pt) {
                            continue;
                        }
                        let effect_id = self.gallery_entries[entry_idx].id.clone();
                        if self.can_edit_effect_as_animation(&effect_id) {
                            self.close_all_popups();
                            self.gallery_anim_menu_open = true;
                            self.gallery_anim_menu_effect_id = Some(effect_id);
                            self.gallery_anim_menu_anchor =
                                Some(DipRect::new(pt.x, pt.y, 1.0, 1.0));
                            self.gallery_anim_menu_from_context = true;
                            self.popup_motion
                                .trigger_popup_open(0x3320, true, Instant::now());
                            return true;
                        }
                        let had_menu = self.gallery_anim_menu_open;
                        self.close_all_popups();
                        return had_menu;
                    }
                }
                if self.gallery_anim_menu_open {
                    self.close_all_popups();
                    return true;
                }
                return false;
            }
            let swatch_area = if self.overlay_settings_popup_open {
                let layout = self.lighting_card_layout(bounds, body_top);
                layout
                    .overlay_swatch_origin
                    .filter(|_| !self.overlay_manual_colors_disabled())
                    .map(|o| (o, layout.overlay_swatch_width))
            } else if vp_opt.as_ref().is_some_and(|vp| !vp.rect.contains(pt)) {
                None
            } else {
                match self.editor.workspace_tab {
                    _ if self.editor.device_tab != LightingDeviceTab::Keyboard => {
                        self.secondary_layout(bounds, body_top).swatch_area()
                    }
                    LightingWorkspaceTab::Lighting => {
                        let layout = self.lighting_card_layout(bounds, body_top);
                        layout
                            .swatch_origin
                            .filter(|_| !self.manual_colors_disabled())
                            .map(|o| (o, layout.swatch_width))
                    }
                    LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                        let al = self.animations_layout(bounds, body_top);
                        Some((al.brush_swatch_origin, al.brush_swatch_width))
                    }
                    _ => None,
                }
            };
            if let Some((origin, width)) = swatch_area {
                let offset = self.visible_swatch_offset();
                let vis_len = self.visible_custom_swatches().len();
                for i in 0..vis_len {
                    if swatch_slot_rect(origin, width, i).contains(pt) {
                        return self.remove_custom_swatch(offset + i);
                    }
                }
            }
            return false;
        }

        if button != MouseButton::Left {
            return false;
        }
        self.active_drag = None;

        let hitting_add_swatch = self.is_clicking_add_swatch(pt, bounds, body_top);
        if self.hex_input.focused
            && !self
                .active_hex_rect(bounds, body_top)
                .is_some_and(|r| r.contains(pt))
        {
            if hitting_add_swatch {
                if let Some(color) = Rgba::from_hex(self.hex_input.text()) {
                    if self.editor.device_tab == LightingDeviceTab::Keyboard {
                        self.set_wheel_color(color);
                    } else {
                        self.secondary_wheel.selected = color;
                        self.secondary_wheel.draft = color;
                        self.hex_input.set_text(color.to_rgb_hex());
                    }
                } else {
                    self.hex_input
                        .set_text(self.current_wheel_color().to_rgb_hex());
                }
            } else {
                let _ = self.commit_hex_input();
            }
            self.hex_input.focused = false;
        }
        if self.overlay_hex_input.focused {
            let layout = self.lighting_card_layout(bounds, body_top);
            let hitting_ov_hex = !self.overlay_manual_colors_disabled()
                && layout.overlay_hex_rect.is_some_and(|r| r.contains(pt));
            if !hitting_ov_hex {
                if hitting_add_swatch {
                    if let Some(color) = Rgba::from_hex(self.overlay_hex_input.text()) {
                        self.set_overlay_color(color, false);
                    } else {
                        self.overlay_hex_input
                            .set_text(self.overlay_color.to_rgb_hex());
                    }
                } else {
                    let _ = self.commit_overlay_hex_input();
                }
                self.overlay_hex_input.focused = false;
            }
        }
        if self.anim_rename_index.is_some() {
            let al = self.animations_layout(bounds, body_top);
            if al.doc_combo.contains(pt) {
                self.anim_rename_box.focused = true;
                self.anim_rename_box
                    .handle_pointer_down(al.doc_combo, pt, is_shift_held());
                return true;
            }
            let _ = self.commit_inline_rename_animation();
        }
        if self.anim_hold_box.focused || self.anim_fade_box.focused {
            let al = self.animations_layout(bounds, body_top);
            let same_hold = self.anim_hold_box.focused && al.hold_box.contains(pt);
            let same_fade = self.anim_fade_box.focused && al.fade_box.contains(pt);
            if !same_hold && !same_fade {
                let _ = self.commit_anim_timing_boxes();
                self.anim_hold_box.focused = false;
                self.anim_fade_box.focused = false;
            }
        }

        // 1. Handle open dropdown popups first so clicks layer cleanly above cards.
        if self.effect_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let labels: Vec<String> = self
                .effect_choices()
                .iter()
                .map(|(_, label, _)| label.clone())
                .collect();
            let popup = self.effect_popup(&layout, bounds, &labels);
            if let Some(idx) = popup.hit(pt) {
                self.select_effect_by_index(idx);
            } else {
                self.popup_motion
                    .trigger_popup_open(0x3300, false, Instant::now());
                self.effect_popup_open = false;
                self.effect_popup_scroll_y = 0.0;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.preset_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(pc) = layout.preset_combo {
                let popup = dropdown_popup_rect(pc, STATIC_PRESET_CHOICES.len(), bounds.bottom());
                if popup.contains(pt) {
                    if let Some(idx) = (0..STATIC_PRESET_CHOICES.len())
                        .find(|&i| dropdown_item_rect(popup, i).contains(pt))
                    {
                        self.select_static_preset_by_index(idx);
                    }
                } else {
                    self.popup_motion
                        .trigger_popup_open(0x3302, false, Instant::now());
                    self.preset_popup_open = false;
                }
            } else {
                self.popup_motion
                    .trigger_popup_open(0x3302, false, Instant::now());
                self.preset_popup_open = false;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.gallery_anim_menu_open {
            let menu = self.gallery_anim_menu_layout(bounds);
            if menu.custom_box.contains(pt) {
                self.gallery_anim_custom_ms_box
                    .handle_pointer_down(menu.custom_box, pt, is_shift_held());
                self.active_drag = Some(ActiveDrag::GalleryAnimCustomMs);
                return true;
            }
            if menu.apply_btn.contains(pt) {
                let _ = self.commit_gallery_anim_custom_ms();
                return true;
            }
            if menu.panel.contains(pt) {
                self.gallery_anim_custom_ms_box.focused = false;
                return true;
            }
            self.close_all_popups();
            return true;
        }
        if self.secondary_mode_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            let count = self
                .secondary_mode_options_for(self.editor.device_tab)
                .len();
            let popup = preysense_ui::controls::DropdownPopup::compute(
                sec.mode_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                sec.mode_combo.width.max(200.0),
                count,
                self.secondary_mode_popup_scroll_y,
            );
            if let Some(idx) = popup.hit(pt) {
                let _ = self.select_secondary_mode_by_index(idx);
            } else {
                self.popup_motion
                    .trigger_popup_open(0x3321, false, Instant::now());
                self.secondary_mode_popup_open = false;
                self.secondary_mode_popup_scroll_y = 0.0;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.direction_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(dc) = layout.direction_combo {
                let count = self.keyboard_lighting_directions().len();
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    dc,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    dc.width.max(175.0),
                    count,
                    self.direction_popup_scroll_y,
                );
                if let Some(idx) = popup.hit(pt) {
                    let _ = self.select_keyboard_direction_by_index(idx);
                } else {
                    self.popup_motion
                        .trigger_popup_open(0x3303, false, Instant::now());
                    self.direction_popup_open = false;
                    self.direction_popup_scroll_y = 0.0;
                }
            } else {
                self.popup_motion
                    .trigger_popup_open(0x3303, false, Instant::now());
                self.direction_popup_open = false;
                self.direction_popup_scroll_y = 0.0;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.secondary_direction_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            if let Some(dc) = sec.direction_combo {
                let count = self
                    .secondary_lighting_directions(self.editor.device_tab)
                    .len();
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    dc,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    dc.width.max(175.0),
                    count,
                    self.secondary_direction_popup_scroll_y,
                );
                if let Some(idx) = popup.hit(pt) {
                    let _ = self.select_secondary_direction_by_index(idx);
                } else {
                    self.popup_motion
                        .trigger_popup_open(0x3322, false, Instant::now());
                    self.secondary_direction_popup_open = false;
                    self.secondary_direction_popup_scroll_y = 0.0;
                }
            } else {
                self.popup_motion
                    .trigger_popup_open(0x3322, false, Instant::now());
                self.secondary_direction_popup_open = false;
                self.secondary_direction_popup_scroll_y = 0.0;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.typing_overlay_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(typing_combo) = layout.typing_combo {
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    typing_combo,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    typing_combo.width.max(190.0),
                    self.typing_overlay_choices.len(),
                    self.typing_overlay_popup_scroll_y,
                );
                if let Some(idx) = popup.hit(pt) {
                    self.select_typing_overlay_by_index(idx);
                } else {
                    self.typing_overlay_popup_open = false;
                    self.typing_overlay_popup_scroll_y = 0.0;
                }
            } else {
                self.typing_overlay_popup_open = false;
                self.typing_overlay_popup_scroll_y = 0.0;
            }
            self.hovered_popup_index = None;
            return true;
        }
        if self.overlay_settings_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(pop) = layout.overlay_settings_popup
                && pop.contains(pt)
            {
                if let Some(auto_r) = layout.overlay_auto_row
                    && auto_r.contains(pt)
                {
                    if !self.active_overlay_color_caps().auto_only {
                        self.overlay_auto_color = !self.overlay_auto_color;
                        self.popup_motion.sync_switch(
                            0x4501,
                            self.overlay_auto_color,
                            false,
                            false,
                            None,
                            Instant::now(),
                        );
                        self.overlay_hex_input.focused = false;
                        self.pending_actions
                            .push(HwViewAction::SetTypingOverlayAutoColor(
                                self.overlay_auto_color,
                            ));
                    }
                    return true;
                }
                if !self.overlay_manual_colors_disabled() {
                    if let Some(hr) = layout.overlay_hex_rect
                        && hr.contains(pt)
                    {
                        self.overlay_hex_input
                            .handle_hex_pointer_down(hr, pt, is_shift_held());
                        self.active_drag = Some(ActiveDrag::OverlayHexInput);
                        return true;
                    }
                    if let Some(wr) = layout.overlay_wheel_rect
                        && ColorWheel::hit_test(wr, pt)
                    {
                        self.active_drag = Some(ActiveDrag::OverlayColorWheel);
                        self.overlay_wheel.dragging = true;
                        let picked = self.overlay_wheel.pick_at(wr, pt, false);
                        self.overlay_color = picked;
                        self.overlay_hex_input.set_text(picked.to_rgb_hex());
                        return true;
                    }
                    if let Some(origin) = layout.overlay_swatch_origin {
                        let sw_w = layout.overlay_swatch_width;
                        let visible = self.visible_custom_swatches().to_vec();
                        for (idx, hex) in visible.iter().enumerate() {
                            if swatch_slot_rect(origin, sw_w, idx).contains(pt) {
                                let c = quick_swatch_color(*hex);
                                self.set_overlay_color(c, true);
                                return true;
                            }
                        }
                        if swatch_slot_rect(origin, sw_w, visible.len()).contains(pt) {
                            let _ = self.add_custom_swatch(self.overlay_color);
                            return true;
                        }
                    }
                }
                return true;
            }
            self.overlay_settings_popup_open = false;
            self.overlay_hex_input.focused = false;
            self.hovered_overlay_swatch_index = None;
            self.hovered_overlay_add_swatch = false;
            return true;
        }
        if self.anim_typing_popup_open {
            let al = self.animations_layout(bounds, body_top);
            let popup = preysense_ui::controls::DropdownPopup::compute(
                al.typing_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                al.typing_combo.width,
                self.typing_overlay_choices.len(),
                self.anim_typing_popup_scroll_y,
            );
            let hit = popup.hit(pt);
            self.close_all_popups();
            if let Some(idx) = hit {
                self.set_anim_typing_overlay(idx);
            }
            return true;
        }
        if self.anim_picker_open
            || self.anim_doc_menu_open
            || self.anim_frame_menu_open
            || self.anim_music_popup_open
        {
            let al = self.animations_layout(bounds, body_top);
            let (popup, count) = self.active_anim_popup_rect(&al, bounds, ctx.locale);
            let hit = if popup.contains(pt) {
                (0..count).find(|&i| dropdown_item_rect_for_count(popup, count, i).contains(pt))
            } else {
                None
            };
            let was_picker = self.anim_picker_open;
            let was_doc_menu = self.anim_doc_menu_open;
            let was_frame_menu = self.anim_frame_menu_open;
            let was_music = self.anim_music_popup_open;
            self.close_all_popups();
            if let Some(idx) = hit {
                if was_picker {
                    if self.select_animation_document(idx) {
                        self.editor.playing = true;
                        self.anim_playhead_frame = Some(0);
                        self.anim_playback_elapsed_ms = 0.0;
                        self.last_anim_now_ms = None;
                    }
                } else if was_doc_menu {
                    match idx {
                        0 if !self.animation_documents.is_empty() => {
                            self.begin_inline_rename_animation();
                        }
                        1 if !self.editor.frames.is_empty() => {
                            let base_name = format!("{} Copy", self.active_animation_name());
                            let mut clone_name = base_name.clone();
                            let mut suffix = 2u32;
                            while self
                                .animation_documents
                                .iter()
                                .any(|d| d.name.eq_ignore_ascii_case(&clone_name))
                            {
                                clone_name = format!("{base_name} {suffix}");
                                suffix += 1;
                            }
                            let frames = self.editor.frames.clone();
                            self.animation_documents.push(AnimationDocumentEntry {
                                name: clone_name,
                                frames,
                                music_sync_index: self.anim_music_sync_index,
                                typing_overlay_index: self.anim_typing_overlay_index,
                            });
                            self.selected_animation_index = self.animation_documents.len() - 1;
                            self.editor.clear_history();
                            self.emit_commit_animation(self.editor.playing);
                        }
                        2 => self.import_animation_document(),
                        3 if !self.editor.frames.is_empty() => self.export_active_animation(),
                        4 if !self.editor.frames.is_empty() => {
                            let deleted_name = if !self.animation_documents.is_empty() {
                                Some(
                                    self.animation_documents
                                        .remove(self.selected_animation_index)
                                        .name,
                                )
                            } else {
                                None
                            };
                            if let Some(name) = deleted_name {
                                self.pending_actions
                                    .push(HwViewAction::DeleteAnimation(name));
                            }
                            self.editor.clear_history();
                            if self.animation_documents.is_empty() {
                                self.editor.frames.clear();
                                self.editor.selected_frame = 0;
                                self.editor.playing = false;
                                self.anim_playhead_frame = None;
                                self.sync_selected_frame_to_canvas_and_boxes();
                                self.sync_canvas_interactivity();
                                self.emit_commit_animation(false);
                            } else {
                                let next = self
                                    .selected_animation_index
                                    .min(self.animation_documents.len() - 1);
                                let _ = self.select_animation_document(next);
                            }
                        }
                        _ => {}
                    }
                } else if was_frame_menu {
                    match idx {
                        0 => {
                            let _ = self.duplicate_frame_shifted(ShiftDirection::Left);
                        }
                        1 => {
                            let _ = self.duplicate_frame_shifted(ShiftDirection::Right);
                        }
                        2 => {
                            let _ = self.duplicate_frame_shifted(ShiftDirection::Up);
                        }
                        3 => {
                            let _ = self.duplicate_frame_shifted(ShiftDirection::Down);
                        }
                        4 => {
                            let _ = self.apply_selected_times_to_all();
                        }
                        _ => {}
                    }
                } else if was_music {
                    self.set_anim_music_sync(idx);
                }
            }
            return true;
        }

        // 2. Title-bar Settings gear button.
        if settings_gear_hit_rect(bar).contains(pt) {
            self.open_lighting_settings();
            return true;
        }

        // 3. Primary device tabs (only shown when multiple devices are discovered).
        if let Some(dt_rect) = dt_rect_opt {
            let dev_tabs = SegmentedTabs::lighting_device_tabs(
                self.available_devices
                    .iter()
                    .map(|_| String::new())
                    .collect(),
            );
            for (rect, &tab) in dev_tabs
                .segment_rects(dt_rect)
                .into_iter()
                .zip(self.available_devices.iter())
            {
                if rect.contains(pt) {
                    self.select_device_tab(tab);
                    self.sync_tab_motions(bounds, ctx);
                    return true;
                }
            }
        }

        // 4. Secondary device panel.
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            if vp_opt.as_ref().is_some_and(|vp| !vp.rect.contains(pt)) {
                return false;
            }
            let sec = self.secondary_layout(bounds, body_top);
            if let Some((origin, width)) = sec.swatch_area() {
                let hex_r = swatch_hex_rect(origin, width);
                if hex_r.contains(pt) {
                    self.hex_input
                        .handle_hex_pointer_down(hex_r, pt, is_shift_held());
                    self.active_drag = Some(ActiveDrag::HexInput);
                    return true;
                }
                if self.click_saved_swatch(origin, width, pt) {
                    return true;
                }
            }
            if let Some(wr) = sec.wheel
                && ColorWheel::hit_test(wr, pt)
            {
                self.active_drag = Some(ActiveDrag::SecondaryWheel);
                self.secondary_wheel.dragging = true;
                self.pick_secondary_color(wr, pt, false);
                return true;
            }
            if sec.mode_combo.contains(pt) {
                self.close_all_popups();
                self.secondary_mode_popup_open = true;
                self.secondary_mode_popup_scroll_y = 0.0;
                self.popup_motion
                    .trigger_popup_open(0x3321, true, Instant::now());
                return true;
            }
            if self.current_secondary_show_brightness() && sec.brightness_track.contains(pt) {
                self.active_drag = Some(ActiveDrag::SecondaryBrightness);
                self.drag_secondary_brightness_to(sec.brightness_track, pt.x, Instant::now());
                return true;
            }
            if let Some(st) = sec.speed_track
                && st.contains(pt)
            {
                self.active_drag = Some(ActiveDrag::SecondarySpeed);
                self.drag_secondary_speed_to(st, pt.x, Instant::now());
                return true;
            }
            if let Some(dc) = sec.direction_combo
                && dc.contains(pt)
            {
                self.close_all_popups();
                self.secondary_direction_popup_open = true;
                self.secondary_direction_popup_scroll_y = 0.0;
                self.popup_motion
                    .trigger_popup_open(0x3322, true, Instant::now());
                return true;
            }
            if sec.random_colors_row.is_some_and(|r| r.contains(pt)) {
                let cur = Self::secondary_device_index(self.editor.device_tab)
                    .is_some_and(|idx| self.secondary_devices[idx].random_colors);
                self.set_secondary_random_colors(!cur);
                return true;
            }
            if sec.off_btn.contains(pt) {
                self.pressed_id = Some("Lighting.BtnSecondaryOff");
                let next = !self.is_current_device_off();
                self.set_device_off(next);
                return true;
            }
            if sec.sync_leds_row.is_some_and(|r| r.contains(pt)) {
                self.set_sync_all_bar_leds(!self.sync_all_bar_leds);
                self.popup_motion.sync_switch(
                    0x4502,
                    self.sync_all_bar_leds,
                    false,
                    false,
                    None,
                    Instant::now(),
                );
                return true;
            }
            if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                self.pressed_id = Some("Lighting.BtnGradient");
                return true;
            }
            if sec.preview_inner.contains(pt)
                && let Some(index) = self
                    .secondary_preview
                    .on_mouse_down(sec.preview_inner, pt)
            {
                self.select_bar_led(index);
                return true;
            }
            return false;
        }

        // 5. Keyboard workspace tabs.
        if let Some(ws_rect) = ws_rect_opt {
            let show_anim = self.supports_animations();
            let ws_targets: &[LightingWorkspaceTab] = if show_anim {
                &[
                    LightingWorkspaceTab::Lighting,
                    LightingWorkspaceTab::EffectGallery,
                    LightingWorkspaceTab::Animations,
                ]
            } else {
                &[
                    LightingWorkspaceTab::Lighting,
                    LightingWorkspaceTab::EffectGallery,
                ]
            };
            if let Some(idx) = SegmentedTabs::segment_at(ws_rect, ws_targets.len(), 0.0, pt) {
                self.select_workspace_tab(ws_targets[idx]);
                self.sync_tab_motions(bounds, ctx);
                return true;
            }
        }

        // 6. Active workspace tab contents.
        if vp_opt.as_ref().is_some_and(|vp| !vp.rect.contains(pt)) {
            return false;
        }
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting => {
                let layout = self.lighting_card_layout(bounds, body_top);
                if self.show_paint_tools() {
                    if layout.paint_btn.contains(pt) {
                        self.pressed_id = Some("Lighting.BtnPaint");
                        self.set_tool(LightingTool::Paint);
                        return true;
                    }
                    if layout.erase_btn.contains(pt) {
                        self.pressed_id = Some("Lighting.BtnErase");
                        self.set_tool(LightingTool::Erase);
                        return true;
                    }
                    if layout.canvas_rect.contains(pt) {
                        self.active_drag = Some(ActiveDrag::KeyboardCanvas);
                        self.handle_canvas_pointer_down(layout.canvas_rect, pt, is_shift_held());
                        return true;
                    }
                }
                if layout.effect_combo.contains(pt) {
                    self.close_all_popups();
                    self.effect_popup_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3300, true, Instant::now());
                    return true;
                }
                if let Some(pc) = layout.preset_combo
                    && pc.contains(pt)
                {
                    self.close_all_popups();
                    self.preset_popup_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3302, true, Instant::now());
                    return true;
                }
                if layout.brightness_track.contains(pt) {
                    self.active_drag = Some(ActiveDrag::KeyboardBrightness);
                    self.drag_keyboard_brightness_to(layout.brightness_track, pt.x, Instant::now());
                    return true;
                }
                if let Some(dc) = layout.direction_combo
                    && dc.contains(pt)
                {
                    self.close_all_popups();
                    self.direction_popup_open = true;
                    self.direction_popup_scroll_y = 0.0;
                    self.popup_motion
                        .trigger_popup_open(0x3303, true, Instant::now());
                    return true;
                }
                if let Some(st) = layout.speed_track
                    && st.contains(pt)
                {
                    self.active_drag = Some(ActiveDrag::Speed);
                    self.speed_slider.drag_to_x(st, pt.x, Instant::now());
                    return true;
                }
                if let Some(typing_combo) = layout.typing_combo
                    && typing_combo.contains(pt)
                {
                    self.close_all_popups();
                    self.typing_overlay_popup_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3301, true, Instant::now());
                    return true;
                }
                if let Some(gear) = layout.overlay_settings_btn
                    && gear.contains(pt)
                    && self.show_overlay_settings_button()
                {
                    let was_open = self.overlay_settings_popup_open;
                    self.close_all_popups();
                    self.overlay_settings_popup_open = !was_open;
                    return true;
                }
                if let Some(auto_r) = layout.auto_color_row
                    && auto_r.contains(pt)
                {
                    if !self.effect_color_caps().auto_only {
                        self.auto_color = !self.auto_color;
                        self.popup_motion.sync_switch(
                            0x4500,
                            self.auto_color,
                            false,
                            false,
                            None,
                            Instant::now(),
                        );
                        self.hex_input.focused = false;
                        self.hovered_swatch_index = None;
                        self.hovered_add_swatch = false;
                        self.pending_actions
                            .push(HwViewAction::SetLightingAutoColor {
                                device: LightingTargetDevice::Keyboard,
                                enabled: self.auto_color,
                            });
                    }
                    return true;
                }
                if self.manual_colors_disabled()
                    && layout.right_card.is_some_and(|r| r.contains(pt))
                {
                    return false;
                }
                for (slot_idx, slot_rect_opt) in layout.effect_slot_rects.iter().enumerate() {
                    if let Some(sr) = *slot_rect_opt
                        && sr.contains(pt)
                    {
                        self.active_color_slot = slot_idx;
                        self.set_wheel_color(self.effect_color_slots[slot_idx]);
                        return true;
                    }
                }
                if let Some(demo_rect) = layout.demo_beat_btn
                    && demo_rect.contains(pt)
                {
                    self.pressed_id = Some("Lighting.BtnDemoAudio");
                    self.demo_beat_enabled = !self.demo_beat_enabled;
                    self.pending_actions
                        .push(HwViewAction::SetDemoBeat(self.demo_beat_enabled));
                    return true;
                }
                if layout.off_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.BtnKeyboardOff");
                    self.set_device_off(!self.keyboard_off);
                    return true;
                }
                if let Some(hr) = layout.hex_rect
                    && hr.contains(pt)
                {
                    self.hex_input
                        .handle_hex_pointer_down(hr, pt, is_shift_held());
                    self.active_drag = Some(ActiveDrag::HexInput);
                    return true;
                }
                if let Some(wr) = layout.wheel_rect
                    && ColorWheel::hit_test(wr, pt)
                {
                    self.active_drag = Some(ActiveDrag::ColorWheel);
                    self.color_wheel.dragging = true;
                    let picked = self.color_wheel.pick_at(wr, pt, false);
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                if let Some(origin) = layout.swatch_origin
                    && self.click_saved_swatch(origin, layout.swatch_width, pt)
                {
                    return true;
                }
            }
            LightingWorkspaceTab::EffectGallery => {
                let gl = self.gallery_layout(bounds, content_top, ctx);
                if gl.search_rect.contains(pt) {
                    if self
                        .gallery_search
                        .handle_pointer_down(gl.search_rect, pt, is_shift_held())
                    {
                        self.reset_gallery_scroll_to_top();
                    } else {
                        self.active_drag = Some(ActiveDrag::GallerySearch);
                    }
                    return true;
                }
                let was_focused = self.gallery_search.inner.focused;
                self.gallery_search.inner.focused = false;

                if gl.customize_rect.contains(pt) {
                    if self.can_edit_selected_as_animation() {
                        self.pressed_id = Some("Lighting.BtnCustomize");
                        self.close_all_popups();
                        self.gallery_anim_menu_open = true;
                        self.gallery_anim_menu_effect_id = Some(self.selected_effect_id.clone());
                        self.gallery_anim_menu_anchor = Some(gl.customize_rect);
                        self.gallery_anim_menu_from_context = false;
                        self.popup_motion
                            .trigger_popup_open(0x3320, true, Instant::now());
                        return true;
                    }
                    return false;
                }
                for &(pill_idx, rect) in &gl.pills {
                    if rect.contains(pt) {
                        if let Some(pill) = self.gallery_categories.get(pill_idx) {
                            let id = pill.id.clone();
                            self.select_gallery_category(&id);
                        }
                        return true;
                    }
                }
                if gl.scrollbar_track.contains(pt) && gl.content_height > gl.viewport.height + 0.5 {
                    self.gallery_scroll.viewport_height = gl.viewport.height;
                    self.gallery_scroll.content_height = gl.content_height;
                    self.gallery_scroll.scroll_by(0.0);
                    if let Some(thumb) = self.gallery_scroll.thumb_rect(gl.scrollbar_track)
                        && thumb.contains(pt)
                    {
                        self.gallery_scrollbar_drag_offset = pt.y - thumb.center_y();
                    } else {
                        self.gallery_scrollbar_drag_offset = 0.0;
                        let _ = self
                            .gallery_scroll
                            .scroll_to_pointer_y(gl.scrollbar_track, pt.y);
                    }
                    self.active_drag = Some(ActiveDrag::GalleryScrollbar);
                    self.gallery_scrollbar_dragging = true;
                    return true;
                }
                if gl.viewport.contains(pt) {
                    let scroll_y = self
                        .gallery_scroll
                        .scroll_y
                        .clamp(0.0, (gl.content_height - gl.viewport.height).max(0.0));
                    let filtered = self.filtered_gallery_indices(ctx.locale);
                    for (vis_idx, &entry_idx) in filtered.iter().enumerate() {
                        let tile = gallery_tile_rect(&gl, vis_idx, scroll_y);
                        if !tile.contains(pt) {
                            continue;
                        }
                        let effect_id = self.gallery_entries[entry_idx].id.clone();
                        if gallery_star_rect(tile).contains(pt) {
                            self.toggle_gallery_favorite(&effect_id);
                            return true;
                        }
                        let action_effect_id = if self.keyboard_canvas.zone_count > 0 {
                            self.resolve_zone_gallery_hw_id(&effect_id)
                                .unwrap_or_else(|| effect_id.clone())
                        } else {
                            effect_id.clone()
                        };
                        self.selected_effect_id = action_effect_id.clone();
                        self.active_effect = self.effect_kind_for_id(&action_effect_id);
                        self.sync_canvas_interactivity();
                        self.pending_actions
                            .push(HwViewAction::SelectLightingEffect {
                                device: LightingTargetDevice::Keyboard,
                                effect_id: action_effect_id,
                            });
                        return true;
                    }
                }
                return was_focused;
            }
            LightingWorkspaceTab::Animations => {
                let al = self.animations_layout(bounds, body_top);
                if al.doc_combo.contains(pt) {
                    self.close_all_popups();
                    self.anim_picker_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3310, true, Instant::now());
                    return true;
                }
                if al.doc_new_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimNew");
                    self.close_all_popups();
                    self.create_new_animation_document();
                    return true;
                }
                if al.doc_menu_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimMenu");
                    self.close_all_popups();
                    self.anim_doc_menu_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3312, true, Instant::now());
                    return true;
                }
                if self.editor.frames.is_empty() {
                    if al.empty_new_btn.contains(pt) {
                        self.pressed_id = Some("Lighting.AnimEmptyNew");
                        self.add_animation_frame();
                        return true;
                    }
                    if al.empty_import_btn.contains(pt) {
                        self.pressed_id = Some("Lighting.AnimEmptyImport");
                        self.import_animation_document();
                        return true;
                    }
                    return false;
                }

                // Populated Animations editor interactions.
                if al.paint_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimBrushTool");
                    self.set_tool(LightingTool::Paint);
                    return true;
                }
                if al.erase_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimEraseTool");
                    self.set_tool(LightingTool::Erase);
                    return true;
                }
                if al.undo_btn.contains(pt) {
                    if self.can_undo_animation() {
                        self.pressed_id = Some("Lighting.AnimUndo");
                    }
                    return self.undo_animation();
                }
                if al.redo_btn.contains(pt) {
                    if self.can_redo_animation() {
                        self.pressed_id = Some("Lighting.AnimRedo");
                    }
                    return self.redo_animation();
                }
                if al.play_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimPlay");
                    self.editor.playing = !self.editor.playing;
                    if self.editor.playing {
                        self.anim_playback_elapsed_ms = 0.0;
                        self.anim_playhead_frame = Some(0);
                        self.last_anim_now_ms = None;
                    } else {
                        self.anim_playhead_frame = None;
                        self.sync_selected_frame_to_canvas_and_boxes();
                    }
                    self.emit_commit_animation(self.editor.playing);
                    return true;
                }
                if al.canvas_rect.contains(pt) {
                    if self.editor.playing {
                        self.editor.playing = false;
                        self.anim_playhead_frame = None;
                        self.sync_selected_frame_to_canvas_and_boxes();
                    }
                    self.anim_canvas_undo_pushed = false;
                    self.active_drag = Some(ActiveDrag::KeyboardCanvas);
                    self.handle_canvas_pointer_down(al.canvas_rect, pt, is_shift_held());
                    if self.anim_canvas_undo_pushed {
                        self.sync_canvas_to_selected_frame();
                    }
                    return true;
                }
                if al.strip_max_scroll > 0.5
                    && Self::anim_strip_scrollbar_hit_rect(&al).contains(pt)
                {
                    if let Some(thumb) = self.anim_strip_thumb_rect(&al)
                        && thumb.contains(pt)
                    {
                        self.anim_strip_scrollbar_drag_offset = pt.x - thumb.center_x();
                    } else {
                        self.anim_strip_scrollbar_drag_offset = 0.0;
                        let _ = self.scroll_anim_strip_to_pointer_x(&al, pt.x);
                    }
                    self.active_drag = Some(ActiveDrag::AnimStripScrollbar);
                    self.anim_strip_scrollbar_dragging = true;
                    return true;
                }
                if al.strip_viewport.contains(pt) {
                    for (i, &tr) in al.thumb_rects.iter().enumerate() {
                        if tr.contains(pt) {
                            self.editor.playing = false;
                            self.anim_playhead_frame = None;
                            self.select_animation_frame(i);
                            self.ensure_selected_frame_visible();
                            return true;
                        }
                    }
                }
                if al.strip_new_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimNewFrame");
                    self.add_animation_frame();
                    self.ensure_selected_frame_visible();
                    return true;
                }
                if al.strip_copy_btn.contains(pt) {
                    if let Some(cur) = self.editor.frames.get(self.editor.selected_frame) {
                        self.pressed_id = Some("Lighting.AnimDupFrame");
                        self.anim_copied_frame = Some(cur.clone());
                        return true;
                    }
                    return false;
                }
                if al.strip_paste_btn.contains(pt) {
                    if let Some(copied) = self.anim_copied_frame.clone() {
                        self.pressed_id = Some("Lighting.AnimPasteFrame");
                        self.editor.insert_frame_after_selected(copied);
                        self.sync_active_document_from_editor();
                        self.sync_selected_frame_to_canvas_and_boxes();
                        self.ensure_selected_frame_visible();
                        self.emit_commit_animation(self.editor.playing);
                        return true;
                    }
                    return false;
                }
                if al.strip_del_btn.contains(pt) {
                    if !self.editor.frames.is_empty() {
                        self.pressed_id = Some("Lighting.AnimDelFrame");
                        self.editor.delete_selected_frame();
                        self.sync_active_document_from_editor();
                        self.sync_selected_frame_to_canvas_and_boxes();
                        self.ensure_selected_frame_visible();
                        self.emit_commit_animation(self.editor.playing);
                        return true;
                    }
                    return false;
                }
                if al.strip_earlier_btn.contains(pt) {
                    let moved = self.move_selected_frame_earlier();
                    if moved {
                        self.pressed_id = Some("Lighting.AnimMoveEarlier");
                        self.ensure_selected_frame_visible();
                    }
                    return moved;
                }
                if al.strip_later_btn.contains(pt) {
                    let moved = self.move_selected_frame_later();
                    if moved {
                        self.pressed_id = Some("Lighting.AnimMoveLater");
                        self.ensure_selected_frame_visible();
                    }
                    return moved;
                }
                if al.strip_menu_btn.contains(pt) {
                    self.pressed_id = Some("Lighting.AnimFrameMenu");
                    self.close_all_popups();
                    self.anim_frame_menu_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3313, true, Instant::now());
                    return true;
                }
                if al.hold_box.contains(pt) {
                    self.anim_fade_box.focused = false;
                    self.anim_hold_box
                        .handle_pointer_down(al.hold_box, pt, is_shift_held());
                    self.active_drag = Some(ActiveDrag::AnimHoldBox);
                    return true;
                }
                if al.fade_box.contains(pt) {
                    self.anim_hold_box.focused = false;
                    self.anim_fade_box
                        .handle_pointer_down(al.fade_box, pt, is_shift_held());
                    self.active_drag = Some(ActiveDrag::AnimFadeBox);
                    return true;
                }
                if al.music_combo.contains(pt) {
                    self.close_all_popups();
                    self.anim_music_popup_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3314, true, Instant::now());
                    return true;
                }
                if al.typing_combo.contains(pt) {
                    self.close_all_popups();
                    self.anim_typing_popup_open = true;
                    self.popup_motion
                        .trigger_popup_open(0x3315, true, Instant::now());
                    return true;
                }
                if al.brush_hex.contains(pt) {
                    self.hex_input
                        .handle_hex_pointer_down(al.brush_hex, pt, is_shift_held());
                    self.active_drag = Some(ActiveDrag::HexInput);
                    return true;
                }
                if ColorWheel::hit_test(al.brush_wheel, pt) {
                    self.active_drag = Some(ActiveDrag::AnimColorWheel);
                    self.color_wheel.dragging = true;
                    let picked = self.color_wheel.pick_at(al.brush_wheel, pt, false);
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                let visible = self.visible_custom_swatches().to_vec();
                for (idx, hex) in visible.iter().enumerate() {
                    if swatch_slot_rect(al.brush_swatch_origin, al.brush_swatch_width, idx)
                        .contains(pt)
                    {
                        let c = quick_swatch_color(*hex);
                        self.set_wheel_color(c);
                        return true;
                    }
                }
                if swatch_slot_rect(al.brush_swatch_origin, al.brush_swatch_width, visible.len())
                    .contains(pt)
                {
                    let c = self.color_wheel.selected;
                    let _ = self.add_custom_swatch(c);
                    return true;
                }
                if al.brush_bri_track.contains(pt) {
                    self.active_drag = Some(ActiveDrag::AnimBrightness);
                    self.drag_keyboard_brightness_to(al.brush_bri_track, pt.x, Instant::now());
                    return true;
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
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let (_, body_top) = self.body_top_y(bounds, content_top);

        if let Some(drag) = self.active_drag.take() {
            match drag {
                ActiveDrag::KeyboardCanvas => {
                    let _ = self.keyboard_canvas.end_drag();
                    if self.editor.workspace_tab == LightingWorkspaceTab::Animations {
                        let modified = std::mem::take(&mut self.anim_canvas_undo_pushed);
                        if modified {
                            self.sync_canvas_to_selected_frame();
                            self.emit_commit_animation(self.editor.playing);
                        }
                    }
                    return true;
                }
                ActiveDrag::ColorWheel => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(wr) = layout.wheel_rect.filter(|_| !self.manual_colors_disabled()) {
                        let picked = self.color_wheel.pick_at(wr, pt, true);
                        self.hex_input.set_text(picked.to_rgb_hex());
                        self.apply_color_to_selection(picked, true, true);
                    } else {
                        self.color_wheel.dragging = false;
                        self.set_wheel_color(self.color_wheel.selected);
                    }
                    return true;
                }
                ActiveDrag::OverlayColorWheel => {
                    let layout = self.lighting_card_layout(bounds, body_top);
                    if let Some(wr) = layout
                        .overlay_wheel_rect
                        .filter(|_| !self.overlay_manual_colors_disabled())
                    {
                        let picked = self.overlay_wheel.pick_at(wr, pt, true);
                        self.set_overlay_color(picked, true);
                    } else {
                        self.overlay_wheel.dragging = false;
                        self.set_overlay_color(self.overlay_color, false);
                    }
                    return true;
                }
                ActiveDrag::AnimColorWheel => {
                    let al = self.animations_layout(bounds, body_top);
                    let picked = self.color_wheel.pick_at(al.brush_wheel, pt, true);
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                ActiveDrag::HexInput
                | ActiveDrag::OverlayHexInput
                | ActiveDrag::AnimHoldBox
                | ActiveDrag::AnimFadeBox
                | ActiveDrag::GallerySearch
                | ActiveDrag::GalleryAnimCustomMs => {
                    return true;
                }
                ActiveDrag::KeyboardBrightness | ActiveDrag::AnimBrightness => {
                    let _ = self.release_keyboard_brightness_slider();
                    return true;
                }
                ActiveDrag::Speed => {
                    if let Some(val) = self.speed_slider.end_drag() {
                        self.pending_actions.push(HwViewAction::SetLightingSpeed {
                            device: LightingTargetDevice::Keyboard,
                            speed: speed_level_to_percent(val) as u8,
                        });
                    }
                    return true;
                }
                ActiveDrag::SecondaryWheel => {
                    if let Some(wr) = self.secondary_layout(bounds, body_top).wheel {
                        self.pick_secondary_color(wr, pt, true);
                    }
                    return true;
                }
                ActiveDrag::SecondaryBrightness => {
                    if let Some(val) = self.secondary_brightness_slider.end_drag() {
                        let snapped = snap_lighting_brightness_percent(val.round() as u8);
                        self.secondary_brightness_internal = snapped;
                        if let Some(idx) = Self::secondary_device_index(self.editor.device_tab) {
                            self.secondary_devices[idx].brightness = snapped;
                        }
                        self.secondary_preview.brightness = i32::from(snapped);
                        self.secondary_preview.invalidate_cached_frame();
                        self.pending_actions
                            .push(HwViewAction::SetLightingBrightness {
                                device: to_lighting_target(self.editor.device_tab),
                                percent: snapped,
                            });
                    }
                    return true;
                }
                ActiveDrag::SecondarySpeed => {
                    if let Some(val) = self.secondary_speed_slider.end_drag() {
                        let tab = self.editor.device_tab;
                        let (min, max) = self.secondary_speed_bounds(tab);
                        let speed = secondary_speed_to_percent(val, min, max);
                        let mult = secondary_speed_preview_multiplier(speed);
                        if let Some(idx) = Self::secondary_device_index(tab) {
                            self.secondary_devices[idx].speed_level = val;
                            self.secondary_devices[idx].speed_percent = speed;
                            self.secondary_devices[idx].speed = mult;
                        }
                        self.secondary_preview.speed = mult;
                        self.secondary_preview.invalidate_cached_frame();
                        self.pending_actions.push(HwViewAction::SetLightingSpeed {
                            device: to_lighting_target(tab),
                            speed,
                        });
                    }
                    return true;
                }
                ActiveDrag::GalleryScrollbar => {
                    self.gallery_scrollbar_dragging = false;
                    self.gallery_scrollbar_drag_offset = 0.0;
                    return true;
                }
                ActiveDrag::AnimStripScrollbar => {
                    self.anim_strip_scrollbar_dragging = false;
                    self.anim_strip_scrollbar_drag_offset = 0.0;
                    return true;
                }
            }
        }

        let Some(pressed) = self.pressed_id.take() else {
            return false;
        };
        match pressed {
            "Lighting.BtnGradient" => {
                let sec = self.secondary_layout(bounds, body_top);
                if sec.gradient_btn.is_some_and(|r| r.contains(pt)) {
                    self.sync_all_bar_leds = false;
                    self.secondary_preview.sync_all_leds = false;
                    self.secondary_preview.invalidate_cached_frame();
                    self.pending_actions
                        .push(HwViewAction::FillLightBarGradient);
                }
                true
            }
            _ => true,
        }
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta_notches: f32,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let (_, _, _, content_top) = self.nav_geometry(bounds);
        let (vp_opt, body_top) = self.body_top_y(bounds, content_top);
        if self.effect_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            let labels: Vec<String> = self
                .effect_choices()
                .iter()
                .map(|(_, label, _)| label.clone())
                .collect();
            let popup = self.effect_popup(&layout, bounds, &labels);
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                let next = (self.effect_popup_scroll_y - delta_notches * popup.item_height * 2.0)
                    .clamp(0.0, popup.max_scroll());
                let changed = (next - self.effect_popup_scroll_y).abs() > 0.1;
                self.effect_popup_scroll_y = next;
                return changed;
            }
            return false;
        }
        if self.typing_overlay_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(typing_combo) = layout.typing_combo {
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    typing_combo,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    typing_combo.width.max(190.0),
                    self.typing_overlay_choices.len(),
                    self.typing_overlay_popup_scroll_y,
                );
                if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                    let next = (self.typing_overlay_popup_scroll_y
                        - delta_notches * popup.item_height * 2.0)
                        .clamp(0.0, popup.max_scroll());
                    let changed = (next - self.typing_overlay_popup_scroll_y).abs() > 0.1;
                    self.typing_overlay_popup_scroll_y = next;
                    return changed;
                }
            }
            return false;
        }
        if self.anim_typing_popup_open {
            let al = self.animations_layout(bounds, body_top);
            let popup = preysense_ui::controls::DropdownPopup::compute(
                al.typing_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                al.typing_combo.width,
                self.typing_overlay_choices.len(),
                self.anim_typing_popup_scroll_y,
            );
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                let next = (self.anim_typing_popup_scroll_y
                    - delta_notches * popup.item_height * 2.0)
                    .clamp(0.0, popup.max_scroll());
                let changed = (next - self.anim_typing_popup_scroll_y).abs() > 0.1;
                self.anim_typing_popup_scroll_y = next;
                return changed;
            }
            return false;
        }
        if self.secondary_mode_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            let count = self
                .secondary_mode_options_for(self.editor.device_tab)
                .len();
            let popup = preysense_ui::controls::DropdownPopup::compute(
                sec.mode_combo,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                sec.mode_combo.width.max(200.0),
                count,
                self.secondary_mode_popup_scroll_y,
            );
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                let next = (self.secondary_mode_popup_scroll_y
                    - delta_notches * popup.item_height * 2.0)
                    .clamp(0.0, popup.max_scroll());
                let changed = (next - self.secondary_mode_popup_scroll_y).abs() > 0.1;
                self.secondary_mode_popup_scroll_y = next;
                return changed;
            }
            return false;
        }
        if self.direction_popup_open {
            let layout = self.lighting_card_layout(bounds, body_top);
            if let Some(dc) = layout.direction_combo {
                let count = self.keyboard_lighting_directions().len();
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    dc,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    dc.width.max(175.0),
                    count,
                    self.direction_popup_scroll_y,
                );
                if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                    let next = (self.direction_popup_scroll_y
                        - delta_notches * popup.item_height * 2.0)
                        .clamp(0.0, popup.max_scroll());
                    let changed = (next - self.direction_popup_scroll_y).abs() > 0.1;
                    self.direction_popup_scroll_y = next;
                    return changed;
                }
            }
            return false;
        }
        if self.secondary_direction_popup_open {
            let sec = self.secondary_layout(bounds, body_top);
            if let Some(dc) = sec.direction_combo {
                let count = self
                    .secondary_lighting_directions(self.editor.device_tab)
                    .len();
                let popup = preysense_ui::controls::DropdownPopup::compute(
                    dc,
                    bounds,
                    SpacingTokens::TITLE_BAR_HEIGHT,
                    dc.width.max(175.0),
                    count,
                    self.secondary_direction_popup_scroll_y,
                );
                if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                    let next = (self.secondary_direction_popup_scroll_y
                        - delta_notches * popup.item_height * 2.0)
                        .clamp(0.0, popup.max_scroll());
                    let changed = (next - self.secondary_direction_popup_scroll_y).abs() > 0.1;
                    self.secondary_direction_popup_scroll_y = next;
                    return changed;
                }
            }
            return false;
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::Animations
            && !self.editor.frames.is_empty()
        {
            let al = self.animations_layout(bounds, body_top);
            if al.strip_card.contains(pt) && al.strip_max_scroll > 0.5 {
                let next = (self.anim_timeline_scroll_x - delta_notches * 94.0)
                    .clamp(0.0, al.strip_max_scroll);
                let changed = (next - self.anim_timeline_scroll_x).abs() > 0.1;
                self.anim_timeline_scroll_x = next;
                return changed;
            }
            if let Some(vp) = vp_opt {
                return vp.wheel(pt, delta_notches, &mut self.body_scroll_y);
            }
            return false;
        }
        if let Some(vp) = vp_opt {
            return vp.wheel(pt, delta_notches, &mut self.body_scroll_y);
        }
        let gl = self.gallery_layout(bounds, content_top, ctx);
        if !gl.viewport.contains(pt) && !gl.card.contains(pt) {
            return false;
        }
        self.gallery_scroll.viewport_height = gl.viewport.height;
        self.gallery_scroll.content_height = gl.content_height;
        let before = self.gallery_scroll.scroll_y;
        self.gallery_scroll
            .scroll_by(-delta_notches * GALLERY_WHEEL_STEP_DIP);
        (self.gallery_scroll.scroll_y - before).abs() > 0.01
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        let ctrl = is_ctrl_held();
        let shift = is_shift_held();
        if vk == 0x1B && self.has_open_popup() {
            self.close_all_popups();
            return true;
        }
        if self.overlay_hex_input.focused {
            return match vk {
                0x0D => {
                    let _ = self.commit_overlay_hex_input();
                    self.overlay_hex_input.focused = false;
                    true
                }
                _ => self.overlay_hex_input.handle_hex_key_down(vk, ctrl, shift),
            };
        }
        if self.gallery_anim_menu_open && self.gallery_anim_custom_ms_box.focused {
            return match vk {
                0x0D => {
                    let _ = self.commit_gallery_anim_custom_ms();
                    true
                }
                _ => self
                    .gallery_anim_custom_ms_box
                    .handle_key_down(vk, ctrl, shift),
            };
        }
        if self.hex_input.focused {
            return match vk {
                0x0D => {
                    let _ = self.commit_hex_input();
                    self.hex_input.focused = false;
                    true
                }
                _ => self.hex_input.handle_hex_key_down(vk, ctrl, shift),
            };
        }
        if self.anim_rename_index.is_some() && self.anim_rename_box.focused {
            return match vk {
                0x0D => {
                    let _ = self.commit_inline_rename_animation();
                    true
                }
                _ => self.anim_rename_box.handle_key_down(vk, ctrl, shift),
            };
        }
        if self.anim_rename_index.is_some() && vk == 0x1b {
            self.anim_rename_index = None;
            self.anim_rename_box.focused = false;
            return true;
        }
        if self.anim_hold_box.focused || self.anim_fade_box.focused {
            return match vk {
                0x0D => {
                    let _ = self.commit_anim_timing_boxes();
                    self.anim_hold_box.focused = false;
                    self.anim_fade_box.focused = false;
                    true
                }
                _ => {
                    let bx = if self.anim_hold_box.focused {
                        &mut self.anim_hold_box
                    } else {
                        &mut self.anim_fade_box
                    };
                    bx.handle_key_down(vk, ctrl, shift)
                }
            };
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
        {
            if ctrl && vk == 0x46 {
                self.focus_gallery_search();
                return true;
            }
            if self.gallery_search.inner.focused {
                if vk == 0x08 && ctrl {
                    self.gallery_search.inner.clear();
                    self.reset_gallery_scroll_to_top();
                    return true;
                }
                let before = self.gallery_search.inner.text().to_owned();
                let handled = self.gallery_search.inner.handle_key_down(vk, ctrl, shift);
                if handled && self.gallery_search.inner.text() != before {
                    self.reset_gallery_scroll_to_top();
                }
                return handled;
            }
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::Animations
        {
            if ctrl && shift && vk == 0x5A {
                return self.redo_animation();
            }
            if ctrl && vk == 0x5A {
                return self.undo_animation();
            }
            if ctrl && vk == 0x59 {
                return self.redo_animation();
            }
            if vk == 0x20 && !self.editor.frames.is_empty() {
                self.editor.playing = !self.editor.playing;
                if self.editor.playing {
                    self.anim_playback_elapsed_ms = 0.0;
                    self.anim_playhead_frame = Some(0);
                    self.last_anim_now_ms = None;
                } else {
                    self.anim_playhead_frame = None;
                    self.sync_selected_frame_to_canvas_and_boxes();
                }
                self.emit_commit_animation(self.editor.playing);
                return true;
            }
        }
        false
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        if self.gallery_anim_menu_open && self.gallery_anim_custom_ms_box.focused {
            if !ch.is_ascii_digit() {
                return false;
            }
            let text_len = self.gallery_anim_custom_ms_box.text().chars().count();
            if text_len >= 5 && self.gallery_anim_custom_ms_box.selected_range().is_none() {
                return false;
            }
            self.gallery_anim_custom_ms_box.insert_char(ch);
            return true;
        }
        if self.overlay_hex_input.focused {
            return self.overlay_hex_input.handle_hex_char(ch);
        }
        if self.hex_input.focused {
            return self.hex_input.handle_hex_char(ch);
        }
        if self.anim_rename_index.is_some() && self.anim_rename_box.focused {
            self.anim_rename_box.insert_char(ch);
            return true;
        }
        if self.anim_hold_box.focused || self.anim_fade_box.focused {
            let bx = if self.anim_hold_box.focused {
                &mut self.anim_hold_box
            } else {
                &mut self.anim_fade_box
            };
            return bx.handle_decimal_char(ch, 6);
        }
        if self.editor.device_tab == LightingDeviceTab::Keyboard
            && self.editor.workspace_tab == LightingWorkspaceTab::EffectGallery
            && self.gallery_search.inner.focused
        {
            self.gallery_search.inner.insert_char(ch);
            self.reset_gallery_scroll_to_top();
            return true;
        }
        false
    }
}

impl KeyboardLightingView {
    fn commit_gallery_anim_custom_ms(&mut self) -> bool {
        let raw = self.gallery_anim_custom_ms_box.text().trim();
        let Ok(ms) = raw.parse::<u32>() else {
            self.gallery_anim_custom_ms_box.set_text("5000");
            return false;
        };
        let clamped_ms = ms.clamp(500, 30_000);
        self.gallery_anim_custom_ms_box
            .set_text(clamped_ms.to_string());
        let Some(effect_id) = self.gallery_anim_menu_effect_id.clone() else {
            self.close_all_popups();
            return false;
        };
        self.close_all_popups();
        self.edit_effect_as_animation(&effect_id, f64::from(clamped_ms) / 1000.0)
    }

    fn gallery_anim_menu_layout(&self, bounds: DipRect) -> GalleryAnimMenuLayout {
        let anchor = self.gallery_anim_menu_anchor.unwrap_or(DipRect::new(
            bounds.x + 16.0,
            bounds.y + 80.0,
            1.0,
            1.0,
        ));
        let panel_w = 196.0;
        let panel_h = 44.0;
        let panel_x = (anchor.right() - panel_w)
            .max(bounds.x + 8.0)
            .min((bounds.right() - panel_w - 8.0).max(bounds.x + 8.0));
        let below_y = anchor.bottom() + 4.0;
        let panel_y = if below_y + panel_h <= bounds.bottom() - 8.0 {
            below_y
        } else {
            (anchor.y - 4.0 - panel_h).max(bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 4.0)
        };
        let panel = DipRect::new(panel_x, panel_y, panel_w, panel_h);
        let pad_x = 8.0;
        let apply_w = 30.0;
        let unit_w = 20.0;
        let row_y = panel.y + (panel.height - 28.0) * 0.5;
        let apply_btn = DipRect::new(panel.right() - pad_x - apply_w, row_y, apply_w, 28.0);
        let unit_rect = DipRect::new(apply_btn.x - 4.0 - unit_w, row_y, unit_w, 28.0);
        let custom_box = DipRect::new(
            panel.x + pad_x,
            row_y,
            (unit_rect.x - 6.0 - (panel.x + pad_x)).max(64.0),
            28.0,
        );
        GalleryAnimMenuLayout {
            panel,
            custom_box,
            unit_rect,
            apply_btn,
        }
    }

    fn active_hex_rect(&self, bounds: DipRect, content_top: f32) -> Option<DipRect> {
        if self.editor.device_tab != LightingDeviceTab::Keyboard {
            return self
                .secondary_layout(bounds, content_top)
                .swatch_area()
                .map(|(origin, width)| swatch_hex_rect(origin, width));
        }
        match self.editor.workspace_tab {
            LightingWorkspaceTab::Lighting if !self.manual_colors_disabled() => {
                self.lighting_card_layout(bounds, content_top).hex_rect
            }
            LightingWorkspaceTab::Animations if !self.editor.frames.is_empty() => {
                Some(self.animations_layout(bounds, content_top).brush_hex)
            }
            _ => None,
        }
    }

    fn anim_frame_menu_popup(
        &self,
        al: &AnimationsLayout,
        bounds: DipRect,
        locale: Locale,
    ) -> (DipRect, Vec<String>) {
        let shift = preysense_i18n::get(locale, StringKey::Lighting_Anim_Shift_Copy);
        let items = vec![
            format!("{shift} · {}", preysense_i18n::get(locale, StringKey::Left)),
            format!(
                "{shift} · {}",
                preysense_i18n::get(locale, StringKey::Right)
            ),
            format!("{shift} · {}", preysense_i18n::get(locale, StringKey::Up)),
            format!("{shift} · {}", preysense_i18n::get(locale, StringKey::Down)),
            preysense_i18n::get(locale, StringKey::Lighting_Anim_Apply_Times_All).to_string(),
        ];
        let max_chars = items.iter().map(|s| s.chars().count()).max().unwrap_or(24);
        let desired_w = ((max_chars as f32) * 7.6 + 40.0)
            .max(220.0)
            .min((bounds.width - 16.0).max(220.0));
        let anchor_x = (al.strip_menu_btn.right() - desired_w).max(bounds.x + 8.0);
        let anchor = DipRect::new(
            anchor_x,
            al.strip_menu_btn.y,
            desired_w,
            al.strip_menu_btn.height,
        );
        let h = DROPDOWN_PAD * 2.0 + items.len() as f32 * FRAME_MENU_ITEM_HEIGHT;
        let below_y = anchor.bottom() + 4.0;
        let y = if below_y + h <= bounds.bottom() - 8.0 {
            below_y
        } else {
            (anchor.y - 4.0 - h).max(SpacingTokens::TITLE_BAR_HEIGHT + 4.0)
        };
        (DipRect::new(anchor.x, y, anchor.width, h), items)
    }

    fn active_anim_popup_rect(
        &self,
        al: &AnimationsLayout,
        bounds: DipRect,
        locale: Locale,
    ) -> (DipRect, usize) {
        let window_bottom = bounds.bottom();
        if self.anim_picker_open {
            let count = self.animation_documents.len().max(1);
            (
                dropdown_popup_rect(al.doc_combo, count, window_bottom),
                count,
            )
        } else if self.anim_doc_menu_open {
            let anchor = DipRect::new(
                al.doc_menu_btn.right() - 168.0,
                al.doc_menu_btn.y,
                168.0,
                al.doc_menu_btn.height,
            );
            (dropdown_popup_rect(anchor, 5, window_bottom), 5)
        } else if self.anim_frame_menu_open {
            let (popup, items) = self.anim_frame_menu_popup(al, bounds, locale);
            (popup, items.len())
        } else {
            let count = ANIM_MUSIC_SYNC_CHOICES.len();
            (
                dropdown_popup_rect(al.music_combo, count, window_bottom),
                count,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_saved_swatches_with_add(
    canvas: &mut Canvas<'_>,
    origin: DipPoint,
    avail_w: f32,
    swatches: &[u32],
    selected: Rgba,
    hovered_idx: Option<usize>,
    hovered_add: bool,
    theme: &preysense_ui::theme::ThemeTokens,
) -> Result<(), RenderError> {
    let r = QUICK_SWATCH_SIZE * 0.5;
    for (idx, &hex) in swatches.iter().enumerate() {
        let c = quick_swatch_color(hex);
        let sr = swatch_slot_rect(origin, avail_w, idx);
        let center = DipPoint::new(sr.center_x(), sr.center_y());
        canvas.fill_ellipse(center, r, r, c)?;
        let is_sel = selected.r == c.r && selected.g == c.g && selected.b == c.b;
        let is_hov = hovered_idx == Some(idx);
        let ring = if is_sel {
            theme.text_primary
        } else if is_hov {
            theme.accent
        } else {
            theme.border_main
        };
        canvas.stroke_ellipse(
            center,
            if is_sel { r + 1.5 } else { r },
            if is_sel { r + 1.5 } else { r },
            ring,
            if is_sel || is_hov { 2.0 } else { 1.0 },
        )?;
    }
    // "+" button immediately after the last swatch to save current wheel/hex color.
    let add_rect = swatch_slot_rect(origin, avail_w, swatches.len());
    let add_center = DipPoint::new(add_rect.center_x(), add_rect.center_y());
    canvas.fill_ellipse(
        add_center,
        r,
        r,
        if hovered_add {
            theme.button_hover
        } else {
            theme.elevated_card_bg
        },
    )?;
    canvas.stroke_ellipse(
        add_center,
        r,
        r,
        if hovered_add {
            theme.accent
        } else {
            theme.border_main
        },
        1.2,
    )?;
    ThemedIcon::stroke("Lucide.Plus").draw(
        canvas,
        DipRect::new(add_center.x - 5.5, add_center.y - 5.5, 11.0, 11.0),
        if hovered_add {
            theme.text_primary
        } else {
            theme.text_secondary
        },
    )
}

/// Zone-keyboard native hardware effects shown in the Effect Gallery (matching C# `BuildZoneCatalog`).
/// Tuple: `(gallery_id, display_name, hardware_mode_id, supports_color)`.
const ZONE_HARDWARE_GALLERY_EFFECTS: &[(&str, &str, &str, bool)] = &[
    ("kb-breathing", "Breathing (Hardware)", "hw:1", true),
    ("kb-neon", "Neon Wave (Hardware)", "hw:2", false),
    ("kb-wave", "Color Wave (Hardware)", "hw:3", false),
    ("kb-ripple", "Ripple (Hardware)", "hw:4", true),
    ("kb-zoom", "Zoom (Hardware)", "hw:5", false),
    ("kb-snake", "Snake (Hardware)", "hw:6", true),
    ("kb-disco", "Disco (Hardware)", "hw:7", false),
];

fn zone_hardware_mode_for_id(id: &str) -> Option<&'static str> {
    ZONE_HARDWARE_GALLERY_EFFECTS
        .iter()
        .find(|&&(fx_id, _, _, _)| fx_id.eq_ignore_ascii_case(id))
        .map(|&(_, _, hw_id, _)| hw_id)
}

fn zone_hardware_supports_color(id: &str) -> Option<bool> {
    ZONE_HARDWARE_GALLERY_EFFECTS
        .iter()
        .find(|&&(fx_id, _, _, _)| fx_id.eq_ignore_ascii_case(id))
        .map(|&(_, _, _, supports_color)| supports_color)
}

/// Resolves `(background, optional border, icon color)` for the header power toggle.
/// Matches primary accent button styling (like Demo Beat) when ON, neutral/muted when OFF.
fn header_power_button_visuals(
    is_on: bool,
    hovered: bool,
    pressed: bool,
    theme: &preysense_ui::theme::ThemeTokens,
) -> (Rgba, Option<(Rgba, f32)>, Rgba) {
    let bg = if is_on {
        if pressed {
            theme.accent.mix(Rgba::BLACK, 0.12)
        } else if hovered {
            theme.accent.mix(Rgba::from_rgb(255, 255, 255), 0.12)
        } else {
            theme.accent
        }
    } else if pressed {
        theme.button_second
    } else if hovered {
        theme.button_hover
    } else {
        theme.button_main
    };
    let border = if is_on {
        None
    } else if hovered || pressed {
        Some((theme.border_main, 1.0))
    } else {
        None
    };
    let fg = if is_on {
        theme.text_on_accent
    } else if hovered || pressed {
        theme.text_primary
    } else {
        theme.text_muted
    };
    (bg, border, fg)
}

fn draw_header_off_button(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    is_on: bool,
    hovered: bool,
    pressed: bool,
    theme: &preysense_ui::theme::ThemeTokens,
) -> Result<(), RenderError> {
    let (bg, border, fg) = header_power_button_visuals(is_on, hovered, pressed, theme);
    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
    if let Some((stroke, width)) = border {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, stroke, width)?;
    }
    ThemedIcon::stroke("Lucide.Power").draw(
        canvas,
        DipRect::new(rect.center_x() - 7.0, rect.center_y() - 7.0, 14.0, 14.0),
        fg,
    )
}

fn draw_tool_toggle_button(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    icon_key: &'static str,
    active: bool,
    hovered: bool,
    pressed: bool,
    theme: &preysense_ui::theme::ThemeTokens,
) -> Result<(), RenderError> {
    let bg = if active {
        theme.accent.with_alpha(if pressed { 0x3C } else { 0x28 })
    } else if pressed {
        theme.button_second
    } else if hovered {
        theme.button_hover
    } else {
        theme.button_main
    };
    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
    if active {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.accent, 1.2)?;
    } else if hovered || pressed {
        canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, theme.border_main, 1.0)?;
    }
    let icon_rect = DipRect::new(rect.center_x() - 7.0, rect.center_y() - 7.0, 14.0, 14.0);
    let fg = if active {
        theme.accent
    } else if hovered || pressed {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    ThemedIcon::stroke(icon_key).draw(canvas, icon_rect, fg)
}

#[allow(clippy::too_many_arguments)]
fn draw_dropdown_popup(
    canvas: &mut Canvas<'_>,
    popup: DipRect,
    items: &[String],
    selected_index: usize,
    hovered_index: Option<usize>,
    theme: &preysense_ui::theme::ThemeTokens,
    locale: &str,
    progress: f32,
) -> Result<(), RenderError> {
    let item_h = if items.is_empty() {
        DROPDOWN_ITEM_HEIGHT
    } else {
        ((popup.height - DROPDOWN_PAD * 2.0) / items.len() as f32).max(20.0)
    };
    let dp = preysense_ui::controls::DropdownPopup {
        rect: popup,
        item_height: item_h,
        count: items.len(),
        opens_above: false,
        scroll_y: 0.0,
        content_height: item_h * items.len() as f32,
    };
    dp.draw_animated(
        canvas,
        theme,
        locale,
        items,
        Some(selected_index),
        hovered_index,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_dropdown_popup_with_disabled(
    canvas: &mut Canvas<'_>,
    popup: DipRect,
    items: &[String],
    disabled: &[bool],
    hovered_index: Option<usize>,
    theme: &preysense_ui::theme::ThemeTokens,
    locale: &str,
    progress: f32,
) -> Result<(), RenderError> {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.001 || items.is_empty() {
        return Ok(());
    }
    let animated = p < 0.999;
    let layered = if animated {
        canvas.push_transform(preysense_ui::controls::DropdownPopup::entrance_matrix(
            popup, p, false,
        ));
        let layer_rect = DipRect::new(
            popup.x - 8.0,
            popup.y - 6.0,
            popup.width + 16.0,
            popup.height + 18.0,
        );
        canvas.push_opacity_layer(layer_rect, p)
    } else {
        false
    };
    let alpha_scale = |c: Rgba| {
        if layered || !animated {
            c
        } else {
            c.with_alpha((c.a as f32 * p).round() as u8)
        }
    };
    let res = (|| -> Result<(), RenderError> {
        preysense_ui::controls::DropdownPopup::draw_shadow(
            canvas,
            popup,
            theme,
            if layered { 1.0 } else { p },
        )?;
        preysense_ui::controls::DropdownPopup::draw_surface(
            canvas,
            popup,
            alpha_scale(theme.popup_bg),
            alpha_scale(theme.popup_border),
        )?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        for (i, item) in items.iter().enumerate() {
            let is_disabled = disabled.get(i).copied().unwrap_or(false);
            let row = dropdown_item_rect_for_count(popup, items.len(), i);
            if !is_disabled && hovered_index == Some(i) {
                canvas.fill_rounded_rect(
                    row,
                    RadiiTokens::CONTROL,
                    alpha_scale(theme.popup_item_hover),
                )?;
            }
            let text_rect = DipRect::new(
                row.x + 12.0,
                row.y,
                (row.width - 22.0).max(0.0),
                row.height,
            );
            let fg = if is_disabled {
                theme.text_muted.with_alpha(0x88)
            } else {
                theme.text_primary
            };
            canvas.draw_text(item, text_rect, &fmt, alpha_scale(fg), None)?;
        }
        Ok(())
    })();
    if layered {
        canvas.pop_opacity_layer();
    }
    if animated {
        canvas.pop_transform();
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_speed_slider_round_trips_through_stored_percent() {
        use preysense_lighting::transports::LightingSinkHelpers;
        for level in 1..=10u8 {
            let percent = speed_level_to_percent(f64::from(level));
            assert_eq!(percent, u32::from(level) * 10);
            assert_eq!(
                LightingSinkHelpers::to_hid_keyboard_speed(percent as i32),
                level
            );
        }
        assert_eq!(speed_level_to_percent(f64::NAN), 50);
        assert_eq!(speed_level_to_percent(0.0), 10);
        assert_eq!(speed_level_to_percent(14.0), 100);

        let speed_of = |level: f64| {
            crate::services::lighting_host::effect_speed_multiplier(speed_level_to_percent(level))
        };
        assert!((speed_of(5.0) - 1.6).abs() < 1e-9);
        assert!((speed_of(1.0) - 0.48).abs() < 1e-9);
        assert!((speed_of(10.0) - 3.0).abs() < 1e-9);
    }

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
    fn auto_color_preserves_wheel_geometry_and_blocks_manual_input() {
        let mut view = KeyboardLightingView::new(0, true);
        let ctx = HwViewContext::default();
        view.selected_effect_id = "wave".into();
        view.active_effect = view.effect_kind_for_id("wave");
        let bounds = view.effective_bounds(&ctx);
        let top = view.nav_geometry(bounds).3;
        let layout = view.lighting_card_layout(bounds, top);
        let toggle = layout.auto_color_row.unwrap();
        let wheel = layout.wheel_rect.unwrap();
        let initial = view.color_wheel.selected;
        let toggle_pt = DipPoint::new(toggle.center_x(), toggle.center_y());
        let point = DipPoint::new(wheel.center_x() + 20.0, wheel.center_y());
        view.handle_pointer_down(toggle_pt, MouseButton::Left, bounds, &ctx);
        assert!(view.auto_color);
        assert_eq!(
            view.lighting_card_layout(bounds, top).wheel_rect,
            Some(wheel)
        );
        view.drain_actions();
        view.handle_pointer_down(point, MouseButton::Left, bounds, &ctx);
        view.handle_pointer_up(point, MouseButton::Left, bounds, &ctx);
        assert!(view.drain_actions().is_empty());
        assert_eq!(view.color_wheel.selected, initial);
        view.handle_pointer_down(toggle_pt, MouseButton::Left, bounds, &ctx);
        assert!(!view.auto_color);
        assert!(view.handle_pointer_down(point, MouseButton::Left, bounds, &ctx));
        assert!(view.color_wheel.dragging);
    }

    #[test]
    fn only_static_color_is_listed_and_legacy_custom_opens_custom_preset() {
        let mut view = KeyboardLightingView::new(4, true);
        view.set_hardware_effects(vec![
            ("hw:-1".into(), "Custom colors".into(), true),
            ("hw:1".into(), "Static".into(), true),
            ("hw:2".into(), "Breathing".into(), true),
        ]);
        let choices = view.effect_choices();
        assert_eq!(
            choices
                .iter()
                .filter(|(_, name, _)| is_static_label(name))
                .count(),
            1
        );
        assert!(choices.iter().any(|(id, _, _)| id == "hw:2"));
        let mut cfg = preysense_config::schema::LightingSection::default();
        cfg.keyboard.preset_theme = "Nord".into();
        for tag in ["static", "hw:-1", "HW:1", "custom"] {
            cfg.keyboard.effect_tag = tag.into();
            view.sync_from_lighting_config(&cfg);
            assert_eq!(view.selected_effect_id, "static");
            assert_eq!(
                view.selected_static_preset_index,
                if tag == "static" { 3 } else { 0 }
            );
        }
    }

    #[test]
    fn hex_commit_does_not_flood_live_frame_and_drag_guard_protects_brightness() {
        let mut view = KeyboardLightingView::new(0, true);
        view.selected_effect_id = "static".to_string();
        view.active_effect = KeyboardEffectKind::StaticColor;
        view.keyboard_canvas
            .update_live_frame(&[LightingRgb::new(10, 20, 30); 128]);
        view.hex_input.set_text("#FF00AA");
        assert!(view.commit_hex_input());
        assert_eq!(view.effect_color_slots[0], Rgba::from_rgb(0xFF, 0x00, 0xAA));
        assert_eq!(
            view.keyboard_canvas.live_frame()[0],
            LightingRgb::new(10, 20, 30)
        );

        // Active slider drag prevents external hardware readback from overwriting draft value.
        let now = Instant::now();
        let track = DipRect::new(0.0, 0.0, 230.0, 30.0);
        let dragged = view.drag_keyboard_brightness_to(track, 15.0 + 200.0 * 0.8, now);
        view.apply_hardware_brightness_readback(22);
        assert_eq!(view.keyboard_brightness_slider.committed_value, 22.0);
        assert_eq!(view.keyboard_brightness_internal, dragged);
    }

    #[test]
    fn lighting_static_frame_survives_editor_and_live_effect_changes() {
        let mut view = KeyboardLightingView::new(0, true);
        view.set_preview_active(true);
        let mut cfg = preysense_config::schema::LightingSection::default();
        cfg.keyboard.effect_tag = "static".into();
        let dev = cfg.devices.entry("keyboard".into()).or_default();
        dev.individual_colors = true;
        dev.led_colors.insert(11, "#FF3300".into());
        view.sync_from_lighting_config(&cfg);
        let saved = *view.keyboard_canvas.live_frame();
        assert_eq!(saved[11], LightingRgb::new(255, 51, 0));
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        view.add_animation_frame();
        view.select_workspace_tab(LightingWorkspaceTab::Lighting);
        assert_eq!(*view.keyboard_canvas.live_frame(), saved);
        view.select_effect_by_index(0);
        assert_eq!(
            *view.keyboard_canvas.live_frame(),
            [LightingRgb::BLACK; 128]
        );
        view.select_effect_by_index(1);
        assert_eq!(*view.keyboard_canvas.live_frame(), saved);
    }

    #[test]
    fn lighting_tab_animates_supports_hw_effects_and_toggles_demo_beat() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.set_preview_active(true);
        assert!(!view.needs_animation_tick());

        view.set_hardware_effects(vec![("hw:2".to_string(), "Breathing".to_string(), true)]);
        let choices = view.effect_choices();
        assert_eq!(choices[0].0, "mode");
        assert_eq!(choices[1].0, "static");
        assert_eq!(choices[2].0, "hw:2");
        assert_eq!(
            choices[2].2,
            KeyboardEffectKind::HardwareNative {
                supports_color: true
            }
        );

        view.selected_effect_id = "wave".to_string();
        view.active_effect = view.effect_kind_for_id("wave");
        assert!(!view.needs_animation_tick());
        let frame = [LightingRgb::new(41, 60, 140); 128];
        assert!(view.display_keyboard_frame(&frame));
        assert!(!view.tick_animation(1_350));
        assert_eq!(*view.keyboard_canvas.live_frame(), frame);
        assert!(!view.display_keyboard_frame(&frame));
        view.set_preview_active(false);
        assert!(!view.display_keyboard_frame(&[LightingRgb::BLACK; 128]));
        view.set_preview_active(true);

        // Select music effect -> Demo Beat button appears and emits SetDemoBeat(true).
        view.selected_effect_id = "music".to_string();
        view.active_effect = KeyboardEffectKind::MusicReactive;
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let layout = view.lighting_card_layout(bounds, content_top);
        let demo = layout.demo_beat_btn.expect("Demo Beat button visible");
        assert!(view.handle_pointer_down(
            DipPoint::new(demo.center_x(), demo.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.demo_beat_enabled);
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::SetDemoBeat(true))
        );
        view.select_effect_by_index(1);
        assert!(!view.demo_beat_enabled);
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::SetDemoBeat(false))
        );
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
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::TurboKey,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ]);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, dt_rect_opt, ws_rect_opt, content_top) = view.nav_geometry(bounds);
        let bar = title_bar_rect(bounds);
        let dt_rect = dt_rect_opt.expect("device tabs visible when 4 devices available");
        let ws_rect = ws_rect_opt.expect("workspace tabs visible on Keyboard");

        // 1. Settings gear button emits OpenWindow(LightingSettings).
        let gear = settings_gear_hit_rect(bar);
        let close = view.title_bar.close_button_rect(bar);
        assert_eq!(gear.width, close.width);
        assert_eq!(gear.height, close.height);
        assert_eq!(gear.y, close.y);
        assert_eq!(gear.right(), close.x);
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

        // 2. Paint / Erase toggle buttons switch tool (visible in Static Color mode).
        view.select_effect_by_index(1);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let _ = view.drain_actions();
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
        let popup = preysense_ui::controls::DropdownPopup::compute(
            layout.effect_combo,
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT,
            layout.effect_combo.width.max(180.0),
            view.effect_choices().len(),
            view.effect_popup_scroll_y,
        );
        // Selecting Ripple (index 2 after Mode at 0, Static at 1) hides typing effect overlay.
        let item2 = popup.row_rect(2);
        assert!(view.handle_pointer_move(
            DipPoint::new(item2.center_x(), item2.center_y()),
            bounds,
            &ctx,
        ));
        assert_eq!(view.hovered_popup_index, Some(2));
        assert!(view.handle_pointer_down(
            DipPoint::new(item2.center_x(), item2.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.effect_popup_open);
        assert_eq!(view.active_effect, KeyboardEffectKind::RippleAcross);
        assert!(!view.show_typing_overlay());
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SelectLightingEffect {
                device: LightingTargetDevice::Keyboard,
                effect_id
            } if effect_id == "ripple"
        )));

        // Switch to Static Color (index 1) so Typing Effect Overlay is visible for test step 6.
        view.select_effect_by_index(1);
        assert_eq!(view.active_effect, KeyboardEffectKind::StaticColor);
        assert!(view.show_typing_overlay());

        // 6. Typing Effect Overlay dropdown popup open & select.
        let layout = view.lighting_card_layout(bounds, ws_rect.bottom() + 8.0);
        let tc = layout.typing_combo.expect("typing combo visible on Static");
        assert!(view.handle_pointer_down(
            DipPoint::new(tc.center_x(), tc.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.typing_overlay_popup_open);
        let t_popup = preysense_ui::controls::DropdownPopup::compute(
            tc,
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT,
            tc.width.max(190.0),
            view.typing_overlay_choices().len(),
            view.typing_overlay_popup_scroll_y,
        );
        let t_item2 = t_popup.row_rect(2);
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

    #[test]
    fn device_tab_gating_defaults_to_keyboard_and_falls_back_on_removal() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(4, true);
        assert_eq!(view.available_devices, vec![LightingDeviceTab::Keyboard]);
        assert!(!view.show_device_tabs());
        let bounds_single = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        assert!(view.nav_geometry(bounds_single).1.is_none());

        // Switching to an unavailable device tab is rejected.
        view.select_device_tab(LightingDeviceTab::LightBar);
        assert_eq!(view.editor.device_tab, LightingDeviceTab::Keyboard);

        // Exposing [Keyboard, CoverLogo] shows exactly 2 device tabs.
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::CoverLogo,
        ]);
        assert_eq!(
            view.available_devices,
            vec![LightingDeviceTab::Keyboard, LightingDeviceTab::CoverLogo]
        );
        assert!(view.show_device_tabs());

        // Switch to LightBar when available, then remove it -> falls back to Keyboard.
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ]);
        view.select_device_tab(LightingDeviceTab::LightBar);
        assert_eq!(view.editor.device_tab, LightingDeviceTab::LightBar);

        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
        ]);
        assert_eq!(view.editor.device_tab, LightingDeviceTab::Keyboard);

        // Empty list still keeps Keyboard so the view never becomes tabless.
        view.set_available_devices(Vec::new());
        assert_eq!(view.available_devices, vec![LightingDeviceTab::Keyboard]);
        assert!(!view.show_device_tabs());

        // Secondary device metadata populates preview cleanly.
        view.set_secondary_device_metadata(
            true,
            false,
            12,
            "#FF3366",
            65,
            SecondaryPreviewEffectKind::Breathing,
            1.75,
        );
        assert!(view.secondary_preview.is_neo_logo);
        assert!(!view.secondary_preview.is_continuous_light_bar);
        assert_eq!(view.secondary_preview.led_colors.len(), 12);
        assert_eq!(view.secondary_preview.color_hex, "#FF3366");
        assert_eq!(view.secondary_brightness_internal, 65);
        assert_eq!(view.secondary_preview.brightness, 65);
        assert_eq!(
            view.secondary_preview.effect_mode,
            SecondaryPreviewEffectKind::Breathing
        );
        assert!((view.secondary_preview.speed - 1.75).abs() < 1e-6);
    }

    #[test]
    fn effect_gallery_uses_full_registry_filters_search_favorites_scroll_and_animates() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        assert!(!view.editor.gallery_initialized);
        assert_eq!(view.gallery_item_count(), 0);
        assert!(!view.needs_animation_tick());

        view.set_preview_active(true);
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        assert!(view.editor.gallery_initialized);
        let expected_count = EffectRegistry::per_key_ids()
            .iter()
            .filter(|&&id| id != "custom")
            .count();
        assert_eq!(view.gallery_item_count(), expected_count);
        assert!(!view.filtered_gallery_ids().contains(&"custom"));
        assert!(
            !view
                .effect_choices()
                .iter()
                .any(|(id, _, _)| id == "custom")
        );
        assert!(view.gallery_categories().len() > 2);
        assert_eq!(view.gallery_categories()[0].id, GALLERY_FILTER_ALL);
        assert_eq!(view.gallery_categories()[1].id, GALLERY_FILTER_FAVORITES);
        assert!(view.needs_animation_tick());

        // Scrollbar clamps and supports wheel + thumb drag.
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let gl = view.gallery_layout(bounds, content_top, &ctx);
        assert!(gl.content_height > gl.viewport.height);
        assert!(view.handle_mouse_wheel(
            DipPoint::new(gl.viewport.center_x(), gl.viewport.center_y()),
            -5.0,
            bounds,
            &ctx,
        ));
        assert!(view.gallery_scroll.scroll_y > 0.0);
        let max_scroll = view.gallery_scroll.max_scroll();
        view.handle_mouse_wheel(
            DipPoint::new(gl.viewport.center_x(), gl.viewport.center_y()),
            -999.0,
            bounds,
            &ctx,
        );
        assert!((view.gallery_scroll.scroll_y - max_scroll).abs() < 0.5);

        // Thumb drag updates scroll_y.
        let thumb = view
            .gallery_scroll
            .thumb_rect(gl.scrollbar_track)
            .expect("scrollbar thumb visible");
        assert!(view.handle_pointer_down(
            DipPoint::new(thumb.center_x(), thumb.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_move(
            DipPoint::new(gl.scrollbar_track.center_x(), gl.scrollbar_track.y + 4.0),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(gl.scrollbar_track.center_x(), gl.scrollbar_track.y + 4.0),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.gallery_scroll.scroll_y < max_scroll);

        // Category pill filtering resets scroll to top.
        view.gallery_scroll.scroll_y = 200.0;
        assert!(view.select_gallery_category(EffectCategory::NATURE));
        assert_eq!(view.gallery_scroll.scroll_y, 0.0);
        let nature_ids = view.filtered_gallery_ids();
        assert!(!nature_ids.is_empty());
        assert!(nature_ids.len() < expected_count);

        // Favorites toggle + Favorites pill filter.
        assert!(view.select_gallery_category(GALLERY_FILTER_ALL));
        assert!(view.toggle_gallery_favorite("rainbow"));
        assert!(view.select_gallery_category(GALLERY_FILTER_FAVORITES));
        assert_eq!(view.filtered_gallery_ids(), vec!["rainbow"]);
        assert!(!view.toggle_gallery_favorite("rainbow"));
        assert!(view.filtered_gallery_ids().is_empty());
        assert!(!view.needs_animation_tick());

        // SearchBox Ctrl+F focus, typing, filtering, and inline clear button.
        assert!(view.select_gallery_category(GALLERY_FILTER_ALL));
        assert!(!view.gallery_search.inner.focused);
        assert!(view.handle_gallery_key_down(0x46, true, false));
        assert!(view.gallery_search.inner.focused);
        for vk in [b'R' as u16, b'A' as u16, b'I' as u16, b'N' as u16] {
            assert!(view.handle_gallery_key_down(vk, false, false));
        }
        assert_eq!(view.gallery_search_query(), "rain");
        let rain_ids = view.filtered_gallery_ids();
        assert!(rain_ids.contains(&"rainbow") && rain_ids.contains(&"raindrop"));
        assert!(rain_ids.len() < expected_count);

        let clear = view
            .gallery_search
            .clear_button_rect(gl.search_rect)
            .expect("clear button visible when query non-empty");
        assert!(view.handle_pointer_down(
            DipPoint::new(clear.center_x(), clear.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.gallery_search_query(), "");
        assert_eq!(view.filtered_gallery_ids().len(), expected_count);

        // Live preview animation ticks update visible frames, cull off-screen tiles, and stop when hidden.
        assert!(view.tick_animation(500));
        assert!(
            !view
                .gallery_entries
                .last()
                .expect("last catalog entry")
                .thumbnail
                .holds_state(),
            "off-screen tile must stay dormant when viewport is at top"
        );
        let _ = view.select_gallery_category(EffectCategory::ANIMATED);
        assert!(view.tick_animation(1_000));
        let first_rainbow = view
            .gallery_entries
            .iter()
            .find(|e| e.id == "rainbow")
            .expect("rainbow entry")
            .thumbnail
            .display_cells()
            .to_owned();
        assert!(view.tick_animation(1_500));
        let next_rainbow = view
            .gallery_entries
            .iter()
            .find(|e| e.id == "rainbow")
            .expect("rainbow entry")
            .thumbnail
            .display_cells()
            .to_owned();
        assert_ne!(first_rainbow, next_rainbow);

        view.on_hidden();
        assert!(!view.needs_animation_tick());
        assert!(!view.tick_animation(2_000));
        assert!(
            view.gallery_entries
                .iter()
                .all(|e| !e.thumbnail.holds_state())
        );
    }

    #[test]
    fn secondary_tab_needs_animation_tick_and_advances_when_animated() {
        let mut view = KeyboardLightingView::new(4, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ]);
        view.set_preview_active(true);
        view.select_device_tab(LightingDeviceTab::CoverLogo);

        view.set_secondary_device_metadata(
            true,
            false,
            1,
            "#00AEC7",
            100,
            SecondaryPreviewEffectKind::Static,
            1.0,
        );
        assert!(!view.needs_animation_tick());
        assert!(!view.tick_animation(100));

        view.set_secondary_device_metadata(
            true,
            false,
            1,
            "#00AEC7",
            100,
            SecondaryPreviewEffectKind::Breathing,
            1.0,
        );
        assert!(view.needs_animation_tick());
        assert!(view.tick_animation(100));
        assert!(view.tick_animation(850));

        view.set_device_off(true);
        assert!(!view.needs_animation_tick());
        assert!(!view.tick_animation(1_200));

        view.set_device_off(false);
        assert!(view.needs_animation_tick());
        view.on_hidden();
        assert!(!view.needs_animation_tick());
        assert!(!view.tick_animation(1_500));
    }

    #[test]
    fn topology_filtering_blocks_per_key_effects_on_3_and_4_zone_keyboards() {
        let mut view = KeyboardLightingView::new(4, true);
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        assert_eq!(view.thumbnail_topology(), ThumbnailTopology::FourZone);
        assert_eq!(
            view.gallery_item_count(),
            EffectRegistry::nitro_ids()
                .iter()
                .filter(|&&id| id != "custom")
                .count()
                + ZONE_HARDWARE_GALLERY_EFFECTS.len()
        );
        assert!(!view.filtered_gallery_ids().contains(&"custom"));
        assert!(
            !view.filtered_gallery_ids().contains(&"pat-plasma"),
            "per-key effect must not appear on 4-zone keyboard"
        );
        assert!(view.filtered_gallery_ids().contains(&"nitro-collision"));
        for &(hw_id, _, _, _) in ZONE_HARDWARE_GALLERY_EFFECTS {
            let entry = view
                .gallery_entries
                .iter()
                .find(|e| e.id == hw_id)
                .unwrap_or_else(|| panic!("missing zone hardware gallery entry {hw_id}"));
            assert!(entry.is_hardware, "{hw_id} must be marked hardware");
            assert_eq!(entry.category, EffectCategory::KEYBOARD);
            assert!(!view.can_edit_effect_as_animation(hw_id));
        }
        assert!(
            view.gallery_entries
                .iter()
                .all(|e| e.thumbnail.topology() == ThumbnailTopology::FourZone)
        );

        view.set_keyboard_zone_count(3);
        assert_eq!(view.thumbnail_topology(), ThumbnailTopology::ThreeZone);
        assert_eq!(
            view.gallery_item_count(),
            EffectRegistry::three_zone_ids()
                .iter()
                .filter(|&&id| id != "custom")
                .count()
                + ZONE_HARDWARE_GALLERY_EFFECTS.len()
        );
        assert!(!view.filtered_gallery_ids().contains(&"custom"));
        assert!(view.filtered_gallery_ids().contains(&"nitro-collision"));
        assert!(!view.filtered_gallery_ids().contains(&"pat-plasma"));
        for &(hw_id, _, _, _) in ZONE_HARDWARE_GALLERY_EFFECTS {
            let mut thumb = EffectThumbnail::new(hw_id, ThumbnailTopology::ThreeZone);
            let settings = EffectSettings {
                zone_count: 3,
                ..EffectSettings::default()
            };
            let mut saw_lit = false;
            for step in 0..8 {
                let t = step as f64 * 0.35;
                thumb.advance(t, 0.35, &settings, false, &[]);
                if thumb
                    .display_cells()
                    .iter()
                    .any(|c| c.r > 0 || c.g > 0 || c.b > 0)
                {
                    saw_lit = true;
                }
            }
            assert!(saw_lit, "{hw_id} thumbnail never produced lit cells");
        }
        assert!(
            view.gallery_entries
                .iter()
                .all(|e| e.thumbnail.topology() == ThumbnailTopology::ThreeZone)
        );

        view.set_keyboard_zone_count(0);
        assert_eq!(view.thumbnail_topology(), ThumbnailTopology::PerKey);
        assert_eq!(
            view.gallery_item_count(),
            EffectRegistry::per_key_ids()
                .iter()
                .filter(|&&id| id != "custom")
                .count()
        );
        assert!(!view.filtered_gallery_ids().contains(&"custom"));
        assert!(view.filtered_gallery_ids().contains(&"pat-plasma"));
    }

    #[test]
    fn gallery_filter_pills_wrap_at_32_dip_height_with_6_dip_gap() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let gl = view.gallery_layout(bounds, content_top, &ctx);

        assert!(gl.pills.len() > 8);
        let first_y = gl.pills[0].1.y;
        let has_wrapped_row = gl
            .pills
            .iter()
            .any(|&(_, r)| (r.y - (first_y + 32.0 + 6.0)).abs() < 0.01);
        assert!(
            has_wrapped_row,
            "expected category pills to wrap onto row 2"
        );
        for &(_, rect) in &gl.pills {
            assert_eq!(rect.height, 32.0);
            assert!(rect.width >= 42.0);
            assert!(rect.right() <= gl.customize_rect.x - 4.0);
        }
        // Check 6 DIP horizontal gap between adjacent pills on the same row.
        for pair in gl.pills.windows(2) {
            let a = pair[0].1;
            let b = pair[1].1;
            if (a.y - b.y).abs() < 0.01 {
                assert!((b.x - a.right() - 6.0).abs() < 0.01);
            }
        }
    }

    #[test]
    fn custom_swatch_add_remove_and_typing_combo_dismisses_preset_popup() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.select_effect_by_index(1); // Static Color
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let layout = view.lighting_card_layout(bounds, content_top);

        // Open preset popup, then click typing_combo -> preset_popup_open MUST dismiss!
        let pc = layout.preset_combo.expect("preset combo visible on Static");
        let tc = layout.typing_combo.expect("typing combo visible on Static");
        assert!(view.handle_pointer_down(
            DipPoint::new(pc.center_x(), pc.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.preset_popup_open);
        assert!(view.handle_pointer_down(
            DipPoint::new(tc.center_x(), tc.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.preset_popup_open);
        // Second click opens typing_overlay popup cleanly with preset_popup_open remaining false.
        assert!(view.handle_pointer_down(
            DipPoint::new(tc.center_x(), tc.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.typing_overlay_popup_open);
        assert!(!view.preset_popup_open);
        view.close_all_popups();

        // Set a new color on wheel and click '+' add swatch button -> emits SaveCustomSwatches.
        let origin = layout.swatch_origin.expect("swatch origin");
        let new_color = Rgba::from_rgb(0x12, 0x34, 0x56);
        view.set_wheel_color(new_color);
        let before_len = view.custom_swatches.len();
        let add_rect = swatch_slot_rect(
            origin,
            layout.swatch_width,
            view.visible_custom_swatches().len(),
        );
        assert!(view.handle_pointer_down(
            DipPoint::new(add_rect.center_x(), add_rect.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.custom_swatches.len(), before_len + 1);
        assert!(view.custom_swatches.contains(&0x123456));
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SaveCustomSwatches(list) if list.contains(&0x123456)
        )));

        // Left-clicking swatch 0 updates only the brush/wheel color without writing the live keyboard.
        let sw0 = swatch_slot_rect(origin, layout.swatch_width, 0);
        let expected_sw0 = quick_swatch_color(view.visible_custom_swatches()[0]);
        assert!(view.handle_pointer_down(
            DipPoint::new(sw0.center_x(), sw0.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.color_wheel.selected, expected_sw0);
        assert!(view.drain_actions().is_empty());

        // Right-clicking swatch 0 removes it and emits SaveCustomSwatches.
        assert!(view.handle_pointer_down(
            DipPoint::new(sw0.center_x(), sw0.center_y()),
            MouseButton::Right,
            bounds,
            &ctx,
        ));
        assert_eq!(view.custom_swatches.len(), before_len);
        assert!(
            view.drain_actions()
                .iter()
                .any(|a| matches!(a, HwViewAction::SaveCustomSwatches(_)))
        );
    }

    #[test]
    fn animations_tab_starters_shifted_duplicate_controls_playback_and_disabled_guards() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.set_preview_active(true);
        view.select_workspace_tab(LightingWorkspaceTab::Animations);

        // Empty state Import button emits ImportAnimation.
        let bounds = DipRect::new(0.0, 0.0, 940.0, 760.0);
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let al_empty = view.animations_layout(bounds, content_top);
        assert!(view.handle_pointer_down(
            DipPoint::new(
                al_empty.empty_import_btn.center_x(),
                al_empty.empty_import_btn.center_y()
            ),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::ImportAnimation)
        );

        // Load bundled RaptorSense starter "Ping Pong" (13 frames).
        assert!(view.load_bundled_starter("Ping Pong"));
        assert_eq!(view.editor.frames.len(), 13);
        assert_eq!(view.active_animation_name(), "Ping Pong");
        let _ = view.drain_actions();

        // Disabled Move Earlier on frame 0 ignores hover and click.
        let al = view.animations_layout(bounds, content_top);
        let earlier_pt = DipPoint::new(
            al.strip_earlier_btn.center_x(),
            al.strip_earlier_btn.center_y(),
        );
        view.handle_pointer_move(earlier_pt, bounds, &ctx);
        assert_ne!(view.hovered_id, Some("Lighting.AnimMoveEarlier"));
        assert!(!view.handle_pointer_down(earlier_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.editor.selected_frame, 0);

        // Move Later moves frame 0 -> 1, then Move Earlier moves 1 -> 0.
        assert!(view.move_selected_frame_later());
        assert_eq!(view.editor.selected_frame, 1);
        assert!(view.move_selected_frame_earlier());
        assert_eq!(view.editor.selected_frame, 0);

        // Shifted duplicate Right shifts a lit key one column right.
        let mut custom = AnimationFrameState {
            hold_ms: 200,
            fade_ms: 50,
            cells: vec![[0; 3]; 128],
        };
        custom.cells[0] = [255, 0, 128]; // col 0, row 0 (Ctrl)
        view.editor.frames = vec![custom];
        view.editor.selected_frame = 0;
        assert!(view.duplicate_frame_shifted(ShiftDirection::Right));
        assert_eq!(view.editor.frames.len(), 2);
        assert_eq!(view.editor.frames[1].cells[6], [255, 0, 128]); // col 1, row 0 (Fn)
        assert_eq!(view.editor.frames[1].cells[0], [0, 0, 0]);

        // Editable Hold & Fade via WM_CHAR + Enter + Apply Times to All.
        view.anim_hold_box.set_text("");
        view.anim_hold_box.focused = true;
        for ch in ['4', '0', '0'] {
            assert!(view.handle_char(ch));
        }
        assert!(view.handle_key_down(0x0D, &ctx));
        assert_eq!(view.editor.frames[1].hold_ms, 400);
        assert!(view.apply_selected_times_to_all());
        assert_eq!(view.editor.frames[0].hold_ms, 400);

        // Music Sync, Typing Overlay, and Play playback loop.
        view.set_anim_music_sync(1);
        assert_eq!(view.anim_music_sync_index, 1);
        view.set_anim_typing_overlay(2);
        assert_eq!(view.anim_typing_overlay_index, 2);
        assert_eq!(view.editor.frames.len(), 2);

        view.editor.playing = true;
        assert!(view.needs_animation_tick());
        assert!(view.tick_animation(100));
        let mut advanced = false;
        for t in (200..=700).step_by(100) {
            advanced |= view.tick_animation(t);
        }
        assert!(advanced);
        let _ = view.drain_actions();
    }

    #[test]
    fn animations_keyboard_matches_lighting_keyboard_and_removes_starter_and_duplicates() {
        let mut view = KeyboardLightingView::new(0, true);
        let bounds = DipRect::new(0.0, 0.0, 940.0, 1020.0);
        let (_, _, _, content_top) = view.nav_geometry(bounds);

        let ll = view.lighting_card_layout(bounds, content_top);
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        view.add_animation_frame();
        let al = view.animations_layout(bounds, content_top);

        // Animations keyboard canvas fills the exact same width/scale as Lighting tab.
        assert!((al.canvas_rect.x - ll.canvas_rect.x).abs() < 0.01);
        assert!((al.canvas_rect.width - ll.canvas_rect.width).abs() < 0.01);
        assert!((al.canvas_rect.height - ll.canvas_rect.height).abs() < 0.01);

        // Doc toolbar is `doc_combo | + New | ...` (no From Starter gap).
        assert!((al.doc_menu_btn.x - al.doc_new_btn.right() - 6.0).abs() < 0.01);
        assert!((al.doc_new_btn.x - al.doc_combo.right() - 8.0).abs() < 0.01);

        // Empty state buttons are strictly centered pair: `+ New | Import`.
        assert!((al.empty_import_btn.x - al.empty_new_btn.right() - 8.0).abs() < 0.01);
        let pair_center = (al.empty_new_btn.x + al.empty_import_btn.right()) * 0.5;
        assert!((pair_center - al.empty_card.center_x()).abs() < 0.01);

        // Doc menu has 5 items (Rename, Duplicate, Import, Export, Delete) and frame menu has 5 (4 Shift Copy + Apply Times to All Frames).
        view.anim_doc_menu_open = true;
        assert_eq!(view.active_anim_popup_rect(&al, bounds, Locale::EnUs).1, 5);
        view.close_all_popups();
        view.anim_frame_menu_open = true;
        let (frame_popup, frame_count) = view.active_anim_popup_rect(&al, bounds, Locale::EnUs);
        assert_eq!(frame_count, 5);
        assert!(frame_popup.width >= 260.0);

        // Undo/redo follows real editor history across canvas strokes and timing edits, and inline rename updates the doc.
        view.add_animation_frame();
        let sel = view.editor.selected_frame;
        assert!(view.begin_inline_rename_animation());
        assert_eq!(view.anim_rename_index, Some(0));
        assert!(view.handle_char('X'));
        assert!(view.handle_key_down(0x0D, &HwViewContext::default()));
        assert_eq!(view.anim_rename_index, None);
        assert_eq!(view.active_animation_name(), "X");
        assert!(view.rename_animation_document(0, "My Custom Loop"));
        assert_eq!(view.active_animation_name(), "My Custom Loop");
        view.anim_hold_box.set_text("1500");
        assert!(view.commit_anim_timing_boxes());
        assert_eq!(view.editor.frames[sel].hold_ms, 1500);
        assert!(view.can_undo_animation());
        assert!(view.undo_animation());
        assert_eq!(view.editor.frames[sel].hold_ms, 250);
        assert!(view.can_redo_animation());
        assert!(view.redo_animation());
        assert_eq!(view.editor.frames[sel].hold_ms, 1500);
    }

    #[test]
    fn gallery_loop_menu_supports_5_10_20_seconds_on_button_and_right_click() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let gl = view.gallery_layout(bounds, content_top, &ctx);

        // Select compatible animated effect "rainbow".
        view.selected_effect_id = "rainbow".to_string();
        view.active_effect = view.effect_kind_for_id("rainbow");
        assert!(view.can_edit_selected_as_animation());

        // Clicking Edit as Animation opens the compact ms loop textbox popup.
        assert!(view.handle_pointer_down(
            DipPoint::new(gl.customize_rect.center_x(), gl.customize_rect.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.gallery_anim_menu_open);
        assert!(!view.gallery_anim_menu_from_context);
        let menu = view.gallery_anim_menu_layout(bounds);
        view.gallery_anim_custom_ms_box.set_text("5000");
        assert!(view.handle_pointer_down(
            DipPoint::new(menu.apply_btn.center_x(), menu.apply_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.gallery_anim_menu_open);
        assert_eq!(view.editor.workspace_tab, LightingWorkspaceTab::Animations);
        assert!(!view.active_animation_name().contains("(5s)"));
        let total_ms_5s: u32 = view
            .editor
            .frames
            .iter()
            .map(|f| f.hold_ms + f.fade_ms)
            .sum();
        assert_eq!(total_ms_5s, 5_000);

        // Incompatible effects cannot be edited as animation.
        assert!(!view.can_edit_effect_as_animation("static"));
        assert!(!view.can_edit_effect_as_animation("animation"));
        assert!(!view.can_edit_effect_as_animation("screen-mirror"));
        assert!(!view.can_edit_effect_as_animation("kb-wave"));

        // Right-clicking a compatible gallery tile opens the same compact ms textbox popup.
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        let filtered = view.filtered_gallery_indices(ctx.locale);
        let rainbow_vis = filtered
            .iter()
            .position(|&idx| view.gallery_entries[idx].id == "rainbow")
            .expect("rainbow visible in gallery");
        let tile = gallery_tile_rect(&gl, rainbow_vis, 0.0);
        assert!(view.handle_pointer_down(
            DipPoint::new(tile.center_x(), tile.center_y()),
            MouseButton::Right,
            bounds,
            &ctx,
        ));
        assert!(view.gallery_anim_menu_open);
        assert!(view.gallery_anim_menu_from_context);
        let ctx_menu = view.gallery_anim_menu_layout(bounds);
        view.gallery_anim_custom_ms_box.set_text("10000");
        assert!(view.handle_pointer_down(
            DipPoint::new(ctx_menu.apply_btn.center_x(), ctx_menu.apply_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        let total_ms_10s: u32 = view
            .editor
            .frames
            .iter()
            .map(|f| f.hold_ms + f.fade_ms)
            .sum();
        assert_eq!(total_ms_10s, 10_000);
        assert!(view.edit_effect_as_animation("rainbow", 20.0));
        let total_ms_20s: u32 = view
            .editor
            .frames
            .iter()
            .map(|f| f.hold_ms + f.fade_ms)
            .sum();
        assert_eq!(total_ms_20s, 20_000);

        // Custom ms input inside the popup creates exact custom-duration loop (e.g. 2500 ms).
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        assert!(view.handle_pointer_down(
            DipPoint::new(gl.customize_rect.center_x(), gl.customize_rect.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        let menu = view.gallery_anim_menu_layout(bounds);
        assert!(view.wants_text_cursor(
            DipPoint::new(menu.custom_box.center_x(), menu.custom_box.center_y()),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_down(
            DipPoint::new(menu.custom_box.center_x(), menu.custom_box.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.gallery_anim_menu_open);
        assert!(view.gallery_anim_custom_ms_box.focused);
        view.gallery_anim_custom_ms_box.set_text("2500");
        assert!(view.handle_pointer_down(
            DipPoint::new(menu.apply_btn.center_x(), menu.apply_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.gallery_anim_menu_open);
        let custom_ms: u32 = view
            .editor
            .frames
            .iter()
            .map(|f| f.hold_ms + f.fade_ms)
            .sum();
        assert_eq!(custom_ms, 2_500);
    }

    #[test]
    fn typing_overlay_options_are_topology_filtered_and_recompute() {
        let mut view = KeyboardLightingView::new(0, true);
        let per_key = view.typing_overlay_choices().to_vec();
        assert_eq!(per_key[0], ("none".to_string(), "Off".to_string()));
        assert!(
            per_key.len() > 10,
            "per-key keyboard should expose all overlay-capable effects"
        );
        assert!(per_key.iter().any(|(id, _)| id == "ripple"));
        assert!(per_key.iter().any(|(id, _)| id == "typing-lightning"));

        // Select an overlay only valid on per-key, then switch to 4-zone -> resets to Off (0).
        let pk_idx = per_key
            .iter()
            .position(|(id, _)| id == "typing-lightning")
            .unwrap();
        view.select_typing_overlay_by_index(pk_idx);
        view.set_anim_typing_overlay(pk_idx);

        view.set_keyboard_zone_count(4);
        let four_zone = view.typing_overlay_choices().to_vec();
        assert_eq!(four_zone[0], ("none".to_string(), "Off".to_string()));
        assert!(four_zone.iter().any(|(id, _)| id == "nitro-type-flash"));
        assert!(four_zone.iter().any(|(id, _)| id == "nitro-type-ripple"));
        assert!(four_zone.iter().any(|(id, _)| id == "nitro-type-heat"));
        assert!(!four_zone.iter().any(|(id, _)| id == "typing-lightning"));
        assert_eq!(view.selected_typing_overlay_index, 0);
        assert_eq!(view.anim_typing_overlay_index, 0);

        // Switching to 3-zone keeps the zone overlay IDs and preserves a valid selection.
        view.select_typing_overlay_by_index(1);
        let chosen_id = view.typing_overlay_choices()[1].0.clone();
        view.set_keyboard_zone_count(3);
        let three_zone = view.typing_overlay_choices().to_vec();
        assert_eq!(three_zone[0], ("none".to_string(), "Off".to_string()));
        assert_eq!(
            view.typing_overlay_choices()[view.selected_typing_overlay_index].0,
            chosen_id
        );
    }

    #[test]
    fn gallery_scrollbar_has_balanced_gutter_and_edge_padding() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let gl = view.gallery_layout(bounds, content_top, &ctx);

        let gap_left = gl.scrollbar_track.x - gl.viewport.right();
        let gap_right = gl.card.right() - gl.scrollbar_track.right();
        assert!(gap_left >= 8.0, "tiles should not crowd scrollbar track");
        assert!(
            gap_right >= 10.0,
            "scrollbar track must not jam against card border"
        );
        assert!((gap_left - gap_right).abs() <= 4.0);
    }

    #[test]
    fn paint_tools_hidden_on_non_static_modes_and_paint_resets_preset_to_custom() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        // Default startup mode is Mode (paint tools hidden until Static Color is selected).
        assert_eq!(view.selected_effect_id, "mode");
        assert!(!view.show_paint_tools());
        view.select_effect_by_index(1); // Static Color
        assert!(view.show_paint_tools());

        // Painting a key with a new color resets preset theme dropdown to "Custom" (index 0).
        view.select_static_preset_by_index(1);
        assert_eq!(view.selected_static_preset_index, 1);
        view.color_wheel.selected = Rgba::from_rgb(0xFF, 0x20, 0x40);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        let (_, _, _, content_top) = view.nav_geometry(bounds);
        let ll = view.lighting_card_layout(bounds, content_top);
        let k0 = view
            .keyboard_canvas
            .key_screen_rect(ll.canvas_rect, &view.keyboard_canvas.placements()[0]);
        view.handle_canvas_pointer_down(
            ll.canvas_rect,
            DipPoint::new(k0.center_x(), k0.center_y()),
            false,
        );
        view.keyboard_canvas.end_drag();
        assert_eq!(view.selected_static_preset_index, 0);

        // Selecting Custom Animation hides Paint/Erase and color controls on Lighting tab.
        let anim_idx = view
            .effect_choices()
            .iter()
            .position(|(id, _, _)| id == "animation")
            .expect("animation effect choice");
        view.select_effect_by_index(anim_idx);
        assert!(!view.show_paint_tools());
        assert!(!view.visibility().show_colors_section);
        assert!(!view.keyboard_canvas.interactive);
        assert!(!view.handle_pointer_down(
            DipPoint::new(ll.erase_btn.center_x(), ll.erase_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));

        // Animations tab restores canvas interactivity for frame editing.
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        view.add_animation_frame();
        assert!(view.keyboard_canvas.interactive);
    }

    #[test]
    fn header_power_button_is_inverted_and_secondary_modes_emit_action() {
        let theme = preysense_ui::theme::ThemeTokens::default();
        let (on_bg, on_border, on_fg) = header_power_button_visuals(true, false, false, &theme);
        let (off_bg, off_border, off_fg) = header_power_button_visuals(false, false, false, &theme);
        let (pressed_bg, _, pressed_fg) = header_power_button_visuals(true, false, true, &theme);
        assert_eq!(on_bg, theme.accent);
        assert_eq!(on_fg, theme.text_on_accent);
        assert_ne!(pressed_bg, on_bg);
        assert_eq!(pressed_fg, theme.text_on_accent);
        assert!(on_border.is_none());
        assert_ne!(on_bg, off_bg);
        assert_eq!(off_fg, theme.text_muted);
        assert!(off_border.is_none());

        // The header controls power independently of the current effect.
        let mut view = KeyboardLightingView::new(0, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::TurboKey,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ]);
        view.select_device_tab(LightingDeviceTab::TurboKey);
        assert!(view.is_current_device_power_on());

        let turbo_opts = view.secondary_mode_options_for(LightingDeviceTab::TurboKey);
        assert!(
            turbo_opts
                .iter()
                .any(|o| o.kind == SecondaryLightingModeKind::FollowMode)
        );
        assert!(
            turbo_opts
                .iter()
                .any(|o| o.kind == SecondaryLightingModeKind::SyncWithKeyboard)
        );
        assert!(turbo_opts.iter().all(|o| o.label != "Off"));
        view.set_device_off(true);
        assert!(view.is_current_device_off());
        assert!(!view.is_current_device_power_on());
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SetLightingOff {
                device: LightingTargetDevice::TurboKey,
                ..
            }
        )));
    }

    #[test]
    fn shared_palette_and_hex_input_keep_device_colors_independent() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(4, true);
        let keyboard = LightingDeviceTab::Keyboard;
        let cover = LightingDeviceTab::CoverLogo;
        let bar = LightingDeviceTab::LightBar;
        view.set_available_devices(vec![keyboard, cover, bar]);
        for tab in [cover, bar] {
            view.set_secondary_device(
                tab,
                &preysense_lighting::transports::LightingDeviceInfo {
                    id: String::new(),
                    name: String::new(),
                    kind: String::new(),
                    leds: vec![],
                    details: String::new(),
                    modes: preysense_lighting::build_ec_logo_modes(),
                },
            );
            view.select_device_tab(tab);
            assert!(view.select_secondary_mode_by_index(2));
        }
        view.drain_actions();
        let keyboard_color = view.color_wheel.selected;
        let bounds = view.effective_bounds(&ctx);
        let (origin, width) = view
            .secondary_layout(bounds, view.nav_geometry(bounds).3)
            .swatch_area()
            .unwrap();
        let center = |r: DipRect| DipPoint::new(r.center_x(), r.center_y());
        let hex = center(swatch_hex_rect(origin, width));
        assert!(view.wants_text_cursor(hex, bounds, &ctx));
        assert!(view.handle_pointer_down(hex, MouseButton::Left, bounds, &ctx));
        assert!(view.hex_input.selected_range().is_none());
        assert!(view.handle_pointer_down(hex, MouseButton::Left, bounds, &ctx));
        for ch in "#aB1234".chars() {
            assert!(view.handle_char(ch));
        }
        assert!(view.handle_key_down(0x0D, &ctx));
        let color = quick_swatch_color(0xAB1234);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SetLightingColorSlot {
                device: LightingTargetDevice::LightBar,
                slot: 0,
                color,
            }]
        );
        let add = center(swatch_slot_rect(
            origin,
            width,
            view.visible_custom_swatches().len(),
        ));
        assert!(view.handle_pointer_down(add, MouseButton::Left, bounds, &ctx));
        assert!(
            matches!(view.drain_actions().as_slice(), [HwViewAction::SaveCustomSwatches(colors)]
            if colors.last() == Some(&0xAB1234))
        );
        view.select_device_tab(keyboard);
        assert_eq!(view.hex_input.text(), keyboard_color.to_rgb_hex());
        assert!(view.visible_custom_swatches().contains(&0xAB1234));
        view.select_device_tab(cover);
        assert_ne!(view.hex_input.text(), "#AB1234");
        assert!(view.handle_pointer_down(add, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.hex_input.text(), "#AB1234");
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SetLightingColorSlot {
                device: LightingTargetDevice::CoverLogo,
                slot: 0,
                color,
            }]
        );
        assert!(view.handle_pointer_down(hex, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_down(hex, MouseButton::Left, bounds, &ctx));
        view.handle_char('F');
        assert!(!view.handle_key_down(0x1B, &ctx));
        assert_eq!(view.hex_input.text(), "F");
        assert!(view.drain_actions().is_empty());
        assert!(view.handle_pointer_down(add, MouseButton::Right, bounds, &ctx));
        view.select_device_tab(bar);
        assert!(!view.visible_custom_swatches().contains(&0xAB1234));
        assert_eq!(view.hex_input.text(), "#AB1234");
    }

    #[test]
    fn multi_led_bar_has_dynamic_effects_and_a_single_sync_action() {
        use preysense_lighting::transports::{LightingDeviceInfo, LightingLedInfo};
        let mut v = KeyboardLightingView::new(0,true);
        let tab = LightingDeviceTab::LightBar;
        v.set_available_devices(vec![LightingDeviceTab::Keyboard,tab]);
        v.set_secondary_device(tab,&LightingDeviceInfo{
            id:"bar".into(),kind:"LightBar".into(),name:"Light Bar".into(),details:String::new(),
            leds:(0..8).map(|index|LightingLedInfo{index,name:format!("LED {index}")}).collect(),
            modes:preysense_lighting::transports::build_ec_modes(false,8),
        });
        v.select_device_tab(tab);
        let modes=v.secondary_mode_options_for(tab);
        assert!(modes.iter().any(|o|o.kind == SecondaryLightingModeKind::SoftwareEffect));
        let index=modes.iter().position(|o|o.supports_per_led()).expect("direct mode");
        v.select_secondary_mode_by_index(index);
        let _ = v.drain_actions();
        assert!(v.show_sync_all_leds());
        assert!(v.secondary_preview.show_interactive_leds);
        let original = v.secondary_preview.led_colors[0].clone();
        v.secondary_preview.selected_led_index = Some(2);
        let color = Rgba::from_rgb(1,2,3);
        v.set_secondary_color(color,true);
        assert_eq!(v.secondary_preview.led_colors[0],original);
        assert_eq!(v.secondary_preview.led_colors[2],color.to_rgb_hex());
        assert_eq!(v.drain_actions(),vec![HwViewAction::SetLightBarLed{index:2,color}]);
        v.set_sync_all_bar_leds(true);
        v.set_sync_all_bar_leds(true);
        assert!(v.secondary_preview.sync_all_leds);
        assert_eq!(v.drain_actions(),vec![HwViewAction::SetSyncAllBarLeds(true)]);
    }

    #[test]
    fn secondary_wheels_follow_discovered_modes_and_commit_only_to_the_active_device() {
        use preysense_lighting::transports::LightingDeviceInfo;
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        let tabs = [
            LightingDeviceTab::TurboKey,
            LightingDeviceTab::CoverLogo,
            LightingDeviceTab::LightBar,
        ];
        view.set_available_devices(tabs.to_vec());
        for tab in tabs {
            let modes = match tab {
                LightingDeviceTab::LightBar => {
                    preysense_lighting::devices::build_darfon_lightbar_modes()
                }
                LightingDeviceTab::CoverLogo => preysense_lighting::build_darfon_cover_logo_modes(),
                _ => preysense_lighting::build_ec_logo_modes(),
            };
            view.set_secondary_device(
                tab,
                &LightingDeviceInfo {
                    id: String::new(),
                    kind: String::new(),
                    name: String::new(),
                    leds: vec![],
                    details: String::new(),
                    modes,
                },
            );
            view.select_device_tab(tab);
            let options = view.secondary_mode_options_for(tab);
            assert!(
                options
                    .iter()
                    .all(|opt| !matches!(opt.label.as_str(), "Off" | "Meteor" | "Twinkling"))
            );
            let static_idx = options.iter().position(|o| o.label == "Static").unwrap();
            let fixed_idx = options
                .iter()
                .position(|o| {
                    !o.supports_color_fields && o.kind == SecondaryLightingModeKind::DeviceMode
                })
                .unwrap();
            view.select_secondary_mode_by_index(fixed_idx);
            assert!(!view.secondary_has_color());
            view.select_secondary_mode_by_index(static_idx);
            let bounds = view.effective_bounds(&ctx);
            let layout = view.secondary_layout(bounds, view.nav_geometry(bounds).3);
            let wheel = layout.wheel.unwrap();
            let card = layout.color_card.unwrap();
            assert_eq!(card.width, layout.controls_card.width);
            assert!(card.x > layout.controls_card.right());
            assert!(card.x < wheel.x && wheel.right() < card.right());
            assert!(layout.mode_combo.right() < wheel.x);
            assert!(layout.brightness_track.right() < wheel.x);
            view.drain_actions();
            let p = DipPoint::new(wheel.center_x() + 20.0, wheel.center_y());
            assert!(view.handle_pointer_down(p, MouseButton::Left, bounds, &ctx));
            assert!(view.drain_actions().is_empty());
            assert!(view.handle_pointer_up(p, MouseButton::Left, bounds, &ctx));
            assert_eq!(
                view.drain_actions(),
                [HwViewAction::SetLightingColorSlot {
                    device: to_lighting_target(tab),
                    slot: 0,
                    color: view.secondary_wheel.selected,
                }]
            );
        }
        view.select_device_tab(LightingDeviceTab::CoverLogo);
        let wave = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.label == "Wave")
            .unwrap();
        view.select_secondary_mode_by_index(wave);
        assert!(!view.secondary_has_color());
    }

    #[test]
    fn secondary_cover_logo_and_turbo_key_spacing_matches_keyboard_and_collapses_empty_tail() {
        let mut view = KeyboardLightingView::new(0, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::TurboKey,
            LightingDeviceTab::CoverLogo,
        ]);
        let bounds = DipRect::new(0.0, 0.0, 940.0, 600.0);
        for tab in [LightingDeviceTab::TurboKey, LightingDeviceTab::CoverLogo] {
            view.select_device_tab(tab);
            let sync_idx = view
                .secondary_mode_options_for(tab)
                .iter()
                .position(|o| o.kind == SecondaryLightingModeKind::SyncWithKeyboard)
                .expect("Sync with Keyboard mode present");
            assert!(view.select_secondary_mode_by_index(sync_idx));
            let layout = view.secondary_layout(bounds, 70.0);
            // Preview card header padding and gap match Keyboard deck (8 DIP outer, 6 DIP gap).
            assert_eq!(layout.header_row.y - layout.preview_card.y, 8.0);
            assert_eq!(layout.preview_well.y - layout.header_row.bottom(), 6.0);
            assert_eq!(
                layout.preview_card.bottom() - layout.preview_well.bottom(),
                8.0
            );
            // Controls card wraps tightly around title + Effect row when Brightness is hidden.
            let pad = SpacingTokens::CARD_PADDING;
            assert_eq!(
                layout.controls_card.bottom() - layout.mode_row.bottom(),
                pad
            );
            assert_eq!(layout.controls_card.height, pad * 2.0 + 60.0);
            assert!(layout.color_card.is_none());
            assert_eq!(layout.controls_card.width, layout.preview_card.width);
        }
    }

    #[test]
    fn clicking_add_swatch_from_focused_hex_never_applies_lighting_to_keyboard() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        let breathing_idx = view
            .effect_choices()
            .iter()
            .position(|(id, _, _)| id == "breathing")
            .unwrap();
        view.select_effect_by_index(breathing_idx);
        let _ = view.drain_actions();

        let bounds = view.effective_bounds(&ctx);
        let content_top = view.nav_geometry(bounds).3;
        let layout = view.lighting_card_layout(bounds, content_top);
        let hex_r = layout.hex_rect.expect("hex rect visible");
        let sw_origin = layout.swatch_origin.expect("swatch origin visible");
        let add_r = swatch_slot_rect(
            sw_origin,
            layout.swatch_width,
            view.visible_custom_swatches().len(),
        );

        // Focus hex input, type a fresh color, and click `+` to save the swatch.
        assert!(view.handle_pointer_down(
            DipPoint::new(hex_r.center_x(), hex_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.hex_input.selected_range().is_none());
        assert!(view.handle_pointer_down(
            DipPoint::new(hex_r.center_x(), hex_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        for ch in "#123456".chars() {
            assert!(view.handle_char(ch));
        }
        assert!(view.handle_pointer_down(
            DipPoint::new(add_r.center_x(), add_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));

        let actions = view.drain_actions();
        assert!(
            matches!(actions.as_slice(), [HwViewAction::SaveCustomSwatches(colors)] if colors.last() == Some(&0x123456)),
            "clicking `+` must emit only SaveCustomSwatches without applying lighting: {actions:?}"
        );
    }

    #[test]
    fn overlay_settings_popup_exposes_color_wheel_hex_swatches_and_isolates_text_cursor() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        assert!(!view.show_typing_overlay(), "firmware effects cannot compose typing overlays");
        view.selected_effect_id = "static".to_owned();
        view.active_effect = KeyboardEffectKind::StaticColor;
        assert!(view.show_typing_overlay());
        // Select a typing overlay that exposes manual color controls in its settings popup.
        let ov_idx = (0..view.typing_overlay_choices.len())
            .find(|&idx| {
                view.select_typing_overlay_by_index(idx);
                view.show_overlay_settings_button()
                    && view.active_overlay_color_caps().color_slot_count > 0
            })
            .expect("at least one typing overlay supports manual color");
        view.select_typing_overlay_by_index(ov_idx);
        let _ = view.drain_actions();

        let bounds = view.effective_bounds(&ctx);
        let content_top = view.nav_geometry(bounds).3;
        let base_layout = view.lighting_card_layout(bounds, content_top);
        let gear = base_layout.overlay_settings_btn.expect("gear visible");
        assert!(view.handle_pointer_down(
            DipPoint::new(gear.center_x(), gear.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.overlay_settings_popup_open);

        let pop_layout = view.lighting_card_layout(bounds, content_top);
        let pop = pop_layout.overlay_settings_popup.expect("popup rect");
        let wheel_r = pop_layout.overlay_wheel_rect.expect("overlay wheel");
        let hex_r = pop_layout.overlay_hex_rect.expect("overlay hex");
        let sw_origin = pop_layout.overlay_swatch_origin.expect("overlay swatches");
        assert!(pop.width >= 300.0);
        assert!(wheel_r.width >= 120.0);

        // Text cursor is allowed on overlay hex input, NOT on the underlying card hex input.
        assert!(view.wants_text_cursor(
            DipPoint::new(hex_r.center_x(), hex_r.center_y()),
            bounds,
            &ctx,
        ));
        if let Some(bg_hex) = pop_layout.hex_rect {
            assert!(!view.wants_text_cursor(
                DipPoint::new(bg_hex.center_x(), bg_hex.center_y()),
                bounds,
                &ctx,
            ));
        }

        // Typing hex + Enter emits SetTypingOverlayColor.
        assert!(view.handle_pointer_down(
            DipPoint::new(hex_r.center_x(), hex_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.overlay_hex_input.selected_range().is_none());
        assert!(view.handle_pointer_down(
            DipPoint::new(hex_r.center_x(), hex_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        for ch in "#44AAEE".chars() {
            assert!(view.handle_char(ch));
        }
        assert!(view.handle_key_down(0x0D, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetTypingOverlayColor(Rgba::from_rgb(
                0x44, 0xAA, 0xEE
            ))]
        );

        // Clicking `+` inside overlay popup adds to shared custom swatches without re-emitting overlay color.
        let add_r = swatch_slot_rect(
            sw_origin,
            pop_layout.overlay_swatch_width,
            view.visible_custom_swatches().len(),
        );
        assert!(view.handle_pointer_down(
            DipPoint::new(add_r.center_x(), add_r.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(matches!(
            view.drain_actions().as_slice(),
            [HwViewAction::SaveCustomSwatches(colors)] if colors.last() == Some(&0x44AAEE)
        ));
    }

    #[test]
    fn animations_timeline_scrolls_inserts_after_selected_and_unifies_dropdown_widths() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        let bounds = DipRect::new(0.0, 0.0, 940.0, 900.0);
        view.last_bounds.set(Some(bounds));
        view.last_locale.set(ctx.locale);

        // Add 3 distinct frames; selecting frame 0 and adding/pasting must insert at index 1 (never jump to end).
        view.add_animation_frame();
        view.editor.frames[0].hold_ms = 111;
        view.add_animation_frame();
        view.editor.frames[1].hold_ms = 222;
        view.add_animation_frame();
        view.editor.frames[2].hold_ms = 333;

        view.select_animation_frame(0);
        view.add_animation_frame();
        assert_eq!(view.editor.selected_frame, 1);
        assert_eq!(view.editor.frames.len(), 4);
        assert_eq!(view.editor.frames[0].hold_ms, 111);
        assert_eq!(view.editor.frames[1].hold_ms, 250);
        assert_eq!(view.editor.frames[2].hold_ms, 222);

        // Paste also inserts right after selected frame.
        view.anim_copied_frame = Some(AnimationFrameState {
            hold_ms: 777,
            fade_ms: 40,
            cells: vec![[0; 3]; 128],
        });
        view.select_animation_frame(0);
        let content_top = view.nav_geometry(bounds).3;
        let al = view.animations_layout(bounds, content_top);
        assert!(view.handle_pointer_down(
            DipPoint::new(al.strip_paste_btn.center_x(), al.strip_paste_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert_eq!(view.editor.selected_frame, 1);
        assert_eq!(view.editor.frames[1].hold_ms, 777);

        // Music Sync and Typing Effect Overlay share one wide dropdown width.
        assert_eq!(al.music_combo.width, al.typing_combo.width);
        assert!(al.music_combo.width >= 180.0);

        // Apply Times to All Frames works through the 5th item of the `...` menu.
        view.anim_hold_box.set_text("550");
        view.anim_fade_box.set_text("90");
        assert!(view.commit_anim_timing_boxes());
        assert!(view.handle_pointer_down(
            DipPoint::new(al.strip_menu_btn.center_x(), al.strip_menu_btn.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        let (menu_popup, menu_count) = view.active_anim_popup_rect(&al, bounds, ctx.locale);
        assert_eq!(menu_count, 5);
        assert!(menu_popup.width >= 260.0);
        let apply_all_row = dropdown_item_rect_for_count(menu_popup, menu_count, 4);
        assert!(view.handle_pointer_down(
            DipPoint::new(apply_all_row.center_x(), apply_all_row.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(
            view.editor
                .frames
                .iter()
                .all(|f| f.hold_ms == 550 && f.fade_ms == 90)
        );

        // Adding enough frames enables horizontal mouse-wheel scrolling across all frames.
        for _ in 0..12 {
            view.add_animation_frame();
        }
        view.anim_timeline_scroll_x = 0.0;
        let al_many = view.animations_layout(bounds, content_top);
        assert_eq!(al_many.thumb_rects.len(), view.editor.frames.len());
        assert!(al_many.strip_max_scroll > 50.0);
        assert!(view.handle_mouse_wheel(
            DipPoint::new(
                al_many.strip_viewport.center_x(),
                al_many.strip_viewport.center_y()
            ),
            -1.0,
            bounds,
            &ctx,
        ));
        assert!(view.anim_timeline_scroll_x > 0.0);
    }

    #[test]
    fn mode_effect_displays_mode_preview_color_and_clears_when_off() {
        let mut view = KeyboardLightingView::new(4, true);
        view.set_preview_active(true);
        view.selected_effect_id = "mode".to_string();
        let turbo_rgb = LightingRgb::new(255, 64, 32);
        view.set_mode_preview_color(Some(turbo_rgb));
        assert!(
            view.keyboard_canvas
                .live_frame()
                .iter()
                .all(|&c| c == turbo_rgb),
            "Effect=Mode should fill keyboard preview with the active mode color"
        );
        view.keyboard_off = true;
        view.restore_keyboard_preview();
        assert!(
            view.keyboard_canvas
                .live_frame()
                .iter()
                .all(|&c| c == LightingRgb::BLACK),
            "Power off should clear Mode keyboard preview"
        );
    }

    #[test]
    fn cover_logo_follow_mode_updates_preview_color_and_keyboard_cursor_respects_interactive() {
        let mut view = KeyboardLightingView::new(4, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
        ]);
        let mode_rgb = LightingRgb::new(0xFF, 0x33, 0x11);
        view.set_mode_preview_color(Some(mode_rgb));
        view.select_device_tab(LightingDeviceTab::CoverLogo);

        // Select a non-FollowMode option (Wave) with a different static color, then switch back to FollowMode.
        if let Some(wave_idx) = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.kind != SecondaryLightingModeKind::FollowMode)
        {
            view.secondary_devices[1].color = Rgba::from_rgb(0x11, 0x22, 0x33);
            view.select_secondary_mode_by_index(wave_idx);
        }
        let follow_idx = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.kind == SecondaryLightingModeKind::FollowMode)
            .expect("FollowMode option");
        view.select_secondary_mode_by_index(follow_idx);
        assert_eq!(view.secondary_preview.color_hex, "#FF3311");
        assert_eq!(
            view.secondary_preview.effect_mode,
            SecondaryPreviewEffectKind::Static
        );

        // Keyboard preview cursor is centralized on RgbKeyboardCanvas::cursor_at.
        let rect = DipRect::new(10.0, 20.0, 400.0, 200.0);
        let inside = DipPoint::new(50.0, 50.0);
        view.keyboard_canvas.interactive = false;
        assert_eq!(view.keyboard_canvas.cursor_at(inside, rect), None);
        view.keyboard_canvas.interactive = true;
        assert_eq!(
            view.keyboard_canvas.cursor_at(inside, rect),
            Some(preysense_ui::window::CursorKind::Hand)
        );
    }

    #[test]
    fn zone_gallery_hardware_modes_resolve_to_discovered_hid_opcodes_and_preview_kinds() {
        let mut view = KeyboardLightingView::new(4, true);
        // Exact AcerHidLightingDevice (PHN16S-71) mode table from AcerHidLightingProtocol.
        view.set_hardware_effects(vec![
            ("hw:-1".into(), "Custom colors".into(), true),
            ("hw:2".into(), "Static".into(), true),
            ("hw:4".into(), "Breathing".into(), true),
            ("hw:5".into(), "Neon".into(), false),
            ("hw:7".into(), "Wave".into(), false),
            ("hw:8".into(), "Shifting".into(), true),
            ("hw:9".into(), "Zoom".into(), false),
            ("hw:10".into(), "Meteor".into(), true),
            ("hw:11".into(), "Twinkling".into(), false),
        ]);
        for (gallery_id, expected_hw, expected_preview) in [
            ("kb-breathing", "hw:4", "kb-breathing"),
            ("kb-neon", "hw:5", "kb-neon"),
            ("kb-wave", "hw:7", "kb-wave"),
            ("kb-ripple", "hw:8", "kb-ripple"),
            ("kb-zoom", "hw:9", "kb-zoom"),
            ("kb-snake", "hw:10", "kb-snake"),
            ("kb-disco", "hw:11", "kb-disco"),
        ] {
            assert_eq!(
                view.resolve_zone_gallery_hw_id(gallery_id).as_deref(),
                Some(expected_hw),
                "{gallery_id} must resolve to discovered HID mode {expected_hw}"
            );
            view.selected_effect_id = expected_hw.to_owned();
            assert_eq!(
                view.hardware_preview_gallery_id(),
                Some(expected_preview),
                "{expected_hw} preview must match its discovered mode name"
            );
            let gallery_name = ZONE_HARDWARE_GALLERY_EFFECTS
                .iter()
                .find(|&&(gid, _, _, _)| gid == gallery_id)
                .map(|&(_, name, _, _)| name)
                .unwrap();
            let dropdown_name = view
                .effect_choices()
                .into_iter()
                .find(|(id, _, _)| id == expected_hw)
                .map(|(_, label, _)| label)
                .expect("discovered hardware mode present in Lighting dropdown");
            assert_eq!(
                dropdown_name, gallery_name,
                "{expected_hw} dropdown name must match Effect Gallery tile name"
            );
        }

        // Verify Lighting-tab keyboard preview uses the faithful C# HardwarePreviewEffects:
        // Breathing cycles to a distinct hue each 3s breath cycle.
        view.speed_slider.set_value_from_code(5.0);
        view.set_hardware_effect_speed_caps([
            ("hw:2".into(), false),
            ("hw:4".into(), true),
            ("hw:5".into(), true),
            ("hw:7".into(), true),
            ("hw:8".into(), true),
            ("hw:9".into(), true),
            ("hw:10".into(), true),
            ("hw:11".into(), true),
        ]);
        for expected_hw in ["hw:4", "hw:5", "hw:7", "hw:8", "hw:9", "hw:10", "hw:11"] {
            view.selected_effect_id = expected_hw.to_owned();
            view.active_effect = view.effect_kind_for_id(expected_hw);
            let vis = view.visibility();
            assert!(
                vis.show_speed_slider,
                "{expected_hw} must show the speed slider when advertised as speed-capable"
            );
            assert!(
                !vis.show_colors_section && !vis.show_color_wheel,
                "{expected_hw} must not enable color wheel/swatches for hardware effects"
            );
        }
        view.selected_effect_id = "hw:2".to_owned();
        view.active_effect = view.effect_kind_for_id("hw:2");
        assert!(!view.visibility().show_speed_slider);
        assert!(!view.visibility().show_colors_section);
        view.selected_effect_id = "mode".to_owned();
        view.active_effect = view.effect_kind_for_id("mode");
        assert!(!view.visibility().show_speed_slider);
        assert!(!view.visibility().show_colors_section);
        view.selected_effect_id = "animation".to_owned();
        view.active_effect = view.effect_kind_for_id("animation");
        assert!(!view.visibility().show_colors_section);
        assert!(!view.visibility().show_speed_slider);
        view.selected_effect_id = "hw:4".to_owned();
        view.active_effect = view.effect_kind_for_id("hw:4");
        view.set_preview_active(true);
        let b0 = view.render_hardware_mock_frame(1.5, 0.016).expect("breathing cycle 0");
        let b1 = view.render_hardware_mock_frame(4.5, 0.016).expect("breathing cycle 1");
        assert_ne!(b0, b1, "hardware breathing preview must cycle colors across breaths");

        // Ripple (hw:8 / Shifting) and Snake (hw:10 / Meteor) render distinct animations.
        view.selected_effect_id = "hw:8".to_owned();
        let r0 = view.render_hardware_mock_frame(0.5, 0.016).expect("ripple preview");
        view.selected_effect_id = "hw:10".to_owned();
        let s0 = view.render_hardware_mock_frame(0.5, 0.016).expect("snake preview");
        assert_ne!(r0, s0, "ripple and snake hardware previews must be distinct");

        // Off clears the preview and releases cached effect state.
        view.keyboard_off = true;
        assert!(view.render_hardware_mock_frame(0.5, 0.016).is_none());
        assert!(view.hw_preview_thumb.is_none());
        view.keyboard_off = false;

        // Legacy EC 4-zone mode table (1..=7) continues to resolve 1-to-1.
        view.set_hardware_effects(vec![
            ("hw:1".into(), "Breathing".into(), true),
            ("hw:2".into(), "Neon".into(), false),
            ("hw:3".into(), "Wave".into(), false),
            ("hw:4".into(), "Ripple".into(), true),
            ("hw:5".into(), "Zoom".into(), false),
            ("hw:6".into(), "Snake".into(), true),
            ("hw:7".into(), "Disco".into(), false),
        ]);
        assert_eq!(
            view.resolve_zone_gallery_hw_id("kb-breathing").as_deref(),
            Some("hw:1")
        );
        assert_eq!(
            view.resolve_zone_gallery_hw_id("kb-ripple").as_deref(),
            Some("hw:4")
        );
        assert_eq!(
            view.resolve_zone_gallery_hw_id("kb-snake").as_deref(),
            Some("hw:6")
        );
        assert_eq!(
            view.resolve_zone_gallery_hw_id("kb-disco").as_deref(),
            Some("hw:7")
        );
    }

    #[test]
    fn effect_choices_cache_invalidates_and_overlay_auto_only_disables_manual_colors() {
        let mut view = KeyboardLightingView::new(0, true);
        view.set_keyboard_zone_count(0);
        let first = view.effect_choices();
        let second = view.effect_choices();
        assert_eq!(first, second);
        assert!(view.effect_choices_cache.borrow().is_some());

        view.set_hardware_effects(vec![("hw:9".into(), "Pulse".into(), false)]);
        assert!(view.effect_choices_cache.borrow().is_none());
        let after = view.effect_choices();
        assert!(after.iter().any(|(id, _, _)| id == "hw:9"));

        // Find an overlay with `auto_only` if registered and confirm manual color controls disable.
        if let Some(idx) = view
            .typing_overlay_choices
            .iter()
            .position(|(id, _)| effect_color_capabilities(id).auto_only)
        {
            view.selected_typing_overlay_index = idx;
            view.overlay_auto_color = false;
            assert!(view.overlay_manual_colors_disabled());
            assert!(!view.commit_overlay_hex_input());
        }
    }

    #[test]
    fn base_logo_preserves_identity_and_primary_color_on_breathing_unlike_cover_logo() {
        use preysense_lighting::transports::LightingDeviceInfo;
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
        ]);

        // Regular Cover Logo hides color editor on non-static modes like Breathing.
        let cover = LightingDeviceInfo {
            id: "ec-cover-logo".into(),
            name: "Cover Logo".into(),
            kind: "Logo".into(),
            leds: vec![],
            details: String::new(),
            modes: preysense_lighting::build_ec_logo_modes(),
        };
        view.set_secondary_device(LightingDeviceTab::CoverLogo, &cover);
        view.select_device_tab(LightingDeviceTab::CoverLogo);
        assert!(!view.secondary_devices[1].is_base_logo);
        assert_eq!(
            view.secondary_preview.device_kind,
            SecondaryDevicePreviewKind::CoverLogo
        );
        assert_eq!(
            view.resolved_device_tab_label(LightingDeviceTab::CoverLogo, &ctx),
            ctx.tr(StringKey::Cover_Logo)
        );
        let static_idx = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.label == "Static")
            .unwrap();
        let breathing_idx = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.label == "Breathing")
            .unwrap();
        view.select_secondary_mode_by_index(static_idx);
        assert!(view.secondary_has_color());
        view.select_secondary_mode_by_index(breathing_idx);
        assert!(view.secondary_has_color());

        // Base Logo preserves is_base_logo, BaseLogo preview kind, label, and Breathing color.
        let base = LightingDeviceInfo {
            id: "ec-base-logo".into(),
            name: "Base Logo".into(),
            kind: "Logo".into(),
            leds: vec![],
            details: String::new(),
            modes: preysense_lighting::build_ec_logo_modes(),
        };
        view.set_secondary_device(LightingDeviceTab::CoverLogo, &base);
        assert!(view.secondary_devices[1].is_base_logo);
        assert_eq!(
            view.secondary_preview.device_kind,
            SecondaryDevicePreviewKind::BaseLogo
        );
        assert_eq!(
            view.resolved_device_tab_label(LightingDeviceTab::CoverLogo, &ctx),
            ctx.tr(StringKey::Base_Logo)
        );
        let base_breathing_idx = view
            .secondary_mode_options_for(LightingDeviceTab::CoverLogo)
            .iter()
            .position(|o| o.label == "Breathing")
            .unwrap();
        view.select_secondary_mode_by_index(base_breathing_idx);
        assert!(view.secondary_has_color());
        assert!(view.is_current_device_power_on());
    }

    #[test]
    fn keyboard_direction_selector_gates_on_flags_and_emits_action() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(4, true);
        view.set_hardware_effects(vec![
            ("hw:1".into(), "Breathing".into(), true),
            ("hw:3".into(), "Wave".into(), false),
            ("hw:4".into(), "Shifting".into(), false),
        ]);
        let idx_of = |v: &KeyboardLightingView, id: &str| {
            v.effect_choices().iter().position(|(k, _, _)| k == id).unwrap()
        };

        // Fallback flags match C# HW:3 (0x06 -> L/R/U/D) and HW:4 (0x02 -> L/R).
        view.select_effect_by_index(idx_of(&view, "hw:1"));
        assert!(!view.show_keyboard_direction_selector());
        view.select_effect_by_index(idx_of(&view, "hw:3"));
        assert!(view.show_keyboard_direction_selector());
        assert_eq!(view.keyboard_lighting_directions().len(), 4);
        let bounds = view.effective_bounds(&ctx);
        let layout = view.lighting_card_layout(bounds, view.nav_geometry(bounds).3);
        assert!(layout.direction_row.is_some());
        assert!(layout.direction_combo.is_some());

        view.drain_actions();
        assert!(view.select_keyboard_direction_by_index(2)); // Up = 2
        assert_eq!(view.keyboard_direction, 2);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SelectLightingDirection {
                device: LightingTargetDevice::Keyboard,
                direction: 2,
            }]
        );

        view.select_effect_by_index(idx_of(&view, "hw:4"));
        assert!(view.show_keyboard_direction_selector());
        assert_eq!(view.keyboard_lighting_directions().len(), 2);

        // Explicit discovered direction_flags = 0 overrides fallback.
        view.set_hardware_effect_direction_flags([("hw:3".to_string(), 0), ("hw:4".to_string(), 0x08)]);
        assert_eq!(
            view.keyboard_lighting_directions(),
            vec![(4, StringKey::Horizontal), (5, StringKey::Vertical)]
        );
        view.select_effect_by_index(idx_of(&view, "hw:3"));
        assert!(!view.show_keyboard_direction_selector());
    }

    #[test]
    fn software_effect_direction_selector_exposes_supported_directions() {
        let mut view = KeyboardLightingView::new(0, true);
        let idx_of = |v: &KeyboardLightingView, id: &str| {
            v.effect_choices().iter().position(|(k, _, _)| k == id).unwrap()
        };

        // 2D directional software effect exposes all 6 options.
        view.select_effect_by_index(idx_of(&view, "wave"));
        assert!(view.show_keyboard_direction_selector());
        assert_eq!(view.keyboard_lighting_directions().len(), 6);
        view.drain_actions();
        assert!(view.select_keyboard_direction_by_index(2)); // Up = 2
        assert_eq!(view.keyboard_direction, 2);
        assert_eq!(view.gallery_effect_settings().direction, 2);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SelectLightingDirection {
                device: LightingTargetDevice::Keyboard,
                direction: 2,
            }]
        );

        // 1D directional software effect exposes Left/Right.
        view.select_effect_by_index(idx_of(&view, "snake"));
        assert_eq!(
            view.keyboard_lighting_directions(),
            vec![(0, StringKey::Left), (1, StringKey::Right)]
        );

        // Non-directional software effect hides the selector.
        view.select_effect_by_index(idx_of(&view, "breathing"));
        assert!(!view.show_keyboard_direction_selector());
    }

    #[test]
    fn secondary_speed_direction_and_random_colors_layout_and_emit() {
        use preysense_lighting::transports::{LightingDeviceInfo, LightingModeInfo};
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(0, true);
        let tab = LightingDeviceTab::TurboKey;
        view.set_available_devices(vec![LightingDeviceTab::Keyboard, tab]);
        let info = LightingDeviceInfo {
            id: "turbo".into(),
            name: "Mode Key".into(),
            kind: "Hotkey".into(),
            leds: vec![],
            details: String::new(),
            modes: vec![LightingModeInfo {
                value: 7,
                name: "Wave".into(),
                supports_speed: true,
                supports_color: true,
                supports_random_colors: true,
                speed_min: 1,
                speed_max: 9,
                direction_flags: 0x06,
                default_direction: 1,
            }],
        };
        view.set_secondary_device(tab, &info);
        view.select_device_tab(tab);
        let wave_idx = view
            .secondary_mode_options_for(tab)
            .iter()
            .position(|o| o.value == 7)
            .unwrap();
        view.select_secondary_mode_by_index(wave_idx);

        assert!(view.show_secondary_speed());
        assert!(view.show_secondary_direction());
        assert!(view.show_secondary_random_colors());
        assert_eq!(view.secondary_speed_slider.min, 1.0);
        assert_eq!(view.secondary_speed_slider.max, 9.0);

        let bounds = view.effective_bounds(&ctx);
        let sec = view.secondary_layout(bounds, view.nav_geometry(bounds).3);
        let st = sec.speed_track.expect("speed track visible");
        let dr = sec.direction_row.expect("direction row visible");
        let dc = sec.direction_combo.expect("direction combo visible");
        let rr = sec.random_colors_row.expect("random colors row visible");
        assert!(sec.brightness_track.bottom() < st.y);
        assert!(st.bottom() < dr.y);
        assert!(dr.bottom() < rr.y);
        assert!(rr.bottom() <= sec.controls_card.bottom() - SpacingTokens::CARD_PADDING + 0.5);

        // Speed drag + release emits SetLightingSpeed for TurboKey.
        view.drain_actions();
        let down = DipPoint::new(st.right() - 1.0, st.center_y());
        assert!(view.handle_pointer_down(down, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(down, MouseButton::Left, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SetLightingSpeed {
                device: LightingTargetDevice::TurboKey,
                speed: 100,
            }]
        );

        // Direction click opens popup and selection emits SelectLightingDirection.
        let dc_pt = DipPoint::new(dc.center_x(), dc.center_y());
        assert!(view.handle_pointer_down(dc_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.secondary_direction_popup_open);
        assert!(view.select_secondary_direction_by_index(3)); // Down = 3
        assert!(!view.secondary_direction_popup_open);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SelectLightingDirection {
                device: LightingTargetDevice::TurboKey,
                direction: 3,
            }]
        );

        // Random Colors switch click emits SetRandomColors for TurboKey.
        let rr_pt = DipPoint::new(rr.center_x(), rr.center_y());
        assert!(view.handle_pointer_down(rr_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.secondary_devices[0].random_colors);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SetRandomColors {
                device: LightingTargetDevice::TurboKey,
                enabled: true,
            }]
        );
    }

    #[test]
    fn switching_workspace_tabs_uses_centralized_indicator_animation() {
        let ctx = HwViewContext::default();
        let mut view = KeyboardLightingView::new(4, true);
        view.set_motion_allowed(true);
        let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
        view.last_bounds.set(Some(bounds));
        let (_, _, ws_rect_opt, _) = view.nav_geometry(bounds);
        let ws_rect = ws_rect_opt.expect("workspace tabs rect");
        let count = if view.supports_animations() { 3 } else { 2 };
        let segs = SegmentedTabs {
            labels: vec![String::new(); count],
            selected_index: 0,
            gap_dip: 0.0,
            states: vec![Default::default(); count],
        }
        .segment_rects(ws_rect);

        // First hover/move seeds centralized state without spurious entrance slide.
        let p0 = DipPoint::new(segs[0].center_x(), segs[0].center_y());
        view.handle_pointer_move(p0, bounds, &ctx);
        assert!(view.popup_motion.indicator_x(NODE_LIGHTING_WORKSPACE_TABS).is_none());

        // Switching to Effect Gallery slides indicator smoothly.
        let p1 = DipPoint::new(segs[1].center_x(), segs[1].center_y());
        assert!(view.handle_pointer_down(p1, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.editor.workspace_tab, LightingWorkspaceTab::EffectGallery);
        assert!(view.popup_motion.indicator_x(NODE_LIGHTING_WORKSPACE_TABS).is_some());
    }

    #[test]
    fn clamped_high_dpi_lighting_scrolls_body_and_clips_uia_cleanly() {
        let ctx = HwViewContext {
            dpi: preysense_ui::dpi::DpiScale::uniform(192),
            ..HwViewContext::default()
        };
        let mut view = KeyboardLightingView::new(4, true);
        view.set_available_devices(vec![
            LightingDeviceTab::Keyboard,
            LightingDeviceTab::CoverLogo,
        ]);
        let clamped = DipRect::new(0.0, 0.0, 940.0, 500.0);

        assert!(view.handle_mouse_wheel(
            DipPoint::new(400.0, 300.0),
            -2.0,
            clamped,
            &ctx,
        ));
        assert!(view.body_scroll_y > 0.0);

        let mut store = UiaTreeStore::new(Default::default(), 1501);
        view.register_uia(
            &mut store,
            &ctx,
            ctx.dpi.dip_to_px_rect(clamped),
        );
        store.validate_integrity().unwrap();
        let max_px_bottom = ctx.dpi.dip_to_px_y(500.0);
        for &cid in &store.get(1501).unwrap().child_ids {
            let n = store.get(cid).unwrap();
            if !n.is_offscreen {
                assert!(
                    n.bounds_screen_px.bottom <= max_px_bottom,
                    "node {} overflows 192 DPI height: {:?}",
                    n.automation_id,
                    n.bounds_screen_px
                );
            }
        }
    }
}
