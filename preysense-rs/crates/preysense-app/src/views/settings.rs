//! `Settings.Window` native view (`Width=480`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `SettingsWindow.xaml` and Worker E2 requirements:
//! - Application: Run on Startup, Start Minimized, Minimize to Tray on Close,
//!   Language selector (all 7 autonyms), Check for Updates frequency.
//! - Hardware & Battery: Battery Charge Limit (80%/100%), LCD Overdrive (capability-gated),
//!   USB Power-Off Charging slider (0–30%, step 10 via `SettingSliderRow` + debounce).
//! - Display & Automatic Performance Mode: AC/Battery auto refresh rate & AC/Battery mode selectors.
//! - Logging & Config: Debug logging toggle, Export Config (v4 rollback), Reset to Defaults.
//! - Subwindow links: Personalization, Hotkeys, Hardware Diagnostics.
//! - Inset footer: equal `Check for Updates` and `Quit PreySense` actions (no duplicate version footer).

use std::time::Instant;

use preysense_contracts::{PowerMode, UpdateCheckFrequency};
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, RectangularSwitch, ScrollViewState, SettingActionRow,
    SettingDropdownRow, SettingSliderRow, SettingSwitchRow, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{Canvas, RenderError, TextWeight};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::UiaRangeState;
use preysense_ui::window::MouseButton;

use crate::automation_ids::settings as ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, all_locale_autonyms,
    draw_scrollbar_if_needed, draw_section_header, draw_title_bar, footer_rect_for_window,
    power_mode_label_key, title_bar_close_record, vk,
};

#[derive(Debug, Clone)]
pub struct SettingsSnapshot {
    pub run_on_startup: bool,
    pub can_change_run_on_startup: bool,
    pub start_minimized: bool,
    pub minimize_to_tray_on_close: bool,
    pub update_frequency: UpdateCheckFrequency,
    pub update_available: bool,

    pub battery_charge_limit_enabled: bool,
    pub lcd_overdrive_available: bool,
    pub lcd_overdrive_enabled: bool,
    pub can_change_lcd_overdrive: bool,
    pub usb_charging_cutoff_percent: u8,
    pub can_change_usb_charging: bool,

    pub available_refresh_rates_hz: Vec<u32>,
    pub ac_auto_refresh_hz: Option<u32>,
    pub battery_auto_refresh_hz: Option<u32>,
    pub available_modes: Vec<PowerMode>,
    pub ac_default_mode: PowerMode,
    pub battery_default_mode: PowerMode,
    pub debug_logging_enabled: bool,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            run_on_startup: false,
            can_change_run_on_startup: true,
            start_minimized: true,
            minimize_to_tray_on_close: true,
            update_frequency: UpdateCheckFrequency::Daily,
            update_available: false,
            battery_charge_limit_enabled: false,
            lcd_overdrive_available: false,
            lcd_overdrive_enabled: false,
            can_change_lcd_overdrive: false,
            usb_charging_cutoff_percent: 0,
            can_change_usb_charging: true,
            available_refresh_rates_hz: vec![60, 165, 240],
            ac_auto_refresh_hz: Some(240),
            battery_auto_refresh_hz: Some(60),
            available_modes: PowerMode::ALL.to_vec(),
            ac_default_mode: PowerMode::Balanced,
            battery_default_mode: PowerMode::Eco,
            debug_logging_enabled: false,
        }
    }
}

#[derive(Debug)]
struct SettingsLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    app_card: DipRect,
    run_on_startup: DipRect,
    start_minimized: DipRect,
    minimize_to_tray: DipRect,
    language_row: DipRect,
    update_freq_row: DipRect,
    hw_card: DipRect,
    charge_limit_row: DipRect,
    lcd_overdrive_row: Option<DipRect>,
    usb_header_row: DipRect,
    usb_slider_track: DipRect,
    auto_card: DipRect,
    auto_header: DipRect,
    battery_mode_row: DipRect,
    ac_mode_row: DipRect,
    battery_refresh_row: DipRect,
    ac_refresh_row: DipRect,
    diag_card: DipRect,
    debug_log_row: DipRect,
    export_config_row: DipRect,
    reset_config_row: DipRect,
    links_card: DipRect,
    personalization_row: DipRect,
    hotkeys_row: DipRect,
    diagnostics_row: DipRect,
    btn_check_updates: DipRect,
    btn_quit: DipRect,
}

#[derive(Debug)]
pub struct SettingsWindowView {
    pub snapshot: SettingsSnapshot,
    usb_slider: SettingSliderRow,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    dragging_usb: bool,
}

impl Default for SettingsWindowView {
    fn default() -> Self {
        Self::new(SettingsSnapshot::default())
    }
}

impl SettingsWindowView {
    pub fn new(snapshot: SettingsSnapshot) -> Self {
        let mut usb_slider = SettingSliderRow::new(
            "USB Power-Off Charging",
            0.0,
            30.0,
            snapshot.usb_charging_cutoff_percent as f64,
        );
        usb_slider.small_change = 10.0;
        usb_slider.large_change = 10.0;
        usb_slider.drag_snap_step = 10.0;
        usb_slider.step_increment = 10.0;
        usb_slider.unit = "%".to_string();
        usb_slider.zero_value_text = Some("Disabled".to_string());
        usb_slider.automation_id = ids::USB_CHARGING_SLIDER.to_string();
        Self {
            snapshot,
            usb_slider,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            dragging_usb: false,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: SettingsSnapshot) {
        self.usb_slider
            .set_value_from_code(snapshot.usb_charging_cutoff_percent as f64);
        self.snapshot = snapshot;
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn freq_index(freq: UpdateCheckFrequency) -> usize {
        match freq {
            UpdateCheckFrequency::OnStartup => 0,
            UpdateCheckFrequency::Daily => 1,
            UpdateCheckFrequency::Weekly => 2,
            UpdateCheckFrequency::Never => 3,
        }
    }

    fn freq_from_index(idx: usize) -> UpdateCheckFrequency {
        match idx % 4 {
            0 => UpdateCheckFrequency::OnStartup,
            1 => UpdateCheckFrequency::Daily,
            2 => UpdateCheckFrequency::Weekly,
            _ => UpdateCheckFrequency::Never,
        }
    }

    fn refresh_label(&self, hz: Option<u32>, ctx: &ViewContext) -> String {
        match hz {
            Some(v) => format!("{v} Hz"),
            None => ctx.tr(StringKey::Disabled).to_string(),
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, SettingsLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let gap = SpacingTokens::MAIN_SECTION_MARGIN;
        let row_h = 34.0_f32;
        let inner_w = card_w - cp * 2.0;

        let mut y = 8.0_f32;

        // Card 1: Application (5 rows)
        let app_h = cp * 2.0 + row_h * 5.0;
        let app_rel = DipRect::new(pad_x, y, card_w, app_h);
        y += app_h + gap;

        // Card 2: Battery & Hardware
        let hw_rows_h = row_h
            + if self.snapshot.lcd_overdrive_available {
                row_h
            } else {
                0.0
            }
            + 56.0;
        let hw_h = cp * 2.0 + hw_rows_h;
        let hw_rel = DipRect::new(pad_x, y, card_w, hw_h);
        y += hw_h + gap;

        // Card 3: Automatic Performance Mode & Auto Refresh Rate
        let auto_h = cp * 2.0 + 24.0 + row_h * 4.0;
        let auto_rel = DipRect::new(pad_x, y, card_w, auto_h);
        y += auto_h + gap;

        // Card 4: Logging & Configuration
        let diag_h = cp * 2.0 + row_h * 3.0;
        let diag_rel = DipRect::new(pad_x, y, card_w, diag_h);
        y += diag_h + gap;

        // Card 5: Secondary links
        let links_h = cp * 2.0 + row_h * 3.0;
        let links_rel = DipRect::new(pad_x, y, card_w, links_h);
        y += links_h + 10.0;

        let content_height = y;
        let footer_h = WindowFooterSurface::desired_height();
        let footer_margin_v = SpacingTokens::WINDOW_FOOTER_MARGIN.vertical();
        let total_desired =
            SpacingTokens::TITLE_BAR_HEIGHT + content_height + footer_h + footer_margin_v;
        let win_size = ctx.clamp_content_size(win_w, total_desired, max_work_height_dip);
        let footer_rect = footer_rect_for_window(win_size);
        let scroll_h = (footer_rect.y
            - SpacingTokens::WINDOW_FOOTER_MARGIN.top
            - SpacingTokens::TITLE_BAR_HEIGHT)
            .max(0.0);
        let scroll_viewport = DipRect::new(0.0, SpacingTokens::TITLE_BAR_HEIGHT, win_w, scroll_h);

        let oy = SpacingTokens::TITLE_BAR_HEIGHT - self.scroll.scroll_y;
        let shift = |r: DipRect| DipRect::new(r.x, r.y + oy, r.width, r.height);

        let app_card = shift(app_rel);
        let mut ay = app_card.y + cp;
        let run_on_startup = DipRect::new(app_card.x + cp, ay, inner_w, row_h);
        ay += row_h;
        let start_minimized = DipRect::new(app_card.x + cp, ay, inner_w, row_h);
        ay += row_h;
        let minimize_to_tray = DipRect::new(app_card.x + cp, ay, inner_w, row_h);
        ay += row_h;
        let language_row = DipRect::new(app_card.x + cp, ay, inner_w, row_h);
        ay += row_h;
        let update_freq_row = DipRect::new(app_card.x + cp, ay, inner_w, row_h);

        let hw_card = shift(hw_rel);
        let mut hy = hw_card.y + cp;
        let charge_limit_row = DipRect::new(hw_card.x + cp, hy, inner_w, row_h);
        hy += row_h;
        let lcd_overdrive_row = if self.snapshot.lcd_overdrive_available {
            let r = DipRect::new(hw_card.x + cp, hy, inner_w, row_h);
            hy += row_h;
            Some(r)
        } else {
            None
        };
        let usb_header_row = DipRect::new(hw_card.x + cp, hy, inner_w, 24.0);
        let usb_slider_track = DipRect::new(
            hw_card.x + cp,
            hy + 24.0,
            inner_w,
            SpacingTokens::SLIDER_HIT_TARGET,
        );

        let auto_card = shift(auto_rel);
        let auto_header = DipRect::new(auto_card.x + cp, auto_card.y + cp, inner_w, 24.0);
        let mut my = auto_header.bottom();
        let battery_mode_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);
        my += row_h;
        let ac_mode_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);
        my += row_h;
        let battery_refresh_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);
        my += row_h;
        let ac_refresh_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);

        let diag_card = shift(diag_rel);
        let debug_log_row = DipRect::new(diag_card.x + cp, diag_card.y + cp, inner_w, row_h);
        let export_config_row =
            DipRect::new(diag_card.x + cp, diag_card.y + cp + row_h, inner_w, row_h);
        let reset_config_row = DipRect::new(
            diag_card.x + cp,
            diag_card.y + cp + row_h * 2.0,
            inner_w,
            row_h,
        );

        let links_card = shift(links_rel);
        let personalization_row =
            DipRect::new(links_card.x + cp, links_card.y + cp, inner_w, row_h);
        let hotkeys_row =
            DipRect::new(links_card.x + cp, links_card.y + cp + row_h, inner_w, row_h);
        let diagnostics_row = DipRect::new(
            links_card.x + cp,
            links_card.y + cp + row_h * 2.0,
            inner_w,
            row_h,
        );

        let footer = WindowFooterSurface {
            buttons: vec![
                Button::new("", ButtonVariant::Standard),
                Button::new("", ButtonVariant::SubtleDanger),
            ],
        };
        let f_rects = footer.action_rects(footer_rect);

        (
            win_size,
            SettingsLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                app_card,
                run_on_startup,
                start_minimized,
                minimize_to_tray,
                language_row,
                update_freq_row,
                hw_card,
                charge_limit_row,
                lcd_overdrive_row,
                usb_header_row,
                usb_slider_track,
                auto_card,
                auto_header,
                battery_mode_row,
                ac_mode_row,
                battery_refresh_row,
                ac_refresh_row,
                diag_card,
                debug_log_row,
                export_config_row,
                reset_config_row,
                links_card,
                personalization_row,
                hotkeys_row,
                diagnostics_row,
                btn_check_updates: f_rects[0],
                btn_quit: f_rects[1],
            },
        )
    }
}

impl NativeView for SettingsWindowView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Settings
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Settings).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Settings));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = Some(l.footer_rect);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        frame.controls.push(ControlRecord::toggle(
            id,
            "Settings.RunOnStartup",
            ctx.tr(StringKey::Run_on_Startup),
            l.run_on_startup,
            self.snapshot.run_on_startup,
            self.snapshot.can_change_run_on_startup,
        ));
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            "Settings.StartMinimized",
            "Start Minimized",
            l.start_minimized,
            self.snapshot.start_minimized,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            "Settings.MinimizeToTray",
            "Close to Tray",
            l.minimize_to_tray,
            self.snapshot.minimize_to_tray_on_close,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            crate::automation_ids::personalization::LANGUAGE,
            ctx.tr(StringKey::Language),
            l.language_row,
            ctx.locale.display_name(),
            true,
        ));
        id += 1;
        let freq_text = match self.snapshot.update_frequency {
            UpdateCheckFrequency::OnStartup => ctx.tr(StringKey::Update_Frequency_On_Startup),
            UpdateCheckFrequency::Daily => ctx.tr(StringKey::Update_Frequency_Daily),
            UpdateCheckFrequency::Weekly => ctx.tr(StringKey::Update_Frequency_Weekly),
            UpdateCheckFrequency::Never => ctx.tr(StringKey::Update_Frequency_Never),
        };
        frame.controls.push(ControlRecord::combo(
            id,
            ids::UPDATE_FREQUENCY,
            ctx.tr(StringKey::Check_for_Updates),
            l.update_freq_row,
            freq_text,
            true,
        ));
        id += 1;

        frame.controls.push(ControlRecord::toggle(
            id,
            "Settings.BatteryChargeLimit",
            ctx.tr(StringKey::Battery_Charge_Limit),
            l.charge_limit_row,
            self.snapshot.battery_charge_limit_enabled,
            true,
        ));
        id += 1;
        if let Some(lcd_r) = l.lcd_overdrive_row {
            frame.controls.push(ControlRecord::toggle(
                id,
                "Settings.LcdOverdrive",
                ctx.tr(StringKey::LCD_Overdrive),
                lcd_r,
                self.snapshot.lcd_overdrive_enabled,
                self.snapshot.can_change_lcd_overdrive,
            ));
            id += 1;
        }
        frame.controls.push(ControlRecord::slider(
            id,
            ids::USB_CHARGING_SLIDER,
            ctx.tr(StringKey::USB_Power_Off_Charging),
            l.usb_slider_track,
            UiaRangeState {
                value: self.usb_slider.draft_value,
                min: 0.0,
                max: 30.0,
                small_change: 10.0,
                large_change: 10.0,
            },
            self.snapshot.can_change_usb_charging,
        ));
        id += 1;

        frame.controls.push(ControlRecord::combo(
            id,
            "Settings.BatteryDefaultMode",
            ctx.tr(StringKey::On_Battery),
            l.battery_mode_row,
            ctx.tr(power_mode_label_key(self.snapshot.battery_default_mode)),
            !self.snapshot.available_modes.is_empty(),
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            "Settings.AcDefaultMode",
            ctx.tr(StringKey::On_AC),
            l.ac_mode_row,
            ctx.tr(power_mode_label_key(self.snapshot.ac_default_mode)),
            !self.snapshot.available_modes.is_empty(),
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            "Settings.BatteryAutoRefresh",
            "Auto Refresh (Battery)",
            l.battery_refresh_row,
            self.refresh_label(self.snapshot.battery_auto_refresh_hz, ctx),
            !self.snapshot.available_refresh_rates_hz.is_empty(),
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            "Settings.AcAutoRefresh",
            "Auto Refresh (AC)",
            l.ac_refresh_row,
            self.refresh_label(self.snapshot.ac_auto_refresh_hz, ctx),
            !self.snapshot.available_refresh_rates_hz.is_empty(),
        ));
        id += 1;

        frame.controls.push(ControlRecord::toggle(
            id,
            "Settings.DebugLogging",
            ctx.tr(StringKey::Debug_Logging),
            l.debug_log_row,
            self.snapshot.debug_logging_enabled,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Settings.ExportConfig",
            ctx.tr(StringKey::Export),
            l.export_config_row,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Settings.ResetConfig",
            ctx.tr(StringKey::Reset_to_Defaults),
            l.reset_config_row,
            true,
        ));
        id += 1;

        frame.controls.push(ControlRecord::button(
            id,
            ids::PERSONALIZATION,
            ctx.tr(StringKey::Personalization),
            l.personalization_row,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            ids::HOTKEYS,
            ctx.tr(StringKey::Hotkeys),
            l.hotkeys_row,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            ids::HARDWARE_DIAGNOSTICS,
            ctx.tr(StringKey::Hardware_Diagnostics),
            l.diagnostics_row,
            true,
        ));
        id += 1;

        let check_label = if self.snapshot.update_available {
            ctx.tr(StringKey::Update_Available)
        } else {
            ctx.tr(StringKey::Check_for_Updates)
        };
        frame.controls.push(ControlRecord::button(
            id,
            ids::CHECK_UPDATES,
            check_label,
            l.btn_check_updates,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            ids::QUIT,
            ctx.tr(StringKey::Quit_PreySense),
            l.btn_quit,
            true,
        ));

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
            ctx.tr(StringKey::Settings),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        // Card 1: Application
        canvas.fill_rounded_rect(l.app_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Run_on_Startup).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.run_on_startup,
                on_text: None,
                off_text: None,
                state: self.state_for(
                    "Settings.RunOnStartup",
                    self.snapshot.can_change_run_on_startup,
                ),
                automation_id: "Settings.RunOnStartup".to_string(),
            },
        }
        .draw(canvas, l.run_on_startup, &ctx.theme, ctx.locale.code())?;
        SettingSwitchRow {
            title: "Start Minimized".to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.start_minimized,
                on_text: None,
                off_text: None,
                state: self.state_for("Settings.StartMinimized", true),
                automation_id: "Settings.StartMinimized".to_string(),
            },
        }
        .draw(canvas, l.start_minimized, &ctx.theme, ctx.locale.code())?;
        SettingSwitchRow {
            title: "Close to Tray".to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.minimize_to_tray_on_close,
                on_text: None,
                off_text: None,
                state: self.state_for("Settings.MinimizeToTray", true),
                automation_id: "Settings.MinimizeToTray".to_string(),
            },
        }
        .draw(canvas, l.minimize_to_tray, &ctx.theme, ctx.locale.code())?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Language).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: all_locale_autonyms(),
            selected_index: ctx.locale.index(),
            min_dropdown_width: 155.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(crate::automation_ids::personalization::LANGUAGE, true),
            automation_id: crate::automation_ids::personalization::LANGUAGE.to_string(),
        }
        .draw(canvas, l.language_row, &ctx.theme, ctx.locale.code())?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Check_for_Updates).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: vec![
                ctx.tr(StringKey::Update_Frequency_On_Startup).to_string(),
                ctx.tr(StringKey::Update_Frequency_Daily).to_string(),
                ctx.tr(StringKey::Update_Frequency_Weekly).to_string(),
                ctx.tr(StringKey::Update_Frequency_Never).to_string(),
            ],
            selected_index: Self::freq_index(self.snapshot.update_frequency),
            min_dropdown_width: 145.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(ids::UPDATE_FREQUENCY, true),
            automation_id: ids::UPDATE_FREQUENCY.to_string(),
        }
        .draw(canvas, l.update_freq_row, &ctx.theme, ctx.locale.code())?;

        // Card 2: Hardware & Battery
        canvas.fill_rounded_rect(l.hw_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.battery_charge_limit_enabled,
                on_text: Some("80%".to_string()),
                off_text: Some("100%".to_string()),
                state: self.state_for("Settings.BatteryChargeLimit", true),
                automation_id: "Settings.BatteryChargeLimit".to_string(),
            },
        }
        .draw(canvas, l.charge_limit_row, &ctx.theme, ctx.locale.code())?;
        if let Some(lcd_r) = l.lcd_overdrive_row {
            SettingSwitchRow {
                title: ctx.tr(StringKey::LCD_Overdrive).to_string(),
                icon_key: None,
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.snapshot.lcd_overdrive_enabled,
                    on_text: None,
                    off_text: None,
                    state: self.state_for(
                        "Settings.LcdOverdrive",
                        self.snapshot.can_change_lcd_overdrive,
                    ),
                    automation_id: "Settings.LcdOverdrive".to_string(),
                },
            }
            .draw(canvas, lcd_r, &ctx.theme, ctx.locale.code())?;
        }
        let mut slider = self.usb_slider.clone();
        slider.title = ctx.tr(StringKey::USB_Power_Off_Charging).to_string();
        slider.zero_value_text = Some(ctx.tr(StringKey::Disabled).to_string());
        slider.state = self.state_for(
            ids::USB_CHARGING_SLIDER,
            self.snapshot.can_change_usb_charging,
        );
        slider.draw(
            canvas,
            l.usb_header_row,
            l.usb_slider_track,
            &ctx.theme,
            ctx.locale.code(),
        )?;

        // Card 3: Automatic Performance Mode & Auto Refresh Rate
        canvas.fill_rounded_rect(l.auto_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            l.auto_header,
            None,
            ctx.tr(StringKey::Performance_Mode),
            None,
            None,
            ctx,
        )?;
        let mode_items: Vec<String> = self
            .snapshot
            .available_modes
            .iter()
            .map(|m| ctx.tr(power_mode_label_key(*m)).to_string())
            .collect();
        let batt_idx = self
            .snapshot
            .available_modes
            .iter()
            .position(|&m| m == self.snapshot.battery_default_mode)
            .unwrap_or(0);
        let ac_idx = self
            .snapshot
            .available_modes
            .iter()
            .position(|&m| m == self.snapshot.ac_default_mode)
            .unwrap_or(0);
        SettingDropdownRow {
            title: ctx.tr(StringKey::On_Battery).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: mode_items.clone(),
            selected_index: batt_idx,
            min_dropdown_width: 170.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for("Settings.BatteryDefaultMode", !mode_items.is_empty()),
            automation_id: "Settings.BatteryDefaultMode".to_string(),
        }
        .draw(canvas, l.battery_mode_row, &ctx.theme, ctx.locale.code())?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::On_AC).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: mode_items.clone(),
            selected_index: ac_idx,
            min_dropdown_width: 170.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for("Settings.AcDefaultMode", !mode_items.is_empty()),
            automation_id: "Settings.AcDefaultMode".to_string(),
        }
        .draw(canvas, l.ac_mode_row, &ctx.theme, ctx.locale.code())?;
        let mut hz_items = vec![ctx.tr(StringKey::Disabled).to_string()];
        hz_items.extend(
            self.snapshot
                .available_refresh_rates_hz
                .iter()
                .map(|hz| format!("{hz} Hz")),
        );
        let batt_hz_idx = self
            .snapshot
            .battery_auto_refresh_hz
            .and_then(|hz| {
                self.snapshot
                    .available_refresh_rates_hz
                    .iter()
                    .position(|&v| v == hz)
                    .map(|i| i + 1)
            })
            .unwrap_or(0);
        let ac_hz_idx = self
            .snapshot
            .ac_auto_refresh_hz
            .and_then(|hz| {
                self.snapshot
                    .available_refresh_rates_hz
                    .iter()
                    .position(|&v| v == hz)
                    .map(|i| i + 1)
            })
            .unwrap_or(0);
        SettingDropdownRow {
            title: "Auto Refresh (Battery)".to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: hz_items.clone(),
            selected_index: batt_hz_idx,
            min_dropdown_width: 130.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(
                "Settings.BatteryAutoRefresh",
                !self.snapshot.available_refresh_rates_hz.is_empty(),
            ),
            automation_id: "Settings.BatteryAutoRefresh".to_string(),
        }
        .draw(canvas, l.battery_refresh_row, &ctx.theme, ctx.locale.code())?;
        SettingDropdownRow {
            title: "Auto Refresh (AC)".to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: hz_items,
            selected_index: ac_hz_idx,
            min_dropdown_width: 130.0,
            popup_open: false,
            can_reset: false,
            state: self.state_for(
                "Settings.AcAutoRefresh",
                !self.snapshot.available_refresh_rates_hz.is_empty(),
            ),
            automation_id: "Settings.AcAutoRefresh".to_string(),
        }
        .draw(canvas, l.ac_refresh_row, &ctx.theme, ctx.locale.code())?;

        // Card 4: Logging & Configuration
        canvas.fill_rounded_rect(l.diag_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Debug_Logging).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.debug_logging_enabled,
                on_text: None,
                off_text: None,
                state: self.state_for("Settings.DebugLogging", true),
                automation_id: "Settings.DebugLogging".to_string(),
            },
        }
        .draw(canvas, l.debug_log_row, &ctx.theme, ctx.locale.code())?;
        let mut exp_btn = Button::new(ctx.tr(StringKey::Export), ButtonVariant::Standard);
        exp_btn.state = self.state_for("Settings.ExportConfig", true);
        SettingActionRow {
            title: "Export Config (v4)".to_string(),
            button: exp_btn,
        }
        .draw(canvas, l.export_config_row, &ctx.theme, ctx.locale.code())?;
        let mut rst_btn = Button::subtle_danger(ctx.tr(StringKey::Reset));
        rst_btn.state = self.state_for("Settings.ResetConfig", true);
        SettingActionRow {
            title: ctx.tr(StringKey::Reset_to_Defaults).to_string(),
            button: rst_btn,
        }
        .draw(canvas, l.reset_config_row, &ctx.theme, ctx.locale.code())?;

        // Card 5: Subwindow links
        canvas.fill_rounded_rect(l.links_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        for (rect, title_key, id) in [
            (
                l.personalization_row,
                StringKey::Personalization,
                ids::PERSONALIZATION,
            ),
            (l.hotkeys_row, StringKey::Hotkeys, ids::HOTKEYS),
            (
                l.diagnostics_row,
                StringKey::Hardware_Diagnostics,
                ids::HARDWARE_DIAGNOSTICS,
            ),
        ] {
            let mut btn = Button::new(ctx.tr(StringKey::Open), ButtonVariant::Standard);
            btn.state = self.state_for(id, true);
            SettingActionRow {
                title: ctx.tr(title_key).to_string(),
                button: btn,
            }
            .draw(canvas, rect, &ctx.theme, ctx.locale.code())?;
        }

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        // Pinned footer: Check for Updates + Quit PreySense (no duplicate version footer!)
        let mut check_btn = Button::new(
            if self.snapshot.update_available {
                ctx.tr(StringKey::Update_Available)
            } else {
                ctx.tr(StringKey::Check_for_Updates)
            },
            if self.snapshot.update_available {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Standard
            },
        );
        check_btn.icon_key = Some("Lucide.RefreshCw");
        check_btn.state = self.state_for(ids::CHECK_UPDATES, true);
        let mut quit_btn = Button::subtle_danger(ctx.tr(StringKey::Quit_PreySense));
        quit_btn.icon_key = Some("Lucide.Power");
        quit_btn.state = self.state_for(ids::QUIT, true);
        let footer = WindowFooterSurface {
            buttons: vec![check_btn, quit_btn],
        };
        let _ = TextWeight::Medium;
        let _ = TypographyTokens::FONT_SIZE_BODY;
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        if self.dragging_usb {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let next = self
                .usb_slider
                .drag_to_x(l.usb_slider_track, pt.x, Instant::now());
            self.snapshot.usb_charging_cutoff_percent = next.round() as u8;
            return true;
        }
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
        if button != MouseButton::Left {
            return Vec::new();
        }
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if self.snapshot.can_change_usb_charging && l.usb_slider_track.contains(pt) {
            self.dragging_usb = true;
            let next = self
                .usb_slider
                .drag_to_x(l.usb_slider_track, pt.x, Instant::now());
            self.snapshot.usb_charging_cutoff_percent = next.round() as u8;
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if self.dragging_usb {
            self.dragging_usb = false;
            if let Some(committed) = self.usb_slider.end_drag() {
                let pct = committed.round().clamp(0.0, 30.0) as u8;
                self.snapshot.usb_charging_cutoff_percent = pct;
                return vec![ViewAction::SetUsbChargingCutoff(pct)];
            }
            return Vec::new();
        }
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }

        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Settings)],
            "Settings.RunOnStartup" => {
                self.snapshot.run_on_startup = !self.snapshot.run_on_startup;
                vec![ViewAction::SetRunOnStartup(self.snapshot.run_on_startup)]
            }
            "Settings.StartMinimized" => {
                self.snapshot.start_minimized = !self.snapshot.start_minimized;
                vec![ViewAction::SetStartMinimized(self.snapshot.start_minimized)]
            }
            "Settings.MinimizeToTray" => {
                self.snapshot.minimize_to_tray_on_close = !self.snapshot.minimize_to_tray_on_close;
                vec![ViewAction::SetMinimizeToTrayOnClose(
                    self.snapshot.minimize_to_tray_on_close,
                )]
            }
            crate::automation_ids::personalization::LANGUAGE => {
                let next_idx = (ctx.locale.index() + 1) % Locale::ALL.len();
                vec![ViewAction::SetLanguage(Locale::ALL[next_idx])]
            }
            ids::UPDATE_FREQUENCY => {
                let next =
                    Self::freq_from_index(Self::freq_index(self.snapshot.update_frequency) + 1);
                self.snapshot.update_frequency = next;
                vec![ViewAction::SetUpdateCheckFrequency(next)]
            }
            "Settings.BatteryChargeLimit" => {
                self.snapshot.battery_charge_limit_enabled =
                    !self.snapshot.battery_charge_limit_enabled;
                vec![ViewAction::SetBatteryChargeLimit(
                    self.snapshot.battery_charge_limit_enabled,
                )]
            }
            "Settings.LcdOverdrive" => {
                self.snapshot.lcd_overdrive_enabled = !self.snapshot.lcd_overdrive_enabled;
                vec![ViewAction::SetLcdOverdrive(
                    self.snapshot.lcd_overdrive_enabled,
                )]
            }
            "Settings.BatteryDefaultMode" if !self.snapshot.available_modes.is_empty() => {
                let cur = self
                    .snapshot
                    .available_modes
                    .iter()
                    .position(|&m| m == self.snapshot.battery_default_mode)
                    .unwrap_or(0);
                let next =
                    self.snapshot.available_modes[(cur + 1) % self.snapshot.available_modes.len()];
                self.snapshot.battery_default_mode = next;
                vec![ViewAction::SetBatteryDefaultMode(next)]
            }
            "Settings.AcDefaultMode" if !self.snapshot.available_modes.is_empty() => {
                let cur = self
                    .snapshot
                    .available_modes
                    .iter()
                    .position(|&m| m == self.snapshot.ac_default_mode)
                    .unwrap_or(0);
                let next =
                    self.snapshot.available_modes[(cur + 1) % self.snapshot.available_modes.len()];
                self.snapshot.ac_default_mode = next;
                vec![ViewAction::SetAcDefaultMode(next)]
            }
            "Settings.BatteryAutoRefresh" => {
                let next = cycle_optional_hz(
                    self.snapshot.battery_auto_refresh_hz,
                    &self.snapshot.available_refresh_rates_hz,
                );
                self.snapshot.battery_auto_refresh_hz = next;
                vec![ViewAction::SetAutoRefreshOnBattery(next)]
            }
            "Settings.AcAutoRefresh" => {
                let next = cycle_optional_hz(
                    self.snapshot.ac_auto_refresh_hz,
                    &self.snapshot.available_refresh_rates_hz,
                );
                self.snapshot.ac_auto_refresh_hz = next;
                vec![ViewAction::SetAutoRefreshOnAc(next)]
            }
            "Settings.DebugLogging" => {
                self.snapshot.debug_logging_enabled = !self.snapshot.debug_logging_enabled;
                vec![ViewAction::SetDebugLogging(
                    self.snapshot.debug_logging_enabled,
                )]
            }
            "Settings.ExportConfig" => vec![ViewAction::ExportConfigV4],
            "Settings.ResetConfig" => vec![ViewAction::ResetConfigToDefaults],
            ids::PERSONALIZATION => vec![ViewAction::OpenWindow(WindowSurfaceId::Personalization)],
            ids::HOTKEYS => vec![ViewAction::OpenWindow(WindowSurfaceId::Hotkeys)],
            ids::HARDWARE_DIAGNOSTICS => vec![ViewAction::OpenWindow(WindowSurfaceId::Diagnostics)],
            ids::CHECK_UPDATES => vec![ViewAction::CheckForUpdates],
            ids::QUIT => vec![ViewAction::QuitApplication],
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
        match key {
            vk::ESCAPE => vec![ViewAction::CloseWindow(WindowSurfaceId::Settings)],
            _ => Vec::new(),
        }
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        if let Some(committed) = self.usb_slider.poll_commit(now) {
            let pct = committed.round().clamp(0.0, 30.0) as u8;
            self.snapshot.usb_charging_cutoff_percent = pct;
            return vec![ViewAction::SetUsbChargingCutoff(pct)];
        }
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.usb_slider.debounce.deadline()
    }
}

fn cycle_optional_hz(current: Option<u32>, rates: &[u32]) -> Option<u32> {
    if rates.is_empty() {
        return None;
    }
    match current {
        None => Some(rates[0]),
        Some(cur) => {
            if let Some(idx) = rates.iter().position(|&r| r == cur) {
                rates.get(idx + 1).copied()
            } else {
                Some(rates[0])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn settings_window_matches_spec_and_emits_toggle_slider_and_footer_actions() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 480);
        assert!(ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Settings.Window");

        let mut view = SettingsWindowView::default();
        let frame = view.build_frame(&ctx, 1000.0);
        for aid in [
            ids::UPDATE_FREQUENCY,
            ids::USB_CHARGING_SLIDER,
            ids::PERSONALIZATION,
            ids::HOTKEYS,
            ids::HARDWARE_DIAGNOSTICS,
            ids::CHECK_UPDATES,
            ids::QUIT,
            "Settings.DebugLogging",
            "Settings.ExportConfig",
        ] {
            assert!(frame.find_control(aid).is_some(), "missing {aid}");
        }

        // Toggle debug logging.
        let dbg_rect = frame.find_control("Settings.DebugLogging").unwrap().rect;
        let pt = DipPoint::new(dbg_rect.center_x(), dbg_rect.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetDebugLogging(true)]
        );

        // Drag USB charging slider toward right edge (30%).
        let sl = frame.find_control(ids::USB_CHARGING_SLIDER).unwrap().rect;
        let _ = view.handle_pointer_down(
            DipPoint::new(sl.right() - 10.0, sl.center_y()),
            MouseButton::Left,
            &ctx,
        );
        let actions = view.handle_pointer_up(
            DipPoint::new(sl.right() - 10.0, sl.center_y()),
            MouseButton::Left,
            &ctx,
        );
        assert_eq!(actions, vec![ViewAction::SetUsbChargingCutoff(30)]);

        // Click Quit footer button.
        let q = frame.find_control(ids::QUIT).unwrap().rect;
        let qp = DipPoint::new(q.center_x(), q.center_y());
        let _ = view.handle_pointer_down(qp, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(qp, MouseButton::Left, &ctx),
            vec![ViewAction::QuitApplication]
        );

        // At clamped work-area height (e.g., 1080p @ 150% DPI), footer hit-testing matches clamped frame.
        let mut clamped_ctx = ctx.clone();
        clamped_ctx.max_work_height_dip = 620.0;
        let clamped_frame = view.build_frame(&clamped_ctx, clamped_ctx.max_work_height_dip);
        assert_eq!(clamped_frame.window_size.height, 620.0);
        let cq = clamped_frame.find_control(ids::QUIT).unwrap().rect;
        let cqp = DipPoint::new(cq.center_x(), cq.center_y());
        let _ = view.handle_pointer_down(cqp, MouseButton::Left, &clamped_ctx);
        assert_eq!(
            view.handle_pointer_up(cqp, MouseButton::Left, &clamped_ctx),
            vec![ViewAction::QuitApplication]
        );
    }
}
