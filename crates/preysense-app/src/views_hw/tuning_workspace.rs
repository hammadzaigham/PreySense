//! Merged `Tuning.Window` workspace: Tuning on the left, Fans on the right,
//! one shared performance-mode selector, and a single title-bar close button.

use std::time::{Duration, Instant};

use preysense_contracts::PowerMode;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    InteractionState, SettingDropdownRow, WindowFooterSurface, WindowTitleBar,
};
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
    draw_title_bar_settings_gear, finish_uia_root, power_mode_label, power_mode_to_index,
    push_close_button_uia, push_uia_node, standard_content_rect, title_bar_settings_gear_rect,
};
use super::fan_curve::FanCurveView;
use super::mode_settings::{DropdownPopup, ModeSettingsView};

const NODE_MODE_POPUP: u64 = 0x3300;
const NODE_MODE_COMBO: u64 = 0x3301;
const NODE_SAVE_CHECK: u64 = 0x3302;
const NODE_FOOTER_BASE: u64 = 0x3310;
pub(super) const ROOT_UIA_ID: u64 = 1001;
const SHARED_MODE_UIA_ID: u64 = 1002;
// Distinct from ModeSettingsView's embedded node IDs (1003..1029) so UIA never
// overwrites EnableWindowsPowerMode or inserts duplicate siblings that loop clients.
const SETTINGS_BTN_UIA_ID: u64 = 1050;
const SELECTOR_CARD_HEIGHT: f32 = 54.0;
const MAX_TUNING_PANE_WIDTH: f32 = 464.0;
const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT
    + 8.0
    + SELECTOR_CARD_HEIGHT
    + SpacingTokens::MAIN_SECTION_MARGIN;

use super::common::title_bar_rect;

fn settings_gear_hit_rect(bar: DipRect) -> DipRect {
    title_bar_settings_gear_rect(bar)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspacePane {
    Tuning,
    Fans,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceHit {
    Settings,
    Mode,
    Item(usize),
    Footer(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveFeedback {
    Idle,
    Queued,
    Writing(u64),
    SavedUntil(Instant),
    // A failed disk write can recover on the store's automatic retry.
    Failed(Option<u64>),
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
    save_feedback: SaveFeedback,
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
            save_feedback: SaveFeedback::Idle,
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
            if !self.available_modes.contains(&self.selected_mode())
                && let Some(&first) = self.available_modes.first()
            {
                self.sync_shared_mode(first);
            }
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
        if self.tuning.selected_mode != mode {
            self.clear_save_feedback();
            self.tuning.unsaved_draft = false;
        }
        if self.fans.selected_mode != mode {
            self.fans.unsaved_custom_draft = false;
        }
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
            (bounds.width * 0.44).clamp(360.0, MAX_TUNING_PANE_WIDTH)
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

    pub(crate) fn save_workspace(&mut self) {
        self.clear_save_feedback();
        if !self.fans.queue_save() {
            self.save_feedback = SaveFeedback::Failed(None);
            return;
        }
        self.tuning.click_save();
        self.save_feedback = SaveFeedback::Queued;
    }

    fn clear_save_feedback(&mut self) {
        self.motion.cancel_node(NODE_SAVE_CHECK);
        self.save_feedback = SaveFeedback::Idle;
    }

    pub(crate) fn accept_save(&mut self, mode: PowerMode, revision: u64) {
        if self.selected_mode() == mode && self.save_feedback == SaveFeedback::Queued {
            self.save_feedback = SaveFeedback::Writing(revision);
        }
    }

    pub(crate) fn reject_save(&mut self, mode: PowerMode) {
        if self.selected_mode() == mode && self.save_feedback == SaveFeedback::Queued {
            self.save_feedback = SaveFeedback::Failed(None);
        }
    }

    pub(crate) fn update_save_feedback(
        &mut self,
        persisted_revision: impl FnOnce() -> u64,
        write_failed: bool,
        now: Instant,
    ) -> bool {
        let (SaveFeedback::Writing(target) | SaveFeedback::Failed(Some(target))) =
            self.save_feedback
        else {
            return false;
        };
        let previous = self.save_feedback;
        if self.tuning.unsaved_draft || self.fans.unsaved_custom_draft {
            self.clear_save_feedback();
        } else if persisted_revision() >= target {
            self.save_feedback = SaveFeedback::SavedUntil(now + Duration::from_millis(1800));
            self.motion
                .trigger_content_reveal(NODE_SAVE_CHECK, true, now);
        } else if write_failed {
            self.save_feedback = SaveFeedback::Failed(Some(target));
        }
        previous != self.save_feedback
    }

    pub(crate) fn footer_surface(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut footer = self.tuning.footer_surface(ctx);
        let save = &mut footer.buttons[1];
        let (label, icon) = match self.save_feedback {
            SaveFeedback::Failed(_) => (StringKey::Tuning_Save_Failed, "Lucide.TriangleAlert"),
            _ if self.tuning.unsaved_draft || self.fans.unsaved_custom_draft => {
                (StringKey::Save, "Lucide.Save")
            }
            SaveFeedback::Queued | SaveFeedback::Writing(_) => {
                (StringKey::Tuning_Saving, "Lucide.Save")
            }
            SaveFeedback::SavedUntil(_) => {
                save.icon_reveal = self.motion.reveal_progress(NODE_SAVE_CHECK, true);
                (StringKey::Tuning_Saved, "Lucide.Check")
            }
            SaveFeedback::Idle => (StringKey::Save, "Lucide.Save"),
        };
        save.icon_key = Some(icon);
        save.label = ctx.tr(label).to_owned();
        footer
    }

    fn save_from_curve(&mut self, ctx: &HwViewContext) -> bool {
        if self.focused != WorkspacePane::Fans
            || !self.fans.curve_has_focus()
            || self.capture.is_some()
            || self.pressed.is_some()
            || self.mode_dropdown.popup_open
            || self.tuning.has_dropdown()
            || !ctx.can_write_hardware
            || !self.tuning.hardware_tuning_enabled
        {
            return false;
        }
        self.save_workspace();
        self.collect_child_actions();
        true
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
        ctx.tr(StringKey::Tuning).to_string()
    }

    fn hit_test_title_bar_control(&self, pt: DipPoint, bounds: DipRect) -> bool {
        settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt)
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

        let gear_hit = settings_gear_hit_rect(title_bar_rect(bounds));
        push_uia_node(
            store,
            ROOT_UIA_ID,
            &mut children,
            SETTINGS_BTN_UIA_ID,
            "Tuning.BtnSettings",
            ctx.tr(StringKey::Tuning_Settings),
            UiaControlKind::Button,
            dip_rect_to_screen_px(gear_hit, origin_px, ctx.dpi),
            true,
            None,
            None,
            None,
            None,
        );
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
        if self.mode_dropdown.popup_open {
            let popup = self.popup(&layout, bounds);
            let inner = popup.inner_rect();
            for (i, &mode) in self.available_modes.iter().enumerate() {
                if let Some(clipped) = popup.row_rect(i).intersect(inner) {
                    push_uia_node(
                        store,
                        ROOT_UIA_ID,
                        &mut children,
                        1060 + i as u64,
                        &format!("Tuning.ComboModeSelect.Item.{i}"),
                        power_mode_label(mode, ctx),
                        UiaControlKind::Button,
                        dip_rect_to_screen_px(clipped, origin_px, ctx.dpi),
                        true,
                        None,
                        None,
                        None,
                        None,
                    );
                }
            }
        }
        let footer = self.footer_surface(ctx);
        let rects = footer.action_rects(layout.footer);
        for (index, button) in footer.buttons.iter().enumerate() {
            push_uia_node(
                store,
                ROOT_UIA_ID,
                &mut children,
                1020 + index as u64,
                &button.automation_id,
                &button.label,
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

    fn handle_uia_range_value(&mut self, id: &str, value: f64, ctx: &HwViewContext) -> bool {
        self.tuning.handle_uia_range_value(id, value, ctx)
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let bar = title_bar_rect(bounds);
        draw_localized_title_bar(&self.title_bar, canvas, bar, theme, loc, &self.title(ctx))?;
        let _ = draw_title_bar_settings_gear(
            canvas,
            bar,
            self.hover == Some(WorkspaceHit::Settings),
            self.pressed == Some(WorkspaceHit::Settings),
            theme,
        )?;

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
        let mut footer = self.footer_surface(ctx);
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
                    SpacingTokens::TITLE_BAR_HEIGHT,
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
                    SpacingTokens::TITLE_BAR_HEIGHT,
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
        if settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt)
            || (ctx.can_write_hardware
                && !self.mode_dropdown.state.disabled
                && self
                    .mode_dropdown
                    .combo_rect(layout.selector_row)
                    .contains(pt))
            || self.footer_hit(&layout, pt, ctx).is_some()
        {
            return Some(preysense_ui::window::CursorKind::Hand);
        }
        if self.mode_dropdown.popup_open {
            return self
                .popup(&layout, bounds)
                .hit(pt)
                .map(|_| preysense_ui::window::CursorKind::Hand);
        }
        if self.capture == Some(WorkspacePane::Tuning) {
            return self.tuning.cursor_hint(pt, layout.tuning_pane, ctx);
        }
        if self.capture == Some(WorkspacePane::Fans) {
            return self.fans.cursor_hint(pt, layout.fans_pane, ctx);
        }
        if let Some(slots) = self.fans.slots.get()
            && slots.contains(pt)
            && let Some(c) = self.fans.cursor_hint(pt, bounds, ctx)
        {
            return Some(c);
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
        let selector_hit = settings_gear_hit_rect(title_bar_rect(bounds))
            .contains(pt)
            .then_some(WorkspaceHit::Settings)
            .or_else(|| {
                self.mode_dropdown
                    .combo_rect(layout.selector_row)
                    .contains(pt)
                    .then_some(WorkspaceHit::Mode)
            })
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
            && settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt)
        {
            self.pressed = Some(WorkspaceHit::Settings);
            self.hover = Some(WorkspaceHit::Settings);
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
                WorkspaceHit::Settings
                    if settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt) =>
                {
                    self.pending_actions
                        .push(HwViewAction::OpenWindow(WindowSurfaceId::TuningSettings));
                }
                WorkspaceHit::Footer(index) if self.footer_hit(&layout, pt, ctx) == Some(hit) => {
                    match index {
                        0 => {
                            self.clear_save_feedback();
                            self.tuning.click_reset();
                            self.fans.click_reset();
                        }
                        1 => self.save_workspace(),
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
            return false;
        }
        if vk == 0x53 && super::common::is_ctrl_held() && !super::common::is_shift_held() {
            return self.save_from_curve(ctx);
        }
        let handled = match self.focused {
            WorkspacePane::Tuning => self.tuning.handle_key_down(vk, ctx),
            WorkspacePane::Fans => self.fans.handle_key_down(vk, ctx),
        };
        self.collect_child_actions();
        handled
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
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
        self.tuning.set_motion_allowed(allowed);
        self.fans.set_motion_allowed(allowed);
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let expired = matches!(self.save_feedback, SaveFeedback::SavedUntil(end) if now >= end);
        if expired {
            self.clear_save_feedback();
        }
        let workspace = !self.motion.tick(now).is_empty() || expired;
        if !self.mode_dropdown.popup_open
            && self.motion.popup_progress(NODE_MODE_POPUP, false) <= 0.001
        {
            self.last_mode_popup = None;
        }
        workspace | self.tuning.poll_motion(now) | self.fans.poll_motion(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            match self.save_feedback {
                SaveFeedback::SavedUntil(end) => Some(end),
                _ => None,
            },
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
        self.clear_save_feedback();
        self.motion.clear_all();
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
        assert_eq!(view.spec().width_dip, 1056);
        let bounds = workspace_bounds(&view, &ctx);
        let layout = view.layout(bounds);
        assert_eq!(layout.tuning_pane.width, 464.0);
        assert_eq!(layout.fans_pane.width, 592.0);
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
            assert_eq!(title, localized.tr(StringKey::Tuning));
            assert!(!title.contains("PreySense"));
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
        assert_eq!(
            store.get(1003).map(|n| n.automation_id.as_str()),
            Some("EnableWindowsPowerMode")
        );
        assert_eq!(
            store.get(SETTINGS_BTN_UIA_ID).map(|n| n.automation_id.as_str()),
            Some("Tuning.BtnSettings")
        );
        store.validate_integrity().expect("valid UIA tree");
    }

    #[test]
    fn embedded_fan_pane_omits_inline_gear_and_cursor_only_shows_in_custom() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.set_motion_allowed(false);
        let b = workspace_bounds(&view, &ctx);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        let origin = PxRect::new(0, 0, b.width as i32, b.height as i32);
        view.register_uia(&mut store, &ctx, origin);
        assert!(store.get(1220).is_none());
        assert!(store.get(SETTINGS_BTN_UIA_ID).is_some());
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
    fn title_bar_settings_button_opens_tuning_settings_window() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.fans.apply_hardware_capabilities(None, true);
        let b = workspace_bounds(&view, &ctx);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, b.width as i32, b.height as i32));
        let gear = store.get(SETTINGS_BTN_UIA_ID).expect("title bar settings button");
        let r = gear.bounds_screen_px;
        let gear_rect = DipRect::new(
            r.left as f32,
            r.top as f32,
            r.width() as f32,
            r.height() as f32,
        );
        assert!(view.hit_test_title_bar_control(
            DipPoint::new(gear_rect.center_x(), gear_rect.center_y()),
            b
        ));
        click(&mut view, b, gear_rect);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::OpenWindow(WindowSurfaceId::TuningSettings)]
        );
        // Compact workspace height does not grow when CoolBoost is supported since it lives in TuningSettings.
        let base_h = view.fans.left_height();
        view.fans.apply_hardware_capabilities(None, false);
        assert!((view.fans.left_height() - base_h).abs() <= 0.1);
    }

    #[test]
    fn settings_button_still_opens_after_boost_popup_and_toggles() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.tuning.windows_power_mode_supported = true;
        view.tuning.cpu_boost_supported = true;
        view.tuning.cpu_limits_supported = true;
        view.tuning.gpu_limits_supported = true;
        let mut store = UiaTreeStore::new(Default::default(), 1);
        let click_id = |v: &mut TuningWorkspace, s: &mut UiaTreeStore, id: u64| {
            v.poll_motion(Instant::now() + std::time::Duration::from_secs(1));
            let b = workspace_bounds(v, &ctx);
            s.clear();
            v.register_uia(s, &ctx, PxRect::new(0, 0, b.width as i32, b.height as i32));
            let node = s.get(id).unwrap();
            let r = node.bounds_screen_px;
            let rect = DipRect::new(r.left as f32, r.top as f32, r.width() as f32, r.height() as f32);
            let pt = DipPoint::new(rect.center_x(), rect.center_y());
            v.handle_pointer_move(pt, b, &ctx);
            assert!(v.handle_pointer_down(pt, MouseButton::Left, b, &ctx), "down {id}");
            let _ = v.handle_pointer_up(pt, MouseButton::Left, b, &ctx);
        };
        // Full sequence matching Test-PreySenseFunctionalAudit.ps1.
        click_id(&mut view, &mut store, SHARED_MODE_UIA_ID);
        click_id(&mut view, &mut store, SHARED_MODE_UIA_ID);
        click_id(&mut view, &mut store, 1003);
        click_id(&mut view, &mut store, 1003);
        click_id(&mut view, &mut store, 1004);
        click_id(&mut view, &mut store, 1004);
        click_id(&mut view, &mut store, 1005);
        click_id(&mut view, &mut store, 1005);
        click_id(&mut view, &mut store, 1009);
        click_id(&mut view, &mut store, 1009);
        click_id(&mut view, &mut store, 1005);
        assert!(view.handle_uia_range_value("ModePl1Value", 66.0, &ctx));
        assert!(view.handle_uia_range_value("ModePl2Value", 141.0, &ctx));
        assert!(view.handle_uia_range_value("Tuning.SliderTau", 8.0, &ctx));
        click_id(&mut view, &mut store, 1005);
        click_id(&mut view, &mut store, 1009);
        assert!(view.handle_uia_range_value("Tuning.RowGpuPowerCap", 179.0, &ctx));
        click_id(&mut view, &mut store, 1009);
        click_id(&mut view, &mut store, 1004);
        click_id(&mut view, &mut store, 1023);
        assert!(view.tuning.has_dropdown());
        click_id(&mut view, &mut store, 1023);
        assert!(!view.tuning.has_dropdown());
        click_id(&mut view, &mut store, 1004);
        assert!(!view.tuning.apply_cpu_boost);
        let _ = view.drain_actions();
        click_id(&mut view, &mut store, SETTINGS_BTN_UIA_ID);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::OpenWindow(WindowSurfaceId::TuningSettings)]
        );
    }

    #[test]
    fn curve_save_shortcut_uses_the_shared_footer_and_respects_write_access() {
        let mut ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        view.fans.fan_mode = FanControlMode::Custom;
        let bounds = workspace_bounds(&view, &ctx);
        let layout = view.layout(bounds);
        assert!(!view.save_from_curve(&ctx));
        let point = DipPoint::new(layout.fans_pane.x + 94.0, layout.fans_pane.y + 28.0);
        assert!(view.handle_pointer_down(point, MouseButton::Left, bounds, &ctx));
        assert!(!view.save_from_curve(&ctx));
        assert!(view.handle_pointer_up(point, MouseButton::Left, bounds, &ctx));
        ctx.can_write_hardware = false;
        assert!(!view.save_from_curve(&ctx));
        ctx.can_write_hardware = true;
        assert!(view.save_from_curve(&ctx));
        let keyboard = view.drain_actions();
        assert_eq!(keyboard.len(), 2);
        let save = view.tuning.footer_surface(&ctx).action_rects(layout.footer)[1];
        click(&mut view, bounds, save);
        assert_eq!(view.drain_actions(), keyboard);
    }

    #[test]
    fn save_check_reveals_once_then_expires_and_respects_reduced_motion() {
        let ctx = HwViewContext::default();
        let now = Instant::now();
        let mut view = TuningWorkspace::new();
        for animate in [true, false] {
            view.set_motion_allowed(animate);
            view.save_workspace();
            view.accept_save(view.selected_mode(), 5);
            assert!(!view.update_save_feedback(|| 4, false, now));
            assert_eq!(view.footer_surface(&ctx).buttons[1].label, "Saving…");
            assert!(view.update_save_feedback(|| 5, false, now));
            let button = view.footer_surface(&ctx).buttons.remove(1);
            assert_eq!(button.icon_key, Some("Lucide.Check"));
            assert_eq!(button.icon_reveal < 1.0, animate);
            view.poll_motion(now + Duration::from_millis(300));
            assert_eq!(view.footer_surface(&ctx).buttons[1].icon_reveal, 1.0);
            assert!(view.next_deadline().is_some());
            assert!(view.poll_motion(now + Duration::from_secs(2)));
            assert_eq!(view.footer_surface(&ctx).buttons[1].label, "Save");
        }
    }

    #[test]
    fn edits_mode_changes_and_validation_errors_cannot_show_stale_success() {
        let ctx = HwViewContext::default();
        let mut view = TuningWorkspace::new();
        let mode = view.selected_mode();
        view.save_workspace();
        view.reject_save(mode);
        view.accept_save(mode, 1);
        assert!(!view.update_save_feedback(|| 2, false, Instant::now()));
        assert_eq!(
            view.footer_surface(&ctx).buttons[1].icon_key,
            Some("Lucide.TriangleAlert")
        );
        view.save_workspace();
        view.accept_save(mode, 3);
        view.fans.unsaved_custom_draft = true;
        view.update_save_feedback(|| 3, false, Instant::now());
        assert_eq!(view.save_feedback, SaveFeedback::Idle);
        view.save_workspace();
        view.accept_save(mode, 4);
        view.sync_shared_mode(PowerMode::Turbo);
        assert!(!view.update_save_feedback(|| 4, false, Instant::now()));
        assert_eq!(view.save_feedback, SaveFeedback::Idle);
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
        click(&mut view, bounds, rects[1]);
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
        assert!(!view.handle_key_down(0x1b, &ctx));
        assert!(view.drain_actions().is_empty());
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
