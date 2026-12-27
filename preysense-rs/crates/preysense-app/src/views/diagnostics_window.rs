//! `Diagnostics.Window` native view (`Width=620`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `DiagnosticsWindow.xaml` and `DESIGN.md`:
//! - Fixed collection time + Refresh button above the scroll area.
//! - All 7 collapsible expanders (`System Information` expanded by default;
//!   `CPU & Power Limits`, `GPU & Display`, `Fans & Thermal`, `Battery & AC Adapter`,
//!   `Lighting & Embedded Controller`, `Initialization Failures` collapsed by default,
//!   auto-expanding `Initialization Failures` when failures appear).
//! - 3-state capability badges (`Available`, `Unavailable`, `TemporarilyInaccessible`).
//! - Logging section (Debug Logging switch, Open Logs, Clear Logs).
//! - Footer actions: Run/Generate Report, Copy Sanitized Report, Export Sanitized Report.

use preysense_contracts::RuntimeCapabilityState;
use preysense_core::diagnostics::{HardwareDiagnosticsReport, format_diagnostics_markdown};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, RectangularSwitch, ScrollViewState, SettingSwitchRow,
    ThemedIcon, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::diagnostic_sanitizer::sanitize_diagnostic_text;
use crate::diagnostics_view_state::{DiagnosticsExpansionState, DiagnosticsSection};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_capability_badge,
    draw_section_header, draw_title_bar, draw_wrapped_text, footer_rect_for_window,
    title_bar_close_record, vk,
};

/// Canonical 7 collapsible expander sections matching `DiagnosticsWindow.xaml`.
pub const DIAGNOSTICS_SECTIONS: [(DiagnosticsSection, &str, &str, StringKey); 7] = [
    (
        DiagnosticsSection::SystemInformation,
        "Diagnostics.ExpSystem",
        "Lucide.Laptop",
        StringKey::System_Information,
    ),
    (
        DiagnosticsSection::CpuAndPowerLimits,
        "Diagnostics.ExpCpuPower",
        "Lucide.Cpu",
        StringKey::Diag_Section_CpuPower,
    ),
    (
        DiagnosticsSection::GpuAndDisplay,
        "Diagnostics.ExpGpuDisplay",
        "Lucide.Monitor",
        StringKey::Diag_Section_GpuDisplay,
    ),
    (
        DiagnosticsSection::FansAndThermal,
        "Diagnostics.ExpFansThermal",
        "Lucide.Fan",
        StringKey::Diag_Section_FansThermal,
    ),
    (
        DiagnosticsSection::BatteryAndAcAdapter,
        "Diagnostics.ExpBatteryAc",
        "Lucide.BatteryCharging",
        StringKey::Diag_Section_BatteryAc,
    ),
    (
        DiagnosticsSection::LightingAndEc,
        "Diagnostics.ExpLightingEc",
        "Lucide.Keyboard",
        StringKey::Diag_Section_LightingEc,
    ),
    (
        DiagnosticsSection::InitializationFailures,
        "Diagnostics.ExpFailures",
        "Lucide.TriangleAlert",
        StringKey::Initialization_Failures,
    ),
];

#[derive(Debug, Clone)]
pub struct DiagnosticsSnapshot {
    pub report: Option<HardwareDiagnosticsReport>,
    pub last_collected_text: Option<String>,
    pub is_loading: bool,
    pub error_message: Option<String>,
    pub debug_logging_enabled: bool,
    pub log_size_text: String,
}

impl Default for DiagnosticsSnapshot {
    fn default() -> Self {
        Self {
            report: None,
            last_collected_text: None,
            is_loading: false,
            error_message: None,
            debug_logging_enabled: false,
            log_size_text: "0 KB".to_string(),
        }
    }
}

#[derive(Debug)]
struct ExpanderLayout {
    section: DiagnosticsSection,
    automation_id: &'static str,
    icon_key: &'static str,
    title_key: StringKey,
    card_rect: DipRect,
    header_rect: DipRect,
    body_rows: Vec<(String, String)>,
    capabilities: Vec<(String, RuntimeCapabilityState)>,
}

#[derive(Debug)]
struct DiagnosticsLayout {
    header_rect: DipRect,
    refresh_btn: DipRect,
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    expanders: Vec<ExpanderLayout>,
    logging_card: DipRect,
    debug_log_row: DipRect,
    open_logs_btn: DipRect,
    clear_logs_btn: DipRect,
    btn_run: DipRect,
    btn_copy: DipRect,
    btn_export: DipRect,
}

#[derive(Debug)]
pub struct DiagnosticsWindowView {
    pub snapshot: DiagnosticsSnapshot,
    pub expansion: DiagnosticsExpansionState,
    prev_had_failures: bool,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    scrollbar_hovered: bool,
    dragging_scrollbar: bool,
    scrollbar_drag_offset_y: f32,
}

impl Default for DiagnosticsWindowView {
    fn default() -> Self {
        Self::new(DiagnosticsSnapshot::default())
    }
}

#[derive(Debug, Default)]
struct SectionContent {
    rows: Vec<(String, String)>,
    capabilities: Vec<(String, RuntimeCapabilityState)>,
}

impl DiagnosticsWindowView {
    pub fn new(snapshot: DiagnosticsSnapshot) -> Self {
        let has_failures = snapshot
            .report
            .as_ref()
            .is_some_and(|r| !r.failures.is_empty());
        Self {
            snapshot,
            expansion: DiagnosticsExpansionState::new(has_failures),
            prev_had_failures: has_failures,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            scrollbar_hovered: false,
            dragging_scrollbar: false,
            scrollbar_drag_offset_y: 0.0,
        }
    }

    /// Updates report snapshot while preserving user-toggled expansion flags and
    /// auto-expanding `InitializationFailures` only when new failures appear.
    pub fn apply_report_snapshot(&mut self, snapshot: DiagnosticsSnapshot) {
        let has_failures = snapshot
            .report
            .as_ref()
            .is_some_and(|r| !r.failures.is_empty());
        self.expansion
            .on_refresh(self.prev_had_failures, has_failures);
        self.prev_had_failures = has_failures;
        self.snapshot = snapshot;
    }

    /// Produces a PII/secret-sanitized Markdown diagnostics report.
    pub fn sanitized_report_markdown(
        &self,
        user_name: Option<&str>,
        machine_name: Option<&str>,
        user_profile: Option<&str>,
        local_app_data: Option<&str>,
        app_data: Option<&str>,
    ) -> Option<String> {
        let report = self.snapshot.report.as_ref()?;
        let raw = format_diagnostics_markdown(report);
        Some(sanitize_diagnostic_text(
            &raw,
            user_name,
            machine_name,
            user_profile,
            local_app_data,
            app_data,
        ))
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn section_content(&self, section: DiagnosticsSection, ctx: &ViewContext) -> SectionContent {
        let Some(r) = self.snapshot.report.as_ref() else {
            return SectionContent::default();
        };
        let na = ctx.tr(StringKey::Diag_Unavailable).to_string();
        match section {
            DiagnosticsSection::SystemInformation => {
                let rows = vec![
                    (
                        ctx.tr(StringKey::Manufacturer_and_Model).to_string(),
                        format!("{} {}", r.manufacturer, r.model),
                    ),
                    (
                        ctx.tr(StringKey::BIOS_Version).to_string(),
                        r.bios_version.clone(),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_Motherboard).to_string(),
                        r.motherboard.clone(),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_EcFirmware).to_string(),
                        r.ec_firmware_version.clone(),
                    ),
                    (
                        ctx.tr(StringKey::Windows_Version).to_string(),
                        r.windows_version.clone(),
                    ),
                    ("PreySense".to_string(), r.preysense_version.clone()),
                    (
                        ctx.tr(StringKey::CPU_Model).to_string(),
                        r.cpu_model.clone(),
                    ),
                    (
                        ctx.tr(StringKey::GPU_Models).to_string(),
                        r.gpu_models.join(", "),
                    ),
                    (
                        ctx.tr(StringKey::Diag_ModeAndPower).to_string(),
                        format!("{} / {}", r.active_performance_mode, r.power_source),
                    ),
                ];
                let capabilities = r
                    .capabilities
                    .iter()
                    .map(|c| (c.key.clone(), c.status.to_runtime_state()))
                    .collect();
                SectionContent { rows, capabilities }
            }
            DiagnosticsSection::CpuAndPowerLimits => {
                let c = &r.cpu_power;
                let rows = vec![
                    (
                        ctx.tr(StringKey::Diag_Configured).to_string(),
                        format!(
                            "PL1 {} / PL2 {}",
                            c.configured_pl1_watts
                                .map(|w| format!("{w} W"))
                                .unwrap_or_else(|| na.clone()),
                            c.configured_pl2_watts
                                .map(|w| format!("{w} W"))
                                .unwrap_or_else(|| na.clone()),
                        ),
                    ),
                    (
                        ctx.tr(StringKey::Diag_ConfiguredTau).to_string(),
                        c.configured_tau_seconds
                            .map(|s| format!("{s} s"))
                            .unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_MsrMmioLocks).to_string(),
                        format!(
                            "MSR {} / MMIO {}",
                            lock_text(c.msr_locked, ctx),
                            lock_text(c.mmio_locked, ctx),
                        ),
                    ),
                    ("Interfaces".to_string(), c.available_interfaces.clone()),
                ];
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
            DiagnosticsSection::GpuAndDisplay => {
                let g = &r.gpu_display;
                let rows = vec![
                    (
                        ctx.tr(StringKey::Diag_Label_CurrentGpuMode).to_string(),
                        g.current_gpu_mode.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_DdsMux).to_string(),
                        g.dds_capability.clone(),
                    ),
                    ("BIOS MUX".to_string(), g.bios_mux_capability.clone()),
                    (
                        ctx.tr(StringKey::Diag_Label_DisplayPanel).to_string(),
                        g.display_panel.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_CurrentRefresh).to_string(),
                        g.current_refresh_rate.clone().unwrap_or_else(|| na.clone()),
                    ),
                ];
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
            DiagnosticsSection::FansAndThermal => {
                let f = &r.fans_thermal;
                let rows = vec![
                    (
                        ctx.tr(StringKey::Diag_Label_FanBackend).to_string(),
                        f.fan_control_backend.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_CoolingVariant).to_string(),
                        f.cooling_variant.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_CurrentRpm).to_string(),
                        format!(
                            "CPU {} / GPU {}",
                            f.current_cpu_rpm
                                .map(|v| format!("{v} RPM"))
                                .unwrap_or_else(|| na.clone()),
                            f.current_gpu_rpm
                                .map(|v| format!("{v} RPM"))
                                .unwrap_or_else(|| na.clone()),
                        ),
                    ),
                ];
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
            DiagnosticsSection::BatteryAndAcAdapter => {
                let b = &r.battery_ac;
                let rows = vec![
                    (
                        ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
                        b.battery_charge_limit_percent
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_BatteryHealth).to_string(),
                        b.battery_health_percent
                            .map(|p| format!("{p:.1}%"))
                            .unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_CycleCount).to_string(),
                        b.cycle_count
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| na.clone()),
                    ),
                ];
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
            DiagnosticsSection::LightingAndEc => {
                let l = &r.lighting_ec;
                let rows = vec![
                    (
                        ctx.tr(StringKey::Diag_Label_EcFirmware).to_string(),
                        l.ec_firmware_version.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_EcChip).to_string(),
                        l.ec_chip_id.clone().unwrap_or_else(|| na.clone()),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_BacklightTimeout).to_string(),
                        l.backlight_timeout_seconds
                            .map(|s| format!("{s} s"))
                            .unwrap_or_else(|| na.clone()),
                    ),
                ];
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
            DiagnosticsSection::InitializationFailures => {
                let mut rows = Vec::new();
                if r.failures.is_empty() && r.runtime_warnings.is_empty() {
                    rows.push((
                        ctx.tr(StringKey::No_Failures_Reported).to_string(),
                        String::new(),
                    ));
                } else {
                    for f in &r.failures {
                        rows.push(("Error".to_string(), f.clone()));
                    }
                    for w in &r.runtime_warnings {
                        rows.push(("Warning".to_string(), w.clone()));
                    }
                }
                SectionContent {
                    rows,
                    capabilities: Vec::new(),
                }
            }
        }
    }

    fn scroll_state_for(scroll_y: f32, viewport: DipRect, content_height: f32) -> ScrollViewState {
        let max_scroll = (content_height - viewport.height).max(0.0);
        ScrollViewState {
            scroll_y: scroll_y.clamp(0.0, max_scroll),
            viewport_height: viewport.height,
            content_height,
        }
    }

    fn scrollbar_track_rect(viewport: DipRect) -> DipRect {
        DipRect::new(
            viewport.right() - 10.0,
            viewport.y + 4.0,
            8.0,
            (viewport.height - 8.0).max(0.0),
        )
    }

    fn scrollbar_hit_rect(track: DipRect) -> DipRect {
        DipRect::new(track.x - 4.0, track.y, track.width + 6.0, track.height)
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, DiagnosticsLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let gap = SpacingTokens::MAIN_SECTION_MARGIN;
        let top_bar_h = 34.0_f32;

        let mut expanders = Vec::with_capacity(DIAGNOSTICS_SECTIONS.len());
        let mut rel_y = 8.0_f32;
        for (section, auto_id, icon_key, title_key) in DIAGNOSTICS_SECTIONS {
            let expanded = self.expansion.is_expanded(section);
            let content = self.section_content(section, ctx);
            let body_h = if expanded {
                10.0 + content.rows.len() as f32 * 20.0 + content.capabilities.len() as f32 * 24.0
            } else {
                0.0
            };
            let card_h = cp * 2.0 + 22.0 + body_h;
            expanders.push(ExpanderLayout {
                section,
                automation_id: auto_id,
                icon_key,
                title_key,
                card_rect: DipRect::new(pad_x, rel_y, card_w, card_h),
                header_rect: DipRect::new(pad_x + cp, rel_y + cp, inner_w, 22.0),
                body_rows: content.rows,
                capabilities: content.capabilities,
            });
            rel_y += card_h + gap;
        }

        let logging_h = cp * 2.0 + 22.0 + 34.0 + 8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT;
        let logging_rel_y = rel_y;
        let content_height = logging_rel_y + logging_h + 10.0;

        let footer_h = WindowFooterSurface::desired_height();
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + top_bar_h
            + content_height
            + footer_h
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical();
        let win_size = ctx.clamp_content_size(win_w, total, max_work_height_dip);
        let footer_rect = footer_rect_for_window(win_size);
        let header_rect = DipRect::new(pad_x, SpacingTokens::TITLE_BAR_HEIGHT, card_w, top_bar_h);
        let refresh_btn = DipRect::new(header_rect.right() - 96.0, header_rect.y + 3.0, 96.0, 28.0);
        let scroll_viewport = DipRect::new(
            0.0,
            header_rect.bottom(),
            win_w,
            (footer_rect.y - SpacingTokens::WINDOW_FOOTER_MARGIN.top - header_rect.bottom())
                .max(0.0),
        );

        let sc = Self::scroll_state_for(self.scroll.scroll_y, scroll_viewport, content_height);
        let oy = header_rect.bottom() - sc.scroll_y;
        for exp in &mut expanders {
            exp.card_rect.y += oy;
            exp.header_rect.y += oy;
        }

        let logging_card = DipRect::new(pad_x, logging_rel_y + oy, card_w, logging_h);
        let debug_log_row = DipRect::new(
            logging_card.x + cp,
            logging_card.y + cp + 22.0,
            inner_w,
            34.0,
        );
        let half_w = ((inner_w - 8.0) * 0.5).max(0.0);
        let btn_y = debug_log_row.bottom() + 8.0;
        let open_logs_btn = DipRect::new(
            logging_card.x + cp,
            btn_y,
            half_w,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        );
        let clear_logs_btn = DipRect::new(
            open_logs_btn.right() + 8.0,
            btn_y,
            half_w,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        );

        let footer = WindowFooterSurface {
            buttons: vec![
                Button::primary(""),
                Button::new("", ButtonVariant::Standard),
                Button::new("", ButtonVariant::Standard),
            ],
        };
        let fr = footer.action_rects(footer_rect);

        (
            win_size,
            DiagnosticsLayout {
                header_rect,
                refresh_btn,
                scroll_viewport,
                content_height,
                footer_rect,
                expanders,
                logging_card,
                debug_log_row,
                open_logs_btn,
                clear_logs_btn,
                btn_run: fr[0],
                btn_copy: fr[1],
                btn_export: fr[2],
            },
        )
    }
}

fn lock_text(v: Option<bool>, ctx: &ViewContext) -> &'static str {
    match v {
        Some(true) => ctx.tr(StringKey::Diag_Locked),
        Some(false) => ctx.tr(StringKey::Diag_Unlocked),
        None => ctx.tr(StringKey::Diag_Unavailable),
    }
}

impl NativeView for DiagnosticsWindowView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Diagnostics
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Diagnostics).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Hardware_Diagnostics));
        frame.header_rect = Some(l.header_rect);
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = Some(l.footer_rect);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        for exp in &l.expanders {
            frame.controls.push(
                ControlRecord::button(
                    id,
                    exp.automation_id,
                    ctx.tr(exp.title_key),
                    exp.header_rect,
                    true,
                )
                .with_selected(self.expansion.is_expanded(exp.section)),
            );
            id += 1;
        }

        frame.controls.push(ControlRecord::toggle(
            id,
            "Diagnostics.SwitchDebugLogging",
            ctx.tr(StringKey::Debug_Logging),
            l.debug_log_row,
            self.snapshot.debug_logging_enabled,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnOpenLogs",
            ctx.tr(StringKey::Open_Logs),
            l.open_logs_btn,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnClearLogs",
            ctx.tr(StringKey::Clear_Logs),
            l.clear_logs_btn,
            true,
        ));
        id += 1;

        // Clip scrolled controls so they never steal clicks from fixed header or footer.
        frame.clip_content_controls(l.scroll_viewport);

        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnRefresh",
            ctx.tr(StringKey::Refresh),
            l.refresh_btn,
            !self.snapshot.is_loading,
        ));
        id += 1;

        let has_report = self.snapshot.report.is_some();
        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnGenerateReport",
            ctx.tr(StringKey::Generate_Report),
            l.btn_run,
            !self.snapshot.is_loading,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnCopyReport",
            "Copy Sanitized",
            l.btn_copy,
            has_report,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnExportReport",
            ctx.tr(StringKey::Export),
            l.btn_export,
            has_report,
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
        let cp = SpacingTokens::CARD_PADDING;
        // Paint an opaque shell backdrop so windows behind Diagnostics never bleed through.
        let shell_bg = ctx.theme.window_shell_bg.with_alpha(255);
        canvas.fill_rect(
            DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height),
            shell_bg,
        )?;
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Hardware_Diagnostics),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        // Fixed collection time + Refresh button above scroll viewport.
        let status_text = if self.snapshot.is_loading {
            ctx.tr(StringKey::Collecting_Diagnostics).to_string()
        } else if let Some(err) = self.snapshot.error_message.as_deref() {
            err.to_string()
        } else {
            self.snapshot
                .last_collected_text
                .clone()
                .unwrap_or_else(|| ctx.tr(StringKey::Diag_LastCollected).to_string())
        };
        let status_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            &status_text,
            DipRect::new(
                l.header_rect.x,
                l.header_rect.y,
                (l.refresh_btn.x - l.header_rect.x - 10.0).max(40.0),
                l.header_rect.height,
            ),
            &status_fmt,
            if self.snapshot.error_message.is_some() {
                ctx.theme.warning_text
            } else {
                ctx.theme.text_secondary
            },
            None,
        )?;
        let mut btn_refresh = Button::new(ctx.tr(StringKey::Refresh), ButtonVariant::Standard);
        btn_refresh.icon_key = Some("Lucide.RefreshCw");
        btn_refresh.state = self.state_for("Diagnostics.BtnRefresh", !self.snapshot.is_loading);
        btn_refresh.draw(canvas, l.refresh_btn, &ctx.theme, ctx.locale.code())?;

        canvas.push_clip(l.scroll_viewport);

        let key_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);

        for exp in &l.expanders {
            let expanded = self.expansion.is_expanded(exp.section);
            canvas.fill_rounded_rect(exp.card_rect, RadiiTokens::CARD, ctx.theme.card_bg)?;
            draw_section_header(
                canvas,
                DipRect::new(
                    exp.header_rect.x,
                    exp.header_rect.y,
                    exp.header_rect.width - 20.0,
                    exp.header_rect.height,
                ),
                Some(exp.icon_key),
                ctx.tr(exp.title_key),
                None,
                None,
                ctx,
            )?;
            ThemedIcon::stroke(if expanded {
                "Lucide.ChevronUp"
            } else {
                "Lucide.ChevronDown"
            })
            .draw(
                canvas,
                DipRect::new(
                    exp.header_rect.right() - 16.0,
                    exp.header_rect.center_y() - 7.0,
                    14.0,
                    14.0,
                ),
                ctx.theme.text_secondary,
            )?;

            if expanded {
                let mut y = exp.header_rect.bottom() + 10.0;
                for (k, v) in &exp.body_rows {
                    canvas.draw_text(
                        k,
                        DipRect::new(exp.header_rect.x, y, 195.0, 19.0),
                        &key_fmt,
                        ctx.theme.text_secondary,
                        None,
                    )?;
                    draw_wrapped_text(
                        canvas,
                        DipRect::new(
                            exp.header_rect.x + 205.0,
                            y,
                            (exp.header_rect.width - 205.0).max(40.0),
                            19.0,
                        ),
                        v,
                        TypographyTokens::FONT_SIZE_CONTROL,
                        TextWeight::Medium,
                        ctx.theme.text_primary,
                        ctx,
                    )?;
                    y += 20.0;
                }
                for (cap_name, cap_state) in &exp.capabilities {
                    canvas.draw_text(
                        cap_name,
                        DipRect::new(exp.header_rect.x, y, exp.header_rect.width - 120.0, 22.0),
                        &val_fmt,
                        ctx.theme.text_primary,
                        None,
                    )?;
                    draw_capability_badge(
                        canvas,
                        DipRect::new(exp.header_rect.right() - 110.0, y + 1.0, 110.0, 20.0),
                        *cap_state,
                        ctx,
                    )?;
                    y += 24.0;
                }
            }
        }

        // Logging card
        canvas.fill_rounded_rect(l.logging_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(
                l.logging_card.x + cp,
                l.logging_card.y + cp,
                l.logging_card.width - cp * 2.0,
                22.0,
            ),
            Some("Lucide.Activity"),
            ctx.tr(StringKey::Logging),
            Some(&self.snapshot.log_size_text),
            None,
            ctx,
        )?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Debug_Logging).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.debug_logging_enabled,
                on_text: None,
                off_text: None,
                state: self.state_for("Diagnostics.SwitchDebugLogging", true),
                automation_id: "Diagnostics.SwitchDebugLogging".to_string(),
            },
        }
        .draw(canvas, l.debug_log_row, &ctx.theme, ctx.locale.code())?;
        let mut open_btn = Button::new(ctx.tr(StringKey::Open_Logs), ButtonVariant::Standard);
        open_btn.icon_key = Some("Lucide.FolderOpen");
        open_btn.state = self.state_for("Diagnostics.BtnOpenLogs", true);
        open_btn.draw(canvas, l.open_logs_btn, &ctx.theme, ctx.locale.code())?;
        let mut clear_btn = Button::subtle_danger(ctx.tr(StringKey::Clear_Logs));
        clear_btn.icon_key = Some("Lucide.Trash2");
        clear_btn.state = self.state_for("Diagnostics.BtnClearLogs", true);
        clear_btn.draw(canvas, l.clear_logs_btn, &ctx.theme, ctx.locale.code())?;

        canvas.pop_clip();
        let sc = Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
        if sc.max_scroll() > 0.5 {
            let track = Self::scrollbar_track_rect(l.scroll_viewport);
            canvas.fill_rounded_rect(
                track,
                RadiiTokens::SCROLLBAR_THUMB,
                ctx.theme.control_track.with_alpha(90),
            )?;
            sc.draw_scrollbar(
                canvas,
                track,
                &ctx.theme,
                self.dragging_scrollbar,
                self.scrollbar_hovered,
            )?;
        }

        // Clear the entire footer region opaquely and separate it from scrolled content.
        let footer_band_y = l.scroll_viewport.bottom();
        canvas.fill_rect(
            DipRect::new(
                0.0,
                footer_band_y,
                frame.window_size.width,
                (frame.window_size.height - footer_band_y).max(0.0),
            ),
            shell_bg,
        )?;
        canvas.draw_line(
            DipPoint::new(0.0, footer_band_y),
            DipPoint::new(frame.window_size.width, footer_band_y),
            ctx.theme.border_main,
            1.0,
            false,
        )?;

        // Footer: Run / Copy Sanitized / Export Sanitized
        let has_report = self.snapshot.report.is_some();
        let mut run_btn = Button::primary(ctx.tr(StringKey::Generate_Report));
        run_btn.icon_key = Some("Lucide.FileText");
        run_btn.state = self.state_for("Diagnostics.BtnGenerateReport", !self.snapshot.is_loading);
        let mut copy_btn = Button::new("Copy Sanitized", ButtonVariant::Standard);
        copy_btn.state = self.state_for("Diagnostics.BtnCopyReport", has_report);
        let mut export_btn = Button::new(ctx.tr(StringKey::Export), ButtonVariant::Standard);
        export_btn.state = self.state_for("Diagnostics.BtnExportReport", has_report);
        let footer = WindowFooterSurface {
            buttons: vec![run_btn, copy_btn, export_btn],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        let sc = Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
        let track = Self::scrollbar_track_rect(l.scroll_viewport);
        let hit_track = Self::scrollbar_hit_rect(track);

        if self.dragging_scrollbar {
            let Some(thumb) = sc.thumb_rect(track) else {
                self.dragging_scrollbar = false;
                self.scrollbar_hovered = false;
                return true;
            };
            let travel = (track.height - thumb.height).max(0.0);
            let max_scroll = sc.max_scroll();
            if travel > 0.0 && max_scroll > 0.0 {
                let target_thumb_y =
                    (pt.y - self.scrollbar_drag_offset_y).clamp(track.y, track.y + travel);
                let next_scroll_y =
                    ((target_thumb_y - track.y) / travel * max_scroll).clamp(0.0, max_scroll);
                let changed = (next_scroll_y - self.scroll.scroll_y).abs() > 0.05;
                self.scroll = ScrollViewState {
                    scroll_y: next_scroll_y,
                    viewport_height: l.scroll_viewport.height,
                    content_height: l.content_height,
                };
                self.scrollbar_hovered = true;
                return changed;
            }
            return false;
        }

        let next_sb_hover = sc.thumb_rect(track).is_some() && hit_track.contains(pt);
        let next = if next_sb_hover {
            None
        } else {
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            frame.hit_control(pt).map(|c| c.automation_id.clone())
        };
        let changed = next != self.hovered_id || next_sb_hover != self.scrollbar_hovered;
        self.hovered_id = next;
        self.scrollbar_hovered = next_sb_hover;
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if button == MouseButton::Left {
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let sc =
                Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
            let track = Self::scrollbar_track_rect(l.scroll_viewport);
            let hit_track = Self::scrollbar_hit_rect(track);
            if let Some(thumb) = sc.thumb_rect(track)
                && hit_track.contains(pt)
            {
                self.scroll = sc;
                self.dragging_scrollbar = true;
                self.scrollbar_hovered = true;
                self.pressed_id = None;
                if pt.y >= thumb.y && pt.y <= thumb.bottom() {
                    self.scrollbar_drag_offset_y = pt.y - thumb.y;
                } else {
                    let travel = (track.height - thumb.height).max(0.0);
                    let max_scroll = sc.max_scroll();
                    if travel > 0.0 && max_scroll > 0.0 {
                        let target_y = (pt.y - thumb.height * 0.5).clamp(track.y, track.y + travel);
                        self.scroll.scroll_y =
                            ((target_y - track.y) / travel * max_scroll).clamp(0.0, max_scroll);
                    }
                    self.scrollbar_drag_offset_y = thumb.height * 0.5;
                }
                return Vec::new();
            }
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
        if self.dragging_scrollbar {
            self.dragging_scrollbar = false;
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let sc =
                Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
            let track = Self::scrollbar_track_rect(l.scroll_viewport);
            self.scrollbar_hovered =
                sc.thumb_rect(track).is_some() && Self::scrollbar_hit_rect(track).contains(pt);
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
        let id = hit.automation_id.as_str();
        if id == "BtnClose" {
            return vec![ViewAction::CloseWindow(WindowSurfaceId::Diagnostics)];
        }
        if id == "Diagnostics.BtnRefresh" {
            return vec![ViewAction::RefreshDiagnostics];
        }
        if id == "Diagnostics.SwitchDebugLogging" {
            self.snapshot.debug_logging_enabled = !self.snapshot.debug_logging_enabled;
            return vec![ViewAction::SetDebugLogging(
                self.snapshot.debug_logging_enabled,
            )];
        }
        if id == "Diagnostics.BtnOpenLogs" {
            return vec![ViewAction::OpenLogsFolder];
        }
        if id == "Diagnostics.BtnClearLogs" {
            return vec![ViewAction::ClearLogs];
        }
        if id == "Diagnostics.BtnGenerateReport" {
            return vec![ViewAction::GenerateDiagnosticsReport];
        }
        if id == "Diagnostics.BtnCopyReport" {
            return vec![ViewAction::CopySanitizedDiagnosticsReport];
        }
        if id == "Diagnostics.BtnExportReport" {
            return vec![ViewAction::ExportSanitizedDiagnosticsReport];
        }
        for (section, auto_id, _, _) in DIAGNOSTICS_SECTIONS {
            if id == auto_id {
                let next = !self.expansion.is_expanded(section);
                self.expansion.set_expanded(section, next);
                let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
                self.scroll = Self::scroll_state_for(
                    self.scroll.scroll_y,
                    l.scroll_viewport,
                    l.content_height,
                );
                return vec![ViewAction::ToggleDiagnosticsSection(section)];
            }
        }
        Vec::new()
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
            vec![ViewAction::CloseWindow(WindowSurfaceId::Diagnostics)]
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
    use preysense_ui::uia::UiaTreeStore;

    #[test]
    fn diagnostics_window_has_all_7_expanders_and_preserves_state_on_refresh() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 620);
        assert!(!ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Diagnostics.Window");
        assert_eq!(DIAGNOSTICS_SECTIONS.len(), 7);

        let mut view = DiagnosticsWindowView::default();
        assert!(
            view.expansion
                .is_expanded(DiagnosticsSection::SystemInformation)
        );
        assert!(
            !view
                .expansion
                .is_expanded(DiagnosticsSection::CpuAndPowerLimits)
        );
        assert!(
            !view
                .expansion
                .is_expanded(DiagnosticsSection::InitializationFailures)
        );

        let frame = view.build_frame(&ctx, 1000.0);
        for (_, aid, _, _) in DIAGNOSTICS_SECTIONS {
            assert!(frame.find_control(aid).is_some(), "missing {aid}");
        }

        // Toggle Fans & Thermal open via pointer click.
        let fans_r = frame
            .find_control("Diagnostics.ExpFansThermal")
            .unwrap()
            .rect;
        let pt = DipPoint::new(fans_r.center_x(), fans_r.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::ToggleDiagnosticsSection(
                DiagnosticsSection::FansAndThermal
            )]
        );
        assert!(
            view.expansion
                .is_expanded(DiagnosticsSection::FansAndThermal)
        );

        // Refreshing with a failure auto-expands InitializationFailures while preserving Fans & Thermal.
        let report_with_failure = HardwareDiagnosticsReport {
            manufacturer: String::new(),
            model: String::new(),
            bios_version: String::new(),
            motherboard: String::new(),
            ec_firmware_version: String::new(),
            windows_version: String::new(),
            preysense_version: String::new(),
            cpu_model: String::new(),
            gpu_models: Vec::new(),
            driver_status: String::new(),
            active_performance_mode: String::new(),
            power_source: String::new(),
            capabilities: Vec::new(),
            runtime_warnings: Vec::new(),
            failures: vec!["Sensor read timeout".to_string()],
            cpu_power: Default::default(),
            gpu_display: Default::default(),
            fans_thermal: Default::default(),
            battery_ac: Default::default(),
            lighting_ec: Default::default(),
            commit_revision: String::new(),
            supported_performance_modes: Vec::new(),
            generated_at_utc: String::new(),
            telemetry_backend: None,
            ec_compatibility_profile: None,
        };
        view.apply_report_snapshot(DiagnosticsSnapshot {
            report: Some(report_with_failure),
            ..Default::default()
        });
        assert!(
            view.expansion
                .is_expanded(DiagnosticsSection::FansAndThermal)
        );
        assert!(
            view.expansion
                .is_expanded(DiagnosticsSection::InitializationFailures)
        );

        // Verify UIA node registration for root + all 7 expanders + footer buttons.
        let mut store = UiaTreeStore::new(
            preysense_platform::windows::Win32::Foundation::HWND::default(),
            1,
        );
        frame.sync_uia_store(
            &mut store,
            ctx.spec,
            preysense_ui::dpi::PxPoint { x: 0, y: 0 },
            ctx.dpi,
        );
        assert_eq!(store.get(1).unwrap().automation_id, "Diagnostics.Window");
        assert!(!store.get(1).unwrap().child_ids.is_empty());

        // Lazy NativeViewWindow holds zero graphics surfaces before show().
        let win = super::super::common::NativeViewWindow::new(view, ctx);
        assert!(!win.has_hwnd());
        assert!(!win.has_graphics_surface());
        assert!(!win.is_visible());
    }

    #[test]
    fn diagnostics_window_actions_clipping_and_scrollbar_drag() {
        let mut ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        ctx.max_work_height_dip = 420.0;

        let report = HardwareDiagnosticsReport {
            manufacturer: "Acer".to_string(),
            model: "Predator".to_string(),
            bios_version: "1.0".to_string(),
            motherboard: "Board".to_string(),
            ec_firmware_version: "1.08".to_string(),
            windows_version: "11".to_string(),
            preysense_version: "4.0.0".to_string(),
            cpu_model: "Core Ultra".to_string(),
            gpu_models: vec!["RTX".to_string()],
            driver_status: "OK".to_string(),
            active_performance_mode: "Balanced".to_string(),
            power_source: "AC".to_string(),
            capabilities: Vec::new(),
            runtime_warnings: Vec::new(),
            failures: Vec::new(),
            cpu_power: Default::default(),
            gpu_display: Default::default(),
            fans_thermal: Default::default(),
            battery_ac: Default::default(),
            lighting_ec: Default::default(),
            commit_revision: String::new(),
            supported_performance_modes: Vec::new(),
            generated_at_utc: String::new(),
            telemetry_backend: None,
            ec_compatibility_profile: None,
        };
        let mut view = DiagnosticsWindowView::new(DiagnosticsSnapshot {
            report: Some(report),
            ..Default::default()
        });

        let frame = view.build_frame(&ctx, ctx.max_work_height_dip);
        assert_eq!(frame.window_size.height, 420.0);
        let vp = frame.scroll_viewport.unwrap();
        assert!(frame.content_height > vp.height);

        // Fixed header Refresh button and footer buttons hit-test cleanly at top scroll.
        let click = |v: &mut DiagnosticsWindowView, aid: &str| {
            let f = v.build_frame(&ctx, ctx.max_work_height_dip);
            let r = f.find_control(aid).unwrap().rect;
            let p = DipPoint::new(r.center_x(), r.center_y());
            let _ = v.handle_pointer_down(p, MouseButton::Left, &ctx);
            v.handle_pointer_up(p, MouseButton::Left, &ctx)
        };

        assert_eq!(
            click(&mut view, "Diagnostics.BtnRefresh"),
            vec![ViewAction::RefreshDiagnostics]
        );
        assert_eq!(
            click(&mut view, "Diagnostics.BtnGenerateReport"),
            vec![ViewAction::GenerateDiagnosticsReport]
        );
        assert_eq!(
            click(&mut view, "Diagnostics.BtnCopyReport"),
            vec![ViewAction::CopySanitizedDiagnosticsReport]
        );
        assert_eq!(
            click(&mut view, "Diagnostics.BtnExportReport"),
            vec![ViewAction::ExportSanitizedDiagnosticsReport]
        );

        // Scrolled-out logging controls are clipped out while at scroll_y = 0.
        assert!(
            frame
                .find_control("Diagnostics.BtnOpenLogs")
                .unwrap()
                .is_offscreen
        );
        assert!(
            frame
                .find_control("Diagnostics.SwitchDebugLogging")
                .unwrap()
                .is_offscreen
        );

        // Drag scrollbar thumb to the bottom of the track.
        let track = DiagnosticsWindowView::scrollbar_track_rect(vp);
        let sc = DiagnosticsWindowView::scroll_state_for(0.0, vp, frame.content_height);
        let thumb = sc
            .thumb_rect(track)
            .expect("thumb visible when overflowing");
        let start = DipPoint::new(thumb.center_x(), thumb.center_y());
        let end = DipPoint::new(thumb.center_x(), track.bottom());
        let _ = view.handle_pointer_down(start, MouseButton::Left, &ctx);
        assert!(view.dragging_scrollbar);
        assert!(view.handle_pointer_move(end, &ctx));
        let _ = view.handle_pointer_up(end, MouseButton::Left, &ctx);
        assert!(!view.dragging_scrollbar);
        assert!(
            (view.scroll.scroll_y - sc.max_scroll()).abs() < 1.0,
            "expected scroll at max ({}), got {}",
            sc.max_scroll(),
            view.scroll.scroll_y
        );

        // Logging card controls are now visible and emit exact ViewActions.
        assert_eq!(
            click(&mut view, "Diagnostics.SwitchDebugLogging"),
            vec![ViewAction::SetDebugLogging(true)]
        );
        assert!(view.snapshot.debug_logging_enabled);
        assert_eq!(
            click(&mut view, "Diagnostics.BtnOpenLogs"),
            vec![ViewAction::OpenLogsFolder]
        );
        assert_eq!(
            click(&mut view, "Diagnostics.BtnClearLogs"),
            vec![ViewAction::ClearLogs]
        );

        // Mouse wheel scrolls back up.
        let before = view.scroll.scroll_y;
        assert!(view.handle_mouse_wheel(DipPoint::new(200.0, 200.0), 1.0, &ctx));
        assert!(view.scroll.scroll_y < before);
    }
}
