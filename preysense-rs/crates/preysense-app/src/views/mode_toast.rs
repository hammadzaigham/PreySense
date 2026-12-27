//! `ModeToast.Window` non-activating compact toast matching `ModeToastWindow.xaml`
//! and `DESIGN.md`:
//! - `SW_SHOWNOACTIVATE` (`activates_on_show = false`), `Topmost = true`, `ShowInTaskbar = false`.
//! - `MinWidth = 160`, `MaxWidth = 220`, `Height = 40`, pill radius 20.
//! - Demand-driven auto-dismiss deadline (zero idle loop/polling).

use std::time::{Duration, Instant};

use preysense_ui::controls::ThemedIcon;
use preysense_ui::dpi::{DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::TypographyTokens;

use crate::mode_toast_state::{MODE_TOAST_DURATION_MS, ModeToastState};
use crate::window_specs::WindowSurfaceId;

use super::common::{ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame};

#[derive(Debug)]
pub struct ModeToastView {
    pub state: ModeToastState,
    dismiss_deadline: Option<Instant>,
    boot_instant: Instant,
}

impl Default for ModeToastView {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeToastView {
    pub const MIN_WIDTH_DIP: f32 = 160.0;
    pub const MAX_WIDTH_DIP: f32 = 220.0;
    pub const HEIGHT_DIP: f32 = 40.0;

    pub fn new() -> Self {
        Self {
            state: ModeToastState::new(),
            dismiss_deadline: None,
            boot_instant: Instant::now(),
        }
    }

    pub fn show_mode(&mut self, label: impl Into<String>, icon_key: &'static str, now: Instant) {
        let now_ms = now.saturating_duration_since(self.boot_instant).as_millis() as u64;
        self.state.show(label, icon_key, now_ms);
        self.dismiss_deadline = Some(now + Duration::from_millis(MODE_TOAST_DURATION_MS));
    }

    pub fn hide(&mut self) {
        self.state.hide();
        self.dismiss_deadline = None;
    }

    pub fn computed_width_dip(&self) -> f32 {
        let char_w = 7.6_f32;
        let text_w = self.state.label.chars().count() as f32 * char_w;
        // 12 pad + 18 icon + 9 gap + text + 12 pad
        (51.0 + text_w).clamp(Self::MIN_WIDTH_DIP, Self::MAX_WIDTH_DIP)
    }
}

impl NativeView for ModeToastView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::ModeToast
    }

    fn title(&self, _ctx: &ViewContext) -> String {
        self.state.label.clone()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let size = ctx.clamp_content_size(
            self.computed_width_dip(),
            Self::HEIGHT_DIP,
            max_work_height_dip,
        );
        let mut frame = ViewFrame::empty(
            DipSize::new(
                size.width.clamp(Self::MIN_WIDTH_DIP, Self::MAX_WIDTH_DIP),
                Self::HEIGHT_DIP,
            ),
            &self.state.label,
        );
        frame.controls.push(ControlRecord::text(
            10,
            "ModeToast.Label",
            &self.state.label,
            DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height),
            Some(self.state.label.clone()),
        ));
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let pill = DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height);
        canvas.fill_rounded_rect(pill, 20.0, ctx.theme.toast_surface)?;
        let icon_key = if self.state.icon_key.is_empty() {
            "Lucide.Gauge"
        } else {
            self.state.icon_key
        };
        let label_w = (pill.width - 51.0).max(20.0).min(pill.width - 36.0);
        let group_w = 18.0 + 9.0 + label_w;
        let sx = pill.center_x() - group_w * 0.5;
        ThemedIcon::stroke(icon_key).draw(
            canvas,
            DipRect::new(sx, pill.center_y() - 9.0, 18.0, 18.0),
            ctx.theme.icon_foreground,
        )?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            &self.state.label,
            DipRect::new(sx + 27.0, pill.y, label_w, pill.height),
            &fmt,
            ctx.theme.text_primary,
            None,
        )
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let Some(deadline) = self.dismiss_deadline else {
            return Vec::new();
        };
        if now >= deadline {
            self.hide();
            return vec![ViewAction::ToastDismissed];
        }
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.dismiss_deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn mode_toast_is_non_activating_clamped_and_uses_demand_driven_deadline() {
        let ctx = ViewContext::new(
            WindowSurfaceId::ModeToast,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert!(!ctx.spec.activates_on_show);
        assert!(!ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.min_width_dip, Some(160));
        assert_eq!(ctx.spec.max_width_dip, Some(220));
        assert_eq!(ctx.spec.height_dip, Some(40));

        let mut view = ModeToastView::new();
        assert!(view.next_deadline().is_none());

        let t0 = Instant::now();
        view.show_mode("Turbo", "Lucide.Zap", t0);
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.window_size.width >= 160.0 && frame.window_size.width <= 220.0);
        assert_eq!(frame.window_size.height, 40.0);
        assert!(view.next_deadline().is_some());

        assert!(
            view.poll_pending(t0 + Duration::from_millis(500))
                .is_empty()
        );
        assert_eq!(
            view.poll_pending(t0 + Duration::from_millis(MODE_TOAST_DURATION_MS)),
            vec![ViewAction::ToastDismissed]
        );
        assert!(!view.state.visible);
        assert!(view.next_deadline().is_none());
    }
}
