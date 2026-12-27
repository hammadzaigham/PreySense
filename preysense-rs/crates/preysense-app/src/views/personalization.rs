//! `Personalization.Window` native view (`Width=460`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `PersonalizationWindow.xaml` and Worker E2 requirements:
//! - Language selector (all 7 autonyms).
//! - Temperature unit toggle (°C / °F).
//! - All 14 built-in themes + `Custom` entry (15 total).
//! - Glass Acrylic / Mica backdrop selector with Windows 11 22H2+ availability fallback note.
//! - Motion / Reduced-Motion preference toggle.
//! - Live palette preview swatches (Window, Card, Control, Accent).
//! - Launch Custom Theme Editor action.

use preysense_config::themes::{ApplicationPalette, application_palette};
use preysense_contracts::{ApplicationTheme, RuntimeCapabilityState, TemperatureUnit};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, RectangularSwitch, ScrollViewState, SettingActionRow,
    SettingDropdownRow, SettingSwitchRow,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{BUILTIN_THEMES, RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::window::{BackdropMode, MouseButton};

use crate::automation_ids::personalization as ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, all_locale_autonyms,
    draw_color_swatch, draw_scrollbar_if_needed, draw_section_header, draw_title_bar,
    draw_wrapped_text, title_bar_close_record, vk,
};

/// All 14 built-in themes + Custom entry (15 choices total).
pub const PERSONALIZATION_THEME_CHOICES: [ApplicationTheme; 15] = {
    let mut arr = [ApplicationTheme::Graphite; 15];
    let mut i = 0;
    while i < 14 {
        arr[i] = BUILTIN_THEMES[i];
        i += 1;
    }
    arr[14] = ApplicationTheme::Custom;
    arr
};

pub const fn theme_label_key(theme: ApplicationTheme) -> StringKey {
    match theme {
        ApplicationTheme::Dark => StringKey::Dark,
        ApplicationTheme::Light => StringKey::Light,
        ApplicationTheme::Glass => StringKey::Glass,
        ApplicationTheme::Charcoal => StringKey::Charcoal,
        ApplicationTheme::Graphite => StringKey::Graphite,
        ApplicationTheme::Midnight => StringKey::Midnight,
        ApplicationTheme::Predator => StringKey::Predator,
        ApplicationTheme::Nord => StringKey::Nord,
        ApplicationTheme::Mocha => StringKey::Mocha,
        ApplicationTheme::OledBlack => StringKey::OledBlack,
        ApplicationTheme::Obsidian => StringKey::Obsidian,
        ApplicationTheme::Ember => StringKey::Ember,
        ApplicationTheme::Forest => StringKey::Forest,
        ApplicationTheme::Paper => StringKey::Paper,
        ApplicationTheme::Custom => StringKey::Custom,
    }
}

pub const fn theme_display_name(theme: ApplicationTheme) -> &'static str {
    match theme {
        ApplicationTheme::Dark => "Dark",
        ApplicationTheme::Light => "Light",
        ApplicationTheme::Glass => "Glass",
        ApplicationTheme::Charcoal => "Charcoal",
        ApplicationTheme::Graphite => "Graphite",
        ApplicationTheme::Midnight => "Midnight",
        ApplicationTheme::Predator => "Predator",
        ApplicationTheme::Nord => "Nord",
        ApplicationTheme::Mocha => "Mocha",
        ApplicationTheme::OledBlack => "OLED Black",
        ApplicationTheme::Obsidian => "Obsidian",
        ApplicationTheme::Ember => "Ember",
        ApplicationTheme::Forest => "Forest",
        ApplicationTheme::Paper => "Paper",
        ApplicationTheme::Custom => "Custom",
    }
}

#[derive(Debug, Clone)]
pub struct PersonalizationSnapshot {
    pub theme: ApplicationTheme,
    pub custom_palette: Option<ApplicationPalette>,
    pub temperature_unit: TemperatureUnit,
    pub backdrop_mode: BackdropMode,
    pub glass_supported: bool,
    pub reduced_motion: bool,
    /// Authoritative firmware readback state (NOT persisted in `preysense.json`).
    pub boot_animation_enabled: Option<bool>,
    pub boot_animation_capability: RuntimeCapabilityState,
    /// Verified SMBIOS Type 172 (0x0D == 1) + ESP `\EFI\OEM` capability.
    pub boot_logo_capability: RuntimeCapabilityState,
    /// Active custom logo format label (`"GIF"` / `"JPG"`), if present on ESP.
    pub boot_logo_format: Option<String>,
    /// Concise status badge (e.g. `"Restart to apply"` or short validation error).
    pub boot_logo_status: Option<String>,
}

impl Default for PersonalizationSnapshot {
    fn default() -> Self {
        Self {
            theme: ApplicationTheme::Graphite,
            custom_palette: None,
            temperature_unit: TemperatureUnit::Celsius,
            backdrop_mode: BackdropMode::Solid,
            glass_supported: true,
            reduced_motion: false,
            boot_animation_enabled: None,
            boot_animation_capability: RuntimeCapabilityState::Unavailable,
            boot_logo_capability: RuntimeCapabilityState::Unavailable,
            boot_logo_format: None,
            boot_logo_status: None,
        }
    }
}

#[derive(Debug)]
struct PersonalizationLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    main_card: DipRect,
    language_row: DipRect,
    temp_unit_row: DipRect,
    theme_row: DipRect,
    backdrop_row: DipRect,
    backdrop_note_rect: Option<DipRect>,
    motion_row: DipRect,
    preview_card: DipRect,
    swatch_rects: [DipRect; 4],
    custom_editor_row: DipRect,
    boot_card: DipRect,
    boot_header: DipRect,
    boot_toggle_row: Option<DipRect>,
    boot_logo_row: Option<DipRect>,
    boot_logo_browse_btn: Option<DipRect>,
    boot_logo_restore_btn: Option<DipRect>,
}

#[derive(Debug)]
pub struct PersonalizationView {
    pub snapshot: PersonalizationSnapshot,
    boot_expanded: bool,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
}

impl Default for PersonalizationView {
    fn default() -> Self {
        Self::new(PersonalizationSnapshot::default())
    }
}

impl PersonalizationView {
    pub fn new(snapshot: PersonalizationSnapshot) -> Self {
        Self {
            snapshot,
            boot_expanded: false,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        }
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn theme_index(theme: ApplicationTheme) -> usize {
        PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == theme)
            .unwrap_or(4) // Graphite
    }

    fn backdrop_index(mode: BackdropMode) -> usize {
        match mode {
            BackdropMode::Solid => 0,
            BackdropMode::GlassAcrylic => 1,
            BackdropMode::Mica => 2,
        }
    }

    fn backdrop_from_index(idx: usize) -> BackdropMode {
        match idx % 3 {
            0 => BackdropMode::Solid,
            1 => BackdropMode::GlassAcrylic,
            _ => BackdropMode::Mica,
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, PersonalizationLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let row_h = 34.0_f32;

        let show_fallback_note = !self.snapshot.glass_supported
            && (self.snapshot.theme == ApplicationTheme::Glass
                || self.snapshot.backdrop_mode != BackdropMode::Solid);
        let note_h = if show_fallback_note { 34.0 } else { 0.0 };

        let main_h = cp * 2.0 + row_h * 5.0 + note_h;
        let swatch_h = 41.0;
        let preview_h = cp * 2.0 + swatch_h + 8.0 + row_h;
        let boot_h = cp * 2.0
            + 24.0
            + if self.boot_expanded {
                row_h * 2.0 + 8.0
            } else {
                0.0
            };
        let content_height = 8.0
            + main_h
            + SpacingTokens::MAIN_SECTION_MARGIN
            + preview_h
            + SpacingTokens::MAIN_SECTION_MARGIN
            + boot_h
            + 12.0;

        let win_size = ctx.clamp_content_size(
            win_w,
            SpacingTokens::TITLE_BAR_HEIGHT + content_height,
            max_work_height_dip,
        );
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_w,
            (win_size.height - SpacingTokens::TITLE_BAR_HEIGHT).max(0.0),
        );

        let offset = self
            .scroll
            .scroll_y
            .min((content_height - scroll_viewport.height).max(0.0));
        let oy = SpacingTokens::TITLE_BAR_HEIGHT - offset;
        let main_card = DipRect::new(pad_x, 8.0 + oy, card_w, main_h);
        let mut y = main_card.y + cp;
        let language_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h;
        let temp_unit_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h;
        let theme_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h;
        let backdrop_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h;
        let backdrop_note_rect = if show_fallback_note {
            let r = DipRect::new(main_card.x + cp, y + 2.0, inner_w, 30.0);
            y += note_h;
            Some(r)
        } else {
            None
        };
        let motion_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);

        let preview_card = DipRect::new(
            pad_x,
            main_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            card_w,
            preview_h,
        );
        let swatch_gap = 8.0_f32;
        let sw_w = ((inner_w - swatch_gap * 3.0) / 4.0).max(0.0);
        let sw_y = preview_card.y + cp;
        let swatch_rects = core::array::from_fn(|i| {
            DipRect::new(
                preview_card.x + cp + i as f32 * (sw_w + swatch_gap),
                sw_y,
                sw_w,
                swatch_h,
            )
        });
        let custom_editor_row =
            DipRect::new(preview_card.x + cp, sw_y + swatch_h + 8.0, inner_w, row_h);

        let boot_card = DipRect::new(
            pad_x,
            preview_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            card_w,
            boot_h,
        );
        let boot_header = DipRect::new(boot_card.x + cp, boot_card.y + cp, inner_w, 24.0);
        let boot_toggle_row = if self.boot_expanded {
            Some(DipRect::new(
                boot_card.x + cp,
                boot_header.bottom() + 4.0,
                inner_w,
                row_h,
            ))
        } else {
            None
        };
        let (boot_logo_row, boot_logo_browse_btn, boot_logo_restore_btn) = if let Some(toggle_row) =
            boot_toggle_row
        {
            let row = DipRect::new(boot_card.x + cp, toggle_row.bottom() + 4.0, inner_w, row_h);
            let btn_h = 26.0_f32;
            let btn_y = row.y + (row_h - btn_h) * 0.5;
            let restore_w = 78.0_f32;
            let browse_w = 92.0_f32;
            let restore_btn = DipRect::new(row.right() - restore_w, btn_y, restore_w, btn_h);
            let browse_btn = DipRect::new(restore_btn.x - 6.0 - browse_w, btn_y, browse_w, btn_h);
            (Some(row), Some(browse_btn), Some(restore_btn))
        } else {
            (None, None, None)
        };

        (
            win_size,
            PersonalizationLayout {
                scroll_viewport,
                content_height,
                main_card,
                language_row,
                temp_unit_row,
                theme_row,
                backdrop_row,
                backdrop_note_rect,
                motion_row,
                preview_card,
                swatch_rects,
                custom_editor_row,
                boot_card,
                boot_header,
                boot_toggle_row,
                boot_logo_row,
                boot_logo_browse_btn,
                boot_logo_restore_btn,
            },
        )
    }
}

impl NativeView for PersonalizationView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Personalization
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::Personalization).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Personalization));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        frame.controls.push(ControlRecord::combo(
            id,
            ids::LANGUAGE,
            ctx.tr(StringKey::Language),
            l.language_row,
            ctx.locale.display_name(),
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            ids::TEMPERATURE_UNIT,
            ctx.tr(StringKey::Temperature_Unit),
            l.temp_unit_row,
            self.snapshot.temperature_unit == TemperatureUnit::Fahrenheit,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            ids::THEME,
            ctx.tr(StringKey::Theme),
            l.theme_row,
            ctx.tr(theme_label_key(self.snapshot.theme)),
            true,
        ));
        id += 1;
        let backdrop_label = match self.snapshot.backdrop_mode {
            BackdropMode::Solid => "Solid",
            BackdropMode::GlassAcrylic => "Glass Acrylic",
            BackdropMode::Mica => "Mica",
        };
        frame.controls.push(ControlRecord::combo(
            id,
            "Personalization.Backdrop",
            "Window Backdrop",
            l.backdrop_row,
            backdrop_label,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            "Personalization.ReducedMotion",
            "Reduced Motion",
            l.motion_row,
            self.snapshot.reduced_motion,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Personalization.OpenCustomTheme",
            ctx.tr(StringKey::Custom_Theme),
            l.custom_editor_row,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Personalization.BootHeader",
            "Boot",
            l.boot_header,
            true,
        ));
        if let Some(boot_row) = l.boot_toggle_row {
            id += 1;
            let enabled =
                self.snapshot.boot_animation_capability == RuntimeCapabilityState::Available;
            frame.controls.push(ControlRecord::toggle(
                id,
                "Personalization.BootAnimationAndSound",
                "Boot Animation & Startup Sound",
                boot_row,
                self.snapshot.boot_animation_enabled.unwrap_or(false),
                enabled,
            ));
        }
        if let (Some(browse), Some(restore)) = (l.boot_logo_browse_btn, l.boot_logo_restore_btn) {
            let logo_avail =
                self.snapshot.boot_logo_capability == RuntimeCapabilityState::Available;
            let can_browse = logo_avail && self.snapshot.boot_animation_enabled == Some(true);
            let can_restore = logo_avail && self.snapshot.boot_logo_format.is_some();
            id += 1;
            frame.controls.push(ControlRecord::button(
                id,
                "Personalization.BootLogoBrowse",
                ctx.tr(StringKey::Browse),
                browse,
                can_browse,
            ));
            id += 1;
            frame.controls.push(ControlRecord::button(
                id,
                "Personalization.BootLogoRestore",
                "Restore",
                restore,
                can_restore,
            ));
        }

        frame.clip_content_controls(l.scroll_viewport);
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
            ctx.tr(StringKey::Personalization),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        canvas.fill_rounded_rect(l.main_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Language).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: all_locale_autonyms(),
            selected_index: ctx.locale.index(),
            min_dropdown_width: 155.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(ids::LANGUAGE, true),
            automation_id: ids::LANGUAGE.to_string(),
        }
        .draw(canvas, l.language_row, &ctx.theme, ctx.locale.code())?;

        SettingSwitchRow {
            title: ctx.tr(StringKey::Temperature_Unit).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.temperature_unit == TemperatureUnit::Fahrenheit,
                on_text: Some("°F".to_string()),
                off_text: Some("°C".to_string()),
                state: self.state_for(ids::TEMPERATURE_UNIT, true),
                automation_id: ids::TEMPERATURE_UNIT.to_string(),
            },
        }
        .draw(canvas, l.temp_unit_row, &ctx.theme, ctx.locale.code())?;

        let theme_items: Vec<String> = PERSONALIZATION_THEME_CHOICES
            .iter()
            .map(|&t| ctx.tr(theme_label_key(t)).to_string())
            .collect();
        SettingDropdownRow {
            title: ctx.tr(StringKey::Theme).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: theme_items,
            selected_index: Self::theme_index(self.snapshot.theme),
            min_dropdown_width: 150.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(ids::THEME, true),
            automation_id: ids::THEME.to_string(),
        }
        .draw(canvas, l.theme_row, &ctx.theme, ctx.locale.code())?;

        SettingDropdownRow {
            title: "Window Backdrop".to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: vec![
                "Solid".to_string(),
                "Glass Acrylic".to_string(),
                "Mica".to_string(),
            ],
            selected_index: Self::backdrop_index(self.snapshot.backdrop_mode),
            min_dropdown_width: 150.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for("Personalization.Backdrop", true),
            automation_id: "Personalization.Backdrop".to_string(),
        }
        .draw(canvas, l.backdrop_row, &ctx.theme, ctx.locale.code())?;

        if let Some(nr) = l.backdrop_note_rect {
            draw_wrapped_text(
                canvas,
                nr,
                "Glass Acrylic/Mica requires Windows 11 22H2+ (build 22621+). Using solid fallback.",
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.warning_text,
                ctx,
            )?;
        }

        SettingSwitchRow {
            title: "Reduced Motion".to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.reduced_motion,
                on_text: None,
                off_text: None,
                state: self.state_for("Personalization.ReducedMotion", true),
                automation_id: "Personalization.ReducedMotion".to_string(),
            },
        }
        .draw(canvas, l.motion_row, &ctx.theme, ctx.locale.code())?;

        // Preview swatches card + launch custom theme editor
        canvas.fill_rounded_rect(l.preview_card, RadiiTokens::CARD, ctx.theme.card_bg)?;

        let pal = application_palette(self.snapshot.theme, self.snapshot.custom_palette.as_ref());
        let swatches = [
            (ctx.tr(StringKey::Theme_Background), pal.background.as_str()),
            (ctx.tr(StringKey::Theme_Surface), pal.surface.as_str()),
            (ctx.tr(StringKey::Theme_Control), pal.control.as_str()),
            (ctx.tr(StringKey::Accent_Color), pal.accent.as_str()),
        ];
        let cap_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CHART_LABEL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Center, VerticalAlign::Top)
        .with_ellipsis(true);
        for (rect, (label, hex)) in l.swatch_rects.iter().zip(swatches) {
            let color = Rgba::from_hex(hex).unwrap_or(ctx.theme.card_bg);
            draw_color_swatch(
                canvas,
                DipRect::new(rect.x, rect.y, rect.width, 22.0),
                color,
                ctx,
            )?;
            canvas.draw_text(
                label,
                DipRect::new(rect.x, rect.y + 25.0, rect.width, 16.0),
                &cap_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
        }

        let mut edit_btn = Button::new(ctx.tr(StringKey::Open), ButtonVariant::Standard);
        edit_btn.state = self.state_for("Personalization.OpenCustomTheme", true);
        SettingActionRow {
            title: ctx.tr(StringKey::Custom_Theme).to_string(),
            button: edit_btn,
        }
        .draw(canvas, l.custom_editor_row, &ctx.theme, ctx.locale.code())?;

        // Collapsed-by-default Boot section (minimal copy; firmware readback authoritative).
        canvas.fill_rounded_rect(l.boot_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let chevron = if self.boot_expanded {
            "Lucide.ChevronDown"
        } else {
            "Lucide.ChevronRight"
        };
        draw_section_header(
            canvas,
            l.boot_header,
            Some(chevron),
            "Boot",
            None,
            None,
            ctx,
        )?;
        if let Some(boot_row) = l.boot_toggle_row {
            let avail =
                self.snapshot.boot_animation_capability == RuntimeCapabilityState::Available;
            SettingSwitchRow {
                title: "Boot Animation & Startup Sound".to_string(),
                icon_key: None,
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.snapshot.boot_animation_enabled.unwrap_or(false),
                    on_text: None,
                    off_text: None,
                    state: self.state_for("Personalization.BootAnimationAndSound", avail),
                    automation_id: "Personalization.BootAnimationAndSound".to_string(),
                },
            }
            .draw(canvas, boot_row, &ctx.theme, ctx.locale.code())?;
        }

        if let (Some(logo_row), Some(browse_rect), Some(restore_rect)) = (
            l.boot_logo_row,
            l.boot_logo_browse_btn,
            l.boot_logo_restore_btn,
        ) {
            let logo_avail =
                self.snapshot.boot_logo_capability == RuntimeCapabilityState::Available;
            let can_browse = logo_avail && self.snapshot.boot_animation_enabled == Some(true);
            let can_restore = logo_avail && self.snapshot.boot_logo_format.is_some();
            let status_text = self
                .snapshot
                .boot_logo_status
                .as_deref()
                .or(self.snapshot.boot_logo_format.as_deref())
                .unwrap_or("Default");
            let label = format!("Custom Boot Logo ({status_text})");
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                &label,
                DipRect::new(
                    logo_row.x,
                    logo_row.y,
                    (browse_rect.x - logo_row.x - 8.0).max(0.0),
                    logo_row.height,
                ),
                &fmt,
                ctx.theme.text_primary,
                None,
            )?;
            let mut browse_btn = Button::new(ctx.tr(StringKey::Browse), ButtonVariant::Standard);
            browse_btn.state = self.state_for("Personalization.BootLogoBrowse", can_browse);
            browse_btn.draw(canvas, browse_rect, &ctx.theme, ctx.locale.code())?;
            let mut restore_btn = Button::new("Restore", ButtonVariant::Standard);
            restore_btn.state = self.state_for("Personalization.BootLogoRestore", can_restore);
            restore_btn.draw(canvas, restore_rect, &ctx.theme, ctx.locale.code())?;
        }

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        sc.scroll_by(0.0);
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame.hit_control(pt).map(|c| c.automation_id.clone());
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
        if button == MouseButton::Left {
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Personalization)],
            ids::LANGUAGE => {
                let next = preysense_i18n::Locale::ALL
                    [(ctx.locale.index() + 1) % preysense_i18n::Locale::ALL.len()];
                vec![ViewAction::SetLanguage(next)]
            }
            ids::TEMPERATURE_UNIT => {
                let next = if self.snapshot.temperature_unit == TemperatureUnit::Celsius {
                    TemperatureUnit::Fahrenheit
                } else {
                    TemperatureUnit::Celsius
                };
                self.snapshot.temperature_unit = next;
                vec![ViewAction::SetTemperatureUnit(next)]
            }
            ids::THEME => {
                let next = PERSONALIZATION_THEME_CHOICES[(Self::theme_index(self.snapshot.theme)
                    + 1)
                    % PERSONALIZATION_THEME_CHOICES.len()];
                self.snapshot.theme = next;
                vec![ViewAction::SetApplicationTheme(next)]
            }
            "Personalization.Backdrop" => {
                let next = Self::backdrop_from_index(
                    Self::backdrop_index(self.snapshot.backdrop_mode) + 1,
                );
                self.snapshot.backdrop_mode = next;
                vec![ViewAction::SetBackdropMode(next)]
            }
            "Personalization.ReducedMotion" => {
                self.snapshot.reduced_motion = !self.snapshot.reduced_motion;
                vec![ViewAction::SetReducedMotion(self.snapshot.reduced_motion)]
            }
            "Personalization.OpenCustomTheme" => {
                vec![ViewAction::OpenWindow(WindowSurfaceId::CustomTheme)]
            }
            "Personalization.BootHeader" => {
                self.boot_expanded = !self.boot_expanded;
                Vec::new()
            }
            "Personalization.BootAnimationAndSound" => {
                if self.snapshot.boot_animation_capability != RuntimeCapabilityState::Available {
                    return Vec::new();
                }
                let next = !self.snapshot.boot_animation_enabled.unwrap_or(false);
                vec![ViewAction::SetBootAnimationAndSound(next)]
            }
            "Personalization.BootLogoBrowse" => {
                if self.snapshot.boot_logo_capability != RuntimeCapabilityState::Available
                    || self.snapshot.boot_animation_enabled != Some(true)
                {
                    return Vec::new();
                }
                vec![ViewAction::ChooseCustomBootLogo]
            }
            "Personalization.BootLogoRestore" => {
                if self.snapshot.boot_logo_capability != RuntimeCapabilityState::Available
                    || self.snapshot.boot_logo_format.is_none()
                {
                    return Vec::new();
                }
                vec![ViewAction::RestoreCustomBootLogo]
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, _pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        if let Some(vp) = frame.scroll_viewport {
            self.scroll.viewport_height = vp.height;
            self.scroll.content_height = frame.content_height;
            let prev = self.scroll.scroll_y;
            self.scroll.scroll_by(-delta_notches * 48.0);
            return (self.scroll.scroll_y - prev).abs() > 0.1;
        }
        false
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if key == vk::ESCAPE {
            vec![ViewAction::CloseWindow(WindowSurfaceId::Personalization)]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;
    use std::collections::HashSet;

    #[test]
    fn exposes_all_14_builtin_themes_plus_custom_and_fallback_note() {
        assert_eq!(PERSONALIZATION_THEME_CHOICES.len(), 15);
        let uniq: HashSet<_> = PERSONALIZATION_THEME_CHOICES.iter().copied().collect();
        assert_eq!(uniq.len(), 15);
        assert!(uniq.contains(&ApplicationTheme::OledBlack));
        assert!(uniq.contains(&ApplicationTheme::Custom));

        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 460);
        assert!(!ctx.spec.show_in_taskbar);
        let view = PersonalizationView::new(PersonalizationSnapshot {
            theme: ApplicationTheme::Glass,
            glass_supported: false,
            ..Default::default()
        });
        let (_, l) = view.compute_layout(&ctx, 900.0);
        let note = l.backdrop_note_rect.expect("Glass fallback warning");
        assert!(note.y >= l.backdrop_row.bottom());
        assert!(note.bottom() <= l.motion_row.y);
        assert_eq!(
            l.swatch_rects[0].y,
            l.preview_card.y + SpacingTokens::CARD_PADDING
        );
        assert_eq!(
            l.custom_editor_row.bottom(),
            l.preview_card.bottom() - SpacingTokens::CARD_PADDING
        );
        let supported = PersonalizationView::new(PersonalizationSnapshot {
            glass_supported: true,
            ..view.snapshot.clone()
        });
        let (_, no_note) = supported.compute_layout(&ctx, 900.0);
        assert!(no_note.backdrop_note_rect.is_none());
        assert_eq!(no_note.backdrop_row.bottom(), no_note.motion_row.y);
        for theme in PERSONALIZATION_THEME_CHOICES {
            assert_eq!(
                preysense_i18n::get(Locale::EnUs, theme_label_key(theme)),
                theme_display_name(theme)
            );
        }
    }

    #[test]
    fn boot_section_starts_collapsed_and_gates_toggle_on_hardware_capability() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = PersonalizationView::default();
        let (_, collapsed) = view.compute_layout(&ctx, 900.0);
        assert!(collapsed.boot_toggle_row.is_none());

        // Expand Boot header.
        let hdr = collapsed.boot_header;
        let pt = DipPoint::new(hdr.center_x(), hdr.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx)
                .is_empty()
        );

        let (_, expanded) = view.compute_layout(&ctx, 900.0);
        let row = expanded.boot_toggle_row.expect("boot row visible");
        let rpt = DipPoint::new(row.center_x(), row.center_y());

        // Unavailable capability emits nothing.
        let _ = view.handle_pointer_down(rpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx)
                .is_empty()
        );

        // Available capability emits SetBootAnimationAndSound without mutating optimistic state.
        view.snapshot.boot_animation_capability = RuntimeCapabilityState::Available;
        view.snapshot.boot_animation_enabled = Some(false);
        let _ = view.handle_pointer_down(rpt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx),
            vec![ViewAction::SetBootAnimationAndSound(true)]
        );
        assert_eq!(view.snapshot.boot_animation_enabled, Some(false));

        // Custom boot logo Browse stays disabled while 0x06 is OFF even when ESP/SMBIOS is Available.
        view.snapshot.boot_logo_capability = RuntimeCapabilityState::Available;
        for locale in Locale::ALL {
            let localized = ViewContext::new(
                WindowSurfaceId::Personalization,
                ThemeTokens::default(),
                locale,
            );
            let frame = view.build_frame(&localized, 900.0);
            let browse = frame
                .find_control("Personalization.BootLogoBrowse")
                .unwrap();
            assert_eq!(browse.name, localized.tr(StringKey::Browse));
            assert!(!browse.is_enabled);
            assert!(!browse.is_offscreen);
            assert!(
                browse.rect.right()
                    <= frame
                        .find_control("Personalization.BootLogoRestore")
                        .unwrap()
                        .rect
                        .x
            );
        }
        let browse = expanded.boot_logo_browse_btn.expect("browse btn");
        let restore = expanded.boot_logo_restore_btn.expect("restore btn");
        let bpt = DipPoint::new(browse.center_x(), browse.center_y());
        let rst_pt = DipPoint::new(restore.center_x(), restore.center_y());
        let _ = view.handle_pointer_down(bpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(bpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        // Once 0x06 is ON, Browse emits ChooseCustomBootLogo; Restore requires an active logo.
        view.snapshot.boot_animation_enabled = Some(true);
        let _ = view.handle_pointer_down(bpt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(bpt, MouseButton::Left, &ctx),
            vec![ViewAction::ChooseCustomBootLogo]
        );
        let _ = view.handle_pointer_down(rst_pt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(rst_pt, MouseButton::Left, &ctx)
                .is_empty()
        );
        view.snapshot.boot_logo_format = Some("GIF".to_owned());
        let _ = view.handle_pointer_down(rst_pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(rst_pt, MouseButton::Left, &ctx),
            vec![ViewAction::RestoreCustomBootLogo]
        );
    }
}
