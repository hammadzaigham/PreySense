//! `Settings.Window` native view (`Width=480`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `SettingsWindow.xaml` and Worker E2 requirements:
//! - Application: Run on Startup, Language selector (all 7 autonyms),
//!   Check for Updates frequency.
//! - Hardware & Battery: Battery Charge Limit (80%/100%), LCD Overdrive (capability-gated),
//!   USB Power-Off Charging slider (0–30%, step 10 via `SettingSliderRow` + debounce).
//! - Automatic Performance Mode: AC/Battery default mode selectors.
//! - Subwindow links: Personalization, Hotkeys, Hardware Diagnostics.
//! - Inset footer: equal `Check for Updates` and `Quit` actions (no duplicate version footer).

use std::time::Instant;

use preysense_contracts::{PowerMode, UpdateCheckFrequency};
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    Button, ButtonVariant, DropdownPopup, DropdownPopupState, InteractionState, RectangularSwitch,
    ScrollViewState, SettingActionRow, SettingDropdownRow, SettingSliderRow, SettingSwitchRow,
    WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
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
    links_card: DipRect,
    personalization_row: DipRect,
    hotkeys_row: DipRect,
    diagnostics_row: DipRect,
    btn_check_updates: DipRect,
    btn_quit: DipRect,
}

const SETTINGS_POPUP_NODE_BASE: u64 = 0x2100;
const SETTINGS_FOOTER_NODE_BASE: u64 = 0x2140;

fn hash_control_id(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (h & 0xFFFF_FFFF_FFFF_0000) | 0x2200
}
const POPUP_LANGUAGE: usize = 0;
const POPUP_UPDATE_FREQ: usize = 1;
const POPUP_BATTERY_MODE: usize = 2;
const POPUP_AC_MODE: usize = 3;

#[derive(Debug)]
pub struct SettingsWindowView {
    pub snapshot: SettingsSnapshot,
    usb_slider: SettingSliderRow,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    dragging_usb: bool,
    popup: DropdownPopupState,
    motion: MotionEngine,
    #[cfg(test)]
    ignore_os_reduced_motion: bool,
}

impl Default for SettingsWindowView {
    fn default() -> Self {
        Self::new(SettingsSnapshot::default())
    }
}

impl SettingsWindowView {
    pub fn new(snapshot: SettingsSnapshot) -> Self {
        let mut usb_slider =
            SettingSliderRow::new("", 0.0, 30.0, snapshot.usb_charging_cutoff_percent as f64);
        usb_slider.small_change = 10.0;
        usb_slider.large_change = 10.0;
        usb_slider.drag_snap_step = 10.0;
        usb_slider.step_increment = 10.0;
        usb_slider.unit = "%".to_string();
        usb_slider.automation_id = ids::USB_CHARGING_SLIDER.to_string();
        Self {
            snapshot,
            usb_slider,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            dragging_usb: false,
            popup: DropdownPopupState::default(),
            motion: MotionEngine::default(),
            #[cfg(test)]
            ignore_os_reduced_motion: false,
        }
    }

    fn sync_motion_allowed(&mut self, ctx: &ViewContext) {
        #[cfg(test)]
        let allowed = if self.ignore_os_reduced_motion {
            !ctx.reduced_motion
        } else {
            animations_allowed_for(ctx.reduced_motion)
        };
        #[cfg(not(test))]
        let allowed = animations_allowed_for(ctx.reduced_motion);
        self.motion.set_animations_allowed(allowed);
    }

    fn battery_modes(&self) -> impl Iterator<Item = PowerMode> + '_ {
        self.snapshot
            .available_modes
            .iter()
            .copied()
            .filter(|mode| !mode.requires_ac())
    }

    fn popup_meta(
        &self,
        key: usize,
        l: &SettingsLayout,
        ctx: &ViewContext,
    ) -> (DipRect, f32, Vec<String>, usize) {
        let combo = |row: DipRect, min_w: f32| {
            let w = min_w.max(110.0).min((row.width * 0.55).max(110.0));
            DipRect::new(
                row.right() - w,
                row.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
                w,
                SpacingTokens::DROPDOWN_HEIGHT,
            )
        };
        match key {
            POPUP_LANGUAGE => (
                combo(l.language_row, 155.0),
                155.0,
                all_locale_autonyms(),
                ctx.locale.index(),
            ),
            POPUP_UPDATE_FREQ => (
                combo(l.update_freq_row, 155.0),
                155.0,
                vec![
                    ctx.tr(StringKey::Update_Frequency_On_Startup).to_string(),
                    ctx.tr(StringKey::Update_Frequency_Daily).to_string(),
                    ctx.tr(StringKey::Update_Frequency_Weekly).to_string(),
                    ctx.tr(StringKey::Update_Frequency_Never).to_string(),
                ],
                Self::freq_index(self.snapshot.update_frequency),
            ),
            POPUP_BATTERY_MODE => {
                let items: Vec<String> = self
                    .battery_modes()
                    .map(|m| ctx.tr(power_mode_label_key(m)).to_string())
                    .collect();
                let sel = self
                    .battery_modes()
                    .position(|m| m == self.snapshot.battery_default_mode)
                    .unwrap_or(0);
                (combo(l.battery_mode_row, 170.0), 170.0, items, sel)
            }
            _ => {
                let items: Vec<String> = self
                    .snapshot
                    .available_modes
                    .iter()
                    .map(|m| ctx.tr(power_mode_label_key(*m)).to_string())
                    .collect();
                let sel = self
                    .snapshot
                    .available_modes
                    .iter()
                    .position(|&m| m == self.snapshot.ac_default_mode)
                    .unwrap_or(0);
                (combo(l.ac_mode_row, 170.0), 170.0, items, sel)
            }
        }
    }

    fn compute_popup(
        &self,
        key: usize,
        l: &SettingsLayout,
        win_size: DipSize,
        ctx: &ViewContext,
        scroll_y: f32,
    ) -> (DropdownPopup, Vec<String>, usize) {
        let (anchor, min_w, items, sel) = self.popup_meta(key, l, ctx);
        let popup = DropdownPopup::compute(
            anchor,
            DipRect::new(0.0, 0.0, win_size.width, win_size.height),
            SpacingTokens::TITLE_BAR_HEIGHT,
            min_w,
            items.len(),
            scroll_y,
        );
        (popup, items, sel)
    }

    fn apply_popup_selection(&mut self, key: usize, idx: usize) -> Option<ViewAction> {
        match key {
            POPUP_LANGUAGE => Locale::ALL.get(idx).copied().map(ViewAction::SetLanguage),
            POPUP_UPDATE_FREQ => {
                let next = Self::freq_from_index(idx);
                if self.snapshot.update_frequency != next {
                    self.snapshot.update_frequency = next;
                    Some(ViewAction::SetUpdateCheckFrequency(next))
                } else {
                    None
                }
            }
            // The host publishes the saved selection after the active source's
            // switch is confirmed. A queued or rejected request must not stick.
            POPUP_BATTERY_MODE => {
                let next = self.battery_modes().nth(idx)?;
                (self.snapshot.battery_default_mode != next)
                    .then_some(ViewAction::SetBatteryDefaultMode(next))
            }
            POPUP_AC_MODE => {
                let next = *self.snapshot.available_modes.get(idx)?;
                (self.snapshot.ac_default_mode != next)
                    .then_some(ViewAction::SetAcDefaultMode(next))
            }
            _ => None,
        }
    }

    pub fn set_snapshot(&mut self, mut snapshot: SettingsSnapshot) {
        let now = Instant::now();
        for (id, prev, next, enabled) in [
            (
                "Settings.RunOnStartup",
                self.snapshot.run_on_startup,
                snapshot.run_on_startup,
                snapshot.can_change_run_on_startup,
            ),
            (
                "Settings.BatteryChargeLimit",
                self.snapshot.battery_charge_limit_enabled,
                snapshot.battery_charge_limit_enabled,
                true,
            ),
            (
                "Settings.LcdOverdrive",
                self.snapshot.lcd_overdrive_enabled,
                snapshot.lcd_overdrive_enabled,
                snapshot.can_change_lcd_overdrive,
            ),
        ] {
            if prev != next && enabled {
                self.motion
                    .trigger_switch_progress(hash_control_id(id), prev, next, now);
            }
        }
        if self.dragging_usb && snapshot.can_change_usb_charging {
            snapshot.usb_charging_cutoff_percent = self.usb_slider.draft_value.round() as u8;
        } else {
            if self.dragging_usb {
                self.cancel_pointer();
            }
            self.usb_slider
                .set_value_from_code(snapshot.usb_charging_cutoff_percent as f64);
        }
        self.snapshot = snapshot;
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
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
        let row_gap = SpacingTokens::STANDARD_ROW_MARGIN_V;
        let inner_w = card_w - cp * 2.0;

        let mut y = 8.0_f32;

        // Card 1: Application (3 rows)
        let app_h = cp * 2.0 + row_h * 3.0 + row_gap * 2.0;
        let app_rel = DipRect::new(pad_x, y, card_w, app_h);
        y += app_h + gap;

        // Card 2: Battery & Hardware
        let hw_rows_h = row_h
            + row_gap
            + if self.snapshot.lcd_overdrive_available {
                row_h + row_gap
            } else {
                0.0
            }
            + 56.0;
        let hw_h = cp * 2.0 + hw_rows_h;
        let hw_rel = DipRect::new(pad_x, y, card_w, hw_h);
        y += hw_h + gap;

        // Card 3: Automatic Performance Mode (2 rows)
        let auto_h = cp * 2.0 + 24.0 + row_gap + row_h * 2.0 + row_gap;
        let auto_rel = DipRect::new(pad_x, y, card_w, auto_h);
        y += auto_h + gap;

        // Card 4: Secondary links
        let link_gap = SpacingTokens::STANDARD_ROW_MARGIN_V;
        let links_h = cp * 2.0 + row_h * 3.0 + link_gap * 2.0;
        let links_rel = DipRect::new(pad_x, y, card_w, links_h);
        y += links_h;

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
        ay += row_h + row_gap;
        let language_row = DipRect::new(app_card.x + cp, ay, inner_w, row_h);
        ay += row_h + row_gap;
        let update_freq_row = DipRect::new(app_card.x + cp, ay, inner_w, row_h);

        let hw_card = shift(hw_rel);
        let mut hy = hw_card.y + cp;
        let charge_limit_row = DipRect::new(hw_card.x + cp, hy, inner_w, row_h);
        hy += row_h + row_gap;
        let lcd_overdrive_row = if self.snapshot.lcd_overdrive_available {
            let r = DipRect::new(hw_card.x + cp, hy, inner_w, row_h);
            hy += row_h + row_gap;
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
        let mut my = auto_header.bottom() + row_gap;
        let battery_mode_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);
        my += row_h + row_gap;
        let ac_mode_row = DipRect::new(auto_card.x + cp, my, inner_w, row_h);

        let links_card = shift(links_rel);
        let personalization_row =
            DipRect::new(links_card.x + cp, links_card.y + cp, inner_w, row_h);
        let hotkeys_row = DipRect::new(
            links_card.x + cp,
            links_card.y + cp + row_h + link_gap,
            inner_w,
            row_h,
        );
        let diagnostics_row = DipRect::new(
            links_card.x + cp,
            links_card.y + cp + (row_h + link_gap) * 2.0,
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
            self.battery_modes().next().is_some(),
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
            ctx.tr(StringKey::Quit),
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
        .draw_with_motion(
            canvas,
            l.run_on_startup,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id("Settings.RunOnStartup"),
        )?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Language).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: all_locale_autonyms(),
            selected_index: ctx.locale.index(),
            min_dropdown_width: 155.0,
            popup_open: self.popup.is_open(POPUP_LANGUAGE),
            can_reset: false,
            state: self.state_for(crate::automation_ids::personalization::LANGUAGE, true),
            automation_id: crate::automation_ids::personalization::LANGUAGE.to_string(),
        }
        .draw_with_motion(
            canvas,
            l.language_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id(crate::automation_ids::personalization::LANGUAGE),
        )?;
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
            min_dropdown_width: 155.0,
            popup_open: self.popup.is_open(POPUP_UPDATE_FREQ),
            can_reset: false,
            state: self.state_for(ids::UPDATE_FREQUENCY, true),
            automation_id: ids::UPDATE_FREQUENCY.to_string(),
        }
        .draw_with_motion(
            canvas,
            l.update_freq_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id(ids::UPDATE_FREQUENCY),
        )?;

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
        .draw_with_motion(
            canvas,
            l.charge_limit_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id("Settings.BatteryChargeLimit"),
        )?;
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
            .draw_with_motion(
                canvas,
                lcd_r,
                &ctx.theme,
                ctx.locale.code(),
                &self.motion,
                hash_control_id("Settings.LcdOverdrive"),
            )?;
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

        // Card 3: Automatic Performance Mode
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
        let (_, _, battery_items, batt_idx) = self.popup_meta(POPUP_BATTERY_MODE, &l, ctx);
        let (_, _, ac_items, ac_idx) = self.popup_meta(POPUP_AC_MODE, &l, ctx);
        SettingDropdownRow {
            title: ctx.tr(StringKey::On_Battery).to_string(),
            state_text: String::new(),
            is_overridden: false,
            state: self.state_for("Settings.BatteryDefaultMode", !battery_items.is_empty()),
            items: battery_items,
            selected_index: batt_idx,
            min_dropdown_width: 170.0,
            popup_open: self.popup.is_open(POPUP_BATTERY_MODE),
            can_reset: false,
            automation_id: "Settings.BatteryDefaultMode".to_string(),
        }
        .draw_with_motion(
            canvas,
            l.battery_mode_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id("Settings.BatteryDefaultMode"),
        )?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::On_AC).to_string(),
            state_text: String::new(),
            is_overridden: false,
            state: self.state_for("Settings.AcDefaultMode", !ac_items.is_empty()),
            items: ac_items,
            selected_index: ac_idx,
            min_dropdown_width: 170.0,
            popup_open: self.popup.is_open(POPUP_AC_MODE),
            can_reset: false,
            automation_id: "Settings.AcDefaultMode".to_string(),
        }
        .draw_with_motion(
            canvas,
            l.ac_mode_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            hash_control_id("Settings.AcDefaultMode"),
        )?;

        // Card 4: Subwindow links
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
            .draw_with_motion(
                canvas,
                rect,
                &ctx.theme,
                ctx.locale.code(),
                &self.motion,
                hash_control_id(id),
            )?;
        }

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        // Pinned footer: Check for Updates + Quit (no duplicate version footer!)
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
        let mut quit_btn = Button::subtle_danger(ctx.tr(StringKey::Quit));
        quit_btn.icon_key = Some("Lucide.Power");
        quit_btn.state = self.state_for(ids::QUIT, true);
        let footer = WindowFooterSurface {
            buttons: vec![check_btn, quit_btn],
        };
        footer.draw_with_motion(
            canvas,
            l.footer_rect,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            SETTINGS_FOOTER_NODE_BASE,
        )?;

        if let Some((key, progress, _)) = self
            .popup
            .render_target(&self.motion, SETTINGS_POPUP_NODE_BASE)
        {
            let (popup, items, sel) =
                self.compute_popup(key, &l, frame.window_size, ctx, self.popup.scroll_y);
            popup.draw_animated(
                canvas,
                &ctx.theme,
                ctx.locale.code(),
                &items,
                Some(sel),
                self.popup.hovered_index,
                progress,
            )?;
        }
        Ok(())
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn has_open_popup(&self) -> bool {
        self.popup.open_key().is_some()
    }

    fn is_popup_item_hovered(&self) -> bool {
        self.popup.hovered_index.is_some()
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        if std::mem::take(&mut self.dragging_usb) {
            self.usb_slider.debounce.set_drag_active(false);
            let committed = self.usb_slider.committed_value;
            self.usb_slider.set_value_from_code(committed);
            self.snapshot.usb_charging_cutoff_percent = committed.round() as u8;
        }
        self.popup = DropdownPopupState::default();
        self.motion.clear_all();
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        self.sync_motion_allowed(ctx);
        if self.dragging_usb {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let next = self
                .usb_slider
                .drag_to_x(l.usb_slider_track, pt.x, Instant::now());
            self.snapshot.usb_charging_cutoff_percent = next.round() as u8;
            return true;
        }
        if let Some(key) = self.popup.open_key() {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
            let next_h = popup.hit(pt);
            if next_h != self.popup.hovered_index {
                self.popup.hovered_index = next_h;
                return true;
            }
            return false;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            let prev = std::mem::replace(&mut self.hovered_id, next.clone());
            let now = Instant::now();
            for id in [prev, next].into_iter().flatten() {
                let prev_st = InteractionState {
                    hovered: self.hovered_id.as_deref() != Some(id.as_str()),
                    pressed: self.pressed_id.as_deref() == Some(id.as_str()),
                    disabled: false,
                    keyboard_focused: false,
                };
                let next_st = self.state_for(&id, true);
                let node_id = hash_control_id(&id);
                match id.as_str() {
                    "Settings.RunOnStartup" => {
                        let checked = self.snapshot.run_on_startup;
                        let sw = RectangularSwitch {
                            checked,
                            on_text: None,
                            off_text: None,
                            state: next_st,
                            automation_id: id,
                        };
                        sw.animate_interaction(
                            &mut self.motion,
                            node_id,
                            checked,
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    "Settings.BatteryChargeLimit" => {
                        let checked = self.snapshot.battery_charge_limit_enabled;
                        let sw = RectangularSwitch {
                            checked,
                            on_text: Some("80%".to_string()),
                            off_text: Some("100%".to_string()),
                            state: next_st,
                            automation_id: id,
                        };
                        sw.animate_interaction(
                            &mut self.motion,
                            node_id,
                            checked,
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    "Settings.LcdOverdrive" => {
                        let checked = self.snapshot.lcd_overdrive_enabled;
                        let sw = RectangularSwitch {
                            checked,
                            on_text: None,
                            off_text: None,
                            state: next_st,
                            automation_id: id,
                        };
                        sw.animate_interaction(
                            &mut self.motion,
                            node_id,
                            checked,
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    ids::UPDATE_FREQUENCY
                    | "Settings.BatteryDefaultMode"
                    | "Settings.AcDefaultMode"
                    | crate::automation_ids::personalization::LANGUAGE => {
                        let dd = SettingDropdownRow {
                            title: String::new(),
                            state_text: String::new(),
                            is_overridden: false,
                            items: Vec::new(),
                            selected_index: 0,
                            min_dropdown_width: 0.0,
                            popup_open: false,
                            can_reset: false,
                            state: next_st,
                            automation_id: id,
                        };
                        dd.animate_interaction(&mut self.motion, node_id, prev_st, &ctx.theme, now);
                    }
                    ids::PERSONALIZATION | ids::HOTKEYS | ids::HARDWARE_DIAGNOSTICS => {
                        let mut btn = Button::new("", ButtonVariant::Standard);
                        btn.state = next_st;
                        btn.animate_interaction(
                            &mut self.motion,
                            node_id,
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    ids::CHECK_UPDATES => {
                        let mut btn = Button::new(
                            "",
                            if self.snapshot.update_available {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Standard
                            },
                        );
                        btn.state = next_st;
                        btn.animate_interaction(
                            &mut self.motion,
                            preysense_ui::motion::control_child_node_id(
                                SETTINGS_FOOTER_NODE_BASE,
                                0,
                            ),
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    ids::QUIT => {
                        let mut btn = Button::subtle_danger("");
                        btn.state = next_st;
                        btn.animate_interaction(
                            &mut self.motion,
                            preysense_ui::motion::control_child_node_id(
                                SETTINGS_FOOTER_NODE_BASE,
                                1,
                            ),
                            prev_st,
                            &ctx.theme,
                            now,
                        );
                    }
                    _ => {}
                }
            }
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
        self.sync_motion_allowed(ctx);
        if button != MouseButton::Left {
            return Vec::new();
        }
        let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if let Some(key) = self.popup.open_key() {
            let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
            let now = Instant::now();
            self.popup.last_popup = Some((key, popup));
            if let Some(idx) = popup.hit(pt) {
                self.popup
                    .dismiss(&mut self.motion, SETTINGS_POPUP_NODE_BASE, now);
                return self.apply_popup_selection(key, idx).into_iter().collect();
            }
            self.popup
                .dismiss(&mut self.motion, SETTINGS_POPUP_NODE_BASE, now);
            return Vec::new();
        }
        if self.snapshot.can_change_usb_charging
            && l.scroll_viewport.contains(pt)
            && l.usb_slider_track.contains(pt)
        {
            self.dragging_usb = true;
            let next = self
                .usb_slider
                .drag_to_x(l.usb_slider_track, pt.x, Instant::now());
            self.snapshot.usb_charging_cutoff_percent = next.round() as u8;
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        self.pressed_id = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        if button != MouseButton::Left {
            return Vec::new();
        }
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
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }

        let now = Instant::now();
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Settings)],
            "Settings.RunOnStartup" => {
                let prev = self.snapshot.run_on_startup;
                let next = !prev;
                self.snapshot.run_on_startup = next;
                let st = self.state_for("Settings.RunOnStartup", true);
                let sw = RectangularSwitch {
                    checked: next,
                    on_text: None,
                    off_text: None,
                    state: st,
                    automation_id: "Settings.RunOnStartup".to_string(),
                };
                sw.animate_interaction(
                    &mut self.motion,
                    hash_control_id("Settings.RunOnStartup"),
                    prev,
                    st,
                    &ctx.theme,
                    now,
                );
                vec![ViewAction::SetRunOnStartup(next)]
            }
            crate::automation_ids::personalization::LANGUAGE => {
                self.popup.toggle(
                    &mut self.motion,
                    SETTINGS_POPUP_NODE_BASE,
                    POPUP_LANGUAGE,
                    now,
                );
                Vec::new()
            }
            ids::UPDATE_FREQUENCY => {
                self.popup.toggle(
                    &mut self.motion,
                    SETTINGS_POPUP_NODE_BASE,
                    POPUP_UPDATE_FREQ,
                    now,
                );
                Vec::new()
            }
            "Settings.BatteryChargeLimit" => {
                let prev = self.snapshot.battery_charge_limit_enabled;
                let next = !prev;
                self.snapshot.battery_charge_limit_enabled = next;
                let st = self.state_for("Settings.BatteryChargeLimit", true);
                let sw = RectangularSwitch {
                    checked: next,
                    on_text: Some("80%".to_string()),
                    off_text: Some("100%".to_string()),
                    state: st,
                    automation_id: "Settings.BatteryChargeLimit".to_string(),
                };
                sw.animate_interaction(
                    &mut self.motion,
                    hash_control_id("Settings.BatteryChargeLimit"),
                    prev,
                    st,
                    &ctx.theme,
                    now,
                );
                vec![ViewAction::SetBatteryChargeLimit(next)]
            }
            "Settings.LcdOverdrive" => {
                let prev = self.snapshot.lcd_overdrive_enabled;
                let next = !prev;
                self.snapshot.lcd_overdrive_enabled = next;
                let st = self.state_for("Settings.LcdOverdrive", true);
                let sw = RectangularSwitch {
                    checked: next,
                    on_text: None,
                    off_text: None,
                    state: st,
                    automation_id: "Settings.LcdOverdrive".to_string(),
                };
                sw.animate_interaction(
                    &mut self.motion,
                    hash_control_id("Settings.LcdOverdrive"),
                    prev,
                    st,
                    &ctx.theme,
                    now,
                );
                vec![ViewAction::SetLcdOverdrive(next)]
            }
            "Settings.BatteryDefaultMode" if self.battery_modes().next().is_some() => {
                self.popup.toggle(
                    &mut self.motion,
                    SETTINGS_POPUP_NODE_BASE,
                    POPUP_BATTERY_MODE,
                    now,
                );
                Vec::new()
            }
            "Settings.AcDefaultMode" if !self.snapshot.available_modes.is_empty() => {
                self.popup.toggle(
                    &mut self.motion,
                    SETTINGS_POPUP_NODE_BASE,
                    POPUP_AC_MODE,
                    now,
                );
                Vec::new()
            }
            ids::PERSONALIZATION => vec![ViewAction::OpenWindow(WindowSurfaceId::Personalization)],
            ids::HOTKEYS => vec![ViewAction::OpenWindow(WindowSurfaceId::Hotkeys)],
            ids::HARDWARE_DIAGNOSTICS => vec![ViewAction::OpenWindow(WindowSurfaceId::Diagnostics)],
            ids::CHECK_UPDATES => vec![ViewAction::CheckForUpdates],
            ids::QUIT => vec![ViewAction::QuitApplication],
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        if self.dragging_usb {
            return false;
        }
        if let Some(key) = self.popup.open_key() {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                return self.popup.scroll_by(&popup, delta_notches);
            }
            self.sync_motion_allowed(ctx);
            self.popup
                .dismiss(&mut self.motion, SETTINGS_POPUP_NODE_BASE, Instant::now());
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, ctx: &ViewContext) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        if let Some(pkey) = self.popup.open_key() {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (_, items, sel) = self.compute_popup(pkey, &l, win_size, ctx, self.popup.scroll_y);
            let cur = self.popup.hovered_index.unwrap_or(sel);
            match key {
                vk::ESCAPE => {
                    self.popup
                        .dismiss(&mut self.motion, SETTINGS_POPUP_NODE_BASE, Instant::now());
                    return Vec::new();
                }
                vk::UP => {
                    self.popup.hovered_index = Some(cur.saturating_sub(1));
                    return Vec::new();
                }
                vk::DOWN => {
                    self.popup.hovered_index = Some((cur + 1).min(items.len().saturating_sub(1)));
                    return Vec::new();
                }
                vk::RETURN => {
                    self.popup
                        .dismiss(&mut self.motion, SETTINGS_POPUP_NODE_BASE, Instant::now());
                    return self.apply_popup_selection(pkey, cur).into_iter().collect();
                }
                _ => return Vec::new(),
            }
        }
        match key {
            vk::ESCAPE => vec![ViewAction::CloseWindow(WindowSurfaceId::Settings)],
            _ => Vec::new(),
        }
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        self.popup
            .clear_settled(&self.motion, SETTINGS_POPUP_NODE_BASE);
        if let Some(committed) = self.usb_slider.poll_commit(now) {
            let pct = committed.round().clamp(0.0, 30.0) as u8;
            self.snapshot.usb_charging_cutoff_percent = pct;
            return vec![ViewAction::SetUsbChargingCutoff(pct)];
        }
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let a = self.usb_slider.debounce.deadline();
        let b = self.motion.next_deadline(Instant::now());
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn mode_selectors_wait_for_confirmation_and_filter_ac_only_battery_choices() {
        let mut view = SettingsWindowView::new(SettingsSnapshot {
            available_modes: vec![PowerMode::Turbo, PowerMode::Eco, PowerMode::Quiet],
            ..Default::default()
        });
        assert!(matches!(
            view.apply_popup_selection(POPUP_BATTERY_MODE, 1),
            Some(ViewAction::SetBatteryDefaultMode(PowerMode::Quiet))
        ));
        assert!(view.apply_popup_selection(POPUP_BATTERY_MODE, 2).is_none());
        assert!(matches!(
            view.apply_popup_selection(POPUP_AC_MODE, 0),
            Some(ViewAction::SetAcDefaultMode(PowerMode::Turbo))
        ));
        assert_eq!(view.snapshot.battery_default_mode, PowerMode::Eco);
        assert_eq!(view.snapshot.ac_default_mode, PowerMode::Balanced);
    }

    #[test]
    fn usb_drag_survives_refresh_but_cancels_on_capture_or_capability_loss() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = SettingsWindowView::default();
        let (_, layout) = view.compute_layout(&ctx, ctx.max_work_height_dip);
        let track = layout.usb_slider_track;
        let pt = DipPoint::new(track.right() - 5.0, track.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        view.set_snapshot(SettingsSnapshot::default());
        assert_eq!(view.usb_slider.draft_value, 30.0);
        assert!(
            view.handle_pointer_up(pt, MouseButton::Right, &ctx)
                .is_empty()
        );
        assert!(view.dragging_usb);
        view.cancel_pointer();
        assert_eq!(view.usb_slider.draft_value, 0.0);
        assert!(!view.usb_slider.debounce.has_pending());
        assert!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx)
                .is_empty()
        );

        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        view.set_snapshot(SettingsSnapshot {
            can_change_usb_charging: false,
            ..Default::default()
        });
        assert!(!view.dragging_usb);
        assert!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx)
                .is_empty()
        );
    }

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
            "Settings.RunOnStartup",
            crate::automation_ids::personalization::LANGUAGE,
            ids::UPDATE_FREQUENCY,
            "Settings.BatteryChargeLimit",
            ids::USB_CHARGING_SLIDER,
            "Settings.BatteryDefaultMode",
            "Settings.AcDefaultMode",
            ids::PERSONALIZATION,
            ids::HOTKEYS,
            ids::HARDWARE_DIAGNOSTICS,
            ids::CHECK_UPDATES,
            ids::QUIT,
        ] {
            assert!(frame.find_control(aid).is_some(), "missing {aid}");
        }
        for removed in [
            "Settings.StartMinimized",
            "Settings.MinimizeToTray",
            "Settings.BatteryAutoRefresh",
            "Settings.AcAutoRefresh",
            "Settings.DebugLogging",
            "Settings.ExportConfig",
            "Settings.ResetConfig",
        ] {
            assert!(
                frame.find_control(removed).is_none(),
                "removed control still present: {removed}"
            );
        }

        // Toggle Run on Startup.
        let run_rect = frame.find_control("Settings.RunOnStartup").unwrap().rect;
        let pt = DipPoint::new(run_rect.center_x(), run_rect.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetRunOnStartup(true)]
        );

        // Toggle Battery Charge Limit.
        let charge_rect = frame
            .find_control("Settings.BatteryChargeLimit")
            .unwrap()
            .rect;
        let cp = DipPoint::new(charge_rect.center_x(), charge_rect.center_y());
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(cp, MouseButton::Left, &ctx),
            vec![ViewAction::SetBatteryChargeLimit(true)]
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
        clamped_ctx.max_work_height_dip = 460.0;
        let clamped_frame = view.build_frame(&clamped_ctx, clamped_ctx.max_work_height_dip);
        assert_eq!(clamped_frame.window_size.height, 460.0);
        let cq = clamped_frame.find_control(ids::QUIT).unwrap().rect;
        let cqp = DipPoint::new(cq.center_x(), cq.center_y());
        assert!(!view.handle_mouse_wheel(cqp, -1.0, &clamped_ctx));
        let _ = view.handle_pointer_down(cqp, MouseButton::Left, &clamped_ctx);
        assert_eq!(
            view.handle_pointer_up(cqp, MouseButton::Left, &clamped_ctx),
            vec![ViewAction::QuitApplication]
        );

        // Clicking Language opens an animated dropdown popup instead of silently cycling;
        // picking an item emits SetLanguage and dismisses smoothly.
        let lang_r = frame
            .find_control(crate::automation_ids::personalization::LANGUAGE)
            .unwrap()
            .rect;
        let lpt = DipPoint::new(lang_r.center_x(), lang_r.center_y());
        let _ = view.handle_pointer_down(lpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(lpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert_eq!(view.popup.open_key(), Some(POPUP_LANGUAGE));
        let (_, l) = view.compute_layout(&ctx, 1000.0);
        let (popup, _, _) = view.compute_popup(POPUP_LANGUAGE, &l, frame.window_size, &ctx, 0.0);
        let item1 = popup.row_rect(1);
        let ipt = DipPoint::new(item1.center_x(), item1.center_y());
        assert_eq!(
            view.handle_pointer_down(ipt, MouseButton::Left, &ctx),
            vec![ViewAction::SetLanguage(Locale::ALL[1])]
        );
        assert!(view.popup.open_key().is_none());
    }

    #[test]
    fn settings_has_single_auto_refresh_contract_and_disabled_controls_reject_input() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let default_snap = SettingsSnapshot::default();
        let mut view = SettingsWindowView::new(SettingsSnapshot {
            can_change_run_on_startup: false,
            lcd_overdrive_available: true,
            can_change_lcd_overdrive: false,
            can_change_usb_charging: false,
            available_modes: Vec::new(),
            ..default_snap
        });
        let frame = view.build_frame(&ctx, 1000.0);
        assert!(frame.find_control("Settings.BatteryAutoRefresh").is_none());
        assert!(frame.find_control("Settings.AcAutoRefresh").is_none());

        for disabled_id in [
            "Settings.RunOnStartup",
            "Settings.LcdOverdrive",
            ids::USB_CHARGING_SLIDER,
            "Settings.BatteryDefaultMode",
            "Settings.AcDefaultMode",
        ] {
            let ctrl = frame.find_control(disabled_id).unwrap();
            assert!(!ctrl.is_enabled, "{disabled_id} should be disabled");
            let pt = DipPoint::new(ctrl.rect.center_x(), ctrl.rect.center_y());
            assert!(!view.handle_pointer_move(pt, &ctx));
            assert!(
                view.handle_pointer_down(pt, MouseButton::Left, &ctx)
                    .is_empty()
            );
            assert!(view.pressed_id.is_none());
            assert!(
                view.handle_pointer_up(pt, MouseButton::Left, &ctx)
                    .is_empty()
            );
        }
        assert!(!view.dragging_usb);
    }

    #[test]
    fn settings_switch_click_and_rollback_immediately_drive_switch_spring() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = SettingsWindowView {
            ignore_os_reduced_motion: true,
            ..Default::default()
        };
        view.motion.set_animations_allowed(true);
        let frame = view.build_frame(&ctx, 1000.0);
        let run_rect = frame.find_control("Settings.RunOnStartup").unwrap().rect;
        let pt = DipPoint::new(run_rect.center_x(), run_rect.center_y());
        let nid = hash_control_id("Settings.RunOnStartup");

        // Hover seeds an inactive spring at checked=false (0.0).
        let _ = view.handle_pointer_move(pt, &ctx);
        assert_eq!(view.motion.switch_visual(nid, false, false, false).pos, 0.0);

        // Click immediately redirects the live spring toward checked=true (1.0).
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        let actions = view.handle_pointer_up(pt, MouseButton::Left, &ctx);
        assert_eq!(actions, vec![ViewAction::SetRunOnStartup(true)]);
        assert_eq!(view.motion.switch_visual(nid, true, false, false).target, 1.0);
        assert!(view.motion.has_active());

        // Rollback via set_snapshot redirects back toward 0.0.
        view.set_snapshot(SettingsSnapshot {
            run_on_startup: false,
            ..Default::default()
        });
        assert_eq!(view.motion.switch_visual(nid, false, false, false).target, 0.0);
    }
}
