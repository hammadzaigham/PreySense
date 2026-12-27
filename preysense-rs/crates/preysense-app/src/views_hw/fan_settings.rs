//! `FanSettings.Window` — standalone Fan Settings dialog (width 460, `ShowInTaskbar = false`).

use super::mode_settings::switch_rect;
use preysense_i18n::StringKey;
use preysense_ui::controls::{RectangularSwitch, SettingSwitchRow, WindowTitleBar};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

/// View state for `FanSettings.Window`.
#[derive(Debug, Clone)]
pub struct FanSettingsView {
    pub title_bar: WindowTitleBar,
    pub supports_coolboost: bool,
    pub coolboost_enabled: bool,
    hovered: bool,
    pressed: bool,
    pending_actions: Vec<HwViewAction>,
}

impl Default for FanSettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl FanSettingsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::fans::SETTINGS_WINDOW);
        Self {
            title_bar,
            supports_coolboost: false,
            coolboost_enabled: false,
            hovered: false,
            pressed: false,
            pending_actions: Vec::new(),
        }
    }

    fn layout(bounds: DipRect) -> (DipRect, DipRect) {
        let pad = SpacingTokens::CARD_PADDING;
        let card = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
            2.0 * pad + 34.0,
        );
        (card, card.inset(preysense_ui::dpi::Thickness::uniform(pad)))
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        ctx.can_write_hardware
            && self.supports_coolboost
            && switch_rect(Self::layout(bounds).1).contains(pt)
    }

    pub fn set_coolboost(&mut self, enabled: bool) {
        if self.supports_coolboost {
            self.coolboost_enabled = enabled;
            self.pending_actions
                .push(HwViewAction::SetCoolBoost(enabled));
        }
    }
}

impl HwViewSurface for FanSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::FanSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Fan_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + SpacingTokens::CARD_PADDING * 2.0
            + 34.0;
        total.min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let hit = self.hit(pt, bounds, ctx);
        std::mem::replace(&mut self.hovered, hit) != hit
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
        self.pressed = self.hit(pt, bounds, ctx);
        self.pressed
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left || !std::mem::take(&mut self.pressed) {
            return false;
        }
        if self.hit(pt, bounds, ctx) {
            self.set_coolboost(!self.coolboost_enabled);
        }
        true
    }

    fn handle_key_down(&mut self, vk: u16, _: &HwViewContext) -> bool {
        if vk != 0x1b {
            return false;
        }
        self.pending_actions
            .push(HwViewAction::CloseWindow(self.surface_id()));
        true
    }

    fn on_hidden(&mut self) {
        self.hovered = false;
        self.pressed = false;
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1301;
        let mut children = Vec::new();
        if self.supports_coolboost {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1302,
                "FanSettings.CoolBoostSwitch",
                ctx.tr(StringKey::CoolBoost),
                UiaControlKind::CheckBox,
                origin_px,
                true,
                None,
                Some(self.coolboost_enabled),
                None,
                None,
            );
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::fans::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::fans::SETTINGS_WINDOW,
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
            ctx.tr(StringKey::Fan_Settings),
        )?;
        let (card, row) = Self::layout(bounds);
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        if self.supports_coolboost {
            let sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CoolBoost).to_string(),
                icon_key: Some("Lucide.Fan"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.coolboost_enabled,
                    on_text: None,
                    off_text: None,
                    state: preysense_ui::controls::InteractionState {
                        hovered: self.hovered,
                        pressed: self.pressed,
                        disabled: !ctx.can_write_hardware,
                        ..Default::default()
                    },
                    automation_id: "FanSettings.CoolBoostSwitch".to_string(),
                },
            };
            sw.draw(canvas, row, theme, loc)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_requires_supported_press_and_release_inside_track() {
        let mut view = FanSettingsView::new();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 460.0, view.measure_height_dip(&ctx));
        let switch = switch_rect(FanSettingsView::layout(bounds).1);
        let pt = DipPoint::new(switch.center_x(), switch.center_y());
        assert!(!view.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx));
        view.supports_coolboost = true;
        assert!(view.handle_pointer_move(pt, bounds, &ctx));
        assert!(view.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx));
        view.handle_pointer_up(DipPoint::new(0.0, 0.0), MouseButton::Left, bounds, &ctx);
        assert!(view.drain_actions().is_empty());
        view.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx);
        view.handle_pointer_up(pt, MouseButton::Left, bounds, &ctx);
        assert_eq!(view.drain_actions(), [HwViewAction::SetCoolBoost(true)]);
    }

    #[test]
    fn fan_settings_spec_and_capability_gate() {
        let mut view = FanSettingsView::new();
        assert_eq!(view.spec().width_dip, 460);
        assert!(!view.spec().show_in_taskbar);
        view.set_coolboost(true);
        assert!(view.drain_actions().is_empty());

        view.supports_coolboost = true;
        view.set_coolboost(true);
        assert_eq!(view.drain_actions(), vec![HwViewAction::SetCoolBoost(true)]);
    }
}
