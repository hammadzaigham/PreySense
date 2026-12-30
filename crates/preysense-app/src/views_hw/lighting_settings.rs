//! `LightingSettings.Window` — Power Mode colors & backlight idle timeout
//! (width 500, `ShowInTaskbar = false`, child dialog, no footer Close button).

use std::time::Instant;

use preysense_contracts::PowerMode;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, ColorSwatch, ColorSwatchPicker, ColorWheel, InteractionState,
    RectangularSwitch, SettingSliderRow, SettingSwitchRow, TextBox, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice,
    draw_localized_title_bar, draw_separator, finish_uia_root, power_mode_from_index,
    power_mode_label, push_close_button_uia, push_uia_node, standard_content_rect,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsDrag {
    ColorWheel,
    TimeoutSlider,
    HexInput,
}

#[derive(Debug, Clone)]
struct LightingSettingsLayout {
    swatches_rect: DipRect,
    wheel_rect: DipRect,
    color_label_rect: DipRect,
    swatch_rect: DipRect,
    hex_rect: DipRect,
    reset_rect: DipRect,
    timeout_header: DipRect,
    timeout_track: DipRect,
    sep_y: f32,
    fn_sep_y: f32,
    fn_header_rect: DipRect,
    fn_rows: Vec<(LightingTargetDevice, DipRect)>,
}

fn fn_link_section_height(device_count: usize) -> f32 {
    if device_count == 0 {
        0.0
    } else {
        12.0 + 22.0 + 6.0 + device_count as f32 * 30.0 + device_count.saturating_sub(1) as f32 * 6.0
    }
}

fn body_content_height(show_timeout: bool, device_count: usize) -> f32 {
    let mut h = 310.0 + SpacingTokens::CARD_PADDING;
    if show_timeout {
        h += 72.0;
    }
    h + fn_link_section_height(device_count)
}

fn fn_link_device_label(device: LightingTargetDevice, ctx: &HwViewContext) -> &'static str {
    match device {
        LightingTargetDevice::Keyboard => ctx.tr(StringKey::Lighting),
        LightingTargetDevice::TurboKey => ctx.tr(StringKey::Turbo_Key),
        LightingTargetDevice::CoverLogo => ctx.tr(StringKey::Cover_Logo),
        LightingTargetDevice::LightBar => ctx.tr(StringKey::Dynamic_Bar),
    }
}

fn fn_link_automation_id(device: LightingTargetDevice) -> &'static str {
    match device {
        LightingTargetDevice::Keyboard => "Lighting.FnLink.Keyboard",
        LightingTargetDevice::TurboKey => "Lighting.FnLink.TurboKey",
        LightingTargetDevice::CoverLogo => "Lighting.FnLink.CoverLogo",
        LightingTargetDevice::LightBar => "Lighting.FnLink.LightBar",
    }
}

fn compute_layout(
    bounds: DipRect,
    show_timeout: bool,
    fn_devices: &[(LightingTargetDevice, bool)],
    scroll_y: f32,
) -> (DipRect, EditorViewport, DipRect, LightingSettingsLayout) {
    let pad = SpacingTokens::CARD_PADDING;
    let bar = DipRect::new(
        bounds.x,
        bounds.y,
        bounds.width,
        SpacingTokens::TITLE_BAR_HEIGHT,
    );
    let content_h = body_content_height(show_timeout, fn_devices.len());
    let viewport = EditorViewport::with_footer_height(
        bounds,
        SpacingTokens::TITLE_BAR_HEIGHT,
        content_h + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
        scroll_y,
        0.0,
    );
    let card_h = content_h.max(
        (bounds.bottom() - bar.bottom() - SpacingTokens::WINDOW_CONTENT_MARGIN.vertical())
            .max(240.0),
    );
    let card = standard_content_rect(
        bounds,
        bar.bottom() + SpacingTokens::WINDOW_CONTENT_MARGIN.top - viewport.scroll.scroll_y,
        card_h,
    );
    let rw = card.width - pad * 2.0;
    let swatches_rect = DipRect::new(card.x + pad, card.y + pad, rw, 54.0);
    let wheel_rect = DipRect::new(card.center_x() - 70.0, card.y + pad + 64.0, 140.0, 140.0);
    let row_y = wheel_rect.bottom() + 10.0;
    let label_w = 56.0_f32;
    let sw_size = 22.0_f32;
    let hex_w = 88.0_f32;
    let gap = 8.0_f32;
    let group_w = label_w + gap + sw_size + gap + hex_w;
    let gx = card.center_x() - group_w * 0.5;
    let color_label_rect = DipRect::new(gx, row_y, label_w, 30.0);
    let swatch_rect = DipRect::new(
        color_label_rect.right() + gap,
        row_y + (30.0 - sw_size) * 0.5,
        sw_size,
        sw_size,
    );
    let hex_rect = DipRect::new(swatch_rect.right() + gap, row_y, hex_w, 30.0);
    let reset_rect = DipRect::new(
        card.center_x() - 90.0,
        wheel_rect.bottom() + 50.0,
        180.0,
        SpacingTokens::STANDARD_ACTION_HEIGHT,
    );
    let sep_y = wheel_rect.bottom() + 94.0;
    let timeout_header = DipRect::new(card.x + pad, sep_y + 10.0, rw, 22.0);
    let timeout_track = DipRect::new(card.x + pad, sep_y + 32.0, rw, 30.0);
    let fn_sep_y = if show_timeout {
        timeout_track.bottom() + 10.0
    } else {
        sep_y
    };
    let mut fy = fn_sep_y + 12.0;
    let fn_header_rect = DipRect::new(card.x + pad, fy, rw, 22.0);
    fy += 22.0 + if fn_devices.is_empty() { 0.0 } else { 6.0 };
    let mut fn_rows = Vec::with_capacity(fn_devices.len());
    for (idx, &(device, _)) in fn_devices.iter().enumerate() {
        if idx > 0 {
            fy += 6.0;
        }
        fn_rows.push((device, DipRect::new(card.x + pad, fy, rw, 30.0)));
        fy += 30.0;
    }
    (
        bar,
        viewport,
        card,
        LightingSettingsLayout {
            swatches_rect,
            wheel_rect,
            color_label_rect,
            swatch_rect,
            hex_rect,
            reset_rect,
            timeout_header,
            timeout_track,
            sep_y,
            fn_sep_y,
            fn_header_rect,
            fn_rows,
        },
    )
}

fn swatch_index_at(
    swatches_rect: DipRect,
    columns: usize,
    count: usize,
    pt: DipPoint,
) -> Option<usize> {
    if !swatches_rect.contains(pt) || count == 0 {
        return None;
    }
    let cols = columns.max(1);
    let cell_w = swatches_rect.width / cols as f32;
    let cell_h = 54.0_f32;
    let col = ((pt.x - swatches_rect.x) / cell_w).floor() as isize;
    let row = ((pt.y - swatches_rect.y) / cell_h).floor() as isize;
    if col < 0 || row < 0 || col as usize >= cols {
        return None;
    }
    let idx = row as usize * cols + col as usize;
    (idx < count).then_some(idx)
}

/// View state for `LightingSettings.Window`.
#[derive(Debug, Clone)]
pub struct LightingSettingsView {
    pub title_bar: WindowTitleBar,
    pub mode_colors: ColorSwatchPicker,
    pub color_wheel: ColorWheel,
    pub hex_input: TextBox,
    pub show_backlight_timeout: bool,
    pub timeout_slider: SettingSliderRow,
    pub fn_link_devices: Vec<(LightingTargetDevice, bool)>,
    hovered_fn_device: Option<LightingTargetDevice>,
    pressed_fn_device: Option<LightingTargetDevice>,
    active_drag: Option<SettingsDrag>,
    hovered_reset: bool,
    pressed_reset: bool,
    scroll_y: f32,
    motion: preysense_ui::motion::MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl Default for LightingSettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl LightingSettingsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::lighting::SETTINGS_WINDOW);

        // Canonical defaults recovered from PHN16S-71 EC firmware (`ModeKeyLighting.cs`).
        let swatches = vec![
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_hex(preysense_config::themes::MODE_COLOR_ECO)
                    .unwrap_or(Rgba::from_rgb(0x10, 0xFF, 0x10)),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_hex(preysense_config::themes::MODE_COLOR_QUIET)
                    .unwrap_or(Rgba::from_rgb(0xA0, 0xFF, 0x90)),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_hex(preysense_config::themes::MODE_COLOR_BALANCED)
                    .unwrap_or(Rgba::from_rgb(0x00, 0xAE, 0xC7)),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_hex(preysense_config::themes::MODE_COLOR_PERFORMANCE)
                    .unwrap_or(Rgba::from_rgb(0x2E, 0x09, 0xD0)),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_hex(preysense_config::themes::MODE_COLOR_TURBO)
                    .unwrap_or(Rgba::from_rgb(0xC7, 0x00, 0xFF)),
            },
        ];
        let mut hex_input = TextBox::new("#00AEC7");
        hex_input.set_text("#00AEC7");
        hex_input.text_align = TextAlign::Center;
        hex_input.automation_id = "Lighting.TextModeHexColor".to_string();

        let mut timeout_slider = SettingSliderRow::new("", 0.0, 120.0, 30.0);
        timeout_slider.small_change = 10.0;
        timeout_slider.large_change = 30.0;
        timeout_slider.drag_snap_step = 10.0;
        timeout_slider.step_increment = 10.0;
        timeout_slider.unit = "s".to_string();
        timeout_slider.automation_id = "Lighting.SliderKbdTimeout".to_string();

        let mut color_wheel = ColorWheel::default();
        let initial_color = swatches[2].color;
        color_wheel.selected = initial_color;
        color_wheel.draft = initial_color;
        let mut view = Self {
            title_bar,
            mode_colors: ColorSwatchPicker {
                columns: 5,
                swatches,
                selected_index: 2,
                states: vec![Default::default(); 5],
            },
            color_wheel,
            hex_input,
            show_backlight_timeout: true,
            timeout_slider,
            fn_link_devices: Vec::new(),
            hovered_fn_device: None,
            pressed_fn_device: None,
            active_drag: None,
            hovered_reset: false,
            pressed_reset: false,
            scroll_y: 0.0,
            motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        };
        view.sync_locale(&HwViewContext::default());
        view
    }

    pub fn select_mode_swatch(&mut self, index: usize) {
        if index >= self.mode_colors.swatches.len() {
            return;
        }
        self.mode_colors.selected_index = index;
        let color = self.mode_colors.swatches[index].color;
        self.color_wheel.selected = color;
        self.color_wheel.draft = color;
        self.hex_input.set_text(color.to_rgb_hex());
    }

    pub fn commit_hex_color(&mut self, hex: &str) -> bool {
        let Some(color) = Rgba::from_hex(hex) else {
            return false;
        };
        let idx = self.mode_colors.selected_index;
        if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
            swatch.color = color;
            self.color_wheel.selected = color;
            self.color_wheel.draft = color;
            self.hex_input.set_text(color.to_rgb_hex());
            let mode: PowerMode = power_mode_from_index(idx);
            self.pending_actions
                .push(HwViewAction::SaveLightingModeColor { mode, color });
            return true;
        }
        false
    }

    pub fn reset_mode_colors(&mut self) {
        self.pending_actions
            .push(HwViewAction::ResetLightingModeColors);
    }

    pub fn step_backlight_timeout(&mut self, delta: i32, now: Instant) -> Option<u16> {
        if !self.show_backlight_timeout {
            return None;
        }
        let next = self.timeout_slider.step_by(delta, now, true)?.round() as u16;
        self.pending_actions
            .push(HwViewAction::SetBacklightTimeoutSeconds(next));
        Some(next)
    }

    /// Populates discovered secondary devices for Fn brightness linking.
    /// Keyboard is excluded because it always responds to firmware Fn keys.
    pub fn set_fn_link_devices(&mut self, devices: Vec<(LightingTargetDevice, bool)>) {
        self.fn_link_devices = devices
            .into_iter()
            .filter(|(d, _)| *d != LightingTargetDevice::Keyboard)
            .collect();
    }

    pub fn toggle_fn_link_device(&mut self, device: LightingTargetDevice) -> Option<bool> {
        if let Some((_, follows)) = self.fn_link_devices.iter_mut().find(|(d, _)| *d == device) {
            *follows = !*follows;
            let next = *follows;
            self.pending_actions
                .push(HwViewAction::SetLightingZoneFollowsFn {
                    device,
                    follows: next,
                });
            return Some(next);
        }
        None
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        for (idx, swatch) in self.mode_colors.swatches.iter_mut().enumerate() {
            swatch.name = power_mode_label(power_mode_from_index(idx), ctx).to_string();
        }
        self.timeout_slider.title = ctx.tr(StringKey::Backlight_Timeout).to_string();
        self.timeout_slider.zero_value_text = Some(ctx.tr(StringKey::Off).to_string());
    }

    fn sync_fn_switch_motions(&mut self, ctx: &HwViewContext) {
        let now = Instant::now();
        for (idx, &(device, follows)) in self.fn_link_devices.iter().enumerate() {
            let sw = RectangularSwitch {
                checked: follows,
                on_text: None,
                off_text: None,
                state: InteractionState {
                    hovered: self.hovered_fn_device == Some(device),
                    pressed: self.pressed_fn_device == Some(device),
                    ..Default::default()
                },
                automation_id: String::new(),
            };
            sw.sync_motion(&mut self.motion, 0x4700 + idx as u64, &ctx.theme, now);
        }
    }
}

impl HwViewSurface for LightingSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::LightingSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Lighting_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let h = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + body_content_height(self.show_backlight_timeout, self.fn_link_devices.len());
        h.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn cancel_pointer(&mut self) {
        match self.active_drag.take() {
            Some(SettingsDrag::TimeoutSlider) => {
                self.timeout_slider.cancel_drag();
            }
            Some(SettingsDrag::ColorWheel) => {
                let color = self.color_wheel.selected;
                self.color_wheel.draft = color;
                let idx = self.mode_colors.selected_index;
                if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                    swatch.color = color;
                }
                self.hex_input.set_text(color.to_rgb_hex());
            }
            Some(SettingsDrag::HexInput) | None => {}
        }
        self.timeout_slider.state.pressed = false;
        self.timeout_slider.state.hovered = false;
        for state in &mut self.mode_colors.states {
            state.hovered = false;
        }
        self.hovered_reset = false;
        self.pressed_reset = false;
        self.hovered_fn_device = None;
        self.pressed_fn_device = None;
        self.hex_input.focused = false;
        self.color_wheel.dragging = false;
    }

    fn on_hidden(&mut self) {
        self.cancel_pointer();
        self.motion.clear_all();
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        if id != "Lighting.TextModeHexColor" {
            return false;
        }
        self.hex_input.focused = true;
        if let Some(hex) = value {
            self.hex_input.set_text(hex.to_owned());
        }
        true
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1601;
        let mut children = Vec::new();
        let bounds = ctx.client_bounds(origin_px);
        let (_, viewport, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        let screen = |rect: DipRect| {
            super::common::dip_rect_to_screen_px(
                rect.intersect(viewport.rect).unwrap_or(DipRect::ZERO),
                origin_px,
                ctx.dpi,
            )
        };
        push_uia_node(
            store,
            root_id,
            &mut children,
            1602,
            "Lighting.TextModeHexColor",
            ctx.tr(StringKey::Color),
            UiaControlKind::Edit,
            screen(layout.hex_rect),
            true,
            Some(self.hex_input.text().to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1603,
            "Lighting.BtnResetModeColors",
            ctx.tr(StringKey::Reset_to_Defaults),
            UiaControlKind::Button,
            screen(layout.reset_rect),
            true,
            None,
            None,
            None,
            None,
        );
        if self.show_backlight_timeout {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1604,
                "Lighting.SliderKbdTimeout",
                ctx.tr(StringKey::Backlight_Timeout),
                UiaControlKind::Slider,
                screen(layout.timeout_track),
                true,
                Some(self.timeout_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.timeout_slider.draft_value,
                    min: 0.0,
                    max: 120.0,
                    small_change: 10.0,
                    large_change: 30.0,
                }),
                None,
            );
        }
        for (idx, &(device, rect)) in layout.fn_rows.iter().enumerate() {
            let follows = self
                .fn_link_devices
                .iter()
                .find(|(d, _)| *d == device)
                .is_some_and(|&(_, f)| f);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1605 + idx as u64,
                fn_link_automation_id(device),
                &format!(
                    "{} - {}",
                    fn_link_device_label(device, ctx),
                    ctx.tr(StringKey::Lighting_Fn_Brightness_Sync)
                ),
                UiaControlKind::CheckBox,
                screen(rect),
                true,
                None,
                Some(follows),
                None,
                None,
            );
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::lighting::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::lighting::SETTINGS_WINDOW,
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
        let (bar, viewport, card, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Lighting_Settings),
        )?;

        canvas.push_clip(viewport.rect);
        let body_res = (|| -> Result<(), RenderError> {
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let rw = card.width - pad * 2.0;

            self.mode_colors
                .draw(canvas, layout.swatches_rect, theme, loc)?;
            self.color_wheel.draw(canvas, layout.wheel_rect, theme)?;
            let color_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Trailing, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                ctx.tr(StringKey::Color),
                layout.color_label_rect,
                &color_fmt,
                theme.text_primary,
                None,
            )?;
            preysense_ui::controls::draw_color_swatch(
                canvas,
                layout.swatch_rect,
                self.color_wheel.draft,
                4.0,
                theme,
            )?;
            self.hex_input.draw(canvas, layout.hex_rect, theme, loc)?;
            let mut reset_btn = Button::new(
                ctx.tr(StringKey::Reset_to_Defaults),
                ButtonVariant::Standard,
            );
            reset_btn.icon_key = Some("Lucide.RotateCcw");
            reset_btn.automation_id = "Lighting.BtnResetDefaults".to_string();
            reset_btn.state.hovered = self.hovered_reset;
            reset_btn.state.pressed = self.pressed_reset;
            reset_btn.draw(canvas, layout.reset_rect, theme, loc)?;
            if self.show_backlight_timeout {
                draw_separator(canvas, card.x + pad, layout.sep_y, rw, theme)?;
                self.timeout_slider.draw(
                    canvas,
                    layout.timeout_header,
                    layout.timeout_track,
                    theme,
                    loc,
                )?;
            }
            if !self.fn_link_devices.is_empty() {
                draw_separator(canvas, card.x + pad, layout.fn_sep_y, rw, theme)?;
                super::common::draw_section_heading(
                    canvas,
                    layout.fn_header_rect,
                    ctx.tr(StringKey::Lighting_Fn_Brightness_Sync),
                    theme,
                    loc,
                )?;
                for &(device, row_rect) in &layout.fn_rows {
                    let follows = self
                        .fn_link_devices
                        .iter()
                        .find(|(d, _)| *d == device)
                        .is_some_and(|&(_, f)| f);
                    let aid = fn_link_automation_id(device);
                    SettingSwitchRow {
                        title: fn_link_device_label(device, ctx).to_string(),
                        icon_key: None,
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: follows,
                            on_text: None,
                            off_text: None,
                            state: InteractionState {
                                hovered: self.hovered_fn_device == Some(device),
                                pressed: self.pressed_fn_device == Some(device),
                                ..Default::default()
                            },
                            automation_id: aid.to_string(),
                        },
                    }
                    .draw_with_motion(
                        canvas,
                        row_rect,
                        theme,
                        loc,
                        &self.motion,
                        0x4700 + self
                            .fn_link_devices
                            .iter()
                            .position(|&(d, _)| d == device)
                            .unwrap_or(0) as u64,
                    )?;
                }
            }
            Ok(())
        })();
        canvas.pop_clip();
        body_res?;
        viewport.draw_scrollbar(canvas, theme)
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        let (_, viewport, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        viewport.rect.contains(pt) && layout.hex_rect.contains(pt)
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        let (_, viewport, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        if matches!(self.active_drag, Some(SettingsDrag::ColorWheel)) {
            return Some(preysense_ui::window::CursorKind::Hand);
        }
        if !viewport.rect.contains(pt) {
            return None;
        }
        if swatch_index_at(
            layout.swatches_rect,
            self.mode_colors.columns,
            self.mode_colors.swatches.len(),
            pt,
        )
        .is_some()
        {
            return Some(preysense_ui::window::CursorKind::Hand);
        }
        let radius = layout.wheel_rect.width.min(layout.wheel_rect.height) * 0.5;
        let dx = pt.x - layout.wheel_rect.center_x();
        let dy = pt.y - layout.wheel_rect.center_y();
        if dx * dx + dy * dy <= radius * radius {
            return Some(preysense_ui::window::CursorKind::Hand);
        }
        None
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let (_, viewport, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        if let Some(drag) = self.active_drag {
            match drag {
                SettingsDrag::ColorWheel => {
                    let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, false);
                    let idx = self.mode_colors.selected_index;
                    if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                        swatch.color = picked;
                    }
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                SettingsDrag::TimeoutSlider => {
                    if self.show_backlight_timeout {
                        self.timeout_slider
                            .drag_to_x(layout.timeout_track, pt.x, Instant::now());
                        return true;
                    }
                    return false;
                }
                SettingsDrag::HexInput => {
                    return self.hex_input.handle_pointer_drag(layout.hex_rect, pt);
                }
            }
        }

        let in_vp = viewport.rect.contains(pt);
        let mut changed = false;
        let hovered_swatch = in_vp
            .then(|| {
                swatch_index_at(
                    layout.swatches_rect,
                    self.mode_colors.columns,
                    self.mode_colors.swatches.len(),
                    pt,
                )
            })
            .flatten();
        for (i, st) in self.mode_colors.states.iter_mut().enumerate() {
            let h = hovered_swatch == Some(i);
            if st.hovered != h {
                st.hovered = h;
                changed = true;
            }
        }
        let hr = in_vp && layout.reset_rect.contains(pt);
        if hr != self.hovered_reset {
            self.hovered_reset = hr;
            changed = true;
        }
        let hh = in_vp && layout.hex_rect.contains(pt);
        if hh != self.hex_input.state.hovered {
            self.hex_input.state.hovered = hh;
            changed = true;
        }
        let ht = in_vp && self.show_backlight_timeout && layout.timeout_track.contains(pt);
        if ht != self.timeout_slider.state.hovered {
            self.timeout_slider.state.hovered = ht;
            changed = true;
        }
        let hf = in_vp
            .then(|| {
                layout
                    .fn_rows
                    .iter()
                    .find(|(_, r)| r.contains(pt))
                    .map(|&(d, _)| d)
            })
            .flatten();
        if hf != self.hovered_fn_device {
            self.hovered_fn_device = hf;
            self.sync_fn_switch_motions(ctx);
            changed = true;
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
        self.active_drag = None;
        let (_, viewport, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        let was_hex_focused = self.hex_input.focused;
        let hit_hex = viewport.rect.contains(pt) && layout.hex_rect.contains(pt);
        if was_hex_focused && !hit_hex {
            self.hex_input.focused = false;
            let text = self.hex_input.text().to_string();
            if !self.commit_hex_color(&text) {
                self.hex_input
                    .set_text(self.color_wheel.selected.to_rgb_hex());
            }
        }
        if !viewport.rect.contains(pt) {
            return was_hex_focused;
        }
        if hit_hex {
            self.hex_input.handle_hex_pointer_down(
                layout.hex_rect,
                pt,
                super::common::is_shift_held(),
            );
            self.active_drag = Some(SettingsDrag::HexInput);
            return true;
        }
        if let Some(idx) = swatch_index_at(
            layout.swatches_rect,
            self.mode_colors.columns,
            self.mode_colors.swatches.len(),
            pt,
        ) {
            self.select_mode_swatch(idx);
            return true;
        }
        if ColorWheel::hit_test(layout.wheel_rect, pt) {
            self.active_drag = Some(SettingsDrag::ColorWheel);
            self.color_wheel.dragging = true;
            let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, false);
            let idx = self.mode_colors.selected_index;
            if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                swatch.color = picked;
            }
            self.hex_input.set_text(picked.to_rgb_hex());
            return true;
        }
        if layout.reset_rect.contains(pt) {
            self.pressed_reset = true;
            return true;
        }
        if self.show_backlight_timeout && layout.timeout_track.contains(pt) {
            self.active_drag = Some(SettingsDrag::TimeoutSlider);
            self.timeout_slider.state.pressed = true;
            self.timeout_slider
                .drag_to_x(layout.timeout_track, pt.x, Instant::now());
            return true;
        }
        if let Some(&(device, _)) = layout.fn_rows.iter().find(|(_, r)| r.contains(pt)) {
            self.pressed_fn_device = Some(device);
            self.sync_fn_switch_motions(ctx);
            return true;
        }
        was_hex_focused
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
        let (_, _, _, layout) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        if let Some(pressed_dev) = self.pressed_fn_device.take() {
            if layout
                .fn_rows
                .iter()
                .any(|&(d, r)| d == pressed_dev && r.contains(pt))
            {
                let _ = self.toggle_fn_link_device(pressed_dev);
            }
            self.sync_fn_switch_motions(ctx);
            return true;
        }
        if let Some(drag) = self.active_drag.take() {
            match drag {
                SettingsDrag::ColorWheel => {
                    let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, true);
                    let idx = self.mode_colors.selected_index;
                    if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                        swatch.color = picked;
                    }
                    self.hex_input.set_text(picked.to_rgb_hex());
                    let mode = power_mode_from_index(idx);
                    self.pending_actions
                        .push(HwViewAction::SaveLightingModeColor {
                            mode,
                            color: picked,
                        });
                    return true;
                }
                SettingsDrag::TimeoutSlider => {
                    self.timeout_slider.state.pressed = false;
                    if let Some(val) = self.timeout_slider.end_drag() {
                        let secs = val.round().clamp(0.0, 120.0) as u16;
                        self.pending_actions
                            .push(HwViewAction::SetBacklightTimeoutSeconds(secs));
                    }
                    return true;
                }
                SettingsDrag::HexInput => {
                    return true;
                }
            }
        }
        if self.pressed_reset {
            self.pressed_reset = false;
            if layout.reset_rect.contains(pt) {
                self.reset_mode_colors();
            }
            return true;
        }
        false
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta_notches: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let (_, viewport, _, _) = compute_layout(
            bounds,
            self.show_backlight_timeout,
            &self.fn_link_devices,
            self.scroll_y,
        );
        viewport.wheel(pt, delta_notches, &mut self.scroll_y)
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if !self.hex_input.focused {
            return false;
        }
        match vk {
            0x0D => {
                let text = self.hex_input.text().to_string();
                let _ = self.commit_hex_color(&text);
                self.hex_input.focused = false;
                true
            }
            0x1B => {
                self.hex_input
                    .set_text(self.color_wheel.selected.to_rgb_hex());
                self.hex_input.focused = false;
                true
            }
            _ => self.hex_input.handle_hex_key_down(
                vk,
                super::common::is_ctrl_held(),
                super::common::is_shift_held(),
            ),
        }
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if !self.hex_input.focused {
            return false;
        }
        self.hex_input.handle_hex_char(ch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lighting_settings_validates_hex_and_steps_timeout_by_10s() {
        let mut view = LightingSettingsView::new();
        assert_eq!(view.spec().width_dip, 500);
        assert!(view.spec().show_in_taskbar);
        assert!(!view.commit_hex_color("not-a-hex"));
        assert!(view.commit_hex_color("#FF8800"));
        assert_eq!(view.step_backlight_timeout(1, Instant::now()), Some(40));
        let actions = view.drain_actions();
        assert_eq!(actions.len(), 2);

        view.show_backlight_timeout = false;
        assert_eq!(view.step_backlight_timeout(1, Instant::now()), None);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn pointer_interactions_cover_swatches_wheel_hex_reset_and_timeout_slider() {
        let ctx = HwViewContext::default();
        let mut view = LightingSettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 500.0, 440.0);
        let (_, _, _, layout) = compute_layout(
            bounds,
            view.show_backlight_timeout,
            &view.fn_link_devices,
            view.scroll_y,
        );

        // Select swatch 0 (Eco) and verify pointer cursor over swatches & wheel.
        let sw0_pt = DipPoint::new(
            layout.swatches_rect.x + 20.0,
            layout.swatches_rect.center_y(),
        );
        assert_eq!(
            view.cursor_hint(sw0_pt, bounds, &ctx),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        assert!(view.handle_pointer_down(sw0_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.mode_colors.selected_index, 0);

        // Drag color wheel and release -> emits SaveLightingModeColor for Eco.
        let pick_pt = DipPoint::new(
            layout.wheel_rect.center_x() + 24.0,
            layout.wheel_rect.center_y(),
        );
        assert_eq!(
            view.cursor_hint(pick_pt, bounds, &ctx),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        assert_eq!(
            view.cursor_hint(DipPoint::new(bounds.x + 4.0, bounds.y + 4.0), bounds, &ctx),
            None
        );
        assert!(view.handle_pointer_down(pick_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_move(
            DipPoint::new(
                layout.wheel_rect.center_x() + 30.0,
                layout.wheel_rect.center_y() + 10.0
            ),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(
                layout.wheel_rect.center_x() + 30.0,
                layout.wheel_rect.center_y() + 10.0
            ),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SaveLightingModeColor {
                mode: PowerMode::Eco,
                ..
            }
        )));

        // Hex input focus.
        let hex_pt = DipPoint::new(layout.hex_rect.center_x(), layout.hex_rect.center_y());
        assert!(view.handle_pointer_down(hex_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.hex_input.focused);

        // Reset button.
        let reset_pt = DipPoint::new(layout.reset_rect.center_x(), layout.reset_rect.center_y());
        assert!(view.handle_pointer_down(reset_pt, MouseButton::Left, bounds, &ctx));
        assert!(!view.hex_input.focused);
        assert!(view.handle_pointer_up(reset_pt, MouseButton::Left, bounds, &ctx));
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::ResetLightingModeColors)
        );

        // Timeout slider drag & commit.
        let tt = layout.timeout_track;
        assert!(view.handle_pointer_down(
            DipPoint::new(tt.x + tt.width * 0.5, tt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_move(
            DipPoint::new(tt.x + tt.width * 0.75, tt.center_y()),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(tt.x + tt.width * 0.75, tt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(
            view.drain_actions()
                .iter()
                .any(|a| matches!(a, HwViewAction::SetBacklightTimeoutSeconds(_)))
        );
    }

    #[test]
    fn fn_link_toggles_exclude_keyboard_and_emit_per_device_actions() {
        let ctx = HwViewContext::default();
        let mut view = LightingSettingsView::new();
        view.set_fn_link_devices(vec![
            (LightingTargetDevice::Keyboard, true),
            (LightingTargetDevice::CoverLogo, false),
            (LightingTargetDevice::LightBar, true),
        ]);
        assert_eq!(view.fn_link_devices.len(), 2);
        let bounds = DipRect::new(0.0, 0.0, 500.0, view.measure_height_dip(&ctx));
        let (_, _, _, layout) = compute_layout(
            bounds,
            view.show_backlight_timeout,
            &view.fn_link_devices,
            view.scroll_y,
        );
        assert_eq!(layout.fn_rows.len(), 2);
        let (_, logo_rect) = layout.fn_rows[0];
        let logo_pt = DipPoint::new(logo_rect.center_x(), logo_rect.center_y());
        assert!(view.handle_pointer_down(logo_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.drain_actions().is_empty());
        assert!(view.handle_pointer_up(logo_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetLightingZoneFollowsFn {
                device: LightingTargetDevice::CoverLogo,
                follows: true,
            }]
        );
        // Dragging off cancels toggle.
        assert!(view.handle_pointer_down(logo_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(DipPoint::new(0.0, 0.0), MouseButton::Left, bounds, &ctx));
        assert!(view.drain_actions().is_empty());
        let mut store = UiaTreeStore::new(Default::default(), 1601);
        view.register_uia(
            &mut store,
            &ctx,
            PxRect::new(0, 0, 500, bounds.height.round() as i32),
        );
        assert_eq!(
            store.get(1605).unwrap().automation_id,
            "Lighting.FnLink.CoverLogo"
        );
        assert_eq!(
            store.get(1606).unwrap().automation_id,
            "Lighting.FnLink.LightBar"
        );
        assert!(store.get(1607).is_none());
    }

    #[test]
    fn empty_fn_link_hides_section_height_and_clamped_height_scrolls_cleanly() {
        let ctx = HwViewContext::default();
        let empty = LightingSettingsView::new();
        assert_eq!(fn_link_section_height(0), 0.0);
        let h_empty = empty.measure_height_dip(&ctx);

        let mut populated = LightingSettingsView::new();
        populated.set_fn_link_devices(vec![
            (LightingTargetDevice::TurboKey, true),
            (LightingTargetDevice::CoverLogo, false),
            (LightingTargetDevice::LightBar, true),
        ]);
        let h_full = populated.measure_height_dip(&ctx);
        assert!(h_full > h_empty + 80.0);

        let clamped = DipRect::new(0.0, 0.0, 500.0, 420.0);
        assert!(populated.handle_mouse_wheel(
            DipPoint::new(250.0, 200.0),
            -2.0,
            clamped,
            &ctx,
        ));
        assert!(populated.scroll_y > 0.0);

        let mut store = UiaTreeStore::new(Default::default(), 1601);
        populated.register_uia(&mut store, &ctx, PxRect::new(0, 0, 500, 420));
        store.validate_integrity().unwrap();
        for &cid in &store.get(1601).unwrap().child_ids {
            let n = store.get(cid).unwrap();
            if !n.is_offscreen {
                assert!(
                    n.bounds_screen_px.bottom <= 420,
                    "node {} overflows clamped height: {:?}",
                    n.automation_id,
                    n.bounds_screen_px
                );
            }
        }
    }
}
