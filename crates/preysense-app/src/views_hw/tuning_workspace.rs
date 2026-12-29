//! Merged `Tuning.Window` workspace: Tuning on the left, Fans on the right,
//! one shared performance-mode selector, and a single title-bar close button.

use std::time::Instant;

use preysense_contracts::PowerMode;
use preysense_i18n::StringKey;
use preysense_ui::controls::{InteractionState, SettingDropdownRow, WindowTitleBar};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::MotionEngine;
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, dip_rect_to_screen_px, draw_localized_title_bar,
    finish_uia_root, power_mode_label, power_mode_to_index,
    push_close_button_uia, push_uia_node, standard_content_rect,
};
use super::fan_curve::FanCurveView;
use super::mode_settings::{DropdownPopup, ModeSettingsView};

const NODE_MODE_POPUP: u64 = 0x3300;
const NODE_MODE_COMBO: u64 = 0x3301;
const NODE_FOOTER_BASE: u64 = 0x3310;
pub(super) const ROOT_UIA_ID: u64 = 1001;
const SHARED_MODE_UIA_ID: u64 = 1002;
const SELECTOR_CARD_HEIGHT: f32 = 54.0;
const MAX_TUNING_PANE_WIDTH: f32 = 448.0;
const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT
    + 8.0
    + SELECTOR_CARD_HEIGHT
    + SpacingTokens::MAIN_SECTION_MARGIN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspacePane {
    Tuning,
    Fans,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceHit {
    Mode,
    Item(usize),
    Footer(usize),
}

struct WorkspaceLayout {
    footer: DipRect,
    selector_card: DipRect,
    selector_row: DipRect,
    tuning_pane: DipRect,
    fans_pane: DipRect,
}

/// Combined Tuning + Fans surface hosted as `WindowSurfaceId::ModeSettings`.
#[derive(Debug, Clone)]
pub struct TuningWorkspace {
    pub title_bar: WindowTitleBar,
    pub tuning: ModeSettingsView,
    pub fans: FanCurveView,
    pub mode_dropdown: SettingDropdownRow,
    available_modes: Vec<PowerMode>,
    last_mode_popup: Option<preysense_ui::controls::DropdownPopup>,
    hover: Option<WorkspaceHit>,
    pressed: Option<WorkspaceHit>,
    capture: Option<WorkspacePane>,
    focused: WorkspacePane,
    motion: MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl Default for TuningWorkspace {
    fn default() -> Self {
        Self::new()
    }
}

impl TuningWorkspace {
    pub fn new() -> Self {
        let mut tuning = ModeSettingsView::new();
        tuning.embedded = true;
        let mut fans = FanCurveView::new();
        fans.embedded = true;
        let mut workspace = Self {
            title_bar: super::common::title_bar_for(automation_ids::tuning::WINDOW),
            tuning,
            fans,
            available_modes: PowerMode::ALL.to_vec(),
            mode_dropdown: SettingDropdownRow {
                title: String::new(),
                state_text: String::new(),
                is_overridden: false,
                items: Vec::new(),
                selected_index: power_mode_to_index(PowerMode::Balanced),
                min_dropdown_width: 180.0,
                popup_open: false,
                can_reset: false,
                state: Default::default(),
                automation_id: "Tuning.ComboModeSelect".to_string(),
            },
            last_mode_popup: None,
            hover: None,
            pressed: None,
            capture: None,
            focused: WorkspacePane::Tuning,
            motion: MotionEngine::default(),
            pending_actions: Vec::new(),
        };
        workspace.sync_locale(&HwViewContext::default());
        workspace
    }

    pub fn set_available_modes(&mut self, modes: Vec<PowerMode>) {
        if self.available_modes != modes {
            self.dismiss_popup();
            self.hover = None;
            self.available_modes = modes;
            self.mode_dropdown.selected_index = self.selector_index(self.selected_mode());
            self.mode_dropdown.state.disabled = self.available_modes.is_empty();
        }
    }

    fn selector_index(&self, mode: PowerMode) -> usize {
        self.available_modes
            .iter()
            .position(|&m| m == mode)
            .unwrap_or(0)
    }

    pub fn selected_mode(&self) -> PowerMode {
        self.tuning.selected_mode
    }

    /// Keeps the shared selector and both panes on the same performance mode
    /// without emitting a second hardware write.
    pub fn sync_shared_mode(&mut self, mode: PowerMode) {
        self.tuning.selected_mode = mode;
        self.tuning.mode_dropdown.selected_index = power_mode_to_index(mode);
        self.fans.selected_mode = mode;
        self.fans.profile_dropdown.selected_index = power_mode_to_index(mode);
        self.mode_dropdown.selected_index = self.selector_index(mode);
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.tuning.sync_locale(ctx);
        self.fans.sync_locale(ctx);
        self.mode_dropdown.selected_index = self.selector_index(self.selected_mode());
        self.mode_dropdown.title = ctx.tr(StringKey::Performance_Mode).to_string();
        self.mode_dropdown.items = self.available_modes
            .iter()
            .map(|&mode| power_mode_label(mode, ctx).to_string())
            .collect();
    }

    fn layout(&self, bounds: DipRect) -> WorkspaceLayout {
        let selector_card = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 8.0,
            SELECTOR_CARD_HEIGHT,
        );
        let pad = SpacingTokens::CARD_PADDING;
        let selector_row = DipRect::new(
            selector_card.x + pad,
            selector_card.y + pad,
            (selector_card.width - 2.0 * pad).max(0.0),
            30.0,
        );
        let pane_y = bounds.y + BODY_TOP;
        let pane_h = (bounds.bottom() - pane_y).max(0.0);
        // Give the fan curve plot generous horizontal room while keeping the tuning column usable.
        let curves = self.fans.curve_editor_supported();
        let left_w = if curves {
            (bounds.width * 0.45).clamp(360.0, MAX_TUNING_PANE_WIDTH)
        } else {
            bounds.width
        };
        let tuning_pane = DipRect::new(bounds.x, pane_y, left_w, pane_h);
        let fans_pane = if curves {
            DipRect::new(tuning_pane.right(), pane_y, bounds.width - left_w, pane_h)
        } else {
            DipRect::ZERO
        };
        self.tuning.fan_height.set(self.fans.left_height());
        self.fans
            .slots
            .set(Some(self.tuning.fan_slots(tuning_pane, fans_pane)));
        WorkspaceLayout {
            footer: super::common::EditorViewport::new(bounds, BODY_TOP, 0.0, 0.0).footer,
            selector_card,
            selector_row,
            tuning_pane,
            fans_pane,
        }
    }

    fn footer_hit(
        &self,
        layout: &WorkspaceLayout,
        pt: DipPoint,
        ctx: &HwViewContext,
    ) -> Option<WorkspaceHit> {
        if !layout.footer.contains(pt)
            || !ctx.can_write_hardware
            || !self.tuning.hardware_tuning_enabled
        {
            return None;
        }
        self.tuning
            .footer_surface(ctx)
            .action_rects(layout.footer)
            .iter()
            .position(|r| r.contains(pt))
            .map(WorkspaceHit::Footer)
    }

    fn pane_at(&self, layout: &WorkspaceLayout, pt: DipPoint) -> Option<WorkspacePane> {
        if self.fans.settings_expanded {
            return Some(WorkspacePane::Fans);
        }
        if self.tuning.has_dropdown() {
            Some(WorkspacePane::Tuning)
        } else if self.fans.slots.get().is_some_and(|s| s.contains(pt)) {
            Some(WorkspacePane::Fans)
        } else if layout.tuning_pane.contains(pt) {
            Some(WorkspacePane::Tuning)
        } else if layout.fans_pane.contains(pt) {
            Some(WorkspacePane::Fans)
        } else {
            None
        }
    }

    fn popup(&self, layout: &WorkspaceLayout, bounds: DipRect) -> DropdownPopup {
        DropdownPopup::new(
            self.mode_dropdown.combo_rect(layout.selector_row),
            bounds,
            self.available_modes.len(),
        )
    }

    fn select_shared_mode_index(&mut self, index: usize) {
        let Some(&mode) = self.available_modes.get(index) else {
            self.dismiss_popup();
            return;
        };
        if self.selected_mode() == mode {
            let _ = self.dismiss_popup();
            return;
        }
        self.sync_shared_mode(mode);
        self.pending_actions
            .push(HwViewAction::SelectPerformanceMode(mode));
        let _ = self.dismiss_popup();
    }

    fn dismiss_popup(&mut self) -> bool {
        let open = self.mode_dropdown.popup_open;
        if open {
            self.mode_dropdown.popup_open = false;
            self.motion
                .trigger_popup_open(NODE_MODE_POPUP, false, Instant::now());
        }
        open
    }

    fn collect_child_actions(&mut self) {
        let mut merged = self.tuning.drain_actions();
        merged.extend(self.fans.drain_actions());
        for action in merged {
            match action {
                HwViewAction::CloseWindow(WindowSurfaceId::FanCurve) => {
                    self.pending_actions
                        .push(HwViewAction::CloseWindow(WindowSurfaceId::ModeSettings));
                }
                HwViewAction::SelectPerformanceMode(mode) => {
                    self.sync_shared_mode(mode);
                    if !self
                        .pending_actions
                        .iter()
                        .any(|existing| existing == &HwViewAction::SelectPerformanceMode(mode))
                    {
                        self.pending_actions
                            .push(HwViewAction::SelectPerformanceMode(mode));
                    }
                }
                other => self.pending_actions.push(other),
            }
        }
    }

    fn pane_origin(pane: DipRect, window_origin: PxRect, ctx: &HwViewContext) -> PxRect {
        dip_rect_to_screen_px(pane, window_origin, ctx.dpi)
    }
}

impl HwViewSurface for TuningWorkspace {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::ModeSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        format!(
            "{} · {}",
            ctx.tr(StringKey::Tuning),
            ctx.tr(StringKey::Fans)
        )
    }

    fn spec(&self) -> &'static crate::window_specs::WindowSurfaceSpec {
        use crate::window_specs::{WindowSurfaceSpec, spec_for};
        static COMPACT: std::sync::LazyLock<WindowSurfaceSpec> =
            std::sync::LazyLock::new(|| WindowSurfaceSpec {
                width_dip: 540,
                min_width_dip: None,
                max_width_dip: None,
                ..*spec_for(WindowSurfaceId::ModeSettings)
            });
        if self.fans.curve_editor_supported() {
            spec_for(self.surface_id())
        } else {
            &COMPACT
        }
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        self.tuning.fan_height.set(self.fans.left_height());
        let tuning_h = self.tuning.measure_height_dip(ctx);
        let fans_h = self.fans.measure_height_dip(ctx);
        (BODY_TOP + tuning_h.max(fans_h)).min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        self.collect_child_actions();
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let bounds = ctx.client_bounds(origin_px);
        let layout = self.layout(bounds);
        let tuning_origin = Self::pane_origin(layout.tuning_pane, origin_px, ctx);
        self.tuning.register_uia(store, ctx, tuning_origin);
        self.fans.register_uia(store, ctx, origin_px);

        let mut children = store
            .get(ROOT_UIA_ID)
            .map(|root| root.child_ids.clone())
            .unwrap_or_default();
        // Place Fans.Pane behind Tuning children so `hit_test_screen` (which walks
        // children in reverse) never swallows clicks/cursor checks on Tuning switches.
        if self.fans.settings_expanded {
            children.push(1201);
        } else {
            children.insert(0, 1201);
        }

        let combo = self.mode_dropdown.combo_rect(layout.selector_row);
        push_uia_node(
            store,
            ROOT_UIA_ID,
            &mut children,
            SHARED_MODE_UIA_ID,
            "Tuning.ComboModeSelect",
            ctx.tr(StringKey::Performance_Mode),
            UiaControlKind::ComboBox,
            dip_rect_to_screen_px(combo, origin_px, ctx.dpi),
            ctx.can_write_hardware && !self.mode_dropdown.state.disabled,
            Some(power_mode_label(self.selected_mode(), ctx).to_string()),
            None,
            None,
            None,
        );
        let footer = self.tuning.footer_surface(ctx);
        let rects = footer.action_rects(layout.footer);
        for (index, (button, key)) in footer
            .buttons
            .iter()
            .zip([StringKey::Reset, StringKey::Apply, StringKey::Save])
            .enumerate()
        {
            push_uia_node(
                store,
                ROOT_UIA_ID,
                &mut children,
                1020 + index as u64,
                &button.automation_id,
                ctx.tr(key),
                UiaControlKind::Button,
                dip_rect_to_screen_px(rects[index], origin_px, ctx.dpi),
                !button.state.disabled && !self.mode_dropdown.popup_open,
                None,
                None,
                None,
                None,
            );
        }
        push_close_button_uia(
            store,
            ROOT_UIA_ID,
            &mut children,
            automation_ids::tuning::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            ROOT_UIA_ID,
            automation_ids::tuning::WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        self.tuning.handle_uia_edit(id, value) || self.fans.handle_uia_edit(id, value)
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
        draw_localized_title_bar(&self.title_bar, canvas, bar, theme, loc, &self.title(ctx))?;

        let layout = self.layout(bounds);
        canvas.fill_rounded_rect(layout.selector_card, RadiiTokens::CARD, theme.card_bg)?;
        let mut dropdown = self.mode_dropdown.clone();
        dropdown.title = ctx.tr(StringKey::Performance_Mode).to_string();
        dropdown.items = self.available_modes
            .iter()
            .map(|&mode| power_mode_label(mode, ctx).to_string())
            .collect();
        dropdown.state = InteractionState {
            hovered: self.hover == Some(WorkspaceHit::Mode),
            pressed: self.pressed == Some(WorkspaceHit::Mode),
            disabled: !ctx.can_write_hardware || self.mode_dropdown.state.disabled,
            keyboard_focused: false,
        };
        dropdown.draw_with_motion(
            canvas,
            layout.selector_row,
            theme,
            loc,
            &self.motion,
            NODE_MODE_COMBO,
        )?;

        // The fan controls occupy a slot in the left pane. Paint the pane
        // with the open popup last so it also wins overlapping hit tests.
        let tuning_popup = self.tuning.has_dropdown();
        if tuning_popup {
            self.fans.draw(canvas, bounds, ctx)?;
        }
        canvas.push_clip(layout.tuning_pane);
        self.tuning.draw(canvas, layout.tuning_pane, ctx)?;
        canvas.pop_clip();
        if !tuning_popup {
            self.fans.draw(canvas, bounds, ctx)?;
        }
        let mut footer = self.tuning.footer_surface(ctx);
        for (index, button) in footer.buttons.iter_mut().enumerate() {
            let hit = Some(WorkspaceHit::Footer(index));
            button.state.hovered = !button.state.disabled && self.hover == hit;
            button.state.pressed = !button.state.disabled && self.pressed == hit;
        }
        footer.draw_with_motion(
            canvas,
            layout.footer,
            theme,
            loc,
            &self.motion,
            NODE_FOOTER_BASE,
        )?;

        let progress = self
            .motion
            .popup_progress(NODE_MODE_POPUP, self.mode_dropdown.popup_open);
        if progress > 0.001 {
            let popup = if self.mode_dropdown.popup_open {
                preysense_ui::controls::DropdownPopup::compute(
                    self.mode_dropdown.combo_rect(layout.selector_row),
                    bounds,
                    0.0,
                    self.mode_dropdown.combo_rect(layout.selector_row).width,
                    self.available_modes.len(),
                    0.0,
                )
            } else if let Some(cached) = self.last_mode_popup {
                cached
            } else {
                preysense_ui::controls::DropdownPopup::compute(
                    self.mode_dropdown.combo_rect(layout.selector_row),
                    bounds,
                    0.0,
                    self.mode_dropdown.combo_rect(layout.selector_row).width,
                    self.available_modes.len(),
                    0.0,
                )
            };
            let hover = if self.mode_dropdown.popup_open
                && let Some(WorkspaceHit::Item(i)) = self.hover
            {
                Some(i)
            } else {
                None
            };
            popup.draw_animated(
                canvas,
                &ctx.theme,
                ctx.locale_code(),
                &dropdown.items,
                Some(dropdown.selected_index),
                hover,
                progress,
            )?;
        }
        Ok(())
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let layout = self.layout(bounds);
        (layout.tuning_pane.contains(pt)
            && self.tuning.wants_text_cursor(pt, layout.tuning_pane, ctx))
            || (layout.fans_pane.contains(pt)
                && self.fans.wants_text_cursor(pt, layout.fans_pane, ctx))
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        if self.mode_dropdown.popup_open || self.fans.settings_expanded {
            return None;
        }
        let layout = self.layout(bounds);
        if self.capture == Some(WorkspacePane::Tuning) {
            return self.tuning.cursor_hint(pt, layout.tuning_pane, ctx);
        }
        if self.capture == Some(WorkspacePane::Fans) {
            return self.fans.cursor_hint(pt, layout.fans_pane, ctx);
        }
        if layout.tuning_pane.contains(pt)
            && let Some(c) = self.tuning.cursor_hint(pt, layout.tuning_pane, ctx)
        {
            return Some(c);
        }
        if layout.fans_pane.contains(pt) {
            return self.fans.cursor_hint(pt, layout.fans_pane, ctx);
        }
        None
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let layout = self.layout(bounds);
        if let Some(pane) = self.capture {
            return match pane {
                WorkspacePane::Tuning => {
                    self.tuning.handle_pointer_move(pt, layout.tuning_pane, ctx)
                }
                WorkspacePane::Fans => self.fans.handle_pointer_move(pt, layout.fans_pane, ctx),
            };
        }
        if self.mode_dropdown.popup_open {
            let hit = self.popup(&layout, bounds).hit(pt).map(WorkspaceHit::Item);
            return std::mem::replace(&mut self.hover, hit) != hit;
        }
        let selector_hit = self
            .mode_dropdown
            .combo_rect(layout.selector_row)
            .contains(pt)
            .then_some(WorkspaceHit::Mode)
            .or_else(|| self.footer_hit(&layout, pt, ctx));
        let prev_hover = std::mem::replace(&mut self.hover, selector_hit);
        let selector_changed = prev_hover != selector_hit;
        if selector_changed {
            let now = Instant::now();
            for hit in [prev_hover, selector_hit].into_iter().flatten() {
                let prev_st = InteractionState {
                    hovered: prev_hover == Some(hit),
                    pressed: self.pressed == Some(hit),
                    disabled: false,
                    keyboard_focused: false,
                };
                let next_st = InteractionState {
                    hovered: selector_hit == Some(hit),
                    pressed: self.pressed == Some(hit),
                    disabled: false,
                    keyboard_focused: false,
                };
                match hit {
                    WorkspaceHit::Mode
                        if !self.mode_dropdown.state.disabled && ctx.can_write_hardware =>
                    {
                        self.mode_dropdown.state = next_st;
                        self.mode_dropdown.animate_interaction(
                            &mut self.motion,
                            NODE_MODE_COMBO,
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    WorkspaceHit::Footer(i) => {
                        let footer = self.tuning.footer_surface(ctx);
                        if let Some(btn) = footer.buttons.get(i) {
                            let mut next_btn = btn.clone();
                            next_btn.state = InteractionState {
                                disabled: btn.state.disabled,
                                ..next_st
                            };
                            next_btn.animate_interaction(
                                &mut self.motion,
                                preysense_ui::motion::control_child_node_id(NODE_FOOTER_BASE, i),
                                InteractionState {
                                    disabled: btn.state.disabled,
                                    ..prev_st
                                },
                                &ctx.theme,
                                now,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        let pane = self.pane_at(&layout, pt);
        let child_changed = if pane == Some(WorkspacePane::Tuning) {
            self.fans.handle_pointer_leave();
            self.tuning.handle_pointer_move(pt, layout.tuning_pane, ctx)
        } else if pane == Some(WorkspacePane::Fans) {
            self.tuning.handle_pointer_leave();
            self.fans.handle_pointer_move(pt, layout.fans_pane, ctx)
        } else {
            self.tuning.handle_pointer_leave();
            self.fans.handle_pointer_leave();
            false
        };
        selector_changed || child_changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let layout = self.layout(bounds);
        if self.fans.settings_expanded || self.tuning.has_dropdown() {
            let pane = if self.fans.settings_expanded {
                WorkspacePane::Fans
            } else {
                WorkspacePane::Tuning
            };
            self.focused = pane;
            self.capture = Some(pane);
            match pane {
                WorkspacePane::Fans => {
                    self.fans
                        .handle_pointer_down(pt, button, layout.fans_pane, ctx)
                }
                WorkspacePane::Tuning => {
                    self.tuning
                        .handle_pointer_down(pt, button, layout.tuning_pane, ctx)
                }
            };
            return true;
        }
        if self.mode_dropdown.popup_open {
            if button != MouseButton::Left {
                self.dismiss_popup();
                return true;
            }
            if let Some(index) = self.popup(&layout, bounds).hit(pt) {
                self.pressed = Some(WorkspaceHit::Item(index));
                self.hover = Some(WorkspaceHit::Item(index));
                return true;
            }
            self.dismiss_popup();
            return true;
        }
        if button == MouseButton::Left
            && ctx.can_write_hardware
            && !self.mode_dropdown.state.disabled
            && self
                .mode_dropdown
                .combo_rect(layout.selector_row)
                .contains(pt)
        {
            self.pressed = Some(WorkspaceHit::Mode);
            self.hover = Some(WorkspaceHit::Mode);
            return true;
        }
        if button == MouseButton::Left
            && let Some(hit) = self.footer_hit(&layout, pt, ctx)
        {
            self.pressed = Some(hit);
            self.hover = Some(hit);
            return true;
        }
        if let Some(pane) = self.pane_at(&layout, pt) {
            self.focused = pane;
            let handled = match pane {
                WorkspacePane::Tuning => {
                    self.tuning
                        .handle_pointer_down(pt, button, layout.tuning_pane, ctx)
                }
                WorkspacePane::Fans => {
                    self.fans
                        .handle_pointer_down(pt, button, layout.fans_pane, ctx)
                }
            };
            self.capture = handled.then_some(pane);
            return handled;
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let layout = self.layout(bounds);
        if let Some(hit) = self.pressed.take() {
            if button != MouseButton::Left {
                return false;
            }
            match hit {
                WorkspaceHit::Footer(index) if self.footer_hit(&layout, pt, ctx) == Some(hit) => {
                    match index {
                        0 => {
                            self.tuning.click_reset();
                            self.fans.click_reset();
                        }
                        1 => self.tuning.click_apply(),
                        2 => {
                            self.tuning.click_save();
                            self.fans.click_save();
                        }
                        _ => {}
                    }
                }
                WorkspaceHit::Mode
                    if self
                        .mode_dropdown
                        .combo_rect(layout.selector_row)
                        .contains(pt) =>
                {
                    let anchor = self.mode_dropdown.combo_rect(layout.selector_row);
                    self.last_mode_popup = Some(preysense_ui::controls::DropdownPopup::compute(
                        anchor,
                        bounds,
                        0.0,
                        anchor.width,
                        self.available_modes.len(),
                        0.0,
                    ));
                    self.mode_dropdown.popup_open = true;
                    self.motion
                        .trigger_popup_open(NODE_MODE_POPUP, true, Instant::now());
                }
                WorkspaceHit::Item(index) if self.popup(&layout, bounds).hit(pt) == Some(index) => {
                    self.select_shared_mode_index(index);
                }
                _ => {
                    self.dismiss_popup();
                }
            }
            self.hover = None;
            return true;
        }
        if let Some(pane) = self.capture.take() {
            return match pane {
                WorkspacePane::Tuning => {
                    self.tuning
                        .handle_pointer_up(pt, button, layout.tuning_pane, ctx)
                }
                WorkspacePane::Fans => {
                    self.fans
                        .handle_pointer_up(pt, button, layout.fans_pane, ctx)
                }
            };
        }
        false
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if self.fans.settings_expanded {
            return true;
        }
        if self.dismiss_popup() {
            return true;
        }
        let layout = self.layout(bounds);
        if layout.tuning_pane.contains(pt) {
            self.tuning
                .handle_mouse_wheel(pt, delta, layout.tuning_pane, ctx)
        } else if layout.fans_pane.contains(pt) {
            self.fans
                .handle_mouse_wheel(pt, delta, layout.fans_pane, ctx)
        } else {
            false
        }
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        if self.mode_dropdown.popup_open {
            if vk == 0x1b {
                self.dismiss_popup();
                return true;
            }
            let current = self.mode_dropdown.selected_index;
            let i = if let Some(WorkspaceHit::Item(i)) = self.hover {
                i
            } else {
                current
            };
            match vk {
                0x26 => self.hover = Some(WorkspaceHit::Item(i.saturating_sub(1))),
                0x28 => {
                    self.hover = Some(WorkspaceHit::Item(
                        (i + 1).min(self.available_modes.len().saturating_sub(1)),
                    ))
                }
                0x0d | 0x20 => self.select_shared_mode_index(i),
                _ => return false,
            }
            return true;
        }
        if self.fans.settings_expanded && vk == 0x1b {
            self.cancel_pointer();
            return true;
        }
        if vk == 0x1b {
            let handled = match self.focused {
                WorkspacePane::Tuning => self.tuning.handle_key_down(vk, ctx),
                WorkspacePane::Fans => self.fans.handle_key_down(vk, ctx),
            };
            self.collect_child_actions();
            let closed_by_child = self.pending_actions.iter().any(|action| {
                matches!(
                    action,
                    HwViewAction::CloseWindow(WindowSurfaceId::ModeSettings)
                )
            });
            if handled && !closed_by_child {
                return true;
            }
            if !closed_by_child {
                self.pending_actions
                    .push(HwViewAction::CloseWindow(WindowSurfaceId::ModeSettings));
            }
            return true;
        }
        if vk == 0x09 && self.fans.curve_editor_supported() {
            self.focused = match self.focused {
                WorkspacePane::Tuning => WorkspacePane::Fans,
                WorkspacePane::Fans => WorkspacePane::Tuning,
            };
            return true;
        }
        match self.focused {
            WorkspacePane::Tuning => self.tuning.handle_key_down(vk, ctx),
            WorkspacePane::Fans => self.fans.handle_key_down(vk, ctx),
        }
    }

    fn handle_key_up(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        self.focused == WorkspacePane::Fans && self.fans.handle_key_up(vk, ctx)
    }

    fn handle_char(&mut self, ch: char) -> bool {
        self.tuning.handle_char(ch) || self.fans.handle_char(ch)
    }

    fn handle_pointer_leave(&mut self) {
        self.hover = None;
        self.tuning.handle_pointer_leave();
        self.fans.handle_pointer_leave();
    }

    fn cancel_pointer(&mut self) {
        self.pressed = None;
        self.capture = None;
        self.mode_dropdown.popup_open = false;
        self.last_mode_popup = None;
        self.tuning.cancel_pointer();
        self.fans.cancel_pointer();
        self.motion.clear_all();
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
        self.tuning.set_motion_allowed(allowed);
        self.fans.set_motion_allowed(allowed);
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let workspace = !self.motion.tick(now).is_empty();
        if !self.mode_dropdown.popup_open
            && self.motion.popup_progress(NODE_MODE_POPUP, false) <= 0.001
        {
            self.last_mode_popup = None;
        }
        workspace | self.tuning.poll_motion(now) | self.fans.poll_motion(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.motion.next_deadline(Instant::now()),
            self.tuning.next_deadline(),
            self.fans.next_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn on_hidden(&mut self) {
        self.cancel_pointer();
        self.tuning.on_hidden();
        self.fans.on_hidden();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views_hw::mode_settings::click;
    use preysense_contracts::FanControlMode;
    use preysense_i18n::Locale;
    use preysense_ui::uia::UiaTreeStore;

    fn workspace_bounds(view: &TuningWorkspace, ctx: &HwViewContext) -> DipRect {
        DipRect::new(
            0.0,
            0.0,
            view.spec().width_dip as f32,
            view.measure_height_dip(ctx).max(720.0),
        )
    }

    #[test]
    fn merged_workspace_uses_shared_selector_single_close_and_side_by_side_panes() {
        let ctx = HwViewContext::default();
        let view = TuningWorkspace::new();
        assert!(view.tuning.embedded);
        assert!(view.fans.embedded);
        assert_eq!(view.surface_id(), WindowSurfaceId::ModeSettings);
        assert_eq!(view.spec().width_dip, 996);
        let bounds = workspace_bounds(&view, &ctx);
        let layout = view.layout(bounds);
        assert_eq!(layout.tuning_pane.width, 448.0);
        assert_eq!(layout.fans_pane.width, 548.0);
        assert_eq!(layout.tuning_pane.right(), layout.fans_pane.x);
        assert!(view.fans.slots.get().unwrap().controls.right() < layout.fans_pane.x);
        assert!((layout.tuning_pane.y - layout.fans_pane.y).abs() < 0.01);
        assert!(layout.selector_card.y >= SpacingTokens::TITLE_BAR_HEIGHT);

        for locale in Locale::ALL {
            let localized = HwViewContext {
                locale,
                ..Default::default()
            };
            let title = view.title(&localized);
            assert!(title.contains(localized.tr(StringKey::Tuning)));
            assert!(title.contains(localized.tr(StringKey::Fans)));
        }

        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 996, 800));
        let root = store.get(ROOT_UIA_ID).expect("merged root");
        assert_eq!(root.automation_id, "Tuning.Window");
        assert_eq!(root.name, view.title(&ctx));
        let close = store.get(ROOT_UIA_ID + 90).expect("single close");
        assert_eq!(close.automation_id, "Tuning.Window.BtnClose");
        assert!(store.get(1291).is_none());
        let combo = store.get(SHARED_MODE_UIA_ID).expect("shared mode selector");
        assert_eq!(combo.automation_id, "Tuning.ComboModeSelect");
        assert!(store.get(1202).is_none());
    }

    #[test]
    fn gear_popup_changes_method_without_resizing_or_clicking_through() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.set_motion_allowed(false);
        let b = workspace_bounds(&view, &ctx);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        let origin = PxRect::new(0, 0, b.width as i32, b.height as i32);
        view.register_uia(&mut store, &ctx, origin);
        let rect = |s: &UiaTreeStore, id| {
            let r = s.get(id).unwrap().bounds_screen_px;
            DipRect::new(
                r.left as f32,
                r.top as f32,
                r.width() as f32,
                r.height() as f32,
            )
        };
        let gear = rect(&store, 1220);
        let sensors = rect(&store, 1210);
        assert!((gear.x - sensors.right() - 8.0).abs() <= 1.0);
        assert!((gear.center_y() - sensors.center_y()).abs() <= 1.0);
        assert!((gear.height - sensors.height).abs() <= 1.0);
        assert!((gear.width - sensors.height).abs() <= 1.0);
        assert_eq!(view.fans.left_height(), 92.0);
        // Curve points show a pointer cursor only when editable (Custom mode).
        let canvas = view.fans.active_canvas();
        let pt_info = canvas
            .points
            .iter()
            .find(|p| canvas.is_plottable(p))
            .copied()
            .expect("plottable point");
        let handle_pt = {
            let plot = canvas.plot_rect(view.fans.graph_rect(b));
            canvas.handle_position(plot, &pt_info)
        };
        assert_eq!(view.cursor_hint(handle_pt, b, &ctx), None);
        view.fans.fan_mode = preysense_contracts::FanControlMode::Custom;
        assert_eq!(
            view.cursor_hint(handle_pt, b, &ctx),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        view.fans.fan_mode = preysense_contracts::FanControlMode::Auto;
        let old = view.measure_height_dip(&ctx);
        click(&mut view, b, gear);
        assert!(view.fans.settings_expanded);
        assert_eq!(view.measure_height_dip(&ctx), old);
        view.register_uia(&mut store, &ctx, origin);
        let firmware = rect(&store, 1226);
        click(&mut view, b, firmware);
        assert_eq!(
            view.fans.fan_method,
            preysense_contracts::FanControlMethod::NativeEc
        );
        assert_eq!(view.drain_actions().len(), 1);
        assert!(view.handle_key_down(0x1b, &ctx));
        assert!(!view.fans.settings_expanded);
        click(&mut view, b, gear);
        let save = view
            .tuning
            .footer_surface(&ctx)
            .action_rects(view.layout(b).footer)[2];
        let pt = DipPoint::new(save.center_x(), save.center_y());
        assert!(view.handle_pointer_down(pt, MouseButton::Left, b, &ctx));
        view.handle_pointer_up(pt, MouseButton::Left, b, &ctx);
        assert!(!view.fans.settings_expanded);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn compact_models_have_no_graph_and_only_reveal_sliders_in_custom() {
        use preysense_contracts::FanControlMode;
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.fans.apply_hardware_capabilities(None, false);
        assert_eq!(view.spec().width_dip, 540);
        let b = workspace_bounds(&view, &ctx);
        assert!(view.layout(b).fans_pane.is_empty());
        let compact = view.measure_height_dip(&ctx);
        for mode in [
            FanControlMode::Auto,
            FanControlMode::Custom,
            FanControlMode::Max,
        ] {
            view.fans.fan_mode = mode;
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 820));
            let custom = mode == FanControlMode::Custom;
            assert_eq!(view.measure_height_dip(&ctx) > compact, custom);
            assert_eq!(store.get(1212).is_some(), custom);
            assert_eq!(store.get(1213).is_some(), custom);
            assert!(store.get(1210).is_none());
            assert!(store.get(1220).is_none());
        }
    }

    #[test]
    fn compact_models_with_coolboost_show_inline_switch_without_header_gear() {
        use preysense_contracts::FanControlMode;
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.fans.apply_hardware_capabilities(None, false);
        let base_h = view.fans.left_height();
        view.fans.apply_hardware_capabilities(None, true);
        assert!((view.fans.left_height() - (base_h + 38.0)).abs() <= 0.1);
        let b = workspace_bounds(&view, &ctx);
        let rect = |s: &UiaTreeStore, id| {
            let r = s.get(id).unwrap().bounds_screen_px;
            DipRect::new(
                r.left as f32,
                r.top as f32,
                r.width() as f32,
                r.height() as f32,
            )
        };
        for mode in [
            FanControlMode::Auto,
            FanControlMode::Max,
            FanControlMode::Custom,
        ] {
            view.fans.fan_mode = mode;
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 900));
            assert!(store.get(1220).is_none(), "no header gear for CoolBoost-only");
            let sw = rect(&store, 1227);
            assert!(sw.width > 0.0 && sw.height > 0.0);
            if mode == FanControlMode::Custom {
                let cpu = rect(&store, 1212);
                assert!(cpu.y > sw.bottom());
            }
        }
        view.fans.fan_mode = FanControlMode::Auto;
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 900));
        let sw = rect(&store, 1227);
        click(&mut view, b, sw);
        assert!(view.fans.coolboost_enabled);
        assert_eq!(view.drain_actions(), [HwViewAction::SetCoolBoost(true)]);
    }

    #[test]
    fn shared_footer_targets_both_panes_once_for_the_same_mode() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.sync_shared_mode(PowerMode::Performance);
        let bounds = workspace_bounds(&view, &ctx);
        let rects = view
            .tuning
            .footer_surface(&ctx)
            .action_rects(view.layout(bounds).footer);
        click(&mut view, bounds, rects[2]);
        assert!(matches!(
            view.drain_actions().as_slice(),
            [
                HwViewAction::SaveTuningProfile {
                    mode: PowerMode::Performance,
                    ..
                },
                HwViewAction::SaveFanProfile {
                    mode: PowerMode::Performance,
                    ..
                }
            ]
        ));
        click(&mut view, bounds, rects[0]);
        assert_eq!(
            view.drain_actions(),
            [
                HwViewAction::ResetTuningProfile(PowerMode::Performance),
                HwViewAction::ResetFanProfile(PowerMode::Performance)
            ]
        );
    }

    #[test]
    fn filtered_selector_maps_visible_rows_to_firmware_modes() {
        let mut view = TuningWorkspace::new();
        view.set_available_modes(vec![PowerMode::Quiet, PowerMode::Balanced]);
        view.sync_shared_mode(PowerMode::Balanced);
        assert_eq!(view.mode_dropdown.selected_index, 1);
        view.select_shared_mode_index(0);
        view.select_shared_mode_index(2);
        assert_eq!(view.selected_mode(), PowerMode::Quiet);
        assert_eq!(view.drain_actions(), [HwViewAction::SelectPerformanceMode(PowerMode::Quiet)]);
    }

    #[test]
    fn shared_selector_updates_both_panes_and_emits_one_mode_write() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        let bounds = workspace_bounds(&view, &ctx);
        let layout = view.layout(bounds);
        let combo = view.mode_dropdown.combo_rect(layout.selector_row);
        click(&mut view, bounds, combo);
        assert!(view.mode_dropdown.popup_open);
        let combo = view.mode_dropdown.combo_rect(layout.selector_row);
        let first_item = DipRect::new(combo.x, combo.bottom() + 8.0, combo.width, 30.0);
        click(&mut view, bounds, first_item);
        assert_eq!(view.tuning.selected_mode, view.fans.selected_mode);
        assert_eq!(view.selected_mode(), PowerMode::Eco);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SelectPerformanceMode(PowerMode::Eco)]
        );
    }

    #[test]
    fn pane_pointer_capture_and_wheel_stay_on_the_originating_side() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.fans.select_fan_mode(FanControlMode::Custom);
        view.drain_actions();
        let bounds = workspace_bounds(&view, &ctx);
        let layout = view.layout(bounds);
        let fan_pt = DipPoint::new(layout.fans_pane.x + 94.0, layout.fans_pane.y + 28.0);
        assert!(view.handle_pointer_down(fan_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.capture, Some(WorkspacePane::Fans));
        assert!(view.handle_pointer_up(fan_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.capture.is_none());

        let _ = view.handle_mouse_wheel(fan_pt, -3.0, bounds, &ctx);
        let _ = view.handle_mouse_wheel(
            DipPoint::new(layout.tuning_pane.center_x(), layout.tuning_pane.y + 24.0),
            -3.0,
            bounds,
            &ctx,
        );
        assert!(view.handle_key_down(0x1b, &ctx));
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::CloseWindow(WindowSurfaceId::ModeSettings)]
        );
    }

    #[test]
    fn narrow_work_area_keeps_both_panes_visible_and_clamps_height() {
        let ctx = HwViewContext {
            work_area: PxRect::new(0, 0, 800, 600),
            ..Default::default()
        };
        let view = TuningWorkspace::new();
        let height = view.measure_height_dip(&ctx);
        assert!(height <= ctx.max_work_height_dip());
        let bounds = DipRect::new(0.0, 0.0, 760.0, height);
        let layout = view.layout(bounds);
        assert!(layout.tuning_pane.width > 0.0);
        assert!(layout.fans_pane.width > 0.0);
        assert!(layout.fans_pane.right() <= bounds.right() + 0.01);
    }
}
