//! `OverlaySettings.Window` — standalone overlay appearance & layout settings
//! (width 520, MinWidth 460, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §5):
//! - **Completely distinct** from `Overlay.Window` (`metrics.rs`).
//! - All 12 canonical `OverlayTheme` values with `MatchApplication` fallback for unknown names.
//! - Theme dropdown `min_dropdown_width >= 220` DIP across all 7 locales.
//! - `Minimal` sets panel opacity to `0.0` while preserving `saved_opacity`.
//! - Up to 8 coupled metric slots, orientation, FPS/ETW demand toggle, opacity,
//!   HUD scale, entry gap, position anchors, and hotkey trigger.

use std::time::Instant;

use preysense_contracts::OverlayTheme;
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    RectangularSwitch, SettingDropdownRow, SettingSliderRow, SettingSwitchRow, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::overlay_settings_state::{OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP, OverlayAppearanceState};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, OverlayHorizontalAnchor,
    OverlayMetricSlot, OverlayOrientation, OverlayVerticalAnchor, draw_localized_title_bar,
    draw_separator, finish_uia_root, push_close_button_uia, push_uia_node, standard_content_rect,
};
use super::metrics::MAX_OVERLAY_METRIC_SLOTS;

/// All 12 canonical `OverlayTheme` values in selector order.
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
    rect: DipRect,
    count: usize,
    row_height: f32,
}

impl PopupLayout {
    pub(super) fn new(bounds: DipRect, anchor: DipRect, count: usize) -> Self {
        let top = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT;
        let width = anchor.width.max(220.0).min(bounds.width);
        let below = anchor.bottom() + 4.0;
        let above = anchor.y - 4.0;
        let room = (bounds.bottom() - below).max(above - top);
        // Keep the anchor exposed for a second click whenever readable rows fit.
        let height_limit = if room >= 8.0 + 20.0 * count as f32 {
            room
        } else {
            bounds.bottom() - top
        };
        let row_height = ((height_limit - 8.0) / count as f32).clamp(0.0, 30.0);
        let height = row_height * count as f32 + 8.0;
        let y = if below + height <= bounds.bottom() {
            below
        } else {
            (above - height).max(top)
        };
        let x = anchor.right().min(bounds.right()) - width;
        Self {
            rect: DipRect::new(x.max(bounds.x), y, width, height),
            count,
            row_height,
        }
    }

    pub(super) fn row(self, i: usize) -> DipRect {
        DipRect::new(
            self.rect.x + 4.0,
            self.rect.y + 4.0 + i as f32 * self.row_height,
            self.rect.width - 8.0,
            self.row_height,
        )
    }

    pub(super) fn hit(self, pt: DipPoint) -> Option<usize> {
        (0..self.count).find(|&i| self.row(i).contains(pt))
    }

    pub(super) fn draw(
        self,
        canvas: &mut Canvas<'_>,
        ctx: &HwViewContext,
        selected: Option<usize>,
        hovered: Option<usize>,
        label: impl Fn(usize) -> String,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        canvas.fill_rounded_rect(self.rect, RadiiTokens::POPUP, theme.popup_bg)?;
        canvas.stroke_rounded_rect(self.rect, RadiiTokens::POPUP, theme.popup_border, 1.0)?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale_code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        for i in 0..self.count {
            let row = self.row(i);
            if hovered == Some(i) || selected == Some(i) {
                let color = if hovered == Some(i) {
                    theme.popup_item_hover
                } else {
                    theme.popup_item_selected
                };
                canvas.fill_rounded_rect(row, RadiiTokens::CONTROL, color)?;
            }
            canvas.draw_text(
                &label(i),
                DipRect::new(row.x + 8.0, row.y, row.width - 16.0, row.height),
                &fmt,
                theme.text_primary,
                None,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dropdown {
    Theme,
    Horizontal,
    Vertical,
    Orientation,
}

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
impl Dropdown {
    const ALL: [Self; 4] = [
        Self::Theme,
        Self::Horizontal,
        Self::Vertical,
        Self::Orientation,
    ];
    fn count(self) -> usize {
        match self {
            Self::Theme => ALL_OVERLAY_THEMES.len(),
            Self::Horizontal | Self::Vertical => 3,
            Self::Orientation => 2,
        }
    }
    fn label(self, i: usize) -> StringKey {
        match self {
            Self::Theme => overlay_theme_label_key(ALL_OVERLAY_THEMES[i]),
            Self::Horizontal => [StringKey::Left, StringKey::Center, StringKey::Right][i],
            Self::Vertical => [StringKey::Top, StringKey::Center, StringKey::Bottom][i],
            Self::Orientation => [StringKey::Horizontal, StringKey::Vertical][i],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Combo(Dropdown),
    Item(usize),
    Slider(usize),
    Switch(usize),
}

struct Layout {
    card: DipRect,
    combos: [DipRect; 4],
    tracks: [DipRect; 4],
    switches: [DipRect; 5],
    separator: f32,
}

impl Layout {
    fn new(bounds: DipRect, viewport: &EditorViewport) -> Self {
        let pad = SpacingTokens::CARD_PADDING;
        let card = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            viewport.scroll.content_height,
        );
        let row = |dy, h| DipRect::new(card.x + pad, card.y + pad + dy, card.width - pad * 2.0, h);
        let combos = std::array::from_fn(|i| row(i as f32 * 42.0, 34.0));
        let start = 42.0 * combos.len() as f32;
        let switch_y = start + 3.0 * 56.0 + 12.0;
        let switches = std::array::from_fn(|i| row(switch_y + i as f32 * 32.0, 28.0));
        let tracks = std::array::from_fn(|i| {
            let y = if i == 3 {
                switch_y + 5.0 * 32.0
            } else {
                start + i as f32 * 56.0
            };
            row(y + 22.0, 30.0)
        });
        Self {
            card,
            combos,
            tracks,
            switches,
            separator: card.y + pad + switch_y - 10.0,
        }
    }

    fn popup(&self, bounds: DipRect, d: Dropdown) -> PopupLayout {
        let row = self.combos[d as usize];
        PopupLayout::new(
            bounds,
            DipRect::new(
                row.right() - OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP as f32,
                row.y,
                OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP as f32,
                row.height,
            ),
            d.count(),
        )
    }
}

/// View state for `OverlaySettings.Window`.
#[derive(Debug, Clone)]
pub struct OverlaySettingsView {
    pub title_bar: WindowTitleBar,
    pub appearance: OverlayAppearanceState,
    pub theme_dropdown: SettingDropdownRow,
    pub hud_scale_slider: SettingSliderRow,
    pub opacity_slider: SettingSliderRow,
    pub text_opacity_slider: SettingSliderRow,
    pub entry_gap_slider: SettingSliderRow,
    pub horizontal_anchor: OverlayHorizontalAnchor,
    pub vertical_anchor: OverlayVerticalAnchor,
    pub orientation: OverlayOrientation,
    pub show_fps: bool,
    pub show_cpu_metrics: bool,
    pub show_gpu_metrics: bool,
    pub show_headers: bool,
    pub show_labels: bool,
    pub slots: Vec<OverlayMetricSlot>,
    popup: Option<Dropdown>,
    hover: Option<Target>,
    pressed: Option<Target>,
    drag_start: f64,
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl Default for OverlaySettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlaySettingsView {
    const CARD_HEIGHT: f32 = 2.0 * SpacingTokens::CARD_PADDING
            + 4.0 * 42.0 // theme, anchors and orientation
            + 3.0 * 56.0 // scale and opacity
            + 12.0 // separator
            + 5.0 * 32.0 // visibility switches
            + 52.0; // entry gap

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::with_footer_height(
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
            Self::CARD_HEIGHT,
            self.scroll_y,
            0.0,
        )
    }

    fn selected(&self, d: Dropdown) -> usize {
        match d {
            Dropdown::Theme => ALL_OVERLAY_THEMES
                .iter()
                .position(|&t| t == self.appearance.theme)
                .unwrap_or(0),
            Dropdown::Horizontal => self.horizontal_anchor as usize,
            Dropdown::Vertical => self.vertical_anchor as usize,
            Dropdown::Orientation => self.orientation as usize,
        }
    }

    fn slider(&mut self, i: usize) -> &mut SettingSliderRow {
        match i {
            0 => &mut self.hud_scale_slider,
            1 => &mut self.opacity_slider,
            2 => &mut self.text_opacity_slider,
            _ => &mut self.entry_gap_slider,
        }
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let viewport = self.viewport(bounds);
        let l = Layout::new(bounds, &viewport);
        if let Some(d) = self.popup {
            return l.popup(bounds, d).hit(pt).map(Target::Item);
        }
        if !viewport.rect.contains(pt) {
            return None;
        }
        if let Some(i) = l.combos.iter().position(|r| r.contains(pt)) {
            return Some(Target::Combo(Dropdown::ALL[i]));
        }
        if let Some(i) = l.switches.iter().position(|r| r.contains(pt)) {
            return Some(Target::Switch(i));
        }
        l.tracks
            .iter()
            .position(|r| r.contains(pt))
            .map(Target::Slider)
    }

    fn drag(&mut self, i: usize, x: f32, bounds: DipRect) {
        let track = Layout::new(bounds, &self.viewport(bounds)).tracks[i];
        self.slider(i).drag_to_x(track, x, Instant::now());
    }

    fn dismiss(&mut self) {
        self.popup = None;
        self.theme_dropdown.popup_open = false;
        self.hover = None;
        if let Some(Target::Slider(i)) = self.pressed.take() {
            let start = self.drag_start;
            let s = self.slider(i);
            s.end_drag();
            s.set_value_from_code(start);
        }
    }

    fn activate(&mut self, target: Target) {
        match target {
            Target::Combo(d) => {
                self.popup = Some(d);
                self.theme_dropdown.popup_open = d == Dropdown::Theme;
            }
            Target::Item(i) => {
                if let Some(d) = self.popup
                    && self.selected(d) != i
                {
                    match d {
                        Dropdown::Theme => self.select_theme(ALL_OVERLAY_THEMES[i]),
                        Dropdown::Horizontal => {
                            self.set_position(HORIZONTAL[i], self.vertical_anchor)
                        }
                        Dropdown::Vertical => {
                            self.set_position(self.horizontal_anchor, VERTICAL[i])
                        }
                        Dropdown::Orientation => self.set_orientation(ORIENTATIONS[i]),
                    }
                }
                self.dismiss();
            }
            Target::Switch(i) => {
                let (value, action): (&mut bool, fn(bool) -> HwViewAction) = match i {
                    0 => (&mut self.show_fps, HwViewAction::SetOverlayShowFps),
                    1 => (&mut self.show_cpu_metrics, HwViewAction::SetOverlayShowCpu),
                    2 => (&mut self.show_gpu_metrics, HwViewAction::SetOverlayShowGpu),
                    3 => (&mut self.show_headers, HwViewAction::SetOverlayShowHeaders),
                    _ => (&mut self.show_labels, HwViewAction::SetOverlayShowLabels),
                };
                *value = !*value;
                self.pending_actions.push(action(*value));
            }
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
                        2 => HwViewAction::SetOverlayTextOpacity(v as u8),
                        _ => HwViewAction::SetOverlayEntryGap(v as u8),
                    });
                }
            }
        }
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
            88.0,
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

        let mut entry_gap_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Gap),
            0.0,
            24.0,
            8.0,
        );
        entry_gap_slider.small_change = 1.0;
        entry_gap_slider.large_change = 2.0;
        entry_gap_slider.drag_snap_step = 1.0;
        entry_gap_slider.step_increment = 1.0;
        entry_gap_slider.automation_id = "OverlaySettings.SliderEntryGap".to_string();

        Self {
            title_bar,
            appearance: OverlayAppearanceState::default(),
            theme_dropdown,
            hud_scale_slider,
            opacity_slider,
            text_opacity_slider,
            entry_gap_slider,
            horizontal_anchor: OverlayHorizontalAnchor::Left,
            vertical_anchor: OverlayVerticalAnchor::Top,
            orientation: OverlayOrientation::Horizontal,
            show_fps: true,
            show_cpu_metrics: true,
            show_gpu_metrics: true,
            show_headers: true,
            show_labels: true,
            slots: Vec::new(),
            popup: None,
            hover: None,
            pressed: None,
            drag_start: 0.0,
            scroll_y: 0.0,
            pending_actions: Vec::new(),
        }
    }

    /// Selects an overlay theme by raw config name, falling back to `MatchApplication`.
    pub fn select_theme_name(&mut self, name: &str) -> OverlayTheme {
        let resolved = OverlayAppearanceState::resolve_theme_name(name);
        self.select_theme(resolved);
        resolved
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

    pub fn trigger_hotkey(&mut self) {
        self.pending_actions
            .push(HwViewAction::TriggerOverlayHotkey);
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.title_bar.title = ctx.tr(StringKey::Overlay_Settings).to_string();
        self.theme_dropdown.title = ctx.tr(StringKey::Theme).to_string();
        self.theme_dropdown.items = localized_theme_items(ctx.locale);
        self.hud_scale_slider.title = ctx.tr(StringKey::HUD_Scale).to_string();
        self.opacity_slider.title = ctx.tr(StringKey::Background_Opacity).to_string();
        self.text_opacity_slider.title = ctx.tr(StringKey::Text_Opacity).to_string();
        self.entry_gap_slider.title = ctx.tr(StringKey::Gap).to_string();
    }
}

impl HwViewSurface for OverlaySettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::OverlaySettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Overlay_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + Self::CARD_HEIGHT;
        total.min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        if let Some(Target::Slider(i)) = self.pressed {
            let old = self.slider(i).draft_value;
            self.drag(i, pt.x, bounds);
            return old != self.slider(i).draft_value;
        }
        let next = self.hit(pt, bounds);
        std::mem::replace(&mut self.hover, next) != next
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
        self.pressed = self.hit(pt, bounds);
        if self.pressed.is_none() && self.popup.is_some() {
            self.dismiss();
            return true;
        }
        if let Some(Target::Slider(i)) = self.pressed {
            self.drag_start = self.slider(i).committed_value;
            self.drag(i, pt.x, bounds);
        }
        self.pressed.is_some()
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
        let Some(target) = self.pressed.take() else {
            return false;
        };
        if let Target::Slider(i) = target {
            self.drag(i, pt.x, bounds);
        } else if self.hit(pt, bounds) != Some(target) {
            return true;
        }
        self.activate(target);
        true
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if vk == 0x1b && (self.popup.is_some() || self.pressed.is_some()) {
            self.dismiss();
            return true;
        }
        false
    }

    fn on_hidden(&mut self) {
        self.dismiss();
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
        if self.popup.is_some() {
            self.dismiss();
            return true;
        }
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 2201;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            2202,
            "OverlaySettings.DropdownOverlayTheme",
            ctx.tr(StringKey::Theme),
            UiaControlKind::ComboBox,
            origin_px,
            true,
            Some(overlay_theme_label(self.appearance.theme, ctx).to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2203,
            "OverlaySettings.SliderHudScale",
            ctx.tr(StringKey::HUD_Scale),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(self.hud_scale_slider.format_display_value()),
            None,
            Some(UiaRangeState {
                value: self.hud_scale_slider.draft_value,
                min: 50.0,
                max: 200.0,
                small_change: 5.0,
                large_change: 5.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2204,
            "OverlaySettings.CheckShowFps",
            ctx.tr(StringKey::Show_FPS),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_fps),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2205,
            "OverlaySettings.SwitchShowCpuMetrics",
            ctx.tr(StringKey::Show_CPU_Metrics),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_cpu_metrics),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2206,
            "OverlaySettings.SwitchShowGpuMetrics",
            ctx.tr(StringKey::Show_GPU_Metrics),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_gpu_metrics),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2207,
            "OverlaySettings.SliderEntryGap",
            ctx.tr(StringKey::Gap),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(self.entry_gap_slider.format_display_value()),
            None,
            Some(UiaRangeState {
                value: self.entry_gap_slider.draft_value,
                min: 0.0,
                max: 24.0,
                small_change: 1.0,
                large_change: 2.0,
            }),
            None,
        );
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
    pub(super) fn draw_content(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let viewport = self.viewport(bounds);
        let l = Layout::new(bounds, &viewport);
        canvas.push_clip(viewport.rect);
        canvas.fill_rounded_rect(l.card, RadiiTokens::CARD, theme.card_bg)?;
        for d in Dropdown::ALL {
            let mut row = SettingDropdownRow {
                title: String::new(),
                state_text: String::new(),
                is_overridden: false,
                items: Vec::new(),
                selected_index: self.selected(d),
                min_dropdown_width: self.theme_dropdown.min_dropdown_width,
                popup_open: self.popup == Some(d),
                can_reset: false,
                state: Default::default(),
                automation_id: String::new(),
            };
            row.title = ctx
                .tr(match d {
                    Dropdown::Theme => StringKey::Theme,
                    Dropdown::Horizontal => StringKey::Horizontal_Position,
                    Dropdown::Vertical => StringKey::Vertical_Position,
                    Dropdown::Orientation => StringKey::Orientation,
                })
                .to_string();
            row.items = (0..d.count())
                .map(|i| ctx.tr(d.label(i)).to_string())
                .collect();
            row.state.hovered = self.hover == Some(Target::Combo(d));
            row.draw(canvas, l.combos[d as usize], theme, loc)?;
        }
        for (i, (slider, title_key)) in [
            (&self.hud_scale_slider, StringKey::HUD_Scale),
            (&self.opacity_slider, StringKey::Background_Opacity),
            (&self.text_opacity_slider, StringKey::Text_Opacity),
            (&self.entry_gap_slider, StringKey::Gap),
        ]
        .into_iter()
        .enumerate()
        {
            let mut row = slider.clone();
            row.title = ctx.tr(title_key).to_string();
            row.state.hovered = self.hover == Some(Target::Slider(i));
            row.state.pressed = self.pressed == Some(Target::Slider(i));
            let track = l.tracks[i];
            row.draw(
                canvas,
                DipRect::new(track.x, track.y - 22.0, track.width, 22.0),
                track,
                theme,
                loc,
            )?;
        }
        draw_separator(canvas, l.tracks[0].x, l.separator, l.tracks[0].width, theme)?;

        for (i, (title_key, checked, aid)) in [
            (
                StringKey::Show_FPS,
                self.show_fps,
                "OverlaySettings.CheckShowFps",
            ),
            (
                StringKey::Show_CPU_Metrics,
                self.show_cpu_metrics,
                "OverlaySettings.SwitchShowCpuMetrics",
            ),
            (
                StringKey::Show_GPU_Metrics,
                self.show_gpu_metrics,
                "OverlaySettings.SwitchShowGpuMetrics",
            ),
            (
                StringKey::Show_Headers,
                self.show_headers,
                "OverlaySettings.SwitchShowHeaders",
            ),
            (
                StringKey::Show_Labels,
                self.show_labels,
                "OverlaySettings.SwitchShowLabels",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let sw = SettingSwitchRow {
                title: ctx.tr(title_key).to_string(),
                icon_key: None,
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked,
                    on_text: None,
                    off_text: None,
                    state: preysense_ui::controls::InteractionState {
                        hovered: self.hover == Some(Target::Switch(i)),
                        pressed: self.pressed == Some(Target::Switch(i)),
                        ..Default::default()
                    },
                    automation_id: aid.to_string(),
                },
            };
            sw.draw(canvas, l.switches[i], theme, loc)?;
        }
        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        if let Some(d) = self.popup {
            let hovered = if let Some(Target::Item(i)) = self.hover {
                Some(i)
            } else {
                None
            };
            l.popup(bounds, d)
                .draw(canvas, ctx, Some(self.selected(d)), hovered, |i| {
                    ctx.tr(d.label(i)).to_string()
                })?;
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

    #[test]
    fn pointer_menus_visibility_and_position_emit_localized_choices() {
        let mut v = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(8.0, 7.0, 520.0, v.measure_height_dip(&ctx));
        let l = Layout::new(b, &v.viewport(b));
        for (d, i) in [
            (Dropdown::Theme, 11),
            (Dropdown::Horizontal, 2),
            (Dropdown::Vertical, 1),
            (Dropdown::Orientation, 1),
        ] {
            click(&mut v, b, l.combos[d as usize]);
            assert_eq!(v.popup, Some(d));
            click(&mut v, b, l.popup(b, d).row(i));
            assert_eq!(v.popup, None);
        }
        for r in l.switches {
            click(&mut v, b, r);
        }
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
                HwViewAction::SetOverlayShowCpu(false),
                HwViewAction::SetOverlayShowGpu(false),
                HwViewAction::SetOverlayShowHeaders(false),
                HwViewAction::SetOverlayShowLabels(false),
            ]
        );
    }

    #[test]
    fn drag_previews_each_slider_then_commits_once_even_outside_track() {
        let mut v = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, v.measure_height_dip(&ctx));
        for (i, r) in Layout::new(b, &v.viewport(b))
            .tracks
            .into_iter()
            .enumerate()
        {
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
                        HwViewAction::SetOverlayEntryGap(0)
                    ][i]
                        .clone()
                ]
            );
        }
        assert_eq!(v.appearance.saved_opacity, 0.0);
    }

    #[test]
    fn popup_dismissal_and_interrupted_drag_never_commit() {
        let mut v = OverlaySettingsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, 330.0);
        let l = Layout::new(b, &v.viewport(b));
        click(&mut v, b, l.combos[0]);
        click(&mut v, b, DipRect::new(40.0, 100.0, 1.0, 1.0));
        assert!(!v.theme_dropdown.popup_open);
        let r = l.tracks[0];
        v.handle_pointer_down(
            DipPoint::new(r.center_x(), r.center_y()),
            MouseButton::Left,
            b,
            &ctx,
        );
        v.on_hidden();
        assert_eq!(v.hud_scale_slider.draft_value, 100.0);
        assert!(v.drain_actions().is_empty());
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

        // Unknown theme strictly falls back to MatchApplication.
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
}
