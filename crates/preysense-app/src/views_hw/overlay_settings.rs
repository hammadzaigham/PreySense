//! `OverlaySettings.Window` — standalone overlay appearance & layout settings
//! (width 520, MinWidth 460, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §5):
//! - **Completely distinct** from `Overlay.Window` (`metrics.rs`).
//! - Declarative Overlay Studio v1 layouts in a three-column gallery where every
//!   thumbnail and the top Live Preview Well render the preset's real `StudioElement` geometry
//!   (panels, hairline dividers, progress bars, frametime graphs with reference line, and
//!   scaled tabular typography) in the selected `StudioThemeId` palette.
//! - Each layout supports all Studio palettes.
//! - Full Classic Custom Grid mode preserved for editing up to 8 coupled CPU/GPU metric slots,
//!   12 localized `OverlayTheme` values (`min_dropdown_width >= 220` DIP, `MatchApplication`
//!   fallback, `Minimal` preserving `saved_opacity`), orientation, and graph toggles.
//! - Disabled controls strictly ignore hover, press, click, and keyboard activation.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Instant;

use preysense_config::schema::{
    CustomOverlayPreset, OverlayDesignOverride, OverlayOrientation as ConfigOverlayOrientation,
    OverlayPreferences, OverlaySlot,
};
use preysense_config::themes as config_themes;
use preysense_contracts::{OverlayTheme, TemperatureUnit};
use preysense_i18n::{Locale, StringKey};
use preysense_overlay::{
    ALL_METRIC_COUPLES, CLASSIC_PRESET_ID, EstimatedTextMeasurer, GraphStore, LayoutInputs,
    LayoutWidthCache, OverlayDesignPreset, OverlayDesignSpec, OverlayHardwareState,
    OverlayLayoutMetrics, OverlayMetricCoupling, RectI, RgbaColor, STUDIO_HISTORY_CAPACITY,
    STUDIO_PRESET_PREFIX, STUDIO_THEME_ACTION_PREFIX, StudioAnchor, StudioElement, StudioMetricId,
    StudioPalette, StudioPreset, StudioTelemetry, StudioTelemetryHistory, StudioTextAlign,
    StudioTextWeight, StudioThemeId, builtin_studio_preset, builtin_studio_presets,
    compute_auto_graph_bounds, resolve_studio_config, strip_studio_prefix, studio_palette,
};
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, RectangularSwitch, SegmentedTabs, SettingDropdownRow,
    SettingSliderRow, SettingSwitchRow, TextBox, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::overlay_settings_state::{OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP, OverlayAppearanceState};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, OverlayHorizontalAnchor,
    OverlayMetricSlot, OverlayOrientation, OverlayVerticalAnchor, dip_rect_to_screen_px,
    draw_localized_title_bar, finish_uia_root, push_close_button_uia, push_uia_node,
    standard_content_rect,
};
use super::metrics::{MAX_OVERLAY_METRIC_SLOTS, metric_slot_display_label, metric_supports_graph};

fn from_config_orientation(o: ConfigOverlayOrientation) -> OverlayOrientation {
    match o {
        ConfigOverlayOrientation::Horizontal => OverlayOrientation::Horizontal,
        ConfigOverlayOrientation::Vertical => OverlayOrientation::Vertical,
    }
}

#[inline]
const fn to_ui_rgba(c: RgbaColor) -> Rgba {
    Rgba::from_rgba(c.r, c.g, c.b, c.a)
}

#[inline]
fn scale_ui_alpha(c: Rgba, opacity_pct: f32) -> Rgba {
    let pct = opacity_pct.clamp(0.0, 100.0) / 100.0;
    c.with_alpha((f32::from(c.a) * pct).round().clamp(0.0, 255.0) as u8)
}

#[inline]
fn scale_bg_ui_alpha(c: Rgba, opacity_pct: f32) -> Rgba {
    if c.a == 0 {
        return c;
    }
    if opacity_pct >= 100.0 {
        c.with_alpha(255)
    } else {
        scale_ui_alpha(c, opacity_pct)
    }
}

/// All 12 canonical `OverlayTheme` values in selector order (used in Custom Grid mode).
pub const ALL_OVERLAY_THEMES: [OverlayTheme; 12] = [
    OverlayTheme::MatchApplication,
    OverlayTheme::Dark,
    OverlayTheme::Light,
    OverlayTheme::Grey,
    OverlayTheme::Predator,
    OverlayTheme::Cyberpunk,
    OverlayTheme::Terminal,
    OverlayTheme::Nord,
    OverlayTheme::Mocha,
    OverlayTheme::Amber,
    OverlayTheme::Ice,
    OverlayTheme::Minimal,
];

/// Maps an `OverlayTheme` to its canonical localized `StringKey`.
pub const fn overlay_theme_label_key(theme: OverlayTheme) -> StringKey {
    match theme {
        OverlayTheme::MatchApplication => StringKey::Match_Application,
        OverlayTheme::Dark => StringKey::Dark,
        OverlayTheme::Light => StringKey::Light,
        OverlayTheme::Grey => StringKey::Grey,
        OverlayTheme::Predator => StringKey::Predator,
        OverlayTheme::Cyberpunk => StringKey::Cyberpunk,
        OverlayTheme::Terminal => StringKey::Terminal,
        OverlayTheme::Nord => StringKey::Nord,
        OverlayTheme::Mocha => StringKey::Mocha,
        OverlayTheme::Amber => StringKey::Amber,
        OverlayTheme::Ice => StringKey::Ice,
        OverlayTheme::Minimal => StringKey::Minimal,
    }
}

/// Returns the localized display label for an `OverlayTheme`.
pub fn overlay_theme_label(theme: OverlayTheme, ctx: &HwViewContext) -> &'static str {
    ctx.tr(overlay_theme_label_key(theme))
}

fn localized_theme_items(locale: Locale) -> Vec<String> {
    ALL_OVERLAY_THEMES
        .iter()
        .map(|&t| preysense_i18n::get(locale, overlay_theme_label_key(t)).to_string())
        .collect()
}

/// Popup rows share their final, window-clamped geometry between paint and input.
#[derive(Clone, Copy)]
pub(super) struct PopupLayout {
    inner: preysense_ui::controls::DropdownPopup,
}

impl PopupLayout {
    pub(super) fn new_with_scroll(
        bounds: DipRect,
        anchor: DipRect,
        count: usize,
        scroll_y: f32,
    ) -> Self {
        Self::new_with_min_width_and_scroll(bounds, anchor, count, anchor.width.max(220.0), scroll_y)
    }

    pub(super) fn new_with_min_width(
        bounds: DipRect,
        anchor: DipRect,
        count: usize,
        min_width: f32,
    ) -> Self {
        Self::new_with_min_width_and_scroll(bounds, anchor, count, min_width, 0.0)
    }

    pub(super) fn new_with_min_width_and_scroll(
        bounds: DipRect,
        anchor: DipRect,
        count: usize,
        min_width: f32,
        scroll_y: f32,
    ) -> Self {
        Self {
            inner: preysense_ui::controls::DropdownPopup::compute(
                anchor,
                bounds,
                SpacingTokens::TITLE_BAR_HEIGHT,
                min_width,
                count,
                scroll_y,
            ),
        }
    }

    pub(super) fn inner(self) -> preysense_ui::controls::DropdownPopup {
        self.inner
    }

    #[cfg(test)]
    pub(super) fn row(self, i: usize) -> DipRect {
        self.inner.row_rect(i)
    }

    pub(super) fn hit(self, pt: DipPoint) -> Option<usize> {
        self.inner.hit(pt)
    }

    pub(super) fn draw_animated(
        self,
        canvas: &mut Canvas<'_>,
        ctx: &HwViewContext,
        selected: Option<usize>,
        hovered: Option<usize>,
        progress: f32,
        label: impl Fn(usize) -> String,
    ) -> Result<(), RenderError> {
        let items: Vec<String> = (0..self.inner.count).map(label).collect();
        self.inner.draw_animated(
            canvas,
            &ctx.theme,
            ctx.locale_code(),
            &items,
            selected,
            hovered,
            progress,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dropdown {
    Theme,
    Orientation,
    SlotMetric(usize),
}

impl Dropdown {
    fn count(self) -> usize {
        match self {
            Self::Theme => ALL_OVERLAY_THEMES.len(),
            Self::Orientation => 2,
            Self::SlotMetric(_) => ALL_METRIC_COUPLES.len(),
        }
    }

    fn motion_node_id(self) -> u64 {
        match self {
            Self::Theme => 0x3400,
            Self::Orientation => 0x3401,
            Self::SlotMetric(index) => 0x3410 + index as u64,
        }
    }

    fn item_label(self, index: usize, ctx: &HwViewContext) -> String {
        match self {
            Self::Theme => ctx
                .tr(overlay_theme_label_key(ALL_OVERLAY_THEMES[index]))
                .to_owned(),
            Self::Orientation => ctx
                .tr([StringKey::Horizontal, StringKey::Vertical][index])
                .to_owned(),
            Self::SlotMetric(_) => metric_slot_display_label(ALL_METRIC_COUPLES[index].id, ctx),
        }
    }
}

fn slot_couple_index(metric_key: &str) -> usize {
    if let Some(idx) = ALL_METRIC_COUPLES.iter().position(|c| c.id == metric_key) {
        return idx;
    }
    let slot = OverlaySlot {
        cpu_metric: metric_key.to_owned(),
        gpu_metric: metric_key.to_owned(),
        show_graph: false,
        row: None,
        column: None,
    };
    let resolved = OverlayMetricCoupling::resolve(&slot);
    ALL_METRIC_COUPLES
        .iter()
        .position(|c| c.id == resolved.id)
        .unwrap_or(0)
}

const OFFSET_LABELS: [StringKey; 2] = [StringKey::Overlay_Offset_X, StringKey::Overlay_Offset_Y];
const HORIZONTAL: [OverlayHorizontalAnchor; 3] = [
    OverlayHorizontalAnchor::Left,
    OverlayHorizontalAnchor::Center,
    OverlayHorizontalAnchor::Right,
];
const VERTICAL: [OverlayVerticalAnchor; 3] = [
    OverlayVerticalAnchor::Top,
    OverlayVerticalAnchor::Center,
    OverlayVerticalAnchor::Bottom,
];
const ORIENTATIONS: [OverlayOrientation; 2] =
    [OverlayOrientation::Horizontal, OverlayOrientation::Vertical];
const SHOW_FPS_ID: &str = "OverlaySettings.CheckShowFps";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Design,
    Appearance,
    Metrics,
}
const TABS: [Tab; 3] = [Tab::Design, Tab::Appearance, Tab::Metrics];
const STUDIO_TABS: [Tab; 2] = [Tab::Design, Tab::Appearance];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Tab(Tab),
    StudioPreset(usize),
    CustomGrid,
    CustomPreset(usize),
    StudioTheme(usize),
    Combo(Dropdown),
    Item(usize),
    Position(usize),
    Offset(usize),
    Slider(usize),
    ShowFps,
    AddSlot,
    RemoveSlot(usize),
    Graph(usize),
    Move(usize, isize),
}

struct Layout {
    preview: DipRect,
    tabs: DipRect,
    viewport: EditorViewport,
    card: DipRect,
    inner_x: f32,
    inner_w: f32,
    custom_grid_card: DipRect,
    studio_tiles_top: f32,
    custom_presets_top: f32,
    palette_header: DipRect,
    palette_top: f32,
    theme: DipRect,
    position: DipRect,
    sliders: [DipRect; 3],
    orientation: DipRect,
    fps_switch: DipRect,
    slots_header: DipRect,
    add_slot_btn: DipRect,
    slot_top: f32,
}

impl Layout {
    const PREVIEW: f32 = 128.0;
    const TILE_STEP: f32 = 84.0;
    const SWATCH_STEP_Y: f32 = 46.0;
    const SWATCH_HEIGHT: f32 = StudioThemeId::ALL.len().div_ceil(4) as f32 * Self::SWATCH_STEP_Y;
    const SLOTS_HEADER_H: f32 = 34.0;
    const SLOTS_HEADER_GAP: f32 = 6.0;
    const ADD_SLOT_BTN_W: f32 = 120.0;
    const SLOT_STEP: f32 = 39.0;
    const SLOT_ROW_H: f32 = 32.0;
    const SLOT_METRIC_W: f32 = 152.0;
    const SLOT_GRAPH_SWITCH_OFFSET: f32 = 154.0;
    const SLOT_GRAPH_SWITCH_W: f32 = 48.0;
    const SLOT_GRAPH_HEADER_W: f32 = 84.0;
    const SLOT_MOVE_UP_OFFSET: f32 = 100.0;
    const SLOT_MOVE_DOWN_OFFSET: f32 = 66.0;
    const SLOT_REMOVE_OFFSET: f32 = 32.0;
    const SLOT_ICON_BTN: f32 = 30.0;
    const PAD: f32 = SpacingTokens::CARD_PADDING;

    fn body_height(view: &OverlaySettingsView) -> f32 {
        let studio = view.is_studio_mode();
        let spec = view.spec_for_selection();
        let slider_mask = view.slider_visibility_mask();
        let slider_count = slider_mask.into_iter().filter(|&show| show).count();

        Self::PAD * 2.0
            + match view.tab {
                Tab::Design => {
                    let studio_rows = (1 + builtin_studio_presets().len()).div_ceil(3) as f32;
                    let custom_rows = view.custom_presets.len().div_ceil(3) as f32;
                    let custom_section = if view.custom_presets.is_empty() {
                        0.0
                    } else {
                        2.0 + custom_rows * Self::TILE_STEP
                    };
                    studio_rows * Self::TILE_STEP - 6.0 + custom_section
                }
                Tab::Appearance => {
                    let top_block = if studio {
                        22.0 + Self::SWATCH_HEIGHT + 6.0
                    } else {
                        38.0
                    };
                    top_block
                        + 76.0
                        + 52.0 * slider_count as f32
                        + if !studio && spec.supports_orientation {
                            38.0
                        } else {
                            0.0
                        }
                }
                Tab::Metrics => {
                    let slots_h = if view.slots.is_empty() {
                        0.0
                    } else {
                        view.slots.len() as f32 * Self::SLOT_STEP
                            - (Self::SLOT_STEP - Self::SLOT_ROW_H)
                    };
                    34.0 + 10.0 + Self::SLOTS_HEADER_H + Self::SLOTS_HEADER_GAP + slots_h
                }
            }
    }

    fn new(view: &OverlaySettingsView, bounds: DipRect) -> Self {
        let top =
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + SpacingTokens::WINDOW_CONTENT_MARGIN.top;
        let preview_h = (bounds.bottom() - top - 220.0).clamp(72.0, Self::PREVIEW);
        let preview = standard_content_rect(bounds, top, preview_h);
        let tabs = standard_content_rect(
            bounds,
            preview.bottom() + 10.0,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        );
        let body_y = tabs.bottom() + 10.0;
        let studio = view.is_studio_mode();
        let spec = view.spec_for_selection();
        let slider_mask = view.slider_visibility_mask();
        let content = Self::body_height(view);
        let viewport = EditorViewport::with_footer_height(
            bounds,
            body_y - bounds.y,
            content,
            view.scroll_y,
            0.0,
        );
        let card = standard_content_rect(bounds, body_y - viewport.scroll.scroll_y, content);
        let inner_x = card.x + Self::PAD;
        let inner_w = (card.width - 2.0 * Self::PAD).max(0.0);
        let inner_top = card.y + Self::PAD;
        let row = |y, height| DipRect::new(inner_x, y, inner_w, height);

        // PreySense occupies the first slot of the three-column design grid.
        let studio_tiles_top = inner_top;
        let tile_w = (inner_w - 12.0) / 3.0;
        let custom_grid_card = DipRect::new(inner_x, studio_tiles_top, tile_w, Self::TILE_STEP - 6.0);
        let studio_rows = (1 + builtin_studio_presets().len()).div_ceil(3) as f32;
        let custom_presets_top = studio_tiles_top + studio_rows * Self::TILE_STEP + 2.0;

        // Appearance tab geometry
        let (palette_header, palette_top, theme, position_y) = if studio {
            let hdr = row(inner_top, 20.0);
            let sw_top = inner_top + 22.0;
            (
                hdr,
                sw_top,
                DipRect::ZERO,
                sw_top + Self::SWATCH_HEIGHT + 6.0,
            )
        } else {
            (
                DipRect::ZERO,
                inner_top,
                row(inner_top, 32.0),
                inner_top + 38.0,
            )
        };
        let position = row(position_y, 68.0);
        let mut cursor = position.bottom() + 8.0;
        let sliders = slider_mask.map(|show| {
            if !show {
                return DipRect::ZERO;
            }
            let track = row(cursor + 20.0, 30.0);
            cursor += 52.0;
            track
        });
        let orientation = if !studio && spec.supports_orientation {
            row(cursor, 32.0)
        } else {
            DipRect::ZERO
        };

        let fps_switch = row(inner_top, 30.0);
        let slots_header = row(inner_top + 44.0, Self::SLOTS_HEADER_H);
        let add_slot_btn = DipRect::new(
            slots_header.right() - Self::ADD_SLOT_BTN_W,
            slots_header.y,
            Self::ADD_SLOT_BTN_W,
            Self::SLOTS_HEADER_H,
        );
        let slot_top = slots_header.bottom() + Self::SLOTS_HEADER_GAP;

        Self {
            preview,
            tabs,
            viewport,
            card,
            inner_x,
            inner_w,
            custom_grid_card,
            studio_tiles_top,
            custom_presets_top,
            palette_header,
            palette_top,
            theme,
            position,
            sliders,
            orientation,
            fps_switch,
            slots_header,
            add_slot_btn,
            slot_top,
        }
    }

    fn studio_tile(&self, index: usize) -> DipRect {
        let slot = index + 1;
        let width = (self.inner_w - 12.0) / 3.0;
        DipRect::new(
            self.inner_x + (slot % 3) as f32 * (width + 6.0),
            self.studio_tiles_top + (slot / 3) as f32 * Self::TILE_STEP,
            width,
            Self::TILE_STEP - 6.0,
        )
    }

    fn custom_tile(&self, index: usize) -> DipRect {
        let width = (self.inner_w - 12.0) / 3.0;
        DipRect::new(
            self.inner_x + (index % 3) as f32 * (width + 6.0),
            self.custom_presets_top + (index / 3) as f32 * Self::TILE_STEP,
            width,
            Self::TILE_STEP - 6.0,
        )
    }

    fn studio_theme_swatch(&self, index: usize) -> DipRect {
        let cols = 4.0;
        let gap = 6.0;
        let width = (self.inner_w - gap * (cols - 1.0)) / cols;
        DipRect::new(
            self.inner_x + (index % 4) as f32 * (width + gap),
            self.palette_top + (index / 4) as f32 * Self::SWATCH_STEP_Y,
            width,
            Self::SWATCH_STEP_Y - 6.0,
        )
    }

    fn offset_field(&self, axis: usize) -> DipRect {
        DipRect::new(
            self.position.right() - 192.0,
            self.position.y + 5.0 + axis as f32 * 30.0,
            68.0,
            26.0,
        )
    }

    fn position_cell(&self, index: usize) -> DipRect {
        DipRect::new(
            self.position.right() - 110.0 + (index % 3) as f32 * 37.0,
            self.position.y + (index / 3) as f32 * 23.0,
            34.0,
            20.0,
        )
    }

    fn slot(&self, index: usize) -> DipRect {
        DipRect::new(
            self.inner_x,
            self.slot_top + index as f32 * Self::SLOT_STEP,
            self.inner_w,
            Self::SLOT_ROW_H,
        )
    }

    fn slot_metric_combo(&self, index: usize) -> DipRect {
        let row = self.slot(index);
        DipRect::new(
            row.x,
            row.y + (row.height - SpacingTokens::DROPDOWN_HEIGHT) * 0.5,
            Self::SLOT_METRIC_W,
            SpacingTokens::DROPDOWN_HEIGHT,
        )
    }

    fn combo(&self, view: &OverlaySettingsView, dropdown: Dropdown) -> DipRect {
        match dropdown {
            Dropdown::Theme => view.theme_dropdown.combo_rect(self.theme),
            Dropdown::Orientation => view.orientation_dropdown.combo_rect(self.orientation),
            Dropdown::SlotMetric(index) => self.slot_metric_combo(index),
        }
    }

    fn popup(
        &self,
        view: &OverlaySettingsView,
        bounds: DipRect,
        dropdown: Dropdown,
    ) -> PopupLayout {
        PopupLayout::new_with_scroll(
            bounds,
            self.combo(view, dropdown),
            dropdown.count(),
            view.popup_scroll_y,
        )
    }

    fn controls(&self, view: &OverlaySettingsView, mut visit: impl FnMut(Target, DipRect, bool)) {
        let visible_tabs = view.visible_tabs();
        let tab_count = visible_tabs.len() as f32;
        let width = self.tabs.width / tab_count;
        for (index, &tab) in visible_tabs.iter().enumerate() {
            visit(
                Target::Tab(tab),
                DipRect::new(
                    self.tabs.x + index as f32 * width,
                    self.tabs.y,
                    width,
                    self.tabs.height,
                ),
                true,
            );
        }
        let studio = view.is_studio_mode();
        match view.tab {
            Tab::Design => {
                visit(Target::CustomGrid, self.custom_grid_card, true);
                for index in 0..builtin_studio_presets().len() {
                    visit(Target::StudioPreset(index), self.studio_tile(index), true);
                }
                for index in 0..view.custom_presets.len() {
                    visit(Target::CustomPreset(index), self.custom_tile(index), true);
                }
            }
            Tab::Appearance => {
                if studio {
                    for index in 0..StudioThemeId::ALL.len() {
                        visit(
                            Target::StudioTheme(index),
                            self.studio_theme_swatch(index),
                            true,
                        );
                    }
                } else {
                    visit(
                        Target::Combo(Dropdown::Theme),
                        self.combo(view, Dropdown::Theme),
                        true,
                    );
                }
                for index in 0..9 {
                    visit(Target::Position(index), self.position_cell(index), true);
                }
                for axis in 0..2 {
                    visit(Target::Offset(axis), self.offset_field(axis), true);
                }
                for (index, track) in self.sliders.iter().enumerate() {
                    if !track.is_empty() {
                        visit(Target::Slider(index), *track, true);
                    }
                }
                if !self.orientation.is_empty() {
                    visit(
                        Target::Combo(Dropdown::Orientation),
                        self.combo(view, Dropdown::Orientation),
                        true,
                    );
                }
            }
            Tab::Metrics => {
                visit(Target::ShowFps, self.fps_switch, true);
                visit(
                    Target::AddSlot,
                    self.add_slot_btn,
                    view.slots.len() < MAX_OVERLAY_METRIC_SLOTS,
                );
                let supports_graphs = studio || view.spec_for_selection().supports_graphs;
                for (index, slot) in view.slots.iter().enumerate() {
                    let row = self.slot(index);
                    visit(
                        Target::Combo(Dropdown::SlotMetric(index)),
                        self.slot_metric_combo(index),
                        true,
                    );
                    if supports_graphs && metric_supports_graph(&slot.metric_key) {
                        visit(
                            Target::Graph(index),
                            DipRect::new(
                                row.right() - Self::SLOT_GRAPH_SWITCH_OFFSET,
                                row.y + 2.0,
                                Self::SLOT_GRAPH_SWITCH_W,
                                28.0,
                            ),
                            true,
                        );
                    }
                    for (delta, offset, enabled) in [
                        (-1, Self::SLOT_MOVE_UP_OFFSET, index > 0),
                        (1, Self::SLOT_MOVE_DOWN_OFFSET, index + 1 < view.slots.len()),
                    ] {
                        visit(
                            Target::Move(index, delta),
                            DipRect::new(
                                row.right() - offset,
                                row.y + 1.0,
                                Self::SLOT_ICON_BTN,
                                Self::SLOT_ICON_BTN,
                            ),
                            enabled,
                        );
                    }
                    visit(
                        Target::RemoveSlot(index),
                        DipRect::new(
                            row.right() - Self::SLOT_REMOVE_OFFSET,
                            row.y + 1.0,
                            Self::SLOT_ICON_BTN,
                            Self::SLOT_ICON_BTN,
                        ),
                        view.slots.len() > 1,
                    );
                }
            }
        }
    }
}

/// View state for `OverlaySettings.Window`.
#[derive(Debug, Clone)]
pub struct OverlaySettingsView {
    pub title_bar: WindowTitleBar,
    pub selected_preset: Option<OverlayDesignPreset>,
    pub custom_presets: Vec<CustomOverlayPreset>,
    studio_preset_id: Option<String>,
    imported_studio_preset: Option<StudioPreset>,
    studio_theme_id: StudioThemeId,
    preview_cache: RefCell<Option<(PreviewGrid, OverlayLayoutMetrics)>>,
    selected_custom: Option<String>,
    preset_overrides: BTreeMap<String, OverlayDesignOverride>,
    tab: Tab,
    orientation_dropdown: SettingDropdownRow,
    popup_scroll_y: f32,
    pub appearance: OverlayAppearanceState,
    pub theme_dropdown: SettingDropdownRow,
    pub hud_scale_slider: SettingSliderRow,
    pub opacity_slider: SettingSliderRow,
    pub text_opacity_slider: SettingSliderRow,
    pub horizontal_anchor: OverlayHorizontalAnchor,
    pub vertical_anchor: OverlayVerticalAnchor,
    offset_fields: [TextBox; 2],
    offsets: [i32; 2],
    offset_before_edit: i32,
    pub orientation: OverlayOrientation,
    pub show_fps: bool,
    pub slots: Vec<OverlayMetricSlot>,
    popup: Option<Dropdown>,
    last_popup: Option<Dropdown>,
    hover: Option<Target>,
    pressed: Option<Target>,
    drag_start: f64,
    scroll_y: f32,
    popup_motion: preysense_ui::motion::MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl Default for OverlaySettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlaySettingsView {
    /// Returns `true` when an Overlay Studio v1 declarative layout is active.
    pub fn is_studio_mode(&self) -> bool {
        self.active_studio_preset().is_some()
    }

    fn visible_tabs(&self) -> &'static [Tab] {
        if self.is_studio_mode() {
            &STUDIO_TABS
        } else {
            &TABS
        }
    }

    /// Returns the currently selected `StudioPreset` (built-in or JSON-imported), if in Studio mode.
    pub fn active_studio_preset(&self) -> Option<&StudioPreset> {
        let id = self.studio_preset_id.as_deref()?;
        if let Some(builtin) = builtin_studio_preset(id) {
            return Some(builtin);
        }
        self.imported_studio_preset
            .as_ref()
            .filter(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// Returns the currently selected `StudioThemeId` palette.
    pub const fn active_studio_theme(&self) -> StudioThemeId {
        self.studio_theme_id
    }

    fn slider_visibility_mask(&self) -> [bool; 3] {
        let studio = self.is_studio_mode();
        [
            true,
            self.appearance.theme != OverlayTheme::Minimal
                && (studio || self.spec_for_selection().supports_background_opacity),
            true,
        ]
    }

    fn spec_for_selection(&self) -> OverlayDesignSpec {
        self.selected_preset.unwrap_or_default().spec()
    }

    fn selected(&self, dropdown: Dropdown) -> usize {
        match dropdown {
            Dropdown::Theme => self.theme_dropdown.selected_index,
            Dropdown::Orientation => self.orientation as usize,
            Dropdown::SlotMetric(index) => self
                .slots
                .get(index)
                .map_or(0, |slot| slot_couple_index(&slot.metric_key)),
        }
    }

    fn slider_ref(&self, index: usize) -> &SettingSliderRow {
        [
            &self.hud_scale_slider,
            &self.opacity_slider,
            &self.text_opacity_slider,
        ][index]
    }

    fn position_index(&self) -> usize {
        self.vertical_anchor as usize * 3 + self.horizontal_anchor as usize
    }

    fn apply_anchor_from_studio(&mut self, anchor: StudioAnchor) {
        if !anchor.is_centered() && self.horizontal_anchor != OverlayHorizontalAnchor::Center {
            return;
        }
        self.horizontal_anchor = match anchor.horizontal_str() {
            "Center" => OverlayHorizontalAnchor::Center,
            "Right" => OverlayHorizontalAnchor::Right,
            _ => OverlayHorizontalAnchor::Left,
        };
        if anchor.is_centered() {
            self.vertical_anchor = match anchor.vertical_str() {
                "Center" => OverlayVerticalAnchor::Center,
                "Bottom" => OverlayVerticalAnchor::Bottom,
                _ => OverlayVerticalAnchor::Top,
            };
        }
    }

    /// Selects one of the built-in Studio presets by ID (accepts optional `"studio:"` prefix)
    /// and emits `HwViewAction::ApplyCustomOverlayPreset("studio:<id>")`.
    pub fn select_studio_preset(&mut self, raw_id: &str) -> bool {
        let stripped = strip_studio_prefix(raw_id);
        let Some(preset) = builtin_studio_preset(stripped) else {
            return false;
        };
        self.dismiss();
        self.studio_preset_id = Some(preset.id.clone());
        self.studio_theme_id = preset.theme_id;
        self.selected_custom = None;
        if self.tab == Tab::Metrics {
            self.tab = Tab::Design;
            self.scroll_y = 0.0;
        }
        self.apply_anchor_from_studio(preset.anchor);
        self.pending_actions
            .push(HwViewAction::ApplyCustomOverlayPreset(format!(
                "{STUDIO_PRESET_PREFIX}{}",
                preset.id
            )));
        true
    }

    /// Selects one of the interchangeable Studio color palettes and emits
    /// `HwViewAction::ApplyCustomOverlayPreset("studio-theme:<id>")`.
    pub fn select_studio_theme(&mut self, theme_id: StudioThemeId) {
        self.studio_theme_id = theme_id;
        self.pending_actions
            .push(HwViewAction::ApplyCustomOverlayPreset(format!(
                "{STUDIO_THEME_ACTION_PREFIX}{}",
                theme_id.as_str()
            )));
    }

    /// Switches from Studio mode into Classic Custom Grid coupled-slot mode and emits
    /// `HwViewAction::ApplyCustomOverlayPreset("classic")`.
    pub fn switch_to_custom_grid(&mut self) {
        self.dismiss();
        self.studio_preset_id = None;
        self.selected_custom = None;
        self.selected_preset = Some(OverlayDesignPreset::PreySenseDefault);
        self.pending_actions
            .push(HwViewAction::ApplyCustomOverlayPreset(
                CLASSIC_PRESET_ID.to_owned(),
            ));
    }

    pub fn sync_presets(&mut self, prefs: &OverlayPreferences) {
        self.offsets = [prefs.position_offset_x, prefs.position_offset_y];
        for (field, value) in self.offset_fields.iter_mut().zip(self.offsets) {
            if !field.focused && field.text().parse::<i32>() != Ok(value) {
                field.set_text(value.to_string());
            }
        }
        self.custom_presets.clone_from(&prefs.custom_presets);
        self.preset_overrides.clone_from(&prefs.preset_overrides);

        if let Some(resolved) = resolve_studio_config(prefs) {
            self.studio_preset_id = Some(resolved.preset.id.clone());
            self.studio_theme_id = resolved.theme_id;
            if self.tab == Tab::Metrics {
                self.tab = Tab::Design;
                self.scroll_y = 0.0;
            }
            if builtin_studio_preset(&resolved.preset.id).is_none() {
                self.imported_studio_preset = Some(resolved.preset);
            }
            self.selected_custom = prefs
                .active_preset
                .as_deref()
                .and_then(|id| self.custom_presets.iter().find(|p| p.id == id))
                .map(|p| p.id.clone());
            return;
        }

        let active = prefs.active_preset.as_deref();
        // The renderer uses the PreySense grid whenever no Studio design resolves.
        self.studio_preset_id = None;
        let custom = self
            .custom_presets
            .iter()
            .find(|preset| Some(preset.id.as_str()) == active);
        self.selected_custom = custom.map(|preset| preset.id.clone());
        self.selected_preset = custom
            .and_then(|preset| OverlayDesignPreset::from_id(&preset.base_preset))
            .or_else(|| active.and_then(OverlayDesignPreset::from_id))
            .or(Some(OverlayDesignPreset::PreySenseDefault));
    }

    fn slider(&mut self, i: usize) -> &mut SettingSliderRow {
        match i {
            0 => &mut self.hud_scale_slider,
            1 => &mut self.opacity_slider,
            _ => &mut self.text_opacity_slider,
        }
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let layout = Layout::new(self, bounds);
        if let Some(dropdown) = self.popup {
            return layout
                .popup(self, bounds, dropdown)
                .hit(pt)
                .map(Target::Item);
        }
        let mut hit = None;
        layout.controls(self, |target, rect, enabled| {
            if enabled
                && rect.contains(pt)
                && (matches!(target, Target::Tab(_)) || layout.viewport.rect.contains(pt))
            {
                hit = Some(target);
            }
        });
        hit
    }

    fn is_target_enabled(&self, target: Target) -> bool {
        match target {
            Target::Tab(tab) => tab != Tab::Metrics || !self.is_studio_mode(),
            Target::StudioPreset(_)
            | Target::CustomGrid
            | Target::Position(_)
            | Target::Slider(_) => true,
            Target::Offset(axis) => self.tab == Tab::Appearance && axis < 2,
            Target::CustomPreset(idx) => idx < self.custom_presets.len(),
            Target::StudioTheme(idx) => self.is_studio_mode() && idx < StudioThemeId::ALL.len(),
            Target::Combo(d) => match d {
                Dropdown::Theme => !self.is_studio_mode(),
                Dropdown::Orientation => {
                    !self.is_studio_mode() && self.spec_for_selection().supports_orientation
                }
                Dropdown::SlotMetric(index) => index < self.slots.len(),
            },
            Target::Item(i) => self.popup.is_some_and(|d| i < d.count()),
            Target::ShowFps => !self.is_studio_mode(),
            Target::AddSlot => self.slots.len() < MAX_OVERLAY_METRIC_SLOTS,
            Target::RemoveSlot(index) => self.slots.len() > 1 && index < self.slots.len(),
            Target::Graph(index) => {
                (self.is_studio_mode() || self.spec_for_selection().supports_graphs)
                    && self
                        .slots
                        .get(index)
                        .is_some_and(|s| metric_supports_graph(&s.metric_key))
            }
            Target::Move(index, delta) => {
                index < self.slots.len()
                    && index
                        .checked_add_signed(delta)
                        .is_some_and(|other| other < self.slots.len())
            }
        }
    }

    fn drag(&mut self, index: usize, x: f32, bounds: DipRect) {
        let track = Layout::new(self, bounds).sliders[index];
        self.slider(index).drag_to_x(track, x, Instant::now());
    }

    fn dismiss(&mut self) {
        if let Some(d) = self.popup.take() {
            self.last_popup = Some(d);
            self.popup_motion
                .trigger_popup_open(d.motion_node_id(), false, Instant::now());
        }
        self.popup_scroll_y = 0.0;
        self.theme_dropdown.popup_open = false;
        self.hover = None;
        if let Some(Target::Slider(i)) = self.pressed.take() {
            let start = self.drag_start;
            let s = self.slider(i);
            s.end_drag();
            s.set_value_from_code(start);
        }
    }

    fn focused_offset(&self) -> Option<usize> {
        self.offset_fields.iter().position(|field| field.focused)
    }

    fn apply_offset(&mut self, axis: usize, value: i32) {
        if self.offsets[axis] != value {
            self.offsets[axis] = value;
            let [x, y] = self.offsets;
            self.pending_actions.push(HwViewAction::SetOverlayPositionOffset { x, y });
        }
    }

    fn update_offset(&mut self, axis: usize) {
        // Empty and sign-only drafts are valid while typing, but never move the HUD.
        let text = self.offset_fields[axis].text();
        if let Ok(value) = text.parse::<i32>() {
            self.apply_offset(axis, value);
        } else if !matches!(text, "" | "-" | "+") {
            self.offset_fields[axis].set_text(self.offsets[axis].to_string());
        }
    }

    pub(super) fn finish_offset_edit(&mut self) {
        if let Some(axis) = self.focused_offset() {
            let field = &mut self.offset_fields[axis];
            field.focused = false;
            field.set_text(self.offsets[axis].to_string());
        }
    }

    fn activate(&mut self, target: Target) {
        if !self.is_target_enabled(target) {
            return;
        }
        if self.focused_offset().map(Target::Offset) != Some(target) {
            self.finish_offset_edit();
        }
        match target {
            Target::Offset(axis) => {
                if !self.offset_fields[axis].focused {
                    self.offset_before_edit = self.offsets[axis];
                    self.offset_fields[axis].focus_for_typing();
                }
            }
            Target::Tab(tab) => {
                if self.tab != tab {
                    self.dismiss();
                    self.tab = tab;
                    self.scroll_y = 0.0;
                }
            }
            Target::StudioPreset(index) => {
                if let Some(preset) = builtin_studio_presets().get(index) {
                    let id = preset.id.clone();
                    self.select_studio_preset(&id);
                }
            }
            Target::CustomGrid => {
                self.switch_to_custom_grid();
            }
            Target::CustomPreset(index) => {
                self.apply_custom_preset_tile(index);
            }
            Target::StudioTheme(index) => {
                if let Some(&theme_id) = StudioThemeId::ALL.get(index) {
                    self.select_studio_theme(theme_id);
                }
            }
            Target::Position(index) => {
                self.set_position(HORIZONTAL[index % 3], VERTICAL[index / 3]);
            }
            Target::AddSlot => {
                if self.slots.len() >= MAX_OVERLAY_METRIC_SLOTS {
                    return;
                }
                if self.is_studio_mode() {
                    self.switch_to_custom_grid();
                }
                let next_metric = ALL_METRIC_COUPLES
                    .iter()
                    .skip(1)
                    .find(|couple| {
                        !self.slots.iter().any(|slot| {
                            ALL_METRIC_COUPLES[slot_couple_index(&slot.metric_key)].id == couple.id
                        })
                    })
                    .map_or("None", |couple| couple.id);
                let next_id = (self.slots.len() + 1) as u32;
                self.slots.push(OverlayMetricSlot {
                    slot_id: next_id,
                    metric_key: next_metric.to_owned(),
                    show_graph: false,
                    enabled: true,
                });
                self.pending_actions
                    .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
            }
            Target::RemoveSlot(index) => {
                if self.slots.len() <= 1 || index >= self.slots.len() {
                    return;
                }
                if self.is_studio_mode() {
                    self.switch_to_custom_grid();
                }
                self.slots.remove(index);
                for (i, slot) in self.slots.iter_mut().enumerate() {
                    slot.slot_id = (i + 1) as u32;
                }
                self.pending_actions
                    .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
            }
            Target::Move(index, delta) => {
                if let Some(other) = index.checked_add_signed(delta)
                    && other < self.slots.len()
                    && index < self.slots.len()
                {
                    if self.is_studio_mode() {
                        self.switch_to_custom_grid();
                    }
                    self.slots.swap(index, other);
                    for (i, slot) in self.slots.iter_mut().enumerate() {
                        slot.slot_id = (i + 1) as u32;
                    }
                    self.pending_actions
                        .push(HwViewAction::MoveOverlaySlot { index, delta });
                }
            }
            Target::Graph(index) => {
                if index < self.slots.len() {
                    if self.is_studio_mode() {
                        self.switch_to_custom_grid();
                    }
                    if let Some(slot) = self.slots.get_mut(index) {
                        slot.show_graph = !slot.show_graph;
                        let show = slot.show_graph;
                        self.pending_actions
                            .push(HwViewAction::ToggleOverlaySlotGraph { index, show });
                    }
                }
            }
            Target::Combo(d) => {
                if let Some(prev) = self.popup
                    && prev != d
                {
                    self.popup_motion
                        .trigger_popup_open(prev.motion_node_id(), false, Instant::now());
                }
                self.popup = Some(d);
                self.last_popup = Some(d);
                self.popup_scroll_y = 0.0;
                self.theme_dropdown.popup_open = d == Dropdown::Theme;
                self.popup_motion
                    .trigger_popup_open(d.motion_node_id(), true, Instant::now());
            }
            Target::Item(i) => {
                if let Some(d) = self.popup
                    && self.selected(d) != i
                {
                    match d {
                        Dropdown::Theme => self.select_theme(ALL_OVERLAY_THEMES[i]),
                        Dropdown::Orientation => self.set_orientation(ORIENTATIONS[i]),
                        Dropdown::SlotMetric(index) => {
                            if index < self.slots.len()
                                && let Some(couple) = ALL_METRIC_COUPLES.get(i)
                            {
                                if self.is_studio_mode() {
                                    self.switch_to_custom_grid();
                                }
                                if let Some(slot) = self.slots.get_mut(index) {
                                    slot.metric_key = couple.id.to_owned();
                                    if !metric_supports_graph(&slot.metric_key) {
                                        slot.show_graph = false;
                                    }
                                }
                                self.pending_actions
                                    .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
                            }
                        }
                    }
                }
                self.dismiss();
            }
            Target::ShowFps => self.set_show_fps(!self.show_fps),
            Target::Slider(i) => {
                if let Some(v) = self.slider(i).end_drag()
                    && v != self.drag_start
                {
                    self.pending_actions.push(match i {
                        0 => HwViewAction::SetOverlayScale(v as u16),
                        1 => {
                            self.appearance.saved_opacity = v as f32 / 100.0;
                            HwViewAction::SetOverlayOpacity(v as u8)
                        }
                        _ => HwViewAction::SetOverlayTextOpacity(v as u8),
                    });
                }
            }
        }
    }

    fn apply_custom_preset_tile(&mut self, index: usize) {
        let Some(custom) = self.custom_presets.get(index).cloned() else {
            return;
        };
        let base_stripped = strip_studio_prefix(&custom.base_preset);
        if let Some(studio_base) = builtin_studio_preset(base_stripped) {
            self.studio_preset_id = Some(studio_base.id.clone());
            self.studio_theme_id = studio_base.theme_id;
            self.apply_anchor_from_studio(studio_base.anchor);
            self.selected_custom = Some(custom.id.clone());
            if self.tab == Tab::Metrics {
                self.tab = Tab::Design;
                self.scroll_y = 0.0;
            }
            self.pending_actions
                .push(HwViewAction::ApplyCustomOverlayPreset(custom.id));
            return;
        }
        let preset = OverlayDesignPreset::from_id(&custom.base_preset).unwrap_or_default();
        self.apply_classic_preset(preset, Some(&custom.overrides), Some(custom.id));
    }

    fn apply_classic_preset(
        &mut self,
        preset: OverlayDesignPreset,
        overrides: Option<&OverlayDesignOverride>,
        custom_id: Option<String>,
    ) {
        let mut prefs = OverlayPreferences::default();
        preset.apply_with_override(
            &mut prefs,
            overrides,
            self.opacity_slider.draft_value.round() as u32,
        );
        self.studio_preset_id = None;
        self.selected_preset = Some(preset);
        self.selected_custom.clone_from(&custom_id);
        self.appearance.set_theme(prefs.theme);
        self.theme_dropdown.selected_index = ALL_OVERLAY_THEMES
            .iter()
            .position(|&theme| theme == prefs.theme)
            .unwrap_or_default();
        self.opacity_slider
            .set_value_from_code(f64::from(prefs.background_opacity_percent));
        self.appearance.saved_opacity = prefs.background_opacity_percent as f32 / 100.0;
        self.hud_scale_slider
            .set_value_from_code(f64::from(prefs.scale_percent));
        self.text_opacity_slider
            .set_value_from_code(f64::from(prefs.text_opacity_percent));
        self.orientation = from_config_orientation(prefs.orientation);
        if preset.spec().position_horizontal == "Center" {
            self.horizontal_anchor = OverlayHorizontalAnchor::Center;
            self.vertical_anchor = OverlayVerticalAnchor::Top;
        }
        self.show_fps = prefs.show_fps;
        self.slots = prefs
            .slots
            .into_iter()
            .enumerate()
            .map(|(index, slot)| OverlayMetricSlot {
                slot_id: (index + 1) as u32,
                metric_key: if slot.cpu_metric == "Effective Clock" {
                    "Clock".to_owned()
                } else {
                    slot.cpu_metric
                },
                show_graph: slot.show_graph,
                enabled: true,
            })
            .collect();
        self.pending_actions.push(match custom_id {
            Some(id) => HwViewAction::ApplyCustomOverlayPreset(id),
            None => HwViewAction::ApplyOverlayDesignPreset(preset),
        });
    }

    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::overlay::SETTINGS_WINDOW);

        let theme_dropdown = SettingDropdownRow {
            title: preysense_i18n::get(Locale::EnUs, StringKey::Theme).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: localized_theme_items(Locale::EnUs),
            selected_index: 0,
            min_dropdown_width: OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP as f32,
            popup_open: false,
            can_reset: false,
            state: Default::default(),
            automation_id: "OverlaySettings.DropdownOverlayTheme".to_string(),
        };

        let mut hud_scale_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::HUD_Scale),
            50.0,
            200.0,
            100.0,
        );
        hud_scale_slider.small_change = 5.0;
        hud_scale_slider.large_change = 5.0;
        hud_scale_slider.drag_snap_step = 5.0;
        hud_scale_slider.step_increment = 5.0;
        hud_scale_slider.unit = "%".to_string();
        hud_scale_slider.automation_id = "OverlaySettings.SliderHudScale".to_string();

        let mut opacity_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Background_Opacity),
            0.0,
            100.0,
            100.0,
        );
        opacity_slider.small_change = 10.0;
        opacity_slider.large_change = 10.0;
        opacity_slider.drag_snap_step = 10.0;
        opacity_slider.step_increment = 10.0;
        opacity_slider.unit = "%".to_string();
        opacity_slider.automation_id = "OverlaySettings.SliderOpacity".to_string();

        let mut text_opacity_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Text_Opacity),
            0.0,
            100.0,
            100.0,
        );
        text_opacity_slider.small_change = 10.0;
        text_opacity_slider.large_change = 10.0;
        text_opacity_slider.drag_snap_step = 10.0;
        text_opacity_slider.step_increment = 10.0;
        text_opacity_slider.unit = "%".to_string();
        text_opacity_slider.automation_id = "OverlaySettings.SliderTextOpacity".to_string();

        Self {
            title_bar,
            selected_preset: Some(OverlayDesignPreset::PreySenseDefault),
            custom_presets: Vec::new(),
            studio_preset_id: None,
            imported_studio_preset: None,
            studio_theme_id: StudioThemeId::Minimal,
            tab: Tab::Design,
            preview_cache: RefCell::default(),
            selected_custom: None,
            preset_overrides: BTreeMap::new(),
            popup_scroll_y: 0.0,
            orientation_dropdown: SettingDropdownRow {
                title: preysense_i18n::get(Locale::EnUs, StringKey::Orientation).to_string(),
                items: [StringKey::Horizontal, StringKey::Vertical]
                    .map(|key| preysense_i18n::get(Locale::EnUs, key).to_string())
                    .into(),
                automation_id: "OverlaySettings.DropdownOrientation".to_string(),
                ..theme_dropdown.clone()
            },
            appearance: OverlayAppearanceState::default(),
            theme_dropdown,
            hud_scale_slider,
            opacity_slider,
            text_opacity_slider,
            horizontal_anchor: OverlayHorizontalAnchor::Left,
            vertical_anchor: OverlayVerticalAnchor::Top,
            offset_fields: ["X", "Y"].map(|axis| {
                let mut field = TextBox::new("0");
                field.automation_id = format!("OverlaySettings.Offset{axis}");
                field.set_text("0");
                field
            }),
            offsets: [0; 2],
            offset_before_edit: 0,
            orientation: OverlayOrientation::Horizontal,
            show_fps: true,
            slots: OverlayDesignPreset::default()
                .spec()
                .slots
                .iter()
                .enumerate()
                .map(|(index, slot)| OverlayMetricSlot {
                    slot_id: (index + 1) as u32,
                    metric_key: slot.cpu_metric.to_owned(),
                    show_graph: slot.show_graph,
                    enabled: true,
                })
                .collect(),
            popup: None,
            last_popup: None,
            hover: None,
            pressed: None,
            drag_start: 0.0,
            scroll_y: 0.0,
            popup_motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        }
    }

    /// Selects an overlay theme by raw config name, falling back to `MatchApplication`.
    pub fn select_theme_name(&mut self, name: &str) -> OverlayTheme {
        let resolved = OverlayAppearanceState::resolve_theme_name(name);
        self.select_theme(resolved);
        resolved
    }

    /// Applies a classic `OverlayDesignPreset` (switching into Custom Grid mode).
    pub fn apply_design_preset(&mut self, preset: OverlayDesignPreset) {
        let ov = self.preset_overrides.get(preset.spec().id).cloned();
        self.apply_classic_preset(preset, ov.as_ref(), None);
    }

    pub fn select_theme(&mut self, theme: OverlayTheme) {
        self.appearance.set_theme(theme);
        self.theme_dropdown.selected_index = ALL_OVERLAY_THEMES
            .iter()
            .position(|&t| t == theme)
            .unwrap_or(0);
        self.pending_actions
            .push(HwViewAction::SetOverlayTheme(theme));
    }

    pub fn set_show_fps(&mut self, enabled: bool) {
        self.show_fps = enabled;
        self.pending_actions
            .push(HwViewAction::SetOverlayShowFps(enabled));
    }

    pub fn set_orientation(&mut self, orientation: OverlayOrientation) {
        self.orientation = orientation;
        self.pending_actions
            .push(HwViewAction::SetOverlayOrientation(orientation));
    }

    pub fn set_position(
        &mut self,
        horizontal: OverlayHorizontalAnchor,
        vertical: OverlayVerticalAnchor,
    ) {
        self.horizontal_anchor = horizontal;
        self.vertical_anchor = vertical;
        self.pending_actions.push(HwViewAction::SetOverlayPosition {
            horizontal,
            vertical,
        });
    }

    pub fn step_hud_scale(&mut self, delta: i32, now: Instant) -> Option<u16> {
        let next = self.hud_scale_slider.step_by(delta, now, true)?.round() as u16;
        self.pending_actions
            .push(HwViewAction::SetOverlayScale(next));
        Some(next)
    }

    pub fn set_slots(&mut self, mut slots: Vec<OverlayMetricSlot>) {
        slots.truncate(MAX_OVERLAY_METRIC_SLOTS);
        self.slots = slots.clone();
        self.pending_actions
            .push(HwViewAction::SetOverlaySlots(slots));
    }

    pub(super) fn has_open_popup(&self) -> bool {
        self.popup.is_some()
    }

    pub fn trigger_hotkey(&mut self) {
        self.pending_actions
            .push(HwViewAction::TriggerOverlayHotkey);
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.title_bar.title = ctx.tr(StringKey::Overlay_Settings).to_string();
        self.theme_dropdown.title = ctx.tr(StringKey::Theme).to_string();
        self.theme_dropdown.items = localized_theme_items(ctx.locale);
        self.orientation_dropdown.title = ctx.tr(StringKey::Orientation).to_string();
        self.orientation_dropdown.items = [StringKey::Horizontal, StringKey::Vertical]
            .map(|key| ctx.tr(key).to_string())
            .into();
        self.hud_scale_slider.title = ctx.tr(StringKey::HUD_Scale).to_string();
        self.opacity_slider.title = ctx.tr(StringKey::Background_Opacity).to_string();
        self.text_opacity_slider.title = ctx.tr(StringKey::Text_Opacity).to_string();
    }

    fn sync_switch_motions(&mut self, bounds: DipRect, ctx: &HwViewContext) {
        let now = Instant::now();
        let layout = Layout::new(self, bounds);
        let visible_tabs = self.visible_tabs();
        let tab_selected = visible_tabs.iter().position(|&t| t == self.tab).unwrap_or(0);
        let tab_states: Vec<InteractionState> = visible_tabs
            .iter()
            .map(|&t| InteractionState {
                hovered: self.hover == Some(Target::Tab(t)),
                pressed: self.pressed == Some(Target::Tab(t)),
                disabled: false,
                keyboard_focused: false,
            })
            .collect();
        SegmentedTabs::sync_motion_states(
            &mut self.popup_motion,
            layout.tabs,
            0.0,
            0x3800,
            tab_selected,
            &tab_states,
            ctx.theme.button_main,
            &ctx.theme,
            now,
        );
        let show_fps = RectangularSwitch {
            checked: self.show_fps,
            on_text: None,
            off_text: None,
            state: InteractionState {
                hovered: self.hover == Some(Target::ShowFps),
                pressed: self.pressed == Some(Target::ShowFps),
                disabled: !self.is_target_enabled(Target::ShowFps),
                ..Default::default()
            },
            automation_id: String::new(),
        };
        show_fps.sync_motion(&mut self.popup_motion, 0x4400, &ctx.theme, now);
        for index in 0..self.slots.len() {
            let sw = RectangularSwitch {
                checked: self.slots[index].show_graph,
                on_text: None,
                off_text: None,
                state: InteractionState {
                    hovered: self.hover == Some(Target::Graph(index)),
                    pressed: self.pressed == Some(Target::Graph(index)),
                    disabled: !self.is_target_enabled(Target::Graph(index)),
                    ..Default::default()
                },
                automation_id: String::new(),
            };
            sw.sync_motion(
                &mut self.popup_motion,
                0x4410 + index as u64,
                &ctx.theme,
                now,
            );
        }
    }
}

impl HwViewSurface for OverlaySettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Metrics
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Overlay_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + Layout::PREVIEW
            + 20.0
            + SpacingTokens::COMPACT_SELECTION_HEIGHT
            + Layout::body_height(self);
        total.min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        if let Some(Target::Offset(axis)) = self.pressed {
            let rect = Layout::new(self, bounds).offset_field(axis);
            return self.offset_fields[axis].handle_pointer_drag(rect, pt);
        }
        if let Some(Target::Slider(i)) = self.pressed {
            let old = self.slider(i).draft_value;
            self.drag(i, pt.x, bounds);
            return old != self.slider(i).draft_value;
        }
        let next = self.hit(pt, bounds);
        let prev = std::mem::replace(&mut self.hover, next);
        let changed = prev != next;
        if changed {
            self.sync_switch_motions(bounds, ctx);
        }
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        self.pressed = self.hit(pt, bounds);
        if let Some(Target::Offset(axis)) = self.pressed {
            let rect = Layout::new(self, bounds).offset_field(axis);
            if self.focused_offset().is_some_and(|cur| cur != axis) {
                self.finish_offset_edit();
            }
            if !self.offset_fields[axis].focused {
                self.offset_before_edit = self.offsets[axis];
            }
            return self.offset_fields[axis].handle_pointer_down(
                rect,
                pt,
                super::common::is_shift_held(),
            );
        }
        let was_editing = self.focused_offset().is_some();
        self.finish_offset_edit();
        if self.pressed.is_none() && self.popup.is_some() {
            self.dismiss();
            return true;
        }
        if let Some(Target::Slider(i)) = self.pressed {
            self.drag_start = self.slider(i).committed_value;
            self.drag(i, pt.x, bounds);
        }
        self.sync_switch_motions(bounds, ctx);
        was_editing || self.pressed.is_some()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let Some(target) = self.pressed.take() else {
            return false;
        };
        if let Target::Slider(i) = target {
            self.drag(i, pt.x, bounds);
        } else if self.hit(pt, bounds) != Some(target) {
            self.sync_switch_motions(bounds, ctx);
            return true;
        }
        if !matches!(target, Target::Offset(_)) {
            self.activate(target);
        }
        self.sync_switch_motions(bounds, ctx);
        true
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if let Some(axis) = self.focused_offset() {
            match vk {
                0x0D => self.finish_offset_edit(),
                0x09 => {
                    let next = 1 - axis;
                    self.finish_offset_edit();
                    self.offset_before_edit = self.offsets[next];
                    self.offset_fields[next].focus_for_typing();
                    self.offset_fields[next].select_all();
                }
                _ => {
                    let handled = self.offset_fields[axis].handle_key_down(
                        vk, super::common::is_ctrl_held(), super::common::is_shift_held(),
                    );
                    if handled {
                        self.update_offset(axis);
                    }
                    return handled;
                }
            }
            return true;
        }
        false
    }

    fn handle_char(&mut self, ch: char) -> bool {
        let Some(axis) = self.focused_offset() else {
            return false;
        };
        let field = &mut self.offset_fields[axis];
        if ch.is_ascii_digit() || matches!(ch, '-' | '+') {
            field.insert_char(ch);
            self.update_offset(axis);
            return true;
        }
        false
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.popup_motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.dismiss();
    }

    fn on_hidden(&mut self) {
        self.finish_offset_edit();
        self.cancel_pointer();
        self.popup_motion.clear_all();
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.pressed.is_some() {
            return false;
        }
        let layout = Layout::new(self, bounds);
        if let Some(dropdown) = self.popup {
            let popup = layout.popup(self, bounds, dropdown).inner();
            self.popup_scroll_y =
                (popup.scroll_y - delta * popup.item_height * 2.0).clamp(0.0, popup.max_scroll());
            self.hover = layout
                .popup(self, bounds, dropdown)
                .hit(pt)
                .map(Target::Item);
            return true;
        }
        self.hover = None;
        layout.viewport.wheel(pt, delta, &mut self.scroll_y)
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

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        store.clear();
        let root_id = 2201;
        let mut children = Vec::new();
        let bounds = DipRect::new(
            0.0,
            0.0,
            ctx.dpi.px_to_dip_x(origin_px.width()),
            ctx.dpi.px_to_dip_y(origin_px.height()),
        );
        self.register_children(store, ctx, origin_px, bounds, root_id, &mut children);
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::overlay::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::overlay::SETTINGS_WINDOW,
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
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Overlay_Settings),
        )?;

        self.draw_content(canvas, bounds, ctx)
    }
}

impl OverlaySettingsView {
    fn tab_names(ctx: &HwViewContext) -> [&'static str; 3] {
        [
            ctx.tr(StringKey::Overlay_Tab_Design),
            ctx.tr(StringKey::Overlay_Tab_Appearance),
            ctx.tr(StringKey::Metrics),
        ]
    }

    pub(super) fn register_children(
        &self,
        store: &mut UiaTreeStore,
        ctx: &HwViewContext,
        origin: PxRect,
        bounds: DipRect,
        root: u64,
        children: &mut Vec<u64>,
    ) {
        let layout = Layout::new(self, bounds);
        let screen = |rect| dip_rect_to_screen_px(rect, origin, ctx.dpi);
        let studio_presets = builtin_studio_presets();
        layout.controls(self, |target, rect, enabled| {
            let visible = if matches!(target, Target::Tab(_)) {
                rect
            } else {
                rect.intersect(layout.viewport.rect)
                    .unwrap_or(DipRect::ZERO)
            };
            let mut value = None;
            let mut range = None;
            let mut selected = None;
            let mut toggle = None;
            let (id, aid, name, kind) = match target {
                Target::Tab(tab) => {
                    selected = Some(tab == self.tab);
                    (
                        2300 + tab as u64,
                        format!("OverlaySettings.Tab.{tab:?}"),
                        Self::tab_names(ctx)[tab as usize].to_owned(),
                        UiaControlKind::TabItem,
                    )
                }
                Target::StudioPreset(index) => {
                    let preset = &studio_presets[index];
                    let active = self.selected_custom.is_none()
                        && self.studio_preset_id.as_deref() == Some(preset.id.as_str());
                    selected = Some(active);
                    (
                        // Preserve existing UIA node IDs, including Classic at 2232.
                        match index {
                            0 => 2233,
                            1 => 2234,
                            2..=13 => 2220 + (index - 2) as u64,
                            _ => 2270 + (index - 14) as u64,
                        },
                        format!("OverlaySettings.Preset.{}", preset.id),
                        preset.name.clone(),
                        UiaControlKind::Button,
                    )
                }
                Target::CustomGrid => {
                    selected = Some(!self.is_studio_mode() && self.selected_custom.is_none());
                    (
                        2232,
                        "OverlaySettings.Preset.classic".to_owned(),
                        "PreySense".to_owned(),
                        UiaControlKind::Button,
                    )
                }
                Target::CustomPreset(index) => {
                    let custom = &self.custom_presets[index];
                    selected = Some(self.selected_custom.as_deref() == Some(custom.id.as_str()));
                    (
                        30000 + index as u64,
                        format!("OverlaySettings.Preset.{}", custom.id),
                        custom.name.clone(),
                        UiaControlKind::Button,
                    )
                }
                Target::StudioTheme(index) => {
                    let theme_id = StudioThemeId::ALL[index];
                    selected = Some(self.studio_theme_id == theme_id);
                    (
                        match index {
                            0 => 2258,
                            1 => 2259,
                            2..=9 => 2250 + (index - 2) as u64,
                            _ => 2280 + (index - 10) as u64,
                        },
                        format!("OverlaySettings.StudioTheme.{}", theme_id.as_str()),
                        theme_id.display_name().to_owned(),
                        UiaControlKind::Button,
                    )
                }
                Target::Combo(dropdown) => {
                    let (id, aid, name) = match dropdown {
                        Dropdown::Theme => (
                            2202,
                            self.theme_dropdown.automation_id.clone(),
                            self.theme_dropdown.title.clone(),
                        ),
                        Dropdown::Orientation => (
                            2215,
                            self.orientation_dropdown.automation_id.clone(),
                            self.orientation_dropdown.title.clone(),
                        ),
                        Dropdown::SlotMetric(index) => (
                            2420 + index as u64,
                            format!("OverlaySettings.SlotMetric.{index}"),
                            format!("{} {}", ctx.tr(StringKey::Overlay_Metric_Slots), index + 1),
                        ),
                    };
                    value = Some(dropdown.item_label(self.selected(dropdown), ctx));
                    (id, aid, name, UiaControlKind::ComboBox)
                }
                Target::Offset(axis) => {
                    let field = &self.offset_fields[axis];
                    value = Some(field.text().to_owned());
                    (
                        2330 + axis as u64,
                        field.automation_id.clone(),
                        ctx.tr(OFFSET_LABELS[axis]).to_owned(),
                        UiaControlKind::Edit,
                    )
                }
                Target::Position(index) => {
                    let horizontal =
                        [StringKey::Left, StringKey::Center, StringKey::Right][index % 3];
                    let vertical =
                        [StringKey::Top, StringKey::Center, StringKey::Bottom][index / 3];
                    selected = Some(self.position_index() == index);
                    (
                        2320 + index as u64,
                        format!("OverlaySettings.Position.{index}"),
                        format!("{} {}", ctx.tr(vertical), ctx.tr(horizontal)),
                        UiaControlKind::Button,
                    )
                }
                Target::Slider(index) => {
                    let slider = self.slider_ref(index);
                    range = Some(UiaRangeState {
                        value: slider.draft_value,
                        min: slider.min,
                        max: slider.max,
                        small_change: slider.small_change,
                        large_change: slider.large_change,
                    });
                    value = Some(slider.format_display_value());
                    (
                        [2203, 2209, 2210][index],
                        slider.automation_id.clone(),
                        slider.title.clone(),
                        UiaControlKind::Slider,
                    )
                }
                Target::ShowFps => {
                    let title = ctx.tr(StringKey::Show_FPS);
                    let checked = self.show_fps;
                    toggle = Some(checked);
                    (
                        2204,
                        SHOW_FPS_ID.to_owned(),
                        title.to_owned(),
                        UiaControlKind::CheckBox,
                    )
                }
                Target::AddSlot => (
                    2390,
                    "OverlaySettings.AddSlot".to_owned(),
                    ctx.tr(StringKey::Add_Slot).to_owned(),
                    UiaControlKind::Button,
                ),
                Target::RemoveSlot(index) => {
                    let metric = metric_slot_display_label(&self.slots[index].metric_key, ctx);
                    (
                        2380 + index as u64,
                        format!("OverlaySettings.RemoveSlot.{index}"),
                        format!("{}: {metric}", ctx.tr(StringKey::Remove_Slot)),
                        UiaControlKind::Button,
                    )
                }
                Target::Graph(index) => {
                    let slot = &self.slots[index];
                    toggle = Some(slot.show_graph);
                    (
                        2340 + index as u64,
                        format!("OverlaySettings.SlotGraph.{index}"),
                        format!(
                            "{}: {}",
                            ctx.tr(StringKey::Show_graph),
                            metric_slot_display_label(&slot.metric_key, ctx)
                        ),
                        UiaControlKind::CheckBox,
                    )
                }
                Target::Move(index, delta) => {
                    let direction = if delta < 0 { "Up" } else { "Down" };
                    let metric = metric_slot_display_label(&self.slots[index].metric_key, ctx);
                    (
                        2360 + index as u64 * 2 + u64::from(delta > 0),
                        format!("OverlaySettings.Move{direction}.{index}"),
                        format!("Move {metric} {direction}"),
                        UiaControlKind::Button,
                    )
                }
                Target::Item(_) => return,
            };
            push_uia_node(
                store,
                root,
                children,
                id,
                &aid,
                &name,
                kind,
                screen(visible),
                enabled && self.popup.is_none(),
                value,
                toggle,
                range,
                selected,
            );
        });
        if let Some(dropdown) = self.popup {
            let popup = layout.popup(self, bounds, dropdown).inner();
            for index in 0..dropdown.count() {
                let row = popup
                    .row_rect(index)
                    .intersect(popup.inner_rect())
                    .unwrap_or(DipRect::ZERO);
                push_uia_node(
                    store,
                    root,
                    children,
                    2400 + index as u64,
                    &format!("OverlaySettings.{dropdown:?}.{index}"),
                    &dropdown.item_label(index, ctx),
                    UiaControlKind::ListItem,
                    screen(row),
                    true,
                    None,
                    None,
                    None,
                    Some(self.selected(dropdown) == index),
                );
            }
        }
    }
}

impl OverlaySettingsView {
    fn interaction(&self, target: Target, enabled: bool) -> InteractionState {
        if !enabled {
            return InteractionState {
                disabled: true,
                ..Default::default()
            };
        }
        InteractionState {
            hovered: self.hover == Some(target),
            pressed: self.pressed == Some(target),
            ..Default::default()
        }
    }

    pub(super) fn draw_content(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let layout = Layout::new(self, bounds);
        let theme = &ctx.theme;
        let locale = ctx.locale_code();
        let format = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            locale,
        )
        .with_ellipsis(true);
        let caption = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        let trailing_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            locale,
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        let trailing_caption = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);

        // 1. Live Preview Well (draws real StudioPreset elements in Studio mode, or classic grid).
        // Use a recessed dark well instead of `.mix(...)` on translucent Glass white tokens, which
        // previously discarded alpha and turned the well into opaque `#A6A6A6` light gray.
        let well = if theme.is_glass_active {
            Rgba::from_rgba(0x0B, 0x0D, 0x12, 0x6E)
        } else if theme.is_light {
            theme.window_shell_bg.mix(Rgba::BLACK, 0.72)
        } else {
            theme.window_shell_bg.mix(Rgba::BLACK, 0.25)
        };
        canvas.fill_rounded_rect(layout.preview, RadiiTokens::CARD, well)?;
        canvas.stroke_rounded_rect(layout.preview, RadiiTokens::CARD, theme.border_subtle, 1.0)?;

        let sample_telemetry = StudioTelemetry::preview_sample();
        let sample_history = StudioTelemetryHistory::preview_sample();
        let classic_preview = Preview::current(self, ctx);

        if let Some(studio_preset) = self.active_studio_preset() {
            draw_studio_live_preview(
                canvas,
                layout.preview,
                studio_preset,
                self.studio_theme_id,
                self.hud_scale_slider.draft_value as f32 / 100.0,
                if self.appearance.theme == OverlayTheme::Minimal {
                    0.0
                } else {
                    self.opacity_slider.draft_value as f32
                },
                self.text_opacity_slider.draft_value as f32,
                &sample_telemetry,
                &sample_history,
                ctx,
            )?;
        } else {
            let mut cache = self.preview_cache.borrow_mut();
            if cache
                .as_ref()
                .is_none_or(|(key, _)| key != &classic_preview.grid)
            {
                *cache = Some((classic_preview.grid, classic_preview.grid.measure()));
            }
            if let Some((_, metrics)) = cache.as_ref() {
                classic_preview.draw(canvas, layout.preview, metrics, ctx)?;
            }
        }

        // 2. Segmented Tab Track (matches Effect Gallery workspace tabs; Metrics tab is shown only for the PreySense theme)
        let visible_tabs = self.visible_tabs();
        let tab_names = Self::tab_names(ctx);
        let tab_icons: Vec<Option<&'static str>> = visible_tabs
            .iter()
            .map(|&t| {
                Some(match t {
                    Tab::Design => "Lucide.Sparkles",
                    Tab::Appearance => "Lucide.Palette",
                    Tab::Metrics => "Lucide.Activity",
                })
            })
            .collect();
        let mut tabs = SegmentedTabs {
            labels: visible_tabs
                .iter()
                .map(|&t| tab_names[t as usize].to_owned())
                .collect(),
            selected_index: visible_tabs
                .iter()
                .position(|&t| t == self.tab)
                .unwrap_or(0),
            gap_dip: 0.0,
            states: vec![InteractionState::default(); visible_tabs.len()],
        };
        for (idx, &tab) in visible_tabs.iter().enumerate() {
            tabs.states[idx] = self.interaction(Target::Tab(tab), true);
        }
        tabs.draw_track_with_icons_with_motion(
            canvas,
            layout.tabs,
            theme,
            locale,
            &tab_icons,
            &self.popup_motion,
            0x3800,
        )?;

        // 3. Scrollable Tab Body Card
        canvas.push_clip(layout.viewport.rect);
        canvas.fill_rounded_rect(layout.card, RadiiTokens::CARD, theme.card_bg)?;

        if self.tab == Tab::Appearance {
            if self.is_studio_mode() {
                super::common::draw_section_heading(
                    canvas,
                    layout.palette_header,
                    ctx.tr(StringKey::Overlay_Studio_Palette),
                    theme,
                    locale,
                )?;
            }
            canvas.draw_text(
                ctx.tr(StringKey::Overlay_Position),
                DipRect::new(layout.position.x, layout.position.y,
                    (layout.position.width - 304.0).max(0.0), layout.position.height),
                &format,
                theme.text_primary,
                None,
            )?;
        } else if self.tab == Tab::Metrics {
            let supports_graphs =
                self.is_studio_mode() || self.spec_for_selection().supports_graphs;
            if layout
                .slots_header
                .intersect(layout.viewport.rect)
                .is_some()
            {
                let graph_label_w = if supports_graphs {
                    Layout::SLOT_GRAPH_HEADER_W + 10.0
                } else {
                    0.0
                };
                let title_rect = DipRect::new(
                    layout.slots_header.x,
                    layout.slots_header.y,
                    (layout.add_slot_btn.x - layout.slots_header.x - graph_label_w - 8.0).max(0.0),
                    layout.slots_header.height,
                );
                super::common::draw_section_heading(
                    canvas,
                    title_rect,
                    ctx.tr(StringKey::Overlay_Metric_Slots),
                    theme,
                    locale,
                )?;
                if supports_graphs {
                    let graph_label_rect = DipRect::new(
                        layout.add_slot_btn.x - Layout::SLOT_GRAPH_HEADER_W - 10.0,
                        layout.add_slot_btn.y,
                        Layout::SLOT_GRAPH_HEADER_W,
                        layout.add_slot_btn.height,
                    );
                    canvas.draw_text(
                        ctx.tr(StringKey::Show_graph),
                        graph_label_rect,
                        &trailing_caption,
                        theme.text_secondary,
                        None,
                    )?;
                }
            }
        }

        let studio_presets = builtin_studio_presets();
        let mut result = Ok(());
        layout.controls(self, |target, rect, enabled| {
            if matches!(target, Target::Tab(_)) || result.is_err() {
                return;
            }
            let mut paint_bounds = rect;
            if matches!(target, Target::Slider(_)) {
                paint_bounds.y -= 20.0;
                paint_bounds.height += 20.0;
            }
            if paint_bounds.intersect(layout.viewport.rect).is_none() {
                return;
            }
            let state = self.interaction(target, enabled);
            result = (|| match target {
                Target::StudioPreset(index) => {
                    let preset = &studio_presets[index];
                    let active = self.selected_custom.is_none()
                        && self.studio_preset_id.as_deref() == Some(preset.id.as_str());
                    let bg = if state.hovered {
                        theme.button_hover
                    } else if active {
                        theme.control_selected
                    } else {
                        theme.elevated_card_bg
                    };
                    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                    if active {
                        canvas.stroke_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            theme.accent.with_alpha(210),
                            1.4,
                        )?;
                    }
                    let miniature = DipRect::new(
                        rect.x + 5.0,
                        rect.y + 5.0,
                        rect.width - 10.0,
                        rect.height - 29.0,
                    );
                    canvas.fill_rounded_rect(miniature, RadiiTokens::CONTROL, well)?;
                    let thumb_theme = if active {
                        self.studio_theme_id
                    } else {
                        preset.theme_id
                    };
                    draw_studio_thumbnail(
                        canvas,
                        miniature,
                        preset,
                        thumb_theme,
                        &sample_telemetry,
                        &sample_history,
                    )?;
                    canvas.draw_text(
                        &preset.name,
                        DipRect::new(rect.x + 4.0, miniature.bottom(), rect.width - 8.0, 23.0),
                        &caption,
                        theme.text_primary,
                        None,
                    )
                }
                Target::CustomGrid => {
                    let active = !self.is_studio_mode() && self.selected_custom.is_none();
                    let bg = if state.hovered {
                        theme.button_hover
                    } else if active {
                        theme.control_selected
                    } else {
                        theme.elevated_card_bg
                    };
                    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                    if active {
                        canvas.stroke_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            theme.accent.with_alpha(210),
                            1.4,
                        )?;
                    }
                    let miniature = DipRect::new(
                        rect.x + 5.0,
                        rect.y + 5.0,
                        rect.width - 10.0,
                        rect.height - 29.0,
                    );
                    canvas.fill_rounded_rect(miniature, RadiiTokens::CONTROL, well)?;
                    classic_preview.thumbnail(canvas, miniature)?;
                    canvas.draw_text(
                        "PreySense",
                        DipRect::new(rect.x + 4.0, miniature.bottom(), rect.width - 8.0, 23.0),
                        &caption,
                        theme.text_primary,
                        None,
                    )
                }
                Target::CustomPreset(index) => {
                    let custom = &self.custom_presets[index];
                    let active = self.selected_custom.as_deref() == Some(custom.id.as_str());
                    let bg = if state.hovered {
                        theme.button_hover
                    } else if active {
                        theme.control_selected
                    } else {
                        theme.elevated_card_bg
                    };
                    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                    if active {
                        canvas.stroke_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            theme.accent.with_alpha(210),
                            1.4,
                        )?;
                    }
                    let miniature = DipRect::new(
                        rect.x + 5.0,
                        rect.y + 5.0,
                        rect.width - 10.0,
                        rect.height - 29.0,
                    );
                    canvas.fill_rounded_rect(miniature, RadiiTokens::CONTROL, well)?;
                    let base_stripped = strip_studio_prefix(&custom.base_preset);
                    if let Some(studio_base) = builtin_studio_preset(base_stripped) {
                        draw_studio_thumbnail(
                            canvas,
                            miniature,
                            studio_base,
                            studio_base.theme_id,
                            &sample_telemetry,
                            &sample_history,
                        )?;
                    } else {
                        let classic =
                            OverlayDesignPreset::from_id(&custom.base_preset).unwrap_or_default();
                        Preview::preset(classic.spec(), Some(&custom.overrides), ctx)
                            .thumbnail(canvas, miniature)?;
                    }
                    canvas.draw_text(
                        &custom.name,
                        DipRect::new(rect.x + 4.0, miniature.bottom(), rect.width - 8.0, 23.0),
                        &caption,
                        theme.text_primary,
                        None,
                    )
                }
                Target::StudioTheme(index) => {
                    let theme_id = StudioThemeId::ALL[index];
                    let pal = studio_palette(theme_id);
                    let active = self.studio_theme_id == theme_id;
                    let bg = if state.hovered {
                        theme.button_hover
                    } else if active {
                        theme.control_selected
                    } else {
                        theme.elevated_card_bg
                    };
                    canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                    if active {
                        canvas.stroke_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            theme.accent.with_alpha(220),
                            1.4,
                        )?;
                    }
                    let chip = DipRect::new(rect.x + 6.0, rect.y + 5.0, rect.width - 12.0, 14.0);
                    canvas.fill_rounded_rect(chip, 3.0, to_ui_rgba(pal.bg).with_alpha(255))?;
                    canvas.stroke_rounded_rect(
                        chip,
                        3.0,
                        to_ui_rgba(pal.line).with_alpha(170),
                        0.8,
                    )?;
                    let panel_bar = DipRect::new(
                        chip.x + 2.5,
                        chip.y + 2.5,
                        chip.width * 0.42,
                        chip.height - 5.0,
                    );
                    canvas.fill_rounded_rect(
                        panel_bar,
                        2.0,
                        to_ui_rgba(pal.panel).with_alpha(255),
                    )?;
                    for (dot_i, dot_color) in [pal.accent, pal.gpu, pal.cpu].into_iter().enumerate()
                    {
                        let dx = chip.right() - 26.0 + dot_i as f32 * 8.0;
                        let dot = DipRect::new(dx, chip.center_y() - 3.0, 6.0, 6.0);
                        canvas.fill_rounded_rect(
                            dot,
                            3.0,
                            to_ui_rgba(dot_color).with_alpha(255),
                        )?;
                    }
                    canvas.draw_text(
                        theme_id.display_name(),
                        DipRect::new(rect.x + 4.0, chip.bottom() + 1.0, rect.width - 8.0, 19.0),
                        &caption,
                        theme.text_primary,
                        None,
                    )
                }
                Target::AddSlot => {
                    let mut button =
                        Button::new(ctx.tr(StringKey::Add_Slot), ButtonVariant::Standard);
                    button.icon_key = Some("Lucide.Plus");
                    button.automation_id = "OverlaySettings.AddSlot".to_owned();
                    button.state = state;
                    button.draw(canvas, rect, theme, locale)
                }
                Target::Combo(dropdown) => match dropdown {
                    Dropdown::Theme | Dropdown::Orientation => {
                        let (mut combo, row) = match dropdown {
                            Dropdown::Theme => (self.theme_dropdown.clone(), layout.theme),
                            Dropdown::Orientation => {
                                (self.orientation_dropdown.clone(), layout.orientation)
                            }
                            Dropdown::SlotMetric(_) => unreachable!(),
                        };
                        combo.selected_index = self.selected(dropdown);
                        combo.popup_open = self.popup == Some(dropdown);
                        combo.state = state;
                        combo.draw(canvas, row, theme, locale)
                    }
                    Dropdown::SlotMetric(index) => {
                        let popup_open = self.popup == Some(Dropdown::SlotMetric(index));
                        let selected_label = self
                            .slots
                            .get(index)
                            .map(|slot| {
                                metric_slot_display_label(
                                    ALL_METRIC_COUPLES[slot_couple_index(&slot.metric_key)].id,
                                    ctx,
                                )
                            })
                            .unwrap_or_default();
                        preysense_ui::controls::draw_dropdown_trigger(
                            canvas,
                            rect,
                            &selected_label,
                            popup_open,
                            state,
                            theme,
                            locale,
                            None,
                        )
                    }
                },
                Target::Offset(axis) => {
                    let label = DipRect::new(rect.x - 100.0, rect.y, 92.0, rect.height);
                    canvas.draw_text(ctx.tr(OFFSET_LABELS[axis]), label, &trailing_fmt, theme.text_primary, None)?;
                    self.offset_fields[axis].draw_with(canvas, rect, theme, locale, None, Some(state))
                }
                Target::Position(index) => {
                    let active = self.position_index() == index;
                    let color = if active {
                        theme.accent
                    } else if state.hovered {
                        theme.button_hover
                    } else {
                        theme.button_main
                    };
                    canvas.fill_rounded_rect(rect, 4.0, color)?;
                    let dot = DipRect::new(rect.center_x() - 2.5, rect.center_y() - 2.5, 5.0, 5.0);
                    canvas.fill_rounded_rect(
                        dot,
                        2.5,
                        if active {
                            theme.card_bg
                        } else {
                            theme.text_muted
                        },
                    )
                }
                Target::Slider(index) => {
                    let mut slider = self.slider_ref(index).clone();
                    slider.automation_id = format!("Overlay.Slider.{index}");
                    slider.state = state;
                    let header = DipRect::new(rect.x, rect.y - 20.0, rect.width, 20.0);
                    slider.draw(canvas, header, rect, theme, locale)
                }
                Target::ShowFps => {
                    let title = ctx.tr(StringKey::Show_FPS);
                    let checked = self.show_fps;
                    SettingSwitchRow {
                        title: title.to_owned(),
                        icon_key: None,
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked,
                            on_text: None,
                            off_text: None,
                            state,
                            automation_id: SHOW_FPS_ID.to_owned(),
                        },
                    }
                    .draw_with_motion(
                        canvas,
                        rect,
                        theme,
                        locale,
                        &self.popup_motion,
                        0x4400,
                    )
                }
                Target::Graph(index) => RectangularSwitch {
                    checked: self.slots[index].show_graph,
                    on_text: None,
                    off_text: None,
                    state,
                    automation_id: format!("OverlaySettings.SlotGraph.{index}"),
                }
                .draw_with_motion(
                    canvas,
                    rect,
                    theme,
                    locale,
                    &self.popup_motion,
                    0x4410 + index as u64,
                ),
                Target::Move(_, delta) => {
                    let mut button = Button::new("", ButtonVariant::IconOnly);
                    button.icon_key = Some(if delta < 0 {
                        "Lucide.ChevronUp"
                    } else {
                        "Lucide.ChevronDown"
                    });
                    button.state = state;
                    button.draw(canvas, rect, theme, locale)
                }
                Target::RemoveSlot(_) => {
                    let mut button = Button::new("", ButtonVariant::IconOnly);
                    button.icon_key = Some("Lucide.Minus");
                    button.state = state;
                    button.draw(canvas, rect, theme, locale)
                }
                Target::Tab(_) | Target::Item(_) => Ok(()),
            })();
        });
        canvas.pop_clip();
        result?;
        layout.viewport.draw_scrollbar(canvas, theme)?;
        let draw_popup = self.popup.or_else(|| {
            let prev = self.last_popup?;
            (self.popup_motion.popup_progress(prev.motion_node_id(), false) > 0.001).then_some(prev)
        });
        if let Some(dropdown) = draw_popup {
            let is_open = self.popup == Some(dropdown);
            let hovered = if is_open {
                match self.hover {
                    Some(Target::Item(index)) => Some(index),
                    _ => None,
                }
            } else {
                None
            };
            let progress = self
                .popup_motion
                .popup_progress(dropdown.motion_node_id(), is_open);
            layout.popup(self, bounds, dropdown).draw_animated(
                canvas,
                ctx,
                Some(self.selected(dropdown)),
                hovered,
                progress,
                |index| dropdown.item_label(index, ctx),
            )?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Studio Live Preview & Real-Geometry Thumbnail Renderers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_preview_ring(
    canvas: &mut Canvas<'_>,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    track: Rgba,
    fill: Rgba,
    value: Option<f64>,
    max_val: f32,
) -> Result<(), RenderError> {
    if radius <= 2.0 || max_val <= 0.0 {
        return Ok(());
    }
    const SEGMENTS: usize = 32;
    let draw_arc = |canvas: &mut Canvas<'_>, frac: f32, color: Rgba| -> Result<(), RenderError> {
        let steps = ((frac * SEGMENTS as f32).ceil() as usize).clamp(2, SEGMENTS);
        let start = -std::f32::consts::FRAC_PI_2;
        let sweep = frac * std::f32::consts::TAU;
        let mut prev = DipPoint::new(
            cx + start.cos() * radius,
            cy + start.sin() * radius,
        );
        for i in 1..=steps {
            let a = start + sweep * (i as f32 / steps as f32);
            let next = DipPoint::new(cx + a.cos() * radius, cy + a.sin() * radius);
            canvas.draw_line(prev, next, color, thickness, false)?;
            prev = next;
        }
        Ok(())
    };
    draw_arc(canvas, 1.0, track)?;
    if let Some(raw) = value.filter(|v| v.is_finite() && *v > 0.0) {
        let frac = ((raw as f32) / max_val).clamp(0.0, 1.0);
        if frac > 0.01 {
            draw_arc(canvas, frac, fill)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_studio_live_preview(
    canvas: &mut Canvas<'_>,
    well: DipRect,
    preset: &StudioPreset,
    theme_id: StudioThemeId,
    user_scale: f32,
    opacity_pct: f32,
    text_opacity_pct: f32,
    telemetry: &StudioTelemetry,
    history: &StudioTelemetryHistory,
    ctx: &HwViewContext,
) -> Result<(), RenderError> {
    let palette = studio_palette(theme_id);
    let pw = preset.size_dip.width.max(1.0);
    let ph = preset.size_dip.height.max(1.0);
    let fit = ((well.width - 20.0) / pw)
        .min((well.height - 14.0) / ph)
        .max(0.05);
    // Allow user scale slider to visibly adjust preview size while clamping cleanly inside `well`.
    let zoom = (fit * (0.78 + 0.22 * user_scale.clamp(0.5, 2.0))).min(fit);
    let draw_w = pw * zoom;
    let draw_h = ph * zoom;
    let origin_x = well.center_x() - draw_w * 0.5;
    let origin_y = well.center_y() - draw_h * 0.5;
    let canvas_rect = DipRect::new(origin_x, origin_y, draw_w, draw_h);
    let px = |x: f32| origin_x + x * zoom;
    let py = |y: f32| origin_y + y * zoom;

    // 1. Outer rounded HUD panel
    if preset.background && opacity_pct > 0.0 {
        let radius = (preset.corner_radius_dip * zoom).min(draw_w.min(draw_h) * 0.5);
        let bg = scale_bg_ui_alpha(to_ui_rgba(palette.bg), opacity_pct);
        canvas.fill_rounded_rect(canvas_rect, radius, bg)?;
    }

    let font_family: &str = if preset.font_family.eq_ignore_ascii_case("Cascadia Mono") {
        "Cascadia Mono"
    } else if preset.font_family.eq_ignore_ascii_case("Bahnschrift") {
        "Bahnschrift"
    } else {
        "Segoe UI"
    };
    let locale = ctx.locale_code();

    // 2. Render every StudioElement accurately
    for el in &preset.elements {
        match el {
            StudioElement::Panel {
                x,
                y,
                color,
                w,
                h,
                radius,
            } => {
                if opacity_pct <= 0.0 {
                    continue;
                }
                let r_rect = DipRect::new(px(*x), py(*y), *w * zoom, *h * zoom);
                let r = (*radius * zoom).min(r_rect.width.min(r_rect.height) * 0.5);
                let fill = scale_bg_ui_alpha(to_ui_rgba(palette.color(*color)), opacity_pct);
                canvas.fill_rounded_rect(r_rect, r, fill)?;
            }
            StudioElement::Line {
                x,
                y,
                color,
                x2,
                y2,
            } => {
                if text_opacity_pct > 0.0 {
                    canvas.draw_line(
                        DipPoint::new(px(*x), py(*y)),
                        DipPoint::new(px(*x2), py(*y2)),
                        scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct),
                        1.0,
                        false,
                    )?;
                }
            }
            StudioElement::Bar {
                x,
                y,
                color,
                w,
                h,
                metric,
                max,
            } => {
                let b_rect = DipRect::new(px(*x), py(*y), *w * zoom, (*h * zoom).max(2.0));
                let radius = (b_rect.height * 0.5).max(1.0);
                let track = to_ui_rgba(palette.line).with_alpha(120);
                canvas.fill_rounded_rect(b_rect, radius, track)?;
                if text_opacity_pct > 0.0
                    && let Some(val) = telemetry.value_for(*metric)
                    && *max > 0.0
                {
                    let frac = (val as f32 / *max).clamp(0.0, 1.0);
                    let fill_w = (b_rect.width * frac).max(0.0);
                    if fill_w > 0.5 {
                        canvas.fill_rounded_rect(
                            DipRect::new(b_rect.x, b_rect.y, fill_w, b_rect.height),
                            radius.min(fill_w * 0.5),
                            scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct),
                        )?;
                    }
                }
            }
            StudioElement::Ring {
                x,
                y,
                color,
                radius,
                thickness,
                metric,
                max,
            } => {
                draw_preview_ring(
                    canvas,
                    px(*x),
                    py(*y),
                    *radius * zoom,
                    (*thickness * zoom).max(1.2),
                    to_ui_rgba(palette.line).with_alpha(110),
                    scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct),
                    telemetry.value_for(*metric),
                    *max,
                )?;
            }
            StudioElement::Graph {
                x,
                y,
                color,
                w,
                h,
                metric,
                min: _,
                max,
                target,
                history_seconds,
            } => {
                let g_rect = DipRect::new(px(*x), py(*y), *w * zoom, *h * zoom);
                let radius = (4.0 * zoom).min(g_rect.width.min(g_rect.height) * 0.5);
                let series_col = scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct);
                if *h > 16.0 && opacity_pct > 0.0 {
                    canvas.fill_rounded_rect(
                        g_rect,
                        radius,
                        scale_bg_ui_alpha(to_ui_rgba(palette.panel), opacity_pct),
                    )?;
                }
                let max_pts = (*history_seconds as usize).clamp(2, STUDIO_HISTORY_CAPACITY);
                let mut buf = [f32::NAN; STUDIO_HISTORY_CAPACITY];
                let count = history.copy_recent(*metric, max_pts, &mut buf);
                let (g_min, g_max) = compute_auto_graph_bounds(&buf[..count], *max);
                let span = (g_max - g_min).max(0.001);
                let pad_y = 1.5;
                let plot_h = (g_rect.height - pad_y * 2.0).max(1.0);
                let map_y = |v: f32| {
                    let norm = ((v - g_min) / span).clamp(0.0, 1.0);
                    g_rect.bottom() - pad_y - norm * plot_h
                };

                if *h <= 16.0 {
                    let dx = g_rect.width / count.saturating_sub(1).max(1) as f32;
                    for (i, pair) in buf[..count].windows(2).enumerate() {
                        if pair[0].is_finite() && pair[1].is_finite() {
                            let x = g_rect.x + i as f32 * dx;
                            canvas.draw_line(
                                DipPoint::new(x, map_y(pair[0])),
                                DipPoint::new(x + dx, map_y(pair[1])),
                                series_col, zoom.max(1.0), false,
                            )?;
                        }
                    }
                    continue;
                }
                canvas.push_clip(g_rect);
                canvas.fill_vertical_gradient_rounded_rect(
                    g_rect,
                    radius,
                    &[
                        (0.0, series_col.with_alpha(44)),
                        (1.0, series_col.with_alpha(8)),
                    ],
                )?;
                for frac in [0.25f32, 0.50, 0.75] {
                    let gy = g_rect.bottom() - pad_y - frac * plot_h;
                    canvas.draw_line(
                        DipPoint::new(g_rect.x, gy),
                        DipPoint::new(g_rect.right(), gy),
                        to_ui_rgba(palette.line).with_alpha(45),
                        0.8,
                        false,
                    )?;
                }
                let dash_value = if *metric == StudioMetricId::FrameMs {
                    (count > 0).then(|| StudioTelemetryHistory::finite_mean(&buf[..count])).flatten()
                } else {
                    Some(*target)
                };
                if let Some(ref_val) = dash_value
                    && ref_val > g_min
                    && ref_val < g_max
                    && text_opacity_pct > 0.0
                {
                    let ty = map_y(ref_val);
                    canvas.draw_line(
                        DipPoint::new(g_rect.x, ty),
                        DipPoint::new(g_rect.right(), ty),
                        scale_ui_alpha(to_ui_rgba(palette.muted).with_alpha(165), text_opacity_pct),
                        1.0,
                        true,
                    )?;
                }
                let mut pts = [DipPoint::new(0.0, 0.0); STUDIO_HISTORY_CAPACITY];
                let denom = (max_pts.saturating_sub(1)).max(1) as f32;
                let step_x = g_rect.width / denom;
                let x_start = g_rect.right() - (count.saturating_sub(1) as f32) * step_x;
                let mut seg_start = 0usize;
                let mut tip: Option<DipPoint> = None;
                while seg_start < count {
                    while seg_start < count && !buf[seg_start].is_finite() {
                        seg_start += 1;
                    }
                    let mut seg_len = 0usize;
                    while seg_start + seg_len < count && buf[seg_start + seg_len].is_finite() {
                        let idx = seg_start + seg_len;
                        let pt = DipPoint::new(x_start + idx as f32 * step_x, map_y(buf[idx]));
                        pts[seg_len] = pt;
                        tip = Some(pt);
                        seg_len += 1;
                    }
                    if seg_len >= 2 {
                        canvas.draw_polyline(
                            &pts[..seg_len],
                            series_col,
                            (1.6 * zoom).max(1.1),
                            false,
                        )?;
                    }
                    seg_start += seg_len;
                }
                if let Some(tip) = tip {
                    let glow_r = (3.4 * zoom).max(2.2);
                    let core_r = (1.8 * zoom).max(1.2);
                    canvas.fill_ellipse(tip, glow_r, glow_r, series_col.with_alpha(64))?;
                    canvas.fill_ellipse(tip, core_r, core_r, series_col)?;
                }
                let label_size = (8.0 * zoom).max(5.5);
                if g_rect.height >= label_size * 2.4 && g_rect.width >= 100.0 * zoom && text_opacity_pct > 0.0 {
                    let max_label = match metric {
                        StudioMetricId::FrameMs => format!("{g_max:.0}ms"),
                        _ => format!("{g_max:.0}"),
                    };
                    let label_color =
                        scale_ui_alpha(to_ui_rgba(palette.muted).with_alpha(190), text_opacity_pct);
                    let right_x = g_rect.right() - (4.0 * zoom).max(2.0);
                    draw_preview_text_element(
                        canvas,
                        g_rect,
                        right_x,
                        g_rect.y + (2.0 * zoom).max(1.0),
                        &max_label,
                        font_family,
                        label_size,
                        StudioTextWeight::Regular,
                        StudioTextAlign::Right,
                        label_color,
                        locale,
                    )?;
                    draw_preview_text_element(
                        canvas,
                        g_rect,
                        right_x,
                        g_rect.bottom() - label_size - (3.5 * zoom).max(2.0),
                        "0",
                        font_family,
                        label_size,
                        StudioTextWeight::Regular,
                        StudioTextAlign::Right,
                        label_color,
                        locale,
                    )?;
                }
                canvas.pop_clip();
                canvas.stroke_rounded_rect(
                    g_rect,
                    radius,
                    to_ui_rgba(palette.line).with_alpha(110),
                    0.8,
                )?;
            }
            StudioElement::Text {
                x,
                y,
                color,
                text,
                size,
                weight,
                align,
            } => {
                if text_opacity_pct > 0.0 {
                    draw_preview_text_element(
                        canvas,
                        canvas_rect,
                        px(*x),
                        py(*y),
                        text,
                        font_family,
                        (*size * zoom).max(5.5),
                        *weight,
                        *align,
                        scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct),
                        locale,
                    )?;
                }
            }
            StudioElement::Metric {
                x,
                y,
                color,
                metric,
                size,
                weight,
                align,
                show_unit,
                unit_size,
            } => {
                if text_opacity_pct <= 0.0 {
                    continue;
                }
                let text_col = scale_ui_alpha(to_ui_rgba(palette.color(*color)), text_opacity_pct);
                let formatted = telemetry.format_metric(*metric, *show_unit, ctx.temperature_unit);
                let value = if let Some(unit_size) = unit_size
                    && let Some((value, unit)) = formatted
                        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
                        .filter(|&idx| idx > 0)
                        .map(|idx| (&formatted[..idx], formatted[idx..].trim_start()))
                        .filter(|(_, unit)| !unit.is_empty())
                {
                    draw_preview_text_element(
                        canvas, canvas_rect, px(x + 1.0), py(y + 1.5), unit, font_family,
                        (unit_size * zoom).max(5.5), *weight, StudioTextAlign::Left,
                        text_col, locale,
                    )?;
                    value
                } else {
                    &formatted
                };
                draw_preview_text_element(
                    canvas,
                    canvas_rect,
                    px(*x),
                    py(*y),
                    value,
                    font_family,
                    (*size * zoom).max(6.0),
                    *weight,
                    *align,
                    text_col,
                    locale,
                )?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_text_element(
    canvas: &mut Canvas<'_>,
    canvas_rect: DipRect,
    x: f32,
    y: f32,
    text: &str,
    font_family: &str,
    size: f32,
    weight: StudioTextWeight,
    align: StudioTextAlign,
    color: Rgba,
    locale: &str,
) -> Result<(), RenderError> {
    let _ = weight;
    let text_weight = TextWeight::Bold;
    let (h_align, rect) = match align {
        StudioTextAlign::Center => {
            let half = (x - canvas_rect.x).min(canvas_rect.right() - x).max(1.0);
            let height = (size * 1.4).max(10.0);
            (TextAlign::Center, DipRect::new(x - half, y - height * 0.5, 2.0 * half, height))
        }
        StudioTextAlign::Left => (
            TextAlign::Leading,
            DipRect::new(
                x,
                y,
                (canvas_rect.right() - x).max(16.0),
                (size * 1.4).max(10.0),
            ),
        ),
        StudioTextAlign::Right => (
            TextAlign::Trailing,
            DipRect::new(
                canvas_rect.x,
                y,
                (x - canvas_rect.x).max(16.0),
                (size * 1.4).max(10.0),
            ),
        ),
    };
    let vertical = if align == StudioTextAlign::Center {
        VerticalAlign::Center
    } else {
        VerticalAlign::Top
    };
    let fmt = TextFormatKey::new(font_family, size, text_weight, locale)
        .with_align(h_align, vertical)
        .with_tabular(true);
    canvas.draw_text(text, rect, &fmt, color, None)
}

/// Renders a miniature thumbnail directly from `preset`'s actual `StudioElement` geometry
/// (panels, dividers, bars, frametime curves + target reference line, and scaled typography blocks)
/// so every Studio gallery tile is unmistakably distinct.
fn draw_studio_thumbnail(
    canvas: &mut Canvas<'_>,
    well: DipRect,
    preset: &StudioPreset,
    theme_id: StudioThemeId,
    telemetry: &StudioTelemetry,
    history: &StudioTelemetryHistory,
) -> Result<(), RenderError> {
    let palette: StudioPalette = studio_palette(theme_id);
    let pw = preset.size_dip.width.max(1.0);
    let ph = preset.size_dip.height.max(1.0);
    let scale = ((well.width - 8.0) / pw)
        .min((well.height - 6.0) / ph)
        .max(0.02);
    let draw_w = pw * scale;
    let draw_h = ph * scale;
    let ox = well.center_x() - draw_w * 0.5;
    let oy = well.center_y() - draw_h * 0.5;
    let px = |x: f32| ox + x * scale;
    let py = |y: f32| oy + y * scale;

    if preset.background {
        let outer = DipRect::new(ox, oy, draw_w, draw_h);
        let r = (preset.corner_radius_dip * scale).clamp(1.5, 4.0);
        canvas.fill_rounded_rect(outer, r, to_ui_rgba(palette.bg))?;
        canvas.stroke_rounded_rect(outer, r, to_ui_rgba(palette.line).with_alpha(150), 0.7)?;
    }

    for el in &preset.elements {
        match el {
            StudioElement::Panel {
                x,
                y,
                color,
                w,
                h,
                radius,
            } => {
                let rect = DipRect::new(px(*x), py(*y), *w * scale, *h * scale);
                let r = (*radius * scale).min(rect.height.min(rect.width) * 0.5);
                canvas.fill_rounded_rect(rect, r, to_ui_rgba(palette.color(*color)))?;
            }
            StudioElement::Line {
                x,
                y,
                color,
                x2,
                y2,
            } => {
                canvas.draw_line(
                    DipPoint::new(px(*x), py(*y)),
                    DipPoint::new(px(*x2), py(*y2)),
                    to_ui_rgba(palette.color(*color)),
                    0.8,
                    false,
                )?;
            }
            StudioElement::Bar {
                x,
                y,
                color,
                w,
                h,
                metric,
                max,
            } => {
                let bh = (*h * scale).max(1.8);
                let track = DipRect::new(px(*x), py(*y), *w * scale, bh);
                canvas.fill_rounded_rect(
                    track,
                    bh * 0.5,
                    to_ui_rgba(palette.line).with_alpha(120),
                )?;
                if let Some(val) = telemetry.value_for(*metric)
                    && *max > 0.0
                {
                    let frac = (val as f32 / *max).clamp(0.0, 1.0);
                    let fw = (track.width * frac).max(1.0);
                    canvas.fill_rounded_rect(
                        DipRect::new(track.x, track.y, fw, bh),
                        bh * 0.5,
                        to_ui_rgba(palette.color(*color)),
                    )?;
                }
            }
            StudioElement::Ring {
                x,
                y,
                color,
                radius,
                thickness,
                metric,
                max,
            } => {
                draw_preview_ring(
                    canvas,
                    px(*x),
                    py(*y),
                    *radius * scale,
                    (*thickness * scale).max(1.0),
                    to_ui_rgba(palette.line).with_alpha(110),
                    to_ui_rgba(palette.color(*color)),
                    telemetry.value_for(*metric),
                    *max,
                )?;
            }
            StudioElement::Graph {
                x,
                y,
                color,
                w,
                h,
                metric,
                min: _,
                max,
                target,
                history_seconds,
            } => {
                let g_rect = DipRect::new(px(*x), py(*y), *w * scale, *h * scale);
                let series_col = to_ui_rgba(palette.color(*color));
                canvas.fill_rounded_rect(g_rect, 1.5, to_ui_rgba(palette.panel))?;
                let max_pts = (*history_seconds as usize).clamp(2, 16);
                let mut buf = [f32::NAN; 16];
                let count = history.copy_recent(*metric, max_pts, &mut buf);
                let (g_min, g_max) = compute_auto_graph_bounds(&buf[..count], *max);
                let span = (g_max - g_min).max(0.001);
                let pad_y = 1.0;
                let plot_h = (g_rect.height - pad_y * 2.0).max(1.0);
                let map_y = |v: f32| {
                    let norm = ((v - g_min) / span).clamp(0.0, 1.0);
                    g_rect.bottom() - pad_y - norm * plot_h
                };
                for frac in [0.25f32, 0.50, 0.75] {
                    let gy = g_rect.bottom() - pad_y - frac * plot_h;
                    canvas.draw_line(
                        DipPoint::new(g_rect.x, gy),
                        DipPoint::new(g_rect.right(), gy),
                        to_ui_rgba(palette.line).with_alpha(45),
                        0.6,
                        false,
                    )?;
                }
                let dash_value = if *metric == StudioMetricId::FrameMs {
                    (count > 0).then(|| StudioTelemetryHistory::finite_mean(&buf[..count])).flatten()
                } else {
                    Some(*target)
                };
                if let Some(ref_val) = dash_value
                    && ref_val > g_min
                    && ref_val < g_max
                {
                    let ty = map_y(ref_val);
                    canvas.draw_line(
                        DipPoint::new(g_rect.x, ty),
                        DipPoint::new(g_rect.right(), ty),
                        to_ui_rgba(palette.muted).with_alpha(140),
                        0.7,
                        true,
                    )?;
                }
                let mut pts = [DipPoint::new(0.0, 0.0); 16];
                let denom = (max_pts.saturating_sub(1)).max(1) as f32;
                let step_x = g_rect.width / denom;
                let x_start = g_rect.right() - (count.saturating_sub(1) as f32) * step_x;
                let mut seg_start = 0usize;
                while seg_start < count {
                    while seg_start < count && !buf[seg_start].is_finite() {
                        seg_start += 1;
                    }
                    let mut seg_len = 0usize;
                    while seg_start + seg_len < count && buf[seg_start + seg_len].is_finite() {
                        let idx = seg_start + seg_len;
                        pts[seg_len] =
                            DipPoint::new(x_start + idx as f32 * step_x, map_y(buf[idx]));
                        seg_len += 1;
                    }
                    if seg_len >= 2 {
                        canvas.draw_polyline(&pts[..seg_len], series_col, 1.0, false)?;
                    }
                    seg_start += seg_len;
                }
            }
            StudioElement::Text {
                x,
                y,
                color,
                text,
                size,
                align,
                ..
            } => {
                let bh = (*size * scale * 0.62).clamp(1.2, 5.5);
                let est_w =
                    (text.chars().count() as f32 * *size * 0.48 * scale).clamp(3.0, draw_w * 0.65);
                let bx = match align {
                    StudioTextAlign::Center => px(*x) - est_w * 0.5,
                    StudioTextAlign::Left => px(*x),
                    StudioTextAlign::Right => (px(*x) - est_w).max(ox + 1.0),
                };
                canvas.fill_rounded_rect(
                    DipRect::new(bx, if *align == StudioTextAlign::Center { py(*y) - bh * 0.5 } else { py(*y) }, est_w.min((ox + draw_w - bx).max(1.0)), bh),
                    bh * 0.35,
                    to_ui_rgba(palette.color(*color)).with_alpha(180),
                )?;
            }
            StudioElement::Metric {
                x,
                y,
                color,
                metric,
                size,
                align,
                show_unit,
                ..
            } => {
                let formatted =
                    telemetry.format_metric(*metric, *show_unit, TemperatureUnit::Celsius);
                let bh = (*size * scale * 0.72).clamp(1.8, 10.5);
                let est_w = (formatted.chars().count() as f32 * *size * 0.56 * scale)
                    .clamp(4.5, draw_w * 0.72);
                let bx = match align {
                    StudioTextAlign::Center => px(*x) - est_w * 0.5,
                    StudioTextAlign::Left => px(*x),
                    StudioTextAlign::Right => (px(*x) - est_w).max(ox + 1.0),
                };
                canvas.fill_rounded_rect(
                    DipRect::new(bx, if *align == StudioTextAlign::Center { py(*y) - bh * 0.5 } else { py(*y) }, est_w.min((ox + draw_w - bx).max(1.5)), bh),
                    bh * 0.3,
                    to_ui_rgba(palette.color(*color)),
                )?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Classic Custom Grid Preview (preserved for Custom Grid mode & thumbnails)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct PreviewGrid {
    slots: [(&'static str, bool); MAX_OVERLAY_METRIC_SLOTS],
    len: usize,
    vertical: bool,
    cpu: bool,
    gpu: bool,
    fps: bool,
    headers: bool,
    labels: bool,
    gap: i32,
    unit: TemperatureUnit,
}

impl PreviewGrid {
    fn push(&mut self, key: &str, graph: bool) {
        if self.len >= self.slots.len() {
            return;
        }
        if let Some(couple) = ALL_METRIC_COUPLES
            .iter()
            .find(|metric| metric.cpu_metric == key || metric.id == key || metric.gpu_metric == key)
            && couple.id != "None"
        {
            self.slots[self.len] = (couple.cpu_metric, graph && couple.supports_graph());
            self.len += 1;
        }
    }

    fn measure(self) -> OverlayLayoutMetrics {
        let orientation = if self.vertical {
            ConfigOverlayOrientation::Vertical
        } else {
            ConfigOverlayOrientation::Horizontal
        };
        let slots: Vec<_> = self.slots[..self.len]
            .iter()
            .map(|&(key, graph)| OverlaySlot {
                cpu_metric: key.to_owned(),
                gpu_metric: "None".to_owned(),
                show_graph: graph,
                row: None,
                column: None,
            })
            .collect();
        let expanded = OverlayMetricCoupling::expand_for_layout(
            &slots,
            orientation,
            self.cpu && self.len > 0,
            self.gpu && self.len > 0,
        );
        let mut graphs = GraphStore::new();
        graphs.configure(&expanded);
        let hardware = OverlayHardwareState {
            cpu_temp: Some(67.0),
            gpu_temp: Some(61.0),
            cpu_power: Some(32.4),
            gpu_power: Some(88.2),
            cpu_usage: Some(36),
            gpu_usage: Some(94),
            cpu_effective_mhz: Some(4110),
            gpu_active_mhz: Some(2250),
            cpu_voltage: Some(1.08),
            gpu_voltage: Some(0.92),
            cpu_fan_rpm: Some(3420),
            gpu_fan_rpm: Some(3810),
            cpu_pl1_watts: Some(45),
            cpu_pl2_watts: Some(65),
            gpu_power_limit: Some(115.0),
            ram_used_mb: Some(11680),
            vram_used_mb: Some(4864),
            ram_speed_mhz: Some(5600),
            vram_speed_mhz: Some(8000),
            ..Default::default()
        };
        let inputs = LayoutInputs {
            scale: preysense_overlay::BASE_SCALE,
            orientation,
            columns: if self.vertical {
                usize::from(self.cpu) + usize::from(self.gpu)
            } else {
                self.len
            },
            column_cpu: &expanded
                .iter()
                .map(|slot| slot.cpu_metric.clone())
                .collect::<Vec<_>>(),
            column_gpu: &expanded
                .iter()
                .map(|slot| slot.gpu_metric.clone())
                .collect::<Vec<_>>(),
            slot_rows: &expanded.iter().map(|slot| slot.row).collect::<Vec<_>>(),
            slot_cols: &expanded.iter().map(|slot| slot.column).collect::<Vec<_>>(),
            show_fps: self.fps,
            fps_value: 144,
            show_headers: self.headers,
            show_labels: self.labels,
            entry_gap_pixels: self.gap,
            temp_unit: self.unit,
            hardware: &hardware,
            graphs: &graphs,
        };
        preysense_overlay::compute_overlay_layout(
            &inputs,
            &mut EstimatedTextMeasurer,
            &mut LayoutWidthCache::default(),
        )
    }
}

#[derive(Clone, Copy)]
struct Preview {
    grid: PreviewGrid,
    theme: OverlayTheme,
    scale: f32,
    opacity: u8,
    text_alpha: u8,
    radius: f32,
    colors: [Rgba; 4],
}

impl Preview {
    fn palette(theme: OverlayTheme, ctx: &HwViewContext) -> [Rgba; 4] {
        let app = &ctx.theme;
        if theme == OverlayTheme::MatchApplication {
            return [
                app.window_shell_bg,
                app.text_primary,
                app.chart_cpu,
                app.chart_gpu,
            ];
        }
        static PALETTES: OnceLock<[[Rgba; 4]; ALL_OVERLAY_THEMES.len()]> = OnceLock::new();
        let colors = PALETTES.get_or_init(|| {
            ALL_OVERLAY_THEMES.map(|item| {
                if let Some(palette) = config_themes::overlay_palette(
                    item,
                    preysense_contracts::ApplicationTheme::Graphite,
                    None,
                ) {
                    [
                        Rgba::from_hex(&palette.background).unwrap_or(Rgba::BLACK),
                        Rgba::from_hex(&palette.text).unwrap_or(Rgba::WHITE),
                        Rgba::from_hex(&palette.cpu_graph).unwrap_or(Rgba::WHITE),
                        Rgba::from_hex(&palette.gpu_graph).unwrap_or(Rgba::WHITE),
                    ]
                } else {
                    [Rgba::BLACK, Rgba::WHITE, Rgba::WHITE, Rgba::WHITE]
                }
            })
        });
        colors[ALL_OVERLAY_THEMES
            .iter()
            .position(|&item| item == theme)
            .unwrap_or_default()]
    }

    fn preset(
        spec: OverlayDesignSpec,
        overrides: Option<&OverlayDesignOverride>,
        ctx: &HwViewContext,
    ) -> Self {
        let defaults = OverlayDesignOverride::default();
        let settings = overrides.unwrap_or(&defaults);
        let theme = settings.theme.unwrap_or(spec.theme);
        let mut grid = PreviewGrid {
            slots: [("None", false); MAX_OVERLAY_METRIC_SLOTS],
            len: 0,
            vertical: settings
                .orientation
                .filter(|_| spec.supports_orientation)
                .unwrap_or(spec.orientation)
                == ConfigOverlayOrientation::Vertical,
            cpu: settings.show_cpu_metrics.unwrap_or(spec.show_cpu_metrics),
            gpu: settings.show_gpu_metrics.unwrap_or(spec.show_gpu_metrics),
            fps: settings.show_fps.unwrap_or(spec.show_fps),
            headers: settings
                .show_headers
                .filter(|_| spec.supports_headers)
                .unwrap_or(spec.show_headers),
            labels: settings
                .show_labels
                .filter(|_| spec.supports_labels)
                .unwrap_or(spec.show_labels),
            gap: settings.entry_gap_pixels.unwrap_or(spec.entry_gap_pixels) as i32,
            unit: ctx.temperature_unit,
        };
        if let Some(slots) = &settings.slots {
            for slot in slots {
                grid.push(
                    OverlayMetricCoupling::resolve(slot).cpu_metric,
                    spec.supports_graphs && slot.show_graph,
                );
            }
        } else {
            for slot in spec.slots {
                grid.push(slot.cpu_metric, spec.supports_graphs && slot.show_graph);
            }
        }
        Self {
            grid,
            theme,
            scale: settings.scale_percent.unwrap_or(spec.scale_percent) as f32 / 100.0,
            opacity: (settings
                .background_opacity_percent
                .filter(|_| spec.supports_background_opacity)
                .unwrap_or(spec.background_opacity_percent)
                * 255
                / 100) as u8,
            text_alpha: (settings
                .text_opacity_percent
                .unwrap_or(spec.text_opacity_percent)
                * 255
                / 100) as u8,
            radius: settings
                .corner_radius_pixels
                .filter(|_| spec.supports_corner_radius)
                .unwrap_or(spec.corner_radius_pixels) as f32,
            colors: Self::palette(theme, ctx),
        }
    }

    fn current(view: &OverlaySettingsView, ctx: &HwViewContext) -> Self {
        let spec = view.spec_for_selection();
        let mut grid = PreviewGrid {
            slots: [("None", false); MAX_OVERLAY_METRIC_SLOTS],
            len: 0,
            vertical: view.orientation == OverlayOrientation::Vertical,
            cpu: true,
            gpu: true,
            fps: view.show_fps,
            headers: view.orientation == OverlayOrientation::Horizontal,
            labels: true,
            gap: spec.entry_gap_pixels as i32,
            unit: ctx.temperature_unit,
        };
        for slot in &view.slots {
            if slot.enabled {
                grid.push(&slot.metric_key, spec.supports_graphs && slot.show_graph);
            }
        }
        Self {
            grid,
            theme: view.appearance.theme,
            scale: view.hud_scale_slider.draft_value as f32 / 100.0,
            opacity: (view.opacity_slider.draft_value * 2.55).round() as u8,
            text_alpha: (view.text_opacity_slider.draft_value * 2.55).round() as u8,
            radius: spec.corner_radius_pixels as f32,
            colors: Self::palette(view.appearance.theme, ctx),
        }
    }

    fn panel(self, canvas: &mut Canvas<'_>, rect: DipRect, scale: f32) -> Result<(), RenderError> {
        if self.theme == OverlayTheme::Minimal || self.opacity == 0 || rect.is_empty() {
            return Ok(());
        }
        let radius = (self.radius * scale).min(rect.height.min(rect.width) * 0.5);
        let color = self.colors[0].with_alpha(self.opacity);
        canvas.fill_rounded_rect(rect, radius, color)?;
        Ok(())
    }

    fn draw(
        self,
        canvas: &mut Canvas<'_>,
        well: DipRect,
        layout: &OverlayLayoutMetrics,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        use preysense_overlay::layout::{BASE_FONT_SIZE, BASE_LINE_HEIGHT};
        let width = layout.width.max(1) as f32;
        let height = layout.height.max(1) as f32;
        let fit = ((well.width - 22.0) / width)
            .min((well.height - 16.0) / height)
            .max(0.01);
        let zoom = self.scale.min(fit);
        let scale = layout.scale * zoom;
        let project = |rect: RectI| {
            DipRect::new(
                well.center_x() + (rect.x as f32 - width * 0.5) * zoom,
                well.center_y() + (rect.y as f32 - height * 0.5) * zoom,
                rect.width as f32 * zoom,
                rect.height as f32 * zoom,
            )
        };
        let format = |size| {
            TextFormatKey::new("Bahnschrift", size, TextWeight::Bold, ctx.locale_code())
                .with_align(TextAlign::Center, VerticalAlign::Center)
                .with_tabular(true)
        };
        let text = format(BASE_FONT_SIZE * scale * 0.82);
        let color = self.colors[1].with_alpha(self.text_alpha);
        if layout.show_fps {
            let rect = project(layout.fps_panel_rect);
            self.panel(canvas, rect, scale)?;
            canvas.draw_text(
                "144",
                rect,
                &format((22.0 * scale).min(rect.height * 0.8)),
                color,
                None,
            )?;
        }
        for &panel in &layout.text_panel_rects {
            self.panel(canvas, project(panel), scale)?;
        }
        let row_height = BASE_LINE_HEIGHT * layout.scale as i32 + 2 * layout.pad_y;
        for (index, cell) in layout.cells.iter().enumerate() {
            let col = cell.col as usize;
            let row = cell.row as usize;
            let band = if layout.vertical_layout { col } else { row };
            let metric = if layout.vertical_layout { row } else { col };
            let gpu = band != 0 || !self.grid.cpu;
            let left = layout.columns_start_x + layout.col_widths[..col].iter().sum::<i32>();
            let top = layout.metrics_origin_y + layout.row_offsets[row];
            let value_width = layout.value_widths[col];
            let device_color = self.colors[2 + usize::from(gpu)].with_alpha(self.text_alpha);
            if layout.show_headers && metric == 0 {
                let header = if layout.vertical_layout {
                    RectI::new(
                        left - 2,
                        layout.metrics_origin_y,
                        value_width + 4,
                        row_height,
                    )
                } else {
                    RectI::new(
                        layout.left_x,
                        top,
                        (layout.columns_start_x - layout.left_x).max(1),
                        row_height,
                    )
                };
                canvas.draw_text(
                    if gpu { "GPU" } else { "CPU" },
                    project(header),
                    &text,
                    device_color,
                    None,
                )?;
            }
            let (key, graph) = self.grid.slots[metric];
            if layout.show_labels && band == 0 {
                let rect = RectI::new(
                    0,
                    top,
                    layout.columns_start_x
                        - layout.pad_x
                        - layout.inner_pad_x
                        - preysense_overlay::layout::CROSS_GAP * layout.scale as i32,
                    row_height,
                );
                canvas.draw_text(
                    preysense_overlay::descriptive_label(key, gpu),
                    project(rect),
                    &text,
                    color,
                    None,
                )?;
            }
            let reading = &layout.cell_texts[index];
            let rect = project(RectI::new(left - 3, top, value_width + 6, row_height));
            let value = if reading.unit.is_empty() {
                std::borrow::Cow::Borrowed(reading.value.as_str())
            } else {
                std::borrow::Cow::Owned(format!("{}{}", reading.value, reading.unit))
            };
            canvas.draw_text(&value, rect, &text, color, None)?;
            if graph {
                let graph_rect = if layout.vertical_layout {
                    RectI::new(
                        layout.text_panel_rect.x,
                        top + row_height + layout.entry_gap,
                        layout.text_panel_rect.width,
                        preysense_overlay::GRAPH_HEIGHT * layout.scale as i32,
                    )
                } else {
                    RectI::new(
                        left + value_width + layout.entry_gap,
                        top + (row_height
                            - preysense_overlay::INLINE_GRAPH_HEIGHT * layout.scale as i32)
                            / 2,
                        preysense_overlay::GRAPH_WIDTH * layout.scale as i32,
                        preysense_overlay::INLINE_GRAPH_HEIGHT * layout.scale as i32,
                    )
                };
                self.trace(canvas, project(graph_rect), gpu)?;
            }
        }
        Ok(())
    }

    fn thumbnail(self, canvas: &mut Canvas<'_>, well: DipRect) -> Result<(), RenderError> {
        let grid = self.grid;
        let bands = usize::from(grid.cpu) + usize::from(grid.gpu);
        let metrics = if bands > 0 { grid.len } else { 0 };
        let graph_count = grid.slots[..metrics].iter().filter(|slot| slot.1).count();
        let header = if grid.headers && metrics > 0 {
            9.0
        } else {
            0.0
        };
        let label = if grid.labels && grid.vertical && metrics > 0 {
            14.0
        } else {
            0.0
        };
        let gap = 1.5 + grid.gap as f32 * 0.23;
        let fps = if grid.fps { 16.0 } else { 0.0 };
        let (width, height) = if grid.vertical {
            (
                (label + bands as f32 * 22.0).max(fps),
                fps + header + metrics as f32 * (9.0 + gap) + graph_count as f32 * 9.0,
            )
        } else {
            (
                fps + header + metrics as f32 * (14.0 + gap) + graph_count as f32 * 17.0,
                (bands as f32 * 12.0).max(fps),
            )
        };
        let scale = ((well.width - 10.0) / width.max(1.0))
            .min((well.height - 6.0) / height.max(1.0))
            .min(1.45 * self.scale);
        let rect = |left: f32, top: f32, w: f32, h: f32| {
            DipRect::new(
                well.center_x() + (left - width * 0.5) * scale,
                well.center_y() + (top - height * 0.5) * scale,
                w * scale,
                h * scale,
            )
        };
        let ink = self.colors[1].with_alpha(self.text_alpha);
        if grid.fps {
            let panel = if grid.vertical {
                rect(0.0, 0.0, width, 14.0)
            } else {
                rect(0.0, 0.0, 14.0, height)
            };
            self.panel(canvas, panel, scale * 0.5)?;
            for offset in [-3.0, 0.0, 3.0] {
                canvas.fill_rounded_rect(
                    DipRect::new(
                        panel.center_x() + (offset - 0.9) * scale,
                        panel.center_y() - 3.0 * scale,
                        1.8 * scale,
                        6.0 * scale,
                    ),
                    0.5,
                    ink,
                )?;
            }
        }
        if metrics == 0 {
            return Ok(());
        }
        for band in 0..bands {
            let gpu = band > 0 || !grid.cpu;
            let tint = self.colors[2 + usize::from(gpu)].with_alpha(self.text_alpha);
            let base = if grid.vertical {
                label + band as f32 * 22.0
            } else {
                band as f32 * 12.0
            };
            if !grid.vertical {
                self.panel(canvas, rect(fps, base, width - fps, 11.0), scale * 0.5)?;
            }
            if grid.headers {
                let chip = if grid.vertical {
                    rect(base + 4.0, fps + 2.0, 12.0, 4.0)
                } else {
                    rect(fps + 1.0, base + 3.5, 7.0, 4.0)
                };
                canvas.fill_rounded_rect(chip, scale, tint)?;
            }
            let mut cursor = fps + header;
            for &(key, graph) in &grid.slots[..metrics] {
                let span = match key {
                    "Usage" | "Temperature" => 6.0,
                    "Fan Speed" | "Effective Clock" => 11.0,
                    _ => 9.0,
                };
                if grid.vertical {
                    if band == 0 && grid.labels {
                        canvas.fill_rounded_rect(rect(1.0, cursor + 3.0, 10.0, 3.0), scale, ink)?;
                    }
                    self.panel(canvas, rect(base, cursor, 20.0, 9.0), scale * 0.5)?;
                    canvas.fill_rounded_rect(
                        rect(base + 10.0 - span * 0.5, cursor + 3.0, span, 3.0),
                        scale,
                        tint,
                    )?;
                    cursor += 9.0 + gap;
                    if graph {
                        self.trace(canvas, rect(0.0, cursor, width, 8.0), gpu)?;
                        cursor += 9.0;
                    }
                } else {
                    canvas.fill_rounded_rect(
                        rect(cursor + 1.0, base + 4.0, span, 3.0),
                        scale,
                        ink,
                    )?;
                    canvas.fill_rounded_rect(
                        rect(cursor + span + 2.0, base + 5.0, 2.0, 2.0),
                        scale,
                        tint,
                    )?;
                    cursor += 14.0 + gap;
                    if graph {
                        self.trace(canvas, rect(cursor, base + 1.0, 15.0, 9.0), gpu)?;
                        cursor += 17.0;
                    }
                }
            }
        }
        Ok(())
    }

    fn trace(self, canvas: &mut Canvas<'_>, rect: DipRect, gpu: bool) -> Result<(), RenderError> {
        let heights = if gpu {
            [0.46, 0.32, 0.36, 0.12, 0.18, 0.11, 0.31, 0.23, 0.26, 0.09]
        } else {
            [0.75, 0.67, 0.82, 0.56, 0.72, 0.40, 0.63, 0.51, 0.76, 0.66]
        };
        let color = self.colors[2 + usize::from(gpu)].with_alpha(self.text_alpha);
        let point = |index: usize| {
            DipPoint::new(
                rect.x + index as f32 * rect.width / 9.0,
                rect.y + rect.height * heights[index],
            )
        };
        for index in 0..9 {
            canvas.draw_line(
                point(index),
                point(index + 1),
                color,
                1.0,
                gpu && self.grid.vertical,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn click(view: &mut impl HwViewSurface, bounds: DipRect, r: DipRect) {
    let ctx = HwViewContext::default();
    let pt = DipPoint::new(r.center_x(), r.center_y());
    view.handle_pointer_move(pt, bounds, &ctx);
    view.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx);
    view.handle_pointer_up(pt, MouseButton::Left, bounds, &ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_overlay::StudioMetricId;

    #[test]
    fn signed_offset_fields_edit_in_place_and_preserve_drafts_on_sync() {
        let mut view = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0., 0., 520., 700.);
        let mut prefs = OverlayPreferences {
            position_offset_x: 15,
            position_offset_y: -7,
            ..Default::default()
        };
        view.sync_presets(&prefs);
        view.activate(Target::Tab(Tab::Appearance));
        let layout = Layout::new(&view, bounds);
        assert!(layout.offset_field(0).intersect(layout.position_cell(0)).is_none());
        click(&mut view, bounds, layout.offset_field(0));
        assert!(view.offset_fields[0].selected_range().is_none());
        click(&mut view, bounds, layout.offset_field(0));
        assert!(view.handle_char('-'));
        view.sync_presets(&prefs);
        assert_eq!(view.offset_fields[0].text(), "-");
        assert!(view.drain_actions().is_empty());
        assert!(view.handle_char('3'));
        assert_eq!(view.drain_actions(), [HwViewAction::SetOverlayPositionOffset { x: -3, y: -7 }]);
        prefs.position_offset_x = -3;
        view.sync_presets(&prefs);
        assert!(view.handle_key_down(0x09, &ctx));
        assert!(!view.handle_char('a'));
        assert!(view.handle_char('8'));
        assert!(!view.handle_key_down(0x1B, &ctx));
        assert_eq!(view.drain_actions(), [
            HwViewAction::SetOverlayPositionOffset { x: -3, y: 8 },
        ]);
        assert_eq!(view.offset_fields[1].text(), "8");
        assert!(view.handle_key_down(0x0D, &ctx));
        assert!(!view.handle_char('2'));
    }

    #[test]
    fn first_row_has_pill_and_side_layouts_escape_center_but_keep_manual_side() {
        let mut view = OverlaySettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 520.0, 960.0);
        view.set_position(OverlayHorizontalAnchor::Right, OverlayVerticalAnchor::Bottom);
        view.drain_actions();
        let layout = Layout::new(&view, bounds);
        let tile = layout.studio_tile(0);
        assert_eq!(tile.y, layout.studio_tile(0).y);
        click(&mut view, bounds, tile);
        assert_eq!(view.active_studio_preset().unwrap().id, "pill");
        assert_eq!(view.horizontal_anchor, OverlayHorizontalAnchor::Center);
        assert_eq!(view.vertical_anchor, OverlayVerticalAnchor::Top);
        assert_eq!(view.active_studio_theme(), StudioThemeId::ALL[0]);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::ApplyCustomOverlayPreset("studio:pill".to_owned())]
        );
        // Switching from Center to Side Stack moves it to its natural right side.
        assert!(view.select_studio_preset("side-stack"));
        assert_eq!(view.horizontal_anchor, OverlayHorizontalAnchor::Right);
        assert_eq!(view.vertical_anchor, OverlayVerticalAnchor::Top);

        view.set_position(OverlayHorizontalAnchor::Left, OverlayVerticalAnchor::Bottom);
        assert!(view.select_studio_preset("11-edge-rail"));
        assert_eq!(view.horizontal_anchor, OverlayHorizontalAnchor::Left);
        assert_eq!(view.vertical_anchor, OverlayVerticalAnchor::Bottom);
    }

    #[test]
    fn studio_gallery_selects_layouts_and_palettes_emitting_studio_actions() {
        let mut v = OverlaySettingsView::new();
        let b = DipRect::new(0.0, 0.0, 520.0, 960.0);

        assert!(!v.is_studio_mode());
        assert_eq!(
            v.selected_preset,
            Some(OverlayDesignPreset::PreySenseDefault)
        );

        // Frametime Lab follows Pill and the first three bundled designs.
        let tile = Layout::new(&v, b).studio_tile(4);
        click(&mut v, b, tile);
        assert_eq!(
            v.active_studio_preset().map(|p| p.id.as_str()),
            Some("04-frametime-lab")
        );
        assert_eq!(v.active_studio_theme(), StudioThemeId::Studio);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::ApplyCustomOverlayPreset(
                "studio:04-frametime-lab".to_owned()
            )]
        );

        // Switch to Appearance and click Paper.
        v.activate(Target::Tab(Tab::Appearance));
        let swatch = Layout::new(&v, b).studio_theme_swatch(8);
        click(&mut v, b, swatch);
        assert_eq!(v.active_studio_theme(), StudioThemeId::Paper);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::ApplyCustomOverlayPreset(
                "studio-theme:paper".to_owned()
            )]
        );

        // Metrics tab is hidden while a Studio preset is active.
        v.activate(Target::Tab(Tab::Metrics));
        assert_eq!(v.tab, Tab::Appearance);
        assert!(v.is_studio_mode());
        assert!(v.drain_actions().is_empty());

        // Select PreySense (classic) card first in Design tab; Metrics tab now appears.
        v.activate(Target::Tab(Tab::Design));
        let preysense_card = Layout::new(&v, b).custom_grid_card;
        let first_studio_tile = Layout::new(&v, b).studio_tile(0);
        assert_eq!(preysense_card.y, first_studio_tile.y);
        assert_eq!(preysense_card.height, first_studio_tile.height);
        assert!(preysense_card.right() < first_studio_tile.x);
        click(&mut v, b, preysense_card);
        assert!(!v.is_studio_mode());
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::ApplyCustomOverlayPreset("classic".to_owned())]
        );

        v.activate(Target::Tab(Tab::Metrics));
        assert_eq!(v.tab, Tab::Metrics);
        assert_eq!(v.slots.len(), MAX_OVERLAY_METRIC_SLOTS);
        assert!(!v.is_target_enabled(Target::AddSlot));
        v.activate(Target::RemoveSlot(v.slots.len() - 1));
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
        );
        let add_btn = Layout::new(&v, b).add_slot_btn;
        click(&mut v, b, add_btn);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
        );
    }

    #[test]
    fn studio_preset_grid_registers_all_studio_tiles_custom_grid_and_swatches_in_uia() {
        let mut v = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let mut store = UiaTreeStore::new(Default::default(), 1);
        v.register_uia(&mut store, &ctx, PxRect::new(0, 0, 520, 960));

        for (i, preset) in builtin_studio_presets().iter().enumerate() {
            let aid = format!("OverlaySettings.Preset.{}", preset.id);
            let node_id = match i {
                0 => 2233,
                1 => 2234,
                2..=13 => 2220 + (i - 2) as u64,
                _ => 2270 + (i - 14) as u64,
            };
            assert_eq!(
                store.get(node_id).map(|n| n.automation_id.as_str()),
                Some(aid.as_str()),
                "missing Studio UIA tile {aid}"
            );
        }
        let preysense_card = store.get(2232).expect("missing PreySense card");
        assert_eq!(
            preysense_card.automation_id,
            "OverlaySettings.Preset.classic"
        );
        assert_eq!(preysense_card.name, "PreySense");
        for id in 2310..2314 {
            assert!(
                store.get(id).is_none(),
                "removed footer button {id} still registered"
            );
        }

        assert!(v.select_studio_preset("01-fps-lite"));
        v.activate(Target::Tab(Tab::Appearance));
        v.register_uia(&mut store, &ctx, PxRect::new(0, 0, 520, 960));
        for (i, theme_id) in StudioThemeId::ALL.iter().enumerate() {
            let node_id = match i {
                0 => 2258,
                1 => 2259,
                2..=9 => 2250 + (i - 2) as u64,
                _ => 2280 + (i - 10) as u64,
            };
            assert_eq!(
                store.get(node_id).map(|n| n.automation_id.as_str()),
                Some(format!("OverlaySettings.StudioTheme.{}", theme_id.as_str()).as_str())
            );
        }
        for id in 2320..2329 {
            assert_eq!(store.get(id).unwrap().bounds_screen_px.width(), 34);
        }
        for id in [2207, 2211, 2214] {
            assert!(store.get(id).is_none());
        }
    }

    #[test]
    fn studio_unavailable_telemetry_always_formats_as_em_dash() {
        let empty = StudioTelemetry::default();
        for metric in StudioMetricId::ALL {
            assert_eq!(
                empty.format_metric(metric, true, TemperatureUnit::Celsius),
                preysense_overlay::UNAVAILABLE_TEXT
            );
        }
    }

    #[test]
    fn disabled_controls_ignore_hover_press_click_and_keyboard_activation() {
        let mut v = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, 920.0);
        v.switch_to_custom_grid();
        v.drain_actions();
        v.activate(Target::Tab(Tab::Metrics));

        // Slot 0's Move Up button is disabled (`index == 0`).
        let row0 = Layout::new(&v, b).slot(0);
        let disabled_up = DipRect::new(
            row0.right() - Layout::SLOT_MOVE_UP_OFFSET,
            row0.y + 1.0,
            Layout::SLOT_ICON_BTN,
            Layout::SLOT_ICON_BTN,
        );
        let pt = DipPoint::new(disabled_up.center_x(), disabled_up.center_y());

        assert!(!v.handle_pointer_move(pt, b, &ctx));
        assert_eq!(v.hover, None);
        assert!(!v.handle_pointer_down(pt, MouseButton::Left, b, &ctx));
        assert_eq!(v.pressed, None);
        assert!(!v.handle_pointer_up(pt, MouseButton::Left, b, &ctx));
        assert!(!v.handle_key_down(0x0D, &ctx));
        assert!(!v.handle_key_down(0x20, &ctx));
        v.activate(Target::Move(0, -1));
        assert!(v.drain_actions().is_empty());

        // Last slot's Move Down button is disabled.
        let last = v.slots.len() - 1;
        v.activate(Target::Move(last, 1));
        assert!(v.drain_actions().is_empty());
    }

    #[test]
    fn custom_grid_pointer_menus_visibility_and_position_emit_localized_choices() {
        let mut v = OverlaySettingsView::new();
        v.switch_to_custom_grid();
        v.drain_actions();
        let ctx = HwViewContext::default();
        let b = DipRect::new(8.0, 7.0, 520.0, v.measure_height_dip(&ctx));
        let tabs = Layout::new(&v, b).tabs;
        click(&mut v, b, tabs);
        assert_eq!(v.tab, Tab::Appearance);
        let layout = Layout::new(&v, b);
        let theme = layout.combo(&v, Dropdown::Theme);
        click(&mut v, b, theme);
        let popup_rect = layout.popup(&v, b, Dropdown::Theme).inner().rect;
        let popup_pt = DipPoint::new(popup_rect.center_x(), popup_rect.center_y());
        assert!(v.handle_mouse_wheel(popup_pt, -4.0, b, &ctx));
        let item = layout.popup(&v, b, Dropdown::Theme).row(11);
        click(&mut v, b, item);
        let layout = Layout::new(&v, b);
        assert!(layout.sliders[1].is_empty());
        click(&mut v, b, layout.position_cell(2));
        click(&mut v, b, layout.position_cell(5));
        let orientation = layout.combo(&v, Dropdown::Orientation);
        click(&mut v, b, orientation);
        let item = layout.popup(&v, b, Dropdown::Orientation).row(1);
        click(&mut v, b, item);
        click(
            &mut v,
            b,
            DipRect::new(tabs.right() - 30.0, tabs.y, 20.0, 20.0),
        );
        let fps = Layout::new(&v, b).fps_switch;
        click(&mut v, b, fps);
        assert_eq!(
            v.drain_actions(),
            vec![
                HwViewAction::SetOverlayTheme(OverlayTheme::Minimal),
                HwViewAction::SetOverlayPosition {
                    horizontal: OverlayHorizontalAnchor::Right,
                    vertical: OverlayVerticalAnchor::Top
                },
                HwViewAction::SetOverlayPosition {
                    horizontal: OverlayHorizontalAnchor::Right,
                    vertical: OverlayVerticalAnchor::Center
                },
                HwViewAction::SetOverlayOrientation(OverlayOrientation::Vertical),
                HwViewAction::SetOverlayShowFps(false),
            ]
        );
    }

    #[test]
    fn wheel_reaches_last_theme_without_scrolling_editor() {
        let mut view = OverlaySettingsView::new();
        view.switch_to_custom_grid();
        view.drain_actions();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 460.0, 440.0);
        view.activate(Target::Tab(Tab::Appearance));
        let layout = Layout::new(&view, bounds);
        let combo = layout.combo(&view, Dropdown::Theme);
        click(&mut view, bounds, combo);
        let popup = layout.popup(&view, bounds, Dropdown::Theme).inner();
        assert!(popup.max_scroll() > 0.0);
        let pt = DipPoint::new(popup.rect.center_x(), popup.rect.center_y());
        assert!(view.handle_mouse_wheel(pt, -12.0, bounds, &ctx));
        assert_eq!(view.popup_scroll_y, popup.max_scroll());
        assert_eq!(view.scroll_y, 0.0);
        let item = layout.popup(&view, bounds, Dropdown::Theme).row(11);
        click(&mut view, bounds, item);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SetOverlayTheme(OverlayTheme::Minimal)]
        );
    }

    #[test]
    fn custom_gallery_and_metric_actions_follow_design_capabilities() {
        let mut view = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 520.0, 980.0);
        let mut prefs = OverlayPreferences::default();
        prefs.custom_presets.push(CustomOverlayPreset {
            id: "my-id".into(),
            name: "My HUD".into(),
            base_preset: OverlayDesignPreset::LaptopMinibar.spec().id.into(),
            overrides: OverlayDesignOverride {
                text_opacity_percent: Some(80),
                ..Default::default()
            },
        });
        view.sync_presets(&prefs);
        assert!(view.drain_actions().is_empty());
        let tile = Layout::new(&view, bounds).custom_tile(0);
        click(&mut view, bounds, tile);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::ApplyCustomOverlayPreset("my-id".into())]
        );
        assert_eq!(view.text_opacity_slider.draft_value, 80.0);

        let mut store = UiaTreeStore::new(Default::default(), 1);
        let origin = PxRect::new(0, 0, 520, 980);
        view.activate(Target::Tab(Tab::Appearance));
        view.register_uia(&mut store, &ctx, origin);
        assert!(store.get(2215).is_none());
        view.activate(Target::Tab(Tab::Metrics));
        view.register_uia(&mut store, &ctx, origin);
        assert!(
            store.get(2212).is_none() && store.get(2213).is_none() && store.get(2340).is_none()
        );

        view.apply_design_preset(OverlayDesignPreset::PreySenseDefault);
        view.drain_actions();
        view.register_uia(&mut store, &ctx, origin);
        assert!(!store.get(2360).unwrap().is_enabled);
        let graph = store.get(2340).unwrap().bounds_screen_px;
        let down = store.get(2361).unwrap().bounds_screen_px;
        click(&mut view, bounds, ctx.dpi.px_to_dip_rect(graph));
        click(&mut view, bounds, ctx.dpi.px_to_dip_rect(down));
        assert!(view.slots[1].show_graph);
        assert_eq!(
            view.drain_actions(),
            [
                HwViewAction::ToggleOverlaySlotGraph {
                    index: 0,
                    show: true
                },
                HwViewAction::MoveOverlaySlot { index: 0, delta: 1 }
            ]
        );
    }

    #[test]
    fn drag_previews_each_slider_then_commits_once_even_outside_track() {
        let mut v = OverlaySettingsView::new();
        v.switch_to_custom_grid();
        v.drain_actions();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, v.measure_height_dip(&ctx));
        v.activate(Target::Tab(Tab::Appearance));
        for (i, r) in Layout::new(&v, b).sliders.into_iter().enumerate() {
            let pt = DipPoint::new(r.center_x(), r.center_y());
            let end = DipPoint::new(r.x - 30.0, r.bottom() + 10.0);
            let initial = v.slider(i).committed_value;
            assert!(v.handle_pointer_down(pt, MouseButton::Left, b, &ctx));
            v.handle_pointer_move(end, b, &ctx);
            let slider = v.slider(i);
            assert_eq!(slider.draft_value, slider.min);
            assert_eq!(v.slider(i).committed_value, initial);
            assert!(v.drain_actions().is_empty());
            assert!(v.handle_pointer_up(end, MouseButton::Left, b, &ctx));
            assert_eq!(
                v.drain_actions(),
                vec![
                    [
                        HwViewAction::SetOverlayScale(50),
                        HwViewAction::SetOverlayOpacity(0),
                        HwViewAction::SetOverlayTextOpacity(0),
                    ][i]
                        .clone()
                ]
            );
        }
        assert_eq!(v.appearance.saved_opacity, 0.0);
    }

    #[test]
    fn overlay_settings_has_12_themes_220_dropdown_and_match_app_fallback() {
        let mut view = OverlaySettingsView::new();
        assert_eq!(view.spec().width_dip, 520);
        assert_eq!(view.spec().min_width_dip, Some(460));
        assert!(view.spec().show_in_taskbar);
        assert_eq!(ALL_OVERLAY_THEMES.len(), 12);
        assert!(view.theme_dropdown.min_dropdown_width >= 220.0);

        view.appearance.saved_opacity = 0.72;
        assert_eq!(view.select_theme_name("Minimal"), OverlayTheme::Minimal);
        assert_eq!(view.appearance.effective_panel_opacity(), 0.0);
        assert_eq!(view.appearance.saved_opacity, 0.72);

        assert_eq!(
            view.select_theme_name("UnknownLegacyTheme"),
            OverlayTheme::MatchApplication
        );
        assert_eq!(view.appearance.theme, OverlayTheme::MatchApplication);
        assert_eq!(view.appearance.effective_panel_opacity(), 0.72);
    }

    #[test]
    fn overlay_theme_dropdown_labels_are_localized_across_all_7_locales() {
        let mut view = OverlaySettingsView::new();
        view.switch_to_custom_grid();
        view.activate(Target::Tab(Tab::Appearance));
        assert_eq!(
            view.theme_dropdown.items[0],
            preysense_i18n::get(Locale::EnUs, StringKey::Match_Application)
        );
        assert!(
            !view
                .theme_dropdown
                .items
                .iter()
                .any(|s| s == "MatchApplication")
        );

        for locale in Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            view.sync_locale(&ctx);
            assert_eq!(view.theme_dropdown.items.len(), ALL_OVERLAY_THEMES.len());
            for (idx, &theme) in ALL_OVERLAY_THEMES.iter().enumerate() {
                assert_eq!(
                    view.theme_dropdown.items[idx],
                    overlay_theme_label(theme, &ctx)
                );
                assert!(!view.theme_dropdown.items[idx].is_empty());
            }
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 520, 600));
            assert_eq!(
                store.get(2202).and_then(|n| n.value.as_deref()),
                Some(overlay_theme_label(OverlayTheme::MatchApplication, &ctx))
            );
        }
    }

    #[test]
    fn sync_presets_restores_studio_layout_and_palette_override() {
        let mut view = OverlaySettingsView::new();
        let mut prefs = OverlayPreferences {
            active_preset: Some("studio:06-dual-grid".to_owned()),
            studio_theme_id: Some("aurora".to_owned()),
            ..Default::default()
        };
        view.sync_presets(&prefs);
        assert!(view.is_studio_mode());
        assert_eq!(
            view.active_studio_preset().map(|p| p.id.as_str()),
            Some("06-dual-grid")
        );
        assert_eq!(view.active_studio_theme(), StudioThemeId::Aurora);

        view.sync_presets(&OverlayPreferences::default());
        assert!(!view.is_studio_mode());
        assert_eq!(
            view.selected_preset,
            Some(OverlayDesignPreset::PreySenseDefault)
        );

        prefs.active_preset = Some("classic".to_owned());
        view.sync_presets(&prefs);
        assert!(!view.is_studio_mode());
    }

    #[test]
    fn custom_grid_show_graph_label_never_overlaps_metric_label_or_switch_at_min_width() {
        let mut view = OverlaySettingsView::new();
        view.switch_to_custom_grid();
        view.activate(Target::Tab(Tab::Metrics));
        let min_bounds = DipRect::new(0.0, 0.0, 460.0, 820.0);
        let layout = Layout::new(&view, min_bounds);
        let row = layout.slot(0);
        let combo_rect = layout.slot_metric_combo(0);
        let switch_rect = DipRect::new(
            row.right() - Layout::SLOT_GRAPH_SWITCH_OFFSET,
            row.y + 2.0,
            Layout::SLOT_GRAPH_SWITCH_W,
            28.0,
        );
        let header_rect = DipRect::new(
            layout.add_slot_btn.x - Layout::SLOT_GRAPH_HEADER_W - 10.0,
            layout.add_slot_btn.y,
            Layout::SLOT_GRAPH_HEADER_W,
            layout.add_slot_btn.height,
        );
        let move_up_rect = DipRect::new(
            row.right() - Layout::SLOT_MOVE_UP_OFFSET,
            row.y + 1.0,
            Layout::SLOT_ICON_BTN,
            Layout::SLOT_ICON_BTN,
        );
        let move_down_rect = DipRect::new(
            row.right() - Layout::SLOT_MOVE_DOWN_OFFSET,
            row.y + 1.0,
            Layout::SLOT_ICON_BTN,
            Layout::SLOT_ICON_BTN,
        );
        let remove_rect = DipRect::new(
            row.right() - Layout::SLOT_REMOVE_OFFSET,
            row.y + 1.0,
            Layout::SLOT_ICON_BTN,
            Layout::SLOT_ICON_BTN,
        );
        assert_eq!(header_rect.y, layout.add_slot_btn.y);
        assert_eq!(header_rect.height, layout.add_slot_btn.height);
        assert!(header_rect.right() <= layout.add_slot_btn.x);
        assert!(header_rect.bottom() <= row.y);
        assert!(combo_rect.right() < switch_rect.x);
        assert!(switch_rect.right() < move_up_rect.x);
        assert!(move_up_rect.right() < move_down_rect.x);
        assert!(move_down_rect.right() < remove_rect.x);
        assert!(remove_rect.right() <= row.right());
    }

    #[test]
    fn design_tab_uses_preysense_label_and_has_no_footer_buttons() {
        let view = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 520, 960));

        let card = store.get(2232).expect("missing PreySense card");
        assert_eq!(card.name, "PreySense");
        let pill = store.get(2233).expect("missing Pill tile");
        assert_eq!(card.bounds_screen_px.top, pill.bounds_screen_px.top);
        assert_eq!(card.bounds_screen_px.height(), pill.bounds_screen_px.height());
        assert_eq!(card.bounds_screen_px.width(), pill.bounds_screen_px.width());
        assert!(card.bounds_screen_px.right <= pill.bounds_screen_px.left);
        let studio0 = store.get(2220).expect("missing first second-row Studio tile");
        assert!(
            card.bounds_screen_px.bottom <= studio0.bounds_screen_px.top,
            "PreySense row must appear above second row"
        );
        assert!(
            store.get(2302).is_some(),
            "Metrics tab must be visible for PreySense"
        );
        let root = store.get(2201).expect("missing root node");
        assert!(root.child_ids.iter().all(|&id| {
            !store
                .get(id)
                .is_some_and(|n| n.name.contains("Custom Grid"))
        }));
        for id in 2310..2314 {
            assert!(store.get(id).is_none());
        }
        // Body height matches exact card content with no dead space for removed footer.
        let layout = Layout::new(&view, DipRect::new(0.0, 0.0, 520.0, 1200.0));
        let expected_bottom = layout
            .studio_tile(builtin_studio_presets().len() - 1)
            .bottom()
            + Layout::PAD;
        assert!((layout.card.bottom() - expected_bottom).abs() < 0.01);
    }

    #[test]
    fn metrics_tab_in_studio_mode_edits_slots_switches_to_classic_and_enforces_bounds() {
        let mut view = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 520.0, 1000.0);
        let origin = PxRect::new(0, 0, 520, 1000);
        let mut store = UiaTreeStore::new(Default::default(), 1);

        assert!(view.select_studio_preset("01-fps-lite"));
        view.drain_actions();
        assert!(view.is_studio_mode());
        view.activate(Target::Tab(Tab::Metrics));
        assert_eq!(view.tab, Tab::Design);
        assert!(view.drain_actions().is_empty());

        view.register_uia(&mut store, &ctx, origin);
        assert!(
            store.get(2302).is_none(),
            "Metrics tab hidden in Studio mode"
        );

        // Switch to PreySense (classic) mode; Metrics tab is now visible and editable.
        view.switch_to_custom_grid();
        assert!(!view.is_studio_mode());
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::ApplyCustomOverlayPreset("classic".to_owned())]
        );
        view.activate(Target::Tab(Tab::Metrics));
        assert_eq!(view.tab, Tab::Metrics);
        view.register_uia(&mut store, &ctx, origin);
        assert!(
            store.get(2302).is_some(),
            "Metrics tab visible in PreySense mode"
        );
        for id in [2205, 2206, 2212, 2213] {
            assert!(store.get(id).is_none());
        }
        for id in [2204, 2390, 2420, 2380] {
            assert!(store.get(id).is_some(), "missing Metrics UIA node {id}");
        }
        assert_eq!(
            store.get(2390).map(|n| n.automation_id.as_str()),
            Some("OverlaySettings.AddSlot")
        );
        assert!(!store.get(2390).unwrap().is_enabled);
        let root = store.get(2201).expect("missing root node");
        assert!(root.child_ids.iter().all(|&id| {
            store.get(id).is_none_or(|n| {
                n.automation_id != "OverlaySettings.SwitchToCustomGrid"
                    && !n.name.contains("Customize Slots")
            })
        }));

        // Mutating Show FPS emits SetOverlayShowFps in PreySense mode.
        let fps_row = Layout::new(&view, bounds).fps_switch;
        click(&mut view, bounds, fps_row);
        assert!(!view.is_studio_mode());
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetOverlayShowFps(false)]
        );

        // Remove one slot so Add Slot re-enables, then add back to MAX_OVERLAY_METRIC_SLOTS (8).
        view.activate(Target::RemoveSlot(view.slots.len() - 1));
        assert!(matches!(
            view.drain_actions().as_slice(),
            [HwViewAction::SetOverlaySlots(_)]
        ));
        assert!(view.is_target_enabled(Target::AddSlot));
        while view.slots.len() < MAX_OVERLAY_METRIC_SLOTS {
            let add = Layout::new(&view, bounds).add_slot_btn;
            click(&mut view, bounds, add);
            assert!(
                view.drain_actions()
                    .iter()
                    .any(|a| matches!(a, HwViewAction::SetOverlaySlots(_)))
            );
        }
        assert_eq!(view.slots.len(), MAX_OVERLAY_METRIC_SLOTS);
        assert!(!view.is_target_enabled(Target::AddSlot));
        view.activate(Target::AddSlot);
        assert_eq!(view.slots.len(), MAX_OVERLAY_METRIC_SLOTS);
        assert!(view.drain_actions().is_empty());

        // Picking PerfCap on slot 0 clears show_graph and disables its graph toggle.
        view.slots[0].show_graph = true;
        let combo0 = Layout::new(&view, bounds).slot_metric_combo(0);
        click(&mut view, bounds, combo0);
        let perfcap_idx = ALL_METRIC_COUPLES
            .iter()
            .position(|c| c.id == "PerfCap")
            .expect("PerfCap couple");
        let item_rect = Layout::new(&view, bounds)
            .popup(&view, bounds, Dropdown::SlotMetric(0))
            .row(perfcap_idx);
        click(&mut view, bounds, item_rect);
        assert_eq!(view.slots[0].metric_key, "PerfCap");
        assert!(!view.slots[0].show_graph);
        assert!(!view.is_target_enabled(Target::Graph(0)));
        assert!(matches!(
            view.drain_actions().as_slice(),
            [HwViewAction::SetOverlaySlots(_)]
        ));

        // Remove down to 1 slot, verifying renumbering and disabled Remove at len == 1.
        while view.slots.len() > 1 {
            view.activate(Target::RemoveSlot(0));
            for (i, slot) in view.slots.iter().enumerate() {
                assert_eq!(slot.slot_id, (i + 1) as u32);
            }
            assert!(matches!(
                view.drain_actions().as_slice(),
                [HwViewAction::SetOverlaySlots(_)]
            ));
        }
        assert!(!view.is_target_enabled(Target::RemoveSlot(0)));
        view.activate(Target::RemoveSlot(0));
        assert_eq!(view.slots.len(), 1);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn studio_mode_tab_motion_sync_uses_visible_two_tab_slice() {
        let ctx = HwViewContext::default();
        let mut view = OverlaySettingsView::new();
        view.popup_motion.set_animations_allowed(true);
        view.studio_preset_id = Some(builtin_studio_presets()[0].id.to_string());
        assert!(view.is_studio_mode());
        let bounds = DipRect::new(0.0, 0.0, 560.0, 820.0);
        assert_eq!(view.visible_tabs().len(), 2);

        view.tab = Tab::Design;
        view.sync_switch_motions(bounds, &ctx);
        view.tab = Tab::Appearance;
        view.sync_switch_motions(bounds, &ctx);
        let _ = view
            .popup_motion
            .tick(Instant::now() + std::time::Duration::from_millis(120));

        let layout = Layout::new(&view, bounds);
        let two_tab_x = SegmentedTabs::new(vec![String::new(); 2])
            .underline_x_for(layout.tabs, 1)
            .expect("2-tab underline x");
        let three_tab_x = SegmentedTabs::new(vec![String::new(); 3])
            .underline_x_for(layout.tabs, 1)
            .expect("3-tab underline x");
        assert!(two_tab_x > three_tab_x);
        let actual_x = view
            .popup_motion
            .indicator_x(0x3800)
            .expect("in-flight tab underline slide");
        assert!(
            actual_x > three_tab_x && actual_x <= two_tab_x,
            "expected 2-tab indicator x in ({three_tab_x}, {two_tab_x}], got {actual_x}"
        );
    }
}
