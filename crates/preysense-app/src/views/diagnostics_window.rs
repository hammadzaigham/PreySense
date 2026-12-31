//! `Diagnostics.Window` native view (`Width=620`, `SizeToContent="Height"`, `ShowInTaskbar=false`)
//! matching `DiagnosticsWindow.xaml` and `DESIGN.md`:
//! - All 7 collapsible expanders (`System Information` expanded by default;
//!   `CPU & Power Limits`, `GPU & Display`, `Fans & Thermal`, `Battery & AC Adapter`,
//!   `Lighting & Embedded Controller`, `Initialization Failures` collapsed by default,
//!   auto-expanding `Initialization Failures` when failures appear).
//! - 3-state capability badges (`Available`, `Unavailable`, `TemporarilyInaccessible`).
//! - Logging section (Debug Logging switch, Open Logs, Clear Logs).
//! - Footer action: Generate Report (refreshes and exports sanitized report).

use std::path::Path;
use std::time::Instant;

use preysense_core::diagnostics::{
    EramPowerReadingStatus, HardwareDiagnosticsReport, format_diagnostics_markdown,
};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    Button, ButtonVariant, CollapsibleSection, InteractionState, RectangularSwitch,
    ScrollViewState, SettingSwitchRow, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::diagnostic_sanitizer::sanitize_diagnostic_text;
use crate::diagnostics_view_state::{DiagnosticsExpansionState, DiagnosticsSection};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_section_header,
    draw_title_bar, draw_wrapped_text, expander_header_band_rect, footer_rect_for_window,
    title_bar_close_record,
};

/// Canonical 8 collapsible expander sections matching `DiagnosticsWindow.xaml`.
pub const DIAGNOSTICS_SECTIONS: [(DiagnosticsSection, &str, &str, StringKey); 8] = [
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
        DiagnosticsSection::FactoryModeLimits,
        "Diagnostics.ExpFactoryLimits",
        "Lucide.SlidersHorizontal",
        StringKey::Diag_FactoryModeLimits,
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
        StringKey::Fans,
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
    /// Retained for snapshot compatibility with `app_host.rs`; no header row is rendered.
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

const DIAG_EXPANDER_NODE_BASE: u64 = 0x2400;
const TABLE_HEADER_HEIGHT: f32 = 22.0;
const TABLE_ROW_HEIGHT: f32 = 21.0;
const VALUE_LINE_HEIGHT: f32 = 16.0;
const VALUE_ROW_PADDING_V: f32 = 4.0;
const VALUE_ROW_MIN_HEIGHT: f32 = 20.0;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PowerLimitTableRow {
    label: String,
    pl1: String,
    pl2: String,
    tau: Option<String>,
    gpu: Option<String>,
    prochot: Option<String>,
    is_active: bool,
}

#[derive(Debug)]
struct ExpanderLayout {
    section: DiagnosticsSection,
    node_id: u64,
    automation_id: &'static str,
    icon_key: &'static str,
    title_key: StringKey,
    card_rect: DipRect,
    header_rect: DipRect,
    collapsible: CollapsibleSection,
    cpu_limits_table: Vec<PowerLimitTableRow>,
    body_rows: Vec<(String, String, f32)>,
    factory_limits_table: Vec<PowerLimitTableRow>,
    factory_limits_note: Option<String>,
    transports_summary: Option<(String, f32)>,
}

#[derive(Debug)]
struct DiagnosticsLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: DipRect,
    expanders: Vec<ExpanderLayout>,
    logging_card: DipRect,
    debug_log_row: DipRect,
    open_logs_btn: DipRect,
    clear_logs_btn: DipRect,
    btn_run: DipRect,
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
    motion: MotionEngine,
}

impl Default for DiagnosticsWindowView {
    fn default() -> Self {
        Self::new(DiagnosticsSnapshot::default())
    }
}

/// Vertical spacing between a collapsible header row and its first body item.
const SECTION_BODY_TOP_GAP: f32 = 8.0;

#[derive(Debug, Default)]
struct SectionContent {
    cpu_limits_table: Vec<PowerLimitTableRow>,
    rows: Vec<(String, String)>,
    factory_limits_table: Vec<PowerLimitTableRow>,
    factory_limits_note: Option<String>,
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
            motion: MotionEngine::default(),
        }
    }

    fn sync_motion_allowed(&mut self, ctx: &ViewContext) {
        self.motion
            .set_animations_allowed(animations_allowed_for(ctx.reduced_motion));
    }

    fn expander_node_id(section: DiagnosticsSection) -> u64 {
        let idx = DIAGNOSTICS_SECTIONS
            .iter()
            .position(|(s, _, _, _)| *s == section)
            .unwrap_or(0);
        DIAG_EXPANDER_NODE_BASE + idx as u64
    }

    /// Updates report snapshot while preserving user-toggled expansion flags and
    /// auto-expanding `InitializationFailures` only when new failures appear.
    pub fn apply_report_snapshot(&mut self, snapshot: DiagnosticsSnapshot) {
        let was_failures_expanded = self
            .expansion
            .is_expanded(DiagnosticsSection::InitializationFailures);
        let has_failures = snapshot
            .report
            .as_ref()
            .is_some_and(|r| !r.failures.is_empty());
        self.expansion
            .on_refresh(self.prev_had_failures, has_failures);
        self.prev_had_failures = has_failures;
        self.snapshot = snapshot;
        let now_failures_expanded = self
            .expansion
            .is_expanded(DiagnosticsSection::InitializationFailures);
        if was_failures_expanded != now_failures_expanded {
            self.motion.trigger_content_reveal(
                Self::expander_node_id(DiagnosticsSection::InitializationFailures),
                now_failures_expanded,
                Instant::now(),
            );
        }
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

    /// Writes a PII/secret-sanitized Markdown diagnostics report to `path`.
    pub fn save_sanitized_report_to(
        &self,
        path: &Path,
        user_name: Option<&str>,
        machine_name: Option<&str>,
        user_profile: Option<&str>,
        local_app_data: Option<&str>,
        app_data: Option<&str>,
    ) -> std::io::Result<()> {
        let md = self
            .sanitized_report_markdown(
                user_name,
                machine_name,
                user_profile,
                local_app_data,
                app_data,
            )
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "no diagnostics report loaded")
            })?;
        std::fs::write(path, md)
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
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
                        ctx.tr(StringKey::CPU_Model).to_string(),
                        r.cpu_model.clone(),
                    ),
                    (
                        ctx.tr(StringKey::GPU_Models).to_string(),
                        r.gpu_models.join(", "),
                    ),
                    (
                        ctx.tr(StringKey::Diag_Label_Motherboard).to_string(),
                        r.motherboard.clone(),
                    ),
                    (
                        ctx.tr(StringKey::BIOS_Version).to_string(),
                        r.bios_version.clone(),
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
                        ctx.tr(StringKey::Diag_ActivePerformanceMode).to_string(),
                        r.active_performance_mode.clone(),
                    ),
                ];
                SectionContent {
                    rows,
                    ..Default::default()
                }
            }
            DiagnosticsSection::CpuAndPowerLimits => {
                let c = &r.cpu_power;
                let fmt_i32_w =
                    |w: Option<i32>| w.map(|v| format!("{v} W")).unwrap_or_else(|| na.clone());
                let fmt_cfg_i32_w = |w: Option<i32>| {
                    w.map(|v| format!("{v} W"))
                        .unwrap_or_else(|| EM_DASH.to_string())
                };
                let fmt_ec_w = |w: Option<f64>, status: EramPowerReadingStatus| match (w, status) {
                    (_, EramPowerReadingStatus::OutOfRange) => na.clone(),
                    (Some(v), _) if v.is_finite() && v > 0.0 => format!("{v:.0} W"),
                    _ => na.clone(),
                };
                let has_tau = c.configured_tau_seconds.is_some()
                    || c.msr_tau_seconds.is_some()
                    || c.mmio_tau_seconds.is_some();
                let fmt_tau_i32 = |t: Option<i32>| {
                    t.map(|s| format!("{s} s"))
                        .unwrap_or_else(|| EM_DASH.to_string())
                };
                let fmt_tau_f64 = |t: Option<f64>| {
                    t.filter(|v| v.is_finite() && *v > 0.0)
                        .map(|s| format!("{s:.0} s"))
                        .unwrap_or_else(|| na.clone())
                };
                let mut cpu_limits_table = Vec::with_capacity(4);
                if c.configured_pl1_watts.is_some()
                    || c.configured_pl2_watts.is_some()
                    || c.configured_tau_seconds.is_some()
                {
                    cpu_limits_table.push(PowerLimitTableRow {
                        label: ctx.tr(StringKey::Diag_Configured).to_string(),
                        pl1: fmt_cfg_i32_w(c.configured_pl1_watts),
                        pl2: fmt_cfg_i32_w(c.configured_pl2_watts),
                        tau: has_tau.then(|| fmt_tau_i32(c.configured_tau_seconds)),
                        gpu: None,
                        prochot: None,
                        is_active: false,
                    });
                }
                cpu_limits_table.push(PowerLimitTableRow {
                    label: ctx.tr(StringKey::Diag_Ec_Requested).to_string(),
                    pl1: fmt_ec_w(c.ec_requested_pl1_watts, c.ec_requested_pl1_status),
                    pl2: fmt_ec_w(c.ec_requested_pl2_watts, c.ec_requested_pl2_status),
                    tau: has_tau.then(|| EM_DASH.to_string()),
                    gpu: None,
                    prochot: None,
                    is_active: false,
                });
                cpu_limits_table.push(PowerLimitTableRow {
                    label: "MSR".to_string(),
                    pl1: fmt_i32_w(c.msr_pl1_watts),
                    pl2: fmt_i32_w(c.msr_pl2_watts),
                    tau: has_tau.then(|| fmt_tau_f64(c.msr_tau_seconds)),
                    gpu: None,
                    prochot: None,
                    is_active: false,
                });
                cpu_limits_table.push(PowerLimitTableRow {
                    label: "MMIO".to_string(),
                    pl1: fmt_i32_w(c.mmio_pl1_watts),
                    pl2: fmt_i32_w(c.mmio_pl2_watts),
                    tau: has_tau.then(|| fmt_tau_f64(c.mmio_tau_seconds)),
                    gpu: None,
                    prochot: None,
                    is_active: false,
                });
                let mut rows = Vec::new();
                if let Some(boost) = c
                    .cpu_boost_policy
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Cpu_Boost_Policy).to_string(),
                        boost.to_string(),
                    ));
                }
                let msr_lock = lock_text(c.msr_locked, ctx);
                let mmio_lock = lock_text(c.mmio_locked, ctx);
                let msr_status = c
                    .msr_status
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let mmio_status = c
                    .mmio_status
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let msr_mmio_text = match (msr_status, mmio_status) {
                    (Some(ms), Some(mm))
                        if msr_lock == mmio_lock && ms.eq_ignore_ascii_case(mm) =>
                    {
                        format!("{msr_lock} · {ms}")
                    }
                    (Some(ms), Some(mm)) => {
                        format!("MSR {msr_lock} ({ms}) / MMIO {mmio_lock} ({mm})")
                    }
                    (Some(ms), None) => format!("MSR {msr_lock} ({ms}) / MMIO {mmio_lock}"),
                    (None, Some(mm)) => format!("MSR {msr_lock} / MMIO {mmio_lock} ({mm})"),
                    (None, None) if msr_lock == mmio_lock => msr_lock.to_string(),
                    (None, None) => format!("MSR {msr_lock} / MMIO {mmio_lock}"),
                };
                rows.push(("MSR / MMIO".to_string(), msr_mmio_text));
                let mut prochot_meta = Vec::new();
                if let Some(v) = c.prochot_factory_celsius {
                    prochot_meta.push(format!("Factory {v} °C"));
                }
                if let Some(v) = c.prochot_tj_max_celsius {
                    prochot_meta.push(format!("TjMax {v} °C"));
                }
                if let Some(locked) = c.prochot_locked {
                    prochot_meta.push(lock_text(Some(locked), ctx).to_string());
                }
                let prochot_text = match (c.prochot_effective_celsius, prochot_meta.is_empty()) {
                    (Some(eff), false) => Some(format!("{eff} °C ({})", prochot_meta.join(" · "))),
                    (Some(eff), true) => Some(format!("{eff} °C")),
                    (None, false) => Some(prochot_meta.join(" · ")),
                    (None, true) => None,
                };
                if let Some(text) = prochot_text {
                    rows.push(("PROCHOT".to_string(), text));
                }
                let fmt_core_freq =
                    |prefix: &str, base: Option<u32>, turbo: Option<u32>| match (base, turbo) {
                        (Some(b), Some(t)) => Some(format!("{prefix} {b}/{t} MHz")),
                        (Some(b), None) => Some(format!("{prefix} {b} MHz")),
                        (None, Some(t)) => Some(format!("{prefix} {t} MHz")),
                        (None, None) => None,
                    };
                let mut freq_parts = Vec::new();
                if let Some(p) = fmt_core_freq("P", c.cpu_p_core_base_mhz, c.cpu_p_core_turbo_mhz) {
                    freq_parts.push(p);
                }
                if let Some(e) = fmt_core_freq("E", c.cpu_e_core_base_mhz, c.cpu_e_core_turbo_mhz) {
                    freq_parts.push(e);
                }
                if !freq_parts.is_empty() {
                    rows.push(("CPU Frequencies".to_string(), freq_parts.join(" · ")));
                }
                if let Some(s) = c
                    .intel_epo_status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push(("Intel EPO".to_string(), format_intel_epo_display(s)));
                }
                SectionContent {
                    cpu_limits_table,
                    rows,
                    factory_limits_table: Vec::new(),
                    factory_limits_note: None,
                }
            }
            DiagnosticsSection::FactoryModeLimits => {
                let c = &r.cpu_power;
                let fmt_i32_w = |w: Option<i32>| {
                    w.map(|v| format!("{v} W"))
                        .unwrap_or_else(|| EM_DASH.to_string())
                };
                let has_factory_tau = c
                    .factory_mode_tau_seconds
                    .iter()
                    .any(|(_, tau)| tau.is_some());
                let has_factory_gpu = c
                    .factory_mode_limits
                    .iter()
                    .any(|mode| mode.gpu_watts.is_some());
                let has_factory_prochot = c
                    .factory_mode_limits
                    .iter()
                    .any(|mode| mode.prochot_celsius.is_some());
                let factory_limits_table: Vec<PowerLimitTableRow> = c
                    .factory_mode_limits
                    .iter()
                    .map(|mode| {
                        let tau = has_factory_tau.then(|| {
                            c.factory_mode_tau_seconds
                                .iter()
                                .find(|(m, _)| m.eq_ignore_ascii_case(&mode.mode))
                                .and_then(|(_, t)| *t)
                                .map(|s| format!("{s} s"))
                                .unwrap_or_else(|| EM_DASH.to_string())
                        });
                        let gpu = has_factory_gpu.then(|| fmt_i32_w(mode.gpu_watts));
                        let prochot = has_factory_prochot.then(|| {
                            mode.prochot_celsius
                                .map(|c| format!("{c} °C"))
                                .unwrap_or_else(|| EM_DASH.to_string())
                        });
                        PowerLimitTableRow {
                            label: mode.mode.clone(),
                            pl1: fmt_i32_w(mode.pl1_watts),
                            pl2: fmt_i32_w(mode.pl2_watts),
                            tau,
                            gpu,
                            prochot,
                            is_active: mode.mode.eq_ignore_ascii_case(&r.active_performance_mode),
                        }
                    })
                    .collect();
                let factory_limits_note = factory_limits_table
                    .is_empty()
                    .then(|| ctx.tr(StringKey::Diag_FactoryNotCaptured).to_string());
                SectionContent {
                    cpu_limits_table: Vec::new(),
                    rows: Vec::new(),
                    factory_limits_table,
                    factory_limits_note,
                }
            }
            DiagnosticsSection::GpuAndDisplay => {
                let g = &r.gpu_display;
                let dds = g.dds_capability.trim();
                let bios = g.bios_mux_capability.trim();
                let mux_text = if dds.eq_ignore_ascii_case(bios) && !dds.is_empty() {
                    dds.to_string()
                } else if !dds.is_empty() && !bios.is_empty() {
                    format!("DDS {dds} · BIOS {bios}")
                } else if !dds.is_empty() {
                    format!("DDS {dds}")
                } else if !bios.is_empty() {
                    format!("BIOS {bios}")
                } else {
                    EM_DASH.to_string()
                };
                let gpu_range = g
                    .gpu_power_range
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let mut rows = vec![
                    (
                        ctx.tr(StringKey::Diag_Label_CurrentGpuMode).to_string(),
                        g.current_gpu_mode.clone().unwrap_or_else(|| na.clone()),
                    ),
                ];
                if let Some(avail) = g
                    .available_modes
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_AvailableGpuModes).to_string(),
                        avail.to_string(),
                    ));
                }
                rows.push(("MUX".to_string(), mux_text));
                if let Some(range) = gpu_range {
                    rows.push(("GPU Power Limit Range".to_string(), range.to_string()));
                }
                if let Some(w) = g.configured_gpu_power_limit_watts {
                    rows.push(("Configured GPU Power Limit".to_string(), format!("{w} W")));
                }
                if let Some(w) = g.vbios_default_power_limit_watts {
                    rows.push((
                        ctx.tr(StringKey::Diag_GpuVbiosDefault).to_string(),
                        format!("{w} W"),
                    ));
                }
                if let Some(vbios) = g
                    .vbios_version
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_Vbios).to_string(),
                        vbios.to_string(),
                    ));
                }
                if let Some(state) = g
                    .dgpu_power_state
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        "dGPU Power State".to_string(),
                        format_gpu_power_state_display(state),
                    ));
                }
                rows.push((
                    ctx.tr(StringKey::Diag_Label_DisplayPanel).to_string(),
                    g.display_panel.clone().unwrap_or_else(|| na.clone()),
                ));
                if let Some(cur) = g
                    .current_refresh_rate
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_CurrentRefresh).to_string(),
                        cur.to_string(),
                    ));
                }
                if let Some(rates) = g
                    .supported_refresh_rates
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push(("Supported Refresh Rates".to_string(), rates.to_string()));
                }
                if let Some(v) = g.nvapi_hotspot_celsius {
                    rows.push(("NVAPI Hotspot Temp".to_string(), format!("{v} °C")));
                }
                if let Some(v) = g.nvapi_memory_celsius {
                    rows.push(("NVAPI Memory Temp".to_string(), format!("{v} °C")));
                }
                SectionContent {
                    rows,
                    ..Default::default()
                }
            }
            DiagnosticsSection::FansAndThermal => {
                let f = &r.fans_thermal;
                let native_supported = f
                    .native_fan_control_status
                    .as_deref()
                    .is_some_and(|s| matches!(s, "Enabled" | "Disabled"));
                let backend_text = f
                    .fan_control_backend
                    .as_deref()
                    .map(|b| format_fan_backend_display(b, native_supported))
                    .unwrap_or_else(|| na.clone());
                let mut rows = vec![(
                    ctx.tr(StringKey::Diag_Label_FanBackend).to_string(),
                    backend_text,
                )];
                if let Some(variant) = f
                    .cooling_variant
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Variant 0"))
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_CoolingVariant).to_string(),
                        variant.to_string(),
                    ));
                }
                let max_cpu = f.factory_max_cpu_rpm.or(f.measured_max_cpu_rpm);
                let max_gpu = f.factory_max_gpu_rpm.or(f.measured_max_gpu_rpm);
                if max_cpu.is_some() || max_gpu.is_some() {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_FactoryMaxRpm).to_string(),
                        format!(
                            "CPU {} / GPU {}",
                            max_cpu
                                .map(|v| format!("{v} RPM"))
                                .unwrap_or_else(|| na.clone()),
                            max_gpu
                                .map(|v| format!("{v} RPM"))
                                .unwrap_or_else(|| na.clone()),
                        ),
                    ));
                }
                rows.push((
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
                ));
                if f.verified_cpu_temperature_c.is_some() || f.verified_gpu_temperature_c.is_some() {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_VerifiedTemps).to_string(),
                        format!(
                            "CPU {} / GPU {}",
                            f.verified_cpu_temperature_c
                                .map(|v| format!("{v} °C"))
                                .unwrap_or_else(|| na.clone()),
                            f.verified_gpu_temperature_c
                                .map(|v| format!("{v} °C"))
                                .unwrap_or_else(|| na.clone()),
                        ),
                    ));
                }
                if let Some(native) = f
                    .native_fan_control_status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_NativeFanControl).to_string(),
                        native.to_string(),
                    ));
                }
                if let Some(cb) = f
                    .cool_boost_status
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| {
                        !s.is_empty()
                            && !s.eq_ignore_ascii_case("unsupported")
                            && !s.eq_ignore_ascii_case("not supported")
                    })
                {
                    rows.push(("CoolBoost".to_string(), cb.to_string()));
                }
                SectionContent {
                    rows,
                    ..Default::default()
                }
            }
            DiagnosticsSection::BatteryAndAcAdapter => {
                let b = &r.battery_ac;
                let mut rows = Vec::new();
                if let Some(inlet) = b
                    .active_power_inlet
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_ActivePowerSource).to_string(),
                        format_power_source_display(inlet),
                    ));
                }
                if let Some(usbc) = b
                    .usb_c_contract_summary
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_UsbCNegotiatedContract).to_string(),
                        usbc.to_string(),
                    ));
                }
                if let Some(w) = b.factory_adapter_watts {
                    rows.push((
                        ctx.tr(StringKey::Diag_FactoryAdapter).to_string(),
                        format!("{w} W"),
                    ));
                }
                if let Some(w) = b.configured_adapter_limit_watts {
                    rows.push((
                        ctx.tr(StringKey::Diag_Configured_Adapter_Limit).to_string(),
                        format!("{w} W"),
                    ));
                }
                if let Some(p) = b.battery_charge_limit_percent {
                    rows.push((
                        ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
                        format!("{p}%"),
                    ));
                }
                if b.design_capacity_mwh.is_some() || b.full_charge_capacity_mwh.is_some() {
                    let fmt_wh = |mwh: Option<i32>| {
                        mwh.map(|v| format!("{:.1} Wh", v as f64 / 1000.0))
                            .unwrap_or_else(|| na.clone())
                    };
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_BatteryCapacity).to_string(),
                        format!(
                            "{} / {}",
                            fmt_wh(b.design_capacity_mwh),
                            fmt_wh(b.full_charge_capacity_mwh)
                        ),
                    ));
                }
                rows.push((
                    ctx.tr(StringKey::Diag_Label_BatteryHealth).to_string(),
                    b.battery_health_percent
                        .map(|p| format!("{p:.1}%"))
                        .unwrap_or_else(|| na.clone()),
                ));
                rows.push((
                    ctx.tr(StringKey::Diag_Label_CycleCount).to_string(),
                    b.cycle_count
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| na.clone()),
                ));
                if let Some(w) = b.battery_power_watts.filter(|w| w.is_finite()) {
                    rows.push((
                        ctx.tr(StringKey::Battery_Power).to_string(),
                        crate::formatting::format_signed_watts(ctx.locale, Some(w)),
                    ));
                }
                if let Some(state) = b
                    .calibration_state
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unsupported"))
                {
                    rows.push((
                        ctx.tr(StringKey::Battery_Calibration).to_string(),
                        state.to_string(),
                    ));
                }
                SectionContent {
                    rows,
                    ..Default::default()
                }
            }
            DiagnosticsSection::LightingAndEc => {
                let l = &r.lighting_ec;
                let mut rows = Vec::new();
                if let Some(chip) = l
                    .ec_chip_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    rows.push((
                        ctx.tr(StringKey::Diag_Label_EcChip).to_string(),
                        chip.to_string(),
                    ));
                }
                if let Some(on) = l.ec_backlight_enabled {
                    rows.push((
                        "Backlight State".to_string(),
                        if on { "Enabled" } else { "Disabled" }.to_string(),
                    ));
                }
                match (l.configured_rgb_brightness, l.ec_reported_brightness) {
                    (Some(cfg_b), Some(ec_b)) if cfg_b == ec_b => {
                        rows.push(("Brightness".to_string(), format!("{cfg_b}%")));
                    }
                    (Some(cfg_b), Some(ec_b)) => {
                        rows.push(("Brightness".to_string(), format!("{cfg_b}% (EC: {ec_b}%)")));
                    }
                    (Some(cfg_b), None) => {
                        rows.push(("Brightness".to_string(), format!("{cfg_b}%")));
                    }
                    (None, Some(ec_b)) => {
                        rows.push(("Brightness".to_string(), format!("EC: {ec_b}%")));
                    }
                    (None, None) => {}
                }
                match (l.backlight_timeout_seconds, l.ec_timeout_seconds) {
                    (Some(cfg_t), Some(ec_t)) if cfg_t == ec_t => {
                        rows.push((
                            ctx.tr(StringKey::Diag_Label_BacklightTimeout).to_string(),
                            format!("{cfg_t} s"),
                        ));
                    }
                    (Some(cfg_t), Some(ec_t)) => {
                        rows.push((
                            ctx.tr(StringKey::Diag_Label_BacklightTimeout).to_string(),
                            format!("{cfg_t} s (EC: {ec_t} s)"),
                        ));
                    }
                    (Some(cfg_t), None) => {
                        rows.push((
                            ctx.tr(StringKey::Diag_Label_BacklightTimeout).to_string(),
                            format!("{cfg_t} s"),
                        ));
                    }
                    (None, Some(ec_t)) => {
                        rows.push((
                            ctx.tr(StringKey::Diag_Label_BacklightTimeout).to_string(),
                            format!("EC: {ec_t} s"),
                        ));
                    }
                    (None, None) => {}
                }
                if !l.lighting_devices.is_empty() {
                    let formatted = l
                        .lighting_devices
                        .iter()
                        .map(|d| format_lighting_device_display(d))
                        .collect::<Vec<_>>()
                        .join("\n");
                    rows.push(("Lighting Devices".to_string(), formatted));
                }
                if let Some(owner) = l
                    .backlight_timeout_owner
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    rows.push(("Timeout Control Backend".to_string(), owner.to_string()));
                }
                SectionContent {
                    rows,
                    ..Default::default()
                }
            }
            DiagnosticsSection::InitializationFailures => {
                let mut rows = Vec::new();
                for f in &r.failures {
                    rows.push(("Error".to_string(), f.clone()));
                }
                for w in &r.runtime_warnings {
                    rows.push(("Warning".to_string(), w.clone()));
                }
                SectionContent {
                    rows,
                    ..Default::default()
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
        super::common::scrollbar_track(viewport)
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

        let mut expanders = Vec::with_capacity(DIAGNOSTICS_SECTIONS.len());
        let mut rel_y = SpacingTokens::WINDOW_CONTENT_MARGIN.top;
        let val_col_w = (inner_w - 205.0).max(80.0);
        for (idx, (section, auto_id, icon_key, title_key)) in
            DIAGNOSTICS_SECTIONS.into_iter().enumerate()
        {
            let node_id = DIAG_EXPANDER_NODE_BASE + idx as u64;
            let expanded = self.expansion.is_expanded(section);
            let content = self.section_content(section, ctx);
            if self.snapshot.report.is_some()
                && content.rows.is_empty()
                && content.cpu_limits_table.is_empty()
                && content.factory_limits_table.is_empty()
            {
                continue;
            }
            let body_rows: Vec<(String, String, f32)> = content
                .rows
                .into_iter()
                .map(|(k, v)| {
                    let rh = wrapped_value_row_height(&v, val_col_w);
                    (k, v, rh)
                })
                .collect();
            let transports_summary: Option<(String, f32)> = None;
            let mut full_body_h = SECTION_BODY_TOP_GAP;
            if !content.cpu_limits_table.is_empty() {
                full_body_h += TABLE_HEADER_HEIGHT
                    + content.cpu_limits_table.len() as f32 * TABLE_ROW_HEIGHT
                    + 8.0;
            }
            for (_, _, rh) in &body_rows {
                full_body_h += *rh;
            }
            if !content.factory_limits_table.is_empty() {
                full_body_h += TABLE_HEADER_HEIGHT
                    + content.factory_limits_table.len() as f32 * TABLE_ROW_HEIGHT;
            } else if content.factory_limits_note.is_some() {
                full_body_h += 20.0;
            }
            if let Some((_, th)) = &transports_summary {
                full_body_h += *th;
            }
            let collapsible = CollapsibleSection {
                title: ctx.tr(title_key).to_string(),
                expanded,
                body_height_dip: full_body_h,
                header_height_dip: 22.0,
            };
            let animated_inner_h = if full_body_h > 0.0 {
                collapsible.animated_total_height(&self.motion, node_id)
            } else {
                22.0
            };
            let card_h = cp * 2.0 + animated_inner_h;
            expanders.push(ExpanderLayout {
                section,
                node_id,
                automation_id: auto_id,
                icon_key,
                title_key,
                card_rect: DipRect::new(pad_x, rel_y, card_w, card_h),
                header_rect: DipRect::new(pad_x + cp, rel_y + cp, inner_w, 22.0),
                collapsible,
                cpu_limits_table: content.cpu_limits_table,
                body_rows,
                factory_limits_table: content.factory_limits_table,
                factory_limits_note: content.factory_limits_note,
                transports_summary,
            });
            rel_y += card_h + gap;
        }

        let logging_h = cp * 2.0 + 22.0 + 34.0 + 8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT;
        let logging_rel_y = rel_y;
        let content_height = logging_rel_y + logging_h;

        let footer_h = WindowFooterSurface::desired_height();
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + content_height
            + footer_h
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical();
        let win_size = ctx.clamp_content_size(win_w, total, max_work_height_dip);
        let footer_rect = footer_rect_for_window(win_size);
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_w,
            (footer_rect.y
                - SpacingTokens::WINDOW_FOOTER_MARGIN.top
                - SpacingTokens::TITLE_BAR_HEIGHT)
                .max(0.0),
        );

        let sc = Self::scroll_state_for(self.scroll.scroll_y, scroll_viewport, content_height);
        let oy = scroll_viewport.y - sc.scroll_y;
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
            buttons: vec![Button::primary("")],
        };
        let fr = footer.action_rects(footer_rect);

        (
            win_size,
            DiagnosticsLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                expanders,
                logging_card,
                debug_log_row,
                open_logs_btn,
                clear_logs_btn,
                btn_run: fr[0],
            },
        )
    }
}

fn char_width_dip_12(ch: char) -> f32 {
    match ch {
        ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' => 3.2,
        '(' | ')' | '[' | ']' | '/' | '\\' | '·' => 3.8,
        '-' | 'f' | 'j' | 'r' | 't' => 4.3,
        '0'..='9' | '°' => 6.4,
        'a' | 'b' | 'c' | 'd' | 'e' | 'g' | 'h' | 'k' | 'n' | 'o' | 'p' | 'q' | 's' | 'u' | 'v'
        | 'x' | 'y' | 'z' => 6.0,
        'm' | 'w' => 9.2,
        'M' | 'W' => 10.2,
        'A'..='Z' => 7.8,
        '—' => 11.2,
        c if c.is_ascii() => 6.2,
        _ => 11.5,
    }
}

/// Estimates wrapped line count for Segoe UI 12 DIP text using per-glyph widths and word wrapping
/// so single-line values never reserve a bogus extra blank line while long multi-line summaries
/// grow to fit cleanly.
fn estimate_value_lines(text: &str, width_dip: f32) -> usize {
    if text.is_empty() {
        return 1;
    }
    let max_w = width_dip.max(24.0);
    let mut total_lines = 0usize;
    for para in text.split('\n') {
        if para.is_empty() {
            total_lines += 1;
            continue;
        }
        let mut lines = 1usize;
        let mut line_w = 0.0_f32;
        for token in para.split_inclusive(' ') {
            let trimmed_w: f32 = token
                .trim_end_matches(' ')
                .chars()
                .map(char_width_dip_12)
                .sum();
            let full_w: f32 = token.chars().map(char_width_dip_12).sum();
            if line_w > 0.0 && line_w + trimmed_w > max_w {
                lines += 1;
                line_w = 0.0;
            }
            if full_w > max_w {
                let mut cur_w = line_w;
                for ch in token.chars() {
                    let cw = char_width_dip_12(ch);
                    if cur_w > 0.0 && cur_w + cw > max_w {
                        lines += 1;
                        cur_w = cw;
                    } else {
                        cur_w += cw;
                    }
                }
                line_w = cur_w;
            } else {
                line_w += full_w;
            }
        }
        total_lines += lines;
    }
    total_lines.max(1)
}

fn wrapped_value_row_height(text: &str, width_dip: f32) -> f32 {
    let lines = estimate_value_lines(text, width_dip);
    (lines as f32 * VALUE_LINE_HEIGHT + VALUE_ROW_PADDING_V).max(VALUE_ROW_MIN_HEIGHT)
}

#[cfg(test)]
fn format_capability_word(word: &str) -> String {
    match word.to_ascii_lowercase().as_str() {
        "ec" => "EC".to_string(),
        "wmi" => "WMI".to_string(),
        "hid" => "HID".to_string(),
        "gpu" => "GPU".to_string(),
        "cpu" => "CPU".to_string(),
        "ac" => "AC".to_string(),
        "dds" => "DDS".to_string(),
        "mux" => "MUX".to_string(),
        "bios" => "BIOS".to_string(),
        "nvapi" => "NVAPI".to_string(),
        "msr" => "MSR".to_string(),
        "mmio" => "MMIO".to_string(),
        "rgb" => "RGB".to_string(),
        _ => {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

#[cfg(test)]
fn display_capability_label(key: &str) -> String {
    match key.trim() {
        "transport_wmi" => "WMI".to_string(),
        "transport_hid" => "HID".to_string(),
        "transport_ec" | "embedded_controller" => "EC".to_string(),
        "transport_driver" => "Driver".to_string(),
        "transport_gpu" => "GPU".to_string(),
        "cpu_boost_and_power_limits" => "CPU Power".to_string(),
        "gpu_power_limit" => "GPU Power".to_string(),
        "ac_adapter_power_limit" => "AC Adapter".to_string(),
        "fan_control" => "Fans".to_string(),
        "keyboard_lighting" => "Lighting".to_string(),
        "battery_charge_limit" => "Battery Limit".to_string(),
        "mux_dds" => "MUX / DDS".to_string(),
        other => {
            let trimmed = other.strip_prefix("transport_").unwrap_or(other);
            trimmed
                .split('_')
                .filter(|s| !s.is_empty())
                .map(format_capability_word)
                .collect::<Vec<_>>()
                .join(" ")
        }
    }
}

#[cfg(test)]
fn short_transport_label(name: &str) -> String {
    match name.trim() {
        "Embedded Controller" | "embedded_controller" | "transport_ec" => "EC".to_string(),
        "Kernel Driver" | "transport_driver" => "Driver".to_string(),
        "GPU Telemetry" | "transport_gpu" => "GPU".to_string(),
        "transport_wmi" => "WMI".to_string(),
        "transport_hid" => "HID".to_string(),
        "cpu_boost_and_power_limits" | "Cpu Boost And Power Limits" => "CPU Power".to_string(),
        "gpu_power_limit" | "Gpu Power Limit" => "GPU Power".to_string(),
        "ac_adapter_power_limit" | "Ac Adapter Power Limit" => "AC Adapter".to_string(),
        "fan_control" | "Fan Control" => "Fans".to_string(),
        "keyboard_lighting" | "Keyboard Lighting" => "Lighting".to_string(),
        "battery_charge_limit" | "Battery Charge Limit" => "Battery Limit".to_string(),
        "mux_dds" | "Mux Dds" => "MUX / DDS".to_string(),
        other => {
            if other.starts_with("transport_") || other.contains('_') {
                display_capability_label(other)
            } else {
                other.to_string()
            }
        }
    }
}

#[cfg(test)]
fn format_capability_detail_display(detail: &str) -> String {
    let trimmed = detail.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("dgpu asleep") || (lower.contains("asleep") && lower.contains("not woken")) {
        return "Asleep (not woken)".to_string();
    }
    trimmed.to_string()
}

fn format_gpu_power_state_display(state: &str) -> String {
    let trimmed = state.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("asleep") {
        return "Asleep".to_string();
    }
    if lower.contains("active") || lower == "d0" {
        return "Active".to_string();
    }
    trimmed.to_string()
}

fn format_fan_backend_display(backend: &str, native_supported: bool) -> String {
    let trimmed = backend.trim();
    let lower = trimmed.to_ascii_lowercase();
    if native_supported && !lower.contains("firmware") && !lower.contains("native") {
        // Avoid nested parens such as "Firmware & Software (Software (WMI))".
        if let Some(open) = trimmed.find('(')
            && let Some(close) = trimmed.rfind(')')
            && close > open
        {
            let inner = trimmed[open + 1..close].trim();
            if !inner.is_empty() {
                return format!("Firmware & Software ({inner})");
            }
        }
        return format!("Firmware & Software ({trimmed})");
    }
    trimmed.to_string()
}

fn strip_parenthetical_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_power_source_display(source: &str) -> String {
    let trimmed = source.trim();
    if trimmed.eq_ignore_ascii_case("Barrel adapter") {
        return "Barrel Adapter".to_string();
    }
    trimmed.to_string()
}

fn format_intel_epo_display(status: &str) -> String {
    let trimmed = status.trim();
    if trimmed.eq_ignore_ascii_case("Config header valid") {
        return "Available".to_string();
    }
    trimmed.to_string()
}

#[cfg(test)]
fn format_interfaces_display(interfaces: &str) -> String {
    interfaces
        .split(',')
        .map(strip_parenthetical_tags)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
fn format_lighting_transports_display(transports: &str) -> String {
    let items: Vec<&str> = transports
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        return String::new();
    }
    let acer_hid_count = items
        .iter()
        .filter(|s| s.to_ascii_lowercase().starts_with("acer-hid-"))
        .count();
    let mut parts = Vec::new();
    if acer_hid_count > 0 {
        let noun = if acer_hid_count == 1 {
            "device"
        } else {
            "devices"
        };
        parts.push(format!("Acer HID ({acer_hid_count} {noun})"));
    }
    for item in items {
        if !item.to_ascii_lowercase().starts_with("acer-hid-") {
            parts.push(item.to_string());
        }
    }
    parts.join(" · ")
}

fn format_lighting_device_display(entry: &str) -> String {
    let trimmed = entry.trim();
    let (head, tail) = if let Some((h, t)) = trimmed.split_once(" - ") {
        (h.trim(), Some(t.trim()))
    } else {
        (trimmed, None)
    };
    let name = strip_parenthetical_tags(head);
    let Some(detail) = tail else {
        return name;
    };
    let mut parts = Vec::new();
    for seg in detail.split('•').map(str::trim).filter(|s| !s.is_empty()) {
        let cleaned = seg
            .replace("independently controlled ", "")
            .replace("detected hardware effects", "Hardware Effects")
            .replace("hardware effects", "Hardware Effects")
            .replace("1 LEDs", "1 LED")
            .replace("1 zones", "1 Zone")
            .replace(" zones", " Zones")
            .replace(" zone", " Zone");
        parts.push(cleaned);
    }
    if parts.is_empty() {
        name
    } else {
        format!("{name} · {}", parts.join(" · "))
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
                    expander_header_band_rect(exp.card_rect),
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

        // Clip scrolled controls so they never steal clicks from the footer.
        frame.clip_content_controls(l.scroll_viewport);

        frame.controls.push(ControlRecord::button(
            id,
            "Diagnostics.BtnGenerateReport",
            ctx.tr(StringKey::Generate_Report),
            l.btn_run,
            !self.snapshot.is_loading,
        ));

        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) =
            self.compute_layout(ctx, frame.window_size.height.min(ctx.max_work_height_dip));
        let cp = SpacingTokens::CARD_PADDING;
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Hardware_Diagnostics),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        let key_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_single_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);

        for exp in &l.expanders {
            canvas.fill_rounded_rect(exp.card_rect, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let header_state = self.state_for(exp.automation_id, true);
            if header_state.pressed || header_state.hovered {
                let highlight = if header_state.pressed {
                    ctx.theme.button_second
                } else {
                    ctx.theme.button_hover
                };
                canvas.fill_rounded_rect(
                    expander_header_band_rect(exp.card_rect),
                    RadiiTokens::CONTROL,
                    highlight,
                )?;
            }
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
            exp.collapsible.draw_chevron(
                canvas,
                DipRect::new(
                    exp.header_rect.right() - 16.0,
                    exp.header_rect.center_y() - 7.0,
                    14.0,
                    14.0,
                ),
                ctx.theme.text_secondary,
                &self.motion,
                exp.node_id,
            )?;

            let section_inner = DipRect::new(
                exp.header_rect.x,
                exp.header_rect.y,
                exp.header_rect.width,
                (exp.card_rect.bottom() - cp - exp.header_rect.y).max(0.0),
            );
            if let Some(body_clip) =
                exp.collapsible
                    .body_clip_rect(section_inner, &self.motion, exp.node_id)
            {
                let reveal_p = exp.collapsible.reveal_progress(&self.motion, exp.node_id);
                let body_tx = preysense_ui::controls::CollapsibleSection::push_body_transition(
                    canvas, body_clip, reveal_p,
                );
                let mut y = body_clip.y + SECTION_BODY_TOP_GAP;
                if !exp.cpu_limits_table.is_empty() {
                    y = draw_power_limit_table(
                        canvas,
                        exp.header_rect.x,
                        y,
                        exp.header_rect.width,
                        ctx.tr(StringKey::Diag_Source),
                        &exp.cpu_limits_table,
                        ctx,
                    )?;
                    y += 8.0;
                }
                let val_w = (exp.header_rect.width - 205.0).max(40.0);
                for (k, v, rh) in &exp.body_rows {
                    canvas.draw_text(
                        k,
                        DipRect::new(exp.header_rect.x, y, 195.0, VALUE_ROW_MIN_HEIGHT),
                        &key_fmt,
                        ctx.theme.text_secondary,
                        None,
                    )?;
                    let vr = DipRect::new(exp.header_rect.x + 205.0, y, val_w, *rh);
                    if *rh <= VALUE_ROW_MIN_HEIGHT + 0.5 {
                        canvas.draw_text(v, vr, &val_single_fmt, ctx.theme.text_primary, None)?;
                    } else {
                        draw_wrapped_text(
                            canvas,
                            DipRect::new(vr.x, vr.y + 2.0, vr.width, (vr.height - 2.0).max(16.0)),
                            v,
                            TypographyTokens::FONT_SIZE_CONTROL,
                            TextWeight::Medium,
                            ctx.theme.text_primary,
                            ctx,
                        )?;
                    }
                    y += *rh;
                }
                if !exp.factory_limits_table.is_empty() {
                    let _ = draw_power_limit_table(
                        canvas,
                        exp.header_rect.x,
                        y,
                        exp.header_rect.width,
                        ctx.tr(StringKey::Mode),
                        &exp.factory_limits_table,
                        ctx,
                    )?;
                } else if let Some(note) = exp.factory_limits_note.as_deref() {
                    canvas.draw_text(
                        note,
                        DipRect::new(exp.header_rect.x, y, exp.header_rect.width, 20.0),
                        &key_fmt,
                        ctx.theme.text_muted,
                        None,
                    )?;
                }
                if let Some((summary_text, th)) = &exp.transports_summary {
                    canvas.draw_text(
                        "Transports",
                        DipRect::new(exp.header_rect.x, y, 195.0, VALUE_ROW_MIN_HEIGHT),
                        &key_fmt,
                        ctx.theme.text_secondary,
                        None,
                    )?;
                    let tr_rect = DipRect::new(exp.header_rect.x + 205.0, y, val_w, *th);
                    if *th <= VALUE_ROW_MIN_HEIGHT + 0.5 {
                        canvas.draw_text(
                            summary_text,
                            tr_rect,
                            &val_single_fmt,
                            ctx.theme.text_primary,
                            None,
                        )?;
                    } else {
                        draw_wrapped_text(
                            canvas,
                            DipRect::new(
                                tr_rect.x,
                                tr_rect.y + 2.0,
                                tr_rect.width,
                                (tr_rect.height - 2.0).max(16.0),
                            ),
                            summary_text,
                            TypographyTokens::FONT_SIZE_CONTROL,
                            TextWeight::Medium,
                            ctx.theme.text_primary,
                            ctx,
                        )?;
                    }
                }
                preysense_ui::controls::CollapsibleSection::pop_body_transition(canvas, body_tx);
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
        let sw = SettingSwitchRow {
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
        };
        sw.draw_with_motion(
            canvas,
            l.debug_log_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            0x4300,
        )?;
        let mut open_btn = Button::new(ctx.tr(StringKey::Open_Logs), ButtonVariant::Standard);
        open_btn.icon_key = Some("Lucide.FolderOpen");
        open_btn.automation_id = "Diagnostics.BtnOpenLogs".to_string();
        open_btn.state = self.state_for("Diagnostics.BtnOpenLogs", true);
        open_btn.draw(canvas, l.open_logs_btn, &ctx.theme, ctx.locale.code())?;
        let mut clear_btn = Button::subtle_danger(ctx.tr(StringKey::Clear_Logs));
        clear_btn.icon_key = Some("Lucide.Trash2");
        clear_btn.automation_id = "Diagnostics.BtnClearLogs".to_string();
        clear_btn.state = self.state_for("Diagnostics.BtnClearLogs", true);
        clear_btn.draw(canvas, l.clear_logs_btn, &ctx.theme, ctx.locale.code())?;

        canvas.pop_clip();
        let sc = Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
        if sc.max_scroll() > 0.5 {
            let track = Self::scrollbar_track_rect(l.scroll_viewport);
            sc.draw_scrollbar_with_motion(
                canvas,
                track,
                &ctx.theme,
                self.dragging_scrollbar,
                self.scrollbar_hovered,
                &self.motion,
                0x4301,
            )?;
        }

        // Footer: single full-width Generate Report action (generates and opens save dialog).
        let mut run_btn = Button::primary(ctx.tr(StringKey::Generate_Report));
        run_btn.icon_key = Some("Lucide.FileText");
        run_btn.automation_id = "Diagnostics.BtnGenerateReport".to_string();
        run_btn.state = self.state_for("Diagnostics.BtnGenerateReport", !self.snapshot.is_loading);
        let footer = WindowFooterSurface {
            buttons: vec![run_btn],
        };
        footer.draw(canvas, l.footer_rect, &ctx.theme, ctx.locale.code())
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        self.dragging_scrollbar = false;
        self.scrollbar_hovered = false;
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.motion.clear_all();
        Vec::new()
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
            frame
                .hit_control(pt)
                .filter(|c| c.is_enabled)
                .map(|c| c.automation_id.clone())
        };
        let prev_sb = self.dragging_scrollbar || self.scrollbar_hovered;
        let changed = next != self.hovered_id || next_sb_hover != self.scrollbar_hovered;
        self.hovered_id = next;
        self.scrollbar_hovered = next_sb_hover;
        let next_sb = self.dragging_scrollbar || self.scrollbar_hovered;
        if prev_sb != next_sb {
            ScrollViewState::sync_scrollbar_expand(&mut self.motion, 0x4301, next_sb, Instant::now());
        }
        if changed {
            let sw = RectangularSwitch {
                checked: self.snapshot.debug_logging_enabled,
                on_text: None,
                off_text: None,
                state: self.state_for("Diagnostics.SwitchDebugLogging", true),
                automation_id: String::new(),
            };
            sw.sync_motion(&mut self.motion, 0x4300, &ctx.theme, Instant::now());
        }
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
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
                ScrollViewState::sync_scrollbar_expand(&mut self.motion, 0x4301, true, Instant::now());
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
            self.pressed_id = frame
                .hit_control(pt)
                .filter(|c| c.is_enabled)
                .map(|c| c.automation_id.clone());
            let sw = RectangularSwitch {
                checked: self.snapshot.debug_logging_enabled,
                on_text: None,
                off_text: None,
                state: self.state_for("Diagnostics.SwitchDebugLogging", true),
                automation_id: String::new(),
            };
            sw.sync_motion(&mut self.motion, 0x4300, &ctx.theme, Instant::now());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        if self.dragging_scrollbar {
            self.dragging_scrollbar = false;
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let sc =
                Self::scroll_state_for(self.scroll.scroll_y, l.scroll_viewport, l.content_height);
            let track = Self::scrollbar_track_rect(l.scroll_viewport);
            self.scrollbar_hovered =
                sc.thumb_rect(track).is_some() && Self::scrollbar_hit_rect(track).contains(pt);
            ScrollViewState::sync_scrollbar_expand(
                &mut self.motion,
                0x4301,
                self.scrollbar_hovered,
                Instant::now(),
            );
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
        if id == "Diagnostics.SwitchDebugLogging" {
            self.snapshot.debug_logging_enabled = !self.snapshot.debug_logging_enabled;
            let sw = RectangularSwitch {
                checked: self.snapshot.debug_logging_enabled,
                on_text: None,
                off_text: None,
                state: self.state_for("Diagnostics.SwitchDebugLogging", true),
                automation_id: String::new(),
            };
            sw.sync_motion(&mut self.motion, 0x4300, &ctx.theme, Instant::now());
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
        for (section, auto_id, _, _) in DIAGNOSTICS_SECTIONS {
            if id == auto_id {
                let next = !self.expansion.is_expanded(section);
                self.expansion.set_expanded(section, next);
                self.motion.trigger_content_reveal(
                    Self::expander_node_id(section),
                    next,
                    Instant::now(),
                );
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

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn has_resizing_motion(&self) -> bool {
        self.motion.next_deadline(Instant::now()).is_some()
    }
}

fn draw_power_limit_table(
    canvas: &mut Canvas<'_>,
    x: f32,
    start_y: f32,
    width: f32,
    label_header: &str,
    rows: &[PowerLimitTableRow],
    ctx: &ViewContext,
) -> Result<f32, RenderError> {
    let has_tau = rows.iter().any(|r| r.tau.is_some());
    let has_gpu = rows.iter().any(|r| r.gpu.is_some());
    let has_prochot = rows.iter().any(|r| r.prochot.is_some());
    let pl_col_w = if has_prochot {
        64.0_f32
    } else if has_gpu {
        72.0_f32
    } else {
        88.0_f32
    };
    let tau_col_w = if has_tau {
        if has_prochot {
            50.0_f32
        } else if has_gpu {
            56.0_f32
        } else {
            64.0_f32
        }
    } else {
        0.0_f32
    };
    let gpu_col_w = if has_gpu {
        if has_prochot { 64.0_f32 } else { 72.0_f32 }
    } else {
        0.0_f32
    };
    let prochot_col_w = if has_prochot { 72.0_f32 } else { 0.0_f32 };
    let label_col_w =
        (width - pl_col_w * 2.0 - tau_col_w - gpu_col_w - prochot_col_w - 16.0).max(80.0);
    let hdr_rect = DipRect::new(x, start_y, width, TABLE_HEADER_HEIGHT);
    canvas.fill_rounded_rect(hdr_rect, 4.0, ctx.theme.button_main)?;
    let hdr_l = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CAPTION,
        TextWeight::SemiBold,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center);
    let hdr_r = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CAPTION,
        TextWeight::SemiBold,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Trailing, VerticalAlign::Center);
    canvas.draw_text(
        label_header,
        DipRect::new(x + 8.0, start_y, label_col_w, TABLE_HEADER_HEIGHT),
        &hdr_l,
        ctx.theme.text_secondary,
        None,
    )?;
    canvas.draw_text(
        "PL1",
        DipRect::new(
            x + 8.0 + label_col_w,
            start_y,
            pl_col_w,
            TABLE_HEADER_HEIGHT,
        ),
        &hdr_r,
        ctx.theme.text_secondary,
        None,
    )?;
    canvas.draw_text(
        "PL2",
        DipRect::new(
            x + 8.0 + label_col_w + pl_col_w,
            start_y,
            pl_col_w,
            TABLE_HEADER_HEIGHT,
        ),
        &hdr_r,
        ctx.theme.text_secondary,
        None,
    )?;
    if has_tau {
        canvas.draw_text(
            "Tau",
            DipRect::new(
                x + 8.0 + label_col_w + pl_col_w * 2.0,
                start_y,
                tau_col_w,
                TABLE_HEADER_HEIGHT,
            ),
            &hdr_r,
            ctx.theme.text_secondary,
            None,
        )?;
    }
    if has_gpu {
        canvas.draw_text(
            "GPU",
            DipRect::new(
                x + 8.0 + label_col_w + pl_col_w * 2.0 + tau_col_w,
                start_y,
                gpu_col_w,
                TABLE_HEADER_HEIGHT,
            ),
            &hdr_r,
            ctx.theme.text_secondary,
            None,
        )?;
    }
    if has_prochot {
        canvas.draw_text(
            "PROCHOT",
            DipRect::new(
                x + 8.0 + label_col_w + pl_col_w * 2.0 + tau_col_w + gpu_col_w,
                start_y,
                prochot_col_w,
                TABLE_HEADER_HEIGHT,
            ),
            &hdr_r,
            ctx.theme.text_secondary,
            None,
        )?;
    }

    let row_l = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Medium,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    let row_r = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Medium,
        ctx.locale.code(),
    )
    .with_tabular(true)
    .with_align(TextAlign::Trailing, VerticalAlign::Center)
    .with_ellipsis(true);

    let mut y = start_y + TABLE_HEADER_HEIGHT;
    for row in rows {
        let rr = DipRect::new(x, y, width, TABLE_ROW_HEIGHT);
        if row.is_active {
            let row_tint = ctx
                .theme
                .accent
                .with_alpha(if ctx.theme.is_light { 28 } else { 32 });
            canvas.fill_rounded_rect(rr, 4.0, row_tint)?;
            canvas.fill_rounded_rect(
                DipRect::new(rr.x + 2.0, rr.y + 4.0, 2.0, (rr.height - 8.0).max(4.0)),
                1.0,
                ctx.theme.accent,
            )?;
        }
        let fg = if row.is_active {
            ctx.theme.text_primary
        } else {
            ctx.theme.text_secondary
        };
        canvas.draw_text(
            &row.label,
            DipRect::new(x + 8.0, y, label_col_w, TABLE_ROW_HEIGHT),
            &row_l,
            fg,
            None,
        )?;
        canvas.draw_text(
            &row.pl1,
            DipRect::new(x + 8.0 + label_col_w, y, pl_col_w, TABLE_ROW_HEIGHT),
            &row_r,
            ctx.theme.text_primary,
            None,
        )?;
        canvas.draw_text(
            &row.pl2,
            DipRect::new(
                x + 8.0 + label_col_w + pl_col_w,
                y,
                pl_col_w,
                TABLE_ROW_HEIGHT,
            ),
            &row_r,
            ctx.theme.text_primary,
            None,
        )?;
        if has_tau {
            canvas.draw_text(
                row.tau.as_deref().unwrap_or(EM_DASH),
                DipRect::new(
                    x + 8.0 + label_col_w + pl_col_w * 2.0,
                    y,
                    tau_col_w,
                    TABLE_ROW_HEIGHT,
                ),
                &row_r,
                ctx.theme.text_primary,
                None,
            )?;
        }
        if has_gpu {
            canvas.draw_text(
                row.gpu.as_deref().unwrap_or(EM_DASH),
                DipRect::new(
                    x + 8.0 + label_col_w + pl_col_w * 2.0 + tau_col_w,
                    y,
                    gpu_col_w,
                    TABLE_ROW_HEIGHT,
                ),
                &row_r,
                ctx.theme.text_primary,
                None,
            )?;
        }
        if has_prochot {
            canvas.draw_text(
                row.prochot.as_deref().unwrap_or(EM_DASH),
                DipRect::new(
                    x + 8.0 + label_col_w + pl_col_w * 2.0 + tau_col_w + gpu_col_w,
                    y,
                    prochot_col_w,
                    TABLE_ROW_HEIGHT,
                ),
                &row_r,
                ctx.theme.text_primary,
                None,
            )?;
        }
        y += TABLE_ROW_HEIGHT;
    }
    Ok(y)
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
        assert!(ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Diagnostics.Window");
        assert_eq!(DIAGNOSTICS_SECTIONS.len(), 8);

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

        // Header row and Refresh button are removed; scroll viewport starts right below the title bar.
        assert!(frame.header_rect.is_none());
        assert!(frame.find_control("Diagnostics.BtnRefresh").is_none());
        assert_eq!(vp.y, SpacingTokens::TITLE_BAR_HEIGHT);

        let click = |v: &mut DiagnosticsWindowView, aid: &str| {
            let f = v.build_frame(&ctx, ctx.max_work_height_dip);
            let r = f.find_control(aid).unwrap().rect;
            let p = DipPoint::new(r.center_x(), r.center_y());
            let _ = v.handle_pointer_down(p, MouseButton::Left, &ctx);
            v.handle_pointer_up(p, MouseButton::Left, &ctx)
        };

        assert_eq!(
            click(&mut view, "Diagnostics.BtnGenerateReport"),
            vec![ViewAction::GenerateDiagnosticsReport]
        );
        assert!(frame.find_control("Diagnostics.BtnCopyReport").is_none());
        assert!(frame.find_control("Diagnostics.BtnExportReport").is_none());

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
        // Clear Logs emits ViewAction::ClearLogs (confirmed via modal in app host).
        assert_eq!(
            click(&mut view, "Diagnostics.BtnClearLogs"),
            vec![ViewAction::ClearLogs]
        );
        // Footer has only the single full-width Generate Report button (no separate Save button).
        assert!(frame.find_control("Diagnostics.BtnSaveReport").is_none());

        // Mouse wheel scrolls back up.
        let before = view.scroll.scroll_y;
        assert!(view.handle_mouse_wheel(DipPoint::new(200.0, 200.0), 1.0, &ctx));
        assert!(view.scroll.scroll_y < before);
    }

    #[test]
    fn diagnostics_cpu_and_factory_power_tables_render_without_clipping_and_animate_expanders() {
        use preysense_core::diagnostics::{CpuPowerDiagnosticsSection, FactoryModePowerLimit};

        let mut ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let report = HardwareDiagnosticsReport {
            manufacturer: "Acer".to_string(),
            model: "PHN16S-71".to_string(),
            bios_version: "1.08".to_string(),
            motherboard: "Board".to_string(),
            ec_firmware_version: "1.08".to_string(),
            windows_version: "11".to_string(),
            preysense_version: "4.0.0".to_string(),
            cpu_model: "Core Ultra 9".to_string(),
            gpu_models: vec!["RTX 5070 Ti".to_string()],
            driver_status: "OK".to_string(),
            active_performance_mode: "Balanced".to_string(),
            power_source: "AC".to_string(),
            capabilities: Vec::new(),
            runtime_warnings: Vec::new(),
            failures: Vec::new(),
            cpu_power: CpuPowerDiagnosticsSection {
                configured_pl1_watts: Some(55),
                configured_pl2_watts: Some(115),
                configured_tau_seconds: Some(28),
                ec_requested_pl1_watts: Some(1536.0),
                ec_requested_pl2_watts: Some(115.0),
                ec_requested_pl1_status: EramPowerReadingStatus::OutOfRange,
                ec_requested_pl2_status: EramPowerReadingStatus::Valid,
                msr_pl1_watts: Some(55),
                msr_pl2_watts: Some(115),
                mmio_pl1_watts: Some(55),
                mmio_pl2_watts: Some(115),
                factory_mode_limits: vec![
                    FactoryModePowerLimit {
                        mode: "Eco".to_string(),
                        pl1_watts: Some(35),
                        pl2_watts: Some(55),
                        gpu_watts: Some(80),
                        tcc_offset_celsius: None,
                        prochot_celsius: None,
                        raw_pl1_watts: None,
                        raw_pl2_watts: None,
                        policy_source: None,
                    },
                    FactoryModePowerLimit {
                        mode: "Balanced".to_string(),
                        pl1_watts: Some(55),
                        pl2_watts: Some(115),
                        gpu_watts: Some(115),
                        tcc_offset_celsius: Some(8),
                        prochot_celsius: Some(97),
                        raw_pl1_watts: None,
                        raw_pl2_watts: None,
                        policy_source: None,
                    },
                    FactoryModePowerLimit {
                        mode: "Turbo".to_string(),
                        pl1_watts: Some(85),
                        pl2_watts: Some(150),
                        gpu_watts: Some(140),
                        tcc_offset_celsius: Some(0),
                        prochot_celsius: Some(105),
                        raw_pl1_watts: None,
                        raw_pl2_watts: None,
                        policy_source: None,
                    },
                ],
                ..Default::default()
            },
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
        ctx.reduced_motion = true;
        view.expansion
            .set_expanded(DiagnosticsSection::CpuAndPowerLimits, true);
        view.expansion
            .set_expanded(DiagnosticsSection::FactoryModeLimits, true);
        let (_, l) = view.compute_layout(&ctx, 1200.0);
        let cpu_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::CpuAndPowerLimits)
            .expect("CPU expander");
        let factory_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::FactoryModeLimits)
            .expect("Factory Mode Limits expander");
        assert_eq!(cpu_exp.cpu_limits_table.len(), 4);
        assert!(cpu_exp.factory_limits_table.is_empty());
        // Out-of-range Panther Lake ERAM byte (1536) must display Unavailable, never "1536 W".
        assert_eq!(
            cpu_exp.cpu_limits_table[1].pl1,
            ctx.tr(StringKey::Diag_Unavailable)
        );
        assert_eq!(cpu_exp.cpu_limits_table[1].pl2, "115 W");
        assert_eq!(factory_exp.factory_limits_table.len(), 3);
        assert!(factory_exp.factory_limits_table[1].is_active);
        assert_eq!(
            factory_exp.factory_limits_table[1].gpu.as_deref(),
            Some("115 W")
        );
        assert!(factory_exp.body_rows.is_empty());
        // Factory Mode Limits card accommodates its table cleanly without clipping.
        let min_factory_body = TABLE_HEADER_HEIGHT + 3.0 * TABLE_ROW_HEIGHT;
        assert!(
            factory_exp.collapsible.body_height_dip >= min_factory_body,
            "Factory expander body height ({}) must fit all table rows (>= {min_factory_body})",
            factory_exp.collapsible.body_height_dip
        );
    }

    #[test]
    fn diagnostics_polish_transports_em_dash_merged_rows_gpu_limit_and_hover() {
        use preysense_core::diagnostics::{
            CpuPowerDiagnosticsSection, DiagnosticCapabilityItem, DiagnosticCapabilityStatus,
            GpuDisplayDiagnosticsSection,
        };

        // 1. Short transport labels strip transport_ prefix and format acronyms concisely.
        assert_eq!(display_capability_label("transport_wmi"), "WMI");
        assert_eq!(display_capability_label("transport_hid"), "HID");
        assert_eq!(display_capability_label("transport_ec"), "EC");
        assert_eq!(display_capability_label("transport_driver"), "Driver");
        assert_eq!(display_capability_label("transport_gpu"), "GPU");
        assert_eq!(
            display_capability_label("cpu_boost_and_power_limits"),
            "CPU Power"
        );
        assert_eq!(display_capability_label("gpu_power_limit"), "GPU Power");
        assert_eq!(
            short_transport_label("Cpu Boost And Power Limits"),
            "CPU Power"
        );
        assert_eq!(short_transport_label("Gpu Power Limit"), "GPU Power");
        assert_eq!(short_transport_label("Embedded Controller"), "EC");
        assert_eq!(short_transport_label("transport_wmi"), "WMI");
        assert_eq!(short_transport_label("transport_ec"), "EC");

        let mut ctx = ViewContext::new(
            WindowSurfaceId::Diagnostics,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        ctx.reduced_motion = true;

        let report = HardwareDiagnosticsReport {
            manufacturer: "Acer".to_string(),
            model: "PHN16S-71".to_string(),
            bios_version: "1.08".to_string(),
            motherboard: "Board".to_string(),
            ec_firmware_version: "1.08".to_string(),
            windows_version: "11".to_string(),
            preysense_version: "4.0.0".to_string(),
            cpu_model: "Core Ultra 9".to_string(),
            gpu_models: vec!["RTX 5070 Ti".to_string()],
            driver_status: "OK".to_string(),
            active_performance_mode: "Balanced".to_string(),
            power_source: "AC".to_string(),
            capabilities: vec![
                DiagnosticCapabilityItem {
                    key: "embedded_controller".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "cpu_boost_and_power_limits".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "gpu_power_limit".to_string(),
                    status: DiagnosticCapabilityStatus::Unavailable,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "ac_adapter_power_limit".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "fan_control".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "keyboard_lighting".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "battery_charge_limit".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
                DiagnosticCapabilityItem {
                    key: "mux_dds".to_string(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: None,
                },
            ],
            runtime_warnings: Vec::new(),
            failures: Vec::new(),
            cpu_power: CpuPowerDiagnosticsSection {
                configured_pl1_watts: None,
                configured_pl2_watts: None,
                configured_tau_seconds: None,
                cpu_boost_policy: None,
                msr_locked: Some(false),
                mmio_locked: Some(false),
                msr_status: Some("Available".to_string()),
                mmio_status: Some("Available".to_string()),
                prochot_effective_celsius: Some(97),
                prochot_factory_celsius: Some(105),
                prochot_tj_max_celsius: Some(105),
                prochot_tcc_offset_celsius: Some(8),
                prochot_locked: Some(false),
                cpu_p_core_base_mhz: Some(3100),
                cpu_p_core_turbo_mhz: Some(5400),
                cpu_e_core_base_mhz: None,
                cpu_e_core_turbo_mhz: Some(4600),
                ..Default::default()
            },
            gpu_display: GpuDisplayDiagnosticsSection {
                current_gpu_mode: Some("Optimus".to_string()),
                dds_capability: "Supported".to_string(),
                bios_mux_capability: "Supported".to_string(),
                configured_gpu_power_limit_watts: Some(115),
                gpu_power_range: Some("50-115 W".to_string()),
                supported_refresh_rates: Some(
                    "48 Hz, 60 Hz, 96 Hz, 120 Hz, 144 Hz, 165 Hz, 240 Hz".to_string(),
                ),
                current_refresh_rate: Some("240 Hz".to_string()),
                dgpu_power_state: Some("D3cold (asleep)".to_string()),
                ..Default::default()
            },
            fans_thermal: preysense_core::diagnostics::FansThermalDiagnosticsSection {
                verified_temperatures_summary: Some("CPU 70 °C (EC CTMP)".to_string()),
                ..Default::default()
            },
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
        view.expansion
            .set_expanded(DiagnosticsSection::CpuAndPowerLimits, true);
        view.expansion
            .set_expanded(DiagnosticsSection::GpuAndDisplay, true);
        view.expansion
            .set_expanded(DiagnosticsSection::FansAndThermal, true);

        let (_, l) = view.compute_layout(&ctx, 1400.0);

        // System Information omits raw Transports enumeration and does not duplicate power source.
        let sys_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::SystemInformation)
            .expect("System expander");
        assert!(sys_exp.transports_summary.is_none());
        assert!(
            sys_exp
                .body_rows
                .iter()
                .all(|(k, _, _)| k != ctx.tr(StringKey::Diag_ModeAndPower))
        );
        assert!(
            sys_exp
                .body_rows
                .iter()
                .any(|(k, v, _)| k == ctx.tr(StringKey::Diag_ActivePerformanceMode) && !v.is_empty())
        );

        // Empty optional sections (FactoryModeLimits, InitializationFailures) are hidden.
        assert!(
            l.expanders
                .iter()
                .all(|e| e.section != DiagnosticsSection::FactoryModeLimits)
        );
        assert!(
            l.expanders
                .iter()
                .all(|e| e.section != DiagnosticsSection::InitializationFailures)
        );

        // Configured row is hidden when no explicit override exists; MSR/MMIO stay visible.
        let cpu_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::CpuAndPowerLimits)
            .expect("CPU expander");
        assert_eq!(cpu_exp.cpu_limits_table.len(), 3);
        assert!(
            cpu_exp
                .cpu_limits_table
                .iter()
                .all(|r| r.label != ctx.tr(StringKey::Diag_Configured))
        );
        assert_eq!(
            cpu_exp.cpu_limits_table[1].pl1,
            ctx.tr(StringKey::Diag_Unavailable)
        );
        let cpu_row = |k: &str| {
            cpu_exp
                .body_rows
                .iter()
                .find(|(key, _, _)| key == k)
                .map(|(_, val, _)| val.as_str())
        };
        assert!(cpu_row(ctx.tr(StringKey::Diag_Cpu_Boost_Policy)).is_none());
        assert!(cpu_row(ctx.tr(StringKey::Diag_ConfiguredTau)).is_none());
        assert!(cpu_row("Interfaces").is_none());
        assert_eq!(cpu_row("MSR / MMIO"), Some("Unlocked · Available"));
        assert!(cpu_row("MSR Status").is_none());
        assert!(cpu_row("MMIO Status").is_none());
        assert_eq!(
            cpu_row("PROCHOT"),
            Some("97 °C (Factory 105 °C · TjMax 105 °C · Unlocked)")
        );
        assert_eq!(
            cpu_row("CPU Frequencies"),
            Some("P 3100/5400 MHz · E 4600 MHz")
        );
        assert!(cpu_row("P-Core Frequencies").is_none());
        assert!(cpu_row("E-Core Frequencies").is_none());

        // Differing MSR / MMIO locks/status expand cleanly to show both sides.
        let mut diff_view = DiagnosticsWindowView::new(DiagnosticsSnapshot {
            report: view.snapshot.report.clone().map(|mut r| {
                r.cpu_power.msr_locked = Some(false);
                r.cpu_power.mmio_locked = Some(true);
                r.cpu_power.msr_status = Some("Available".to_string());
                r.cpu_power.mmio_status = Some("Unavailable".to_string());
                r.gpu_display.dds_capability = "Supported".to_string();
                r.gpu_display.bios_mux_capability = "Unsupported".to_string();
                r.gpu_display.configured_gpu_power_limit_watts = None;
                r.gpu_display.gpu_power_range = None;
                r.lighting_ec.ec_firmware_version = Some("1.08".to_string());
                r.lighting_ec.configured_rgb_brightness = Some(80);
                r.lighting_ec.ec_reported_brightness = Some(80);
                r.lighting_ec.backlight_timeout_seconds = Some(30);
                r.lighting_ec.ec_timeout_seconds = Some(60);
                r
            }),
            ..Default::default()
        });
        diff_view
            .expansion
            .set_expanded(DiagnosticsSection::CpuAndPowerLimits, true);
        diff_view
            .expansion
            .set_expanded(DiagnosticsSection::GpuAndDisplay, true);
        diff_view
            .expansion
            .set_expanded(DiagnosticsSection::LightingAndEc, true);
        let (_, dl) = diff_view.compute_layout(&ctx, 1400.0);
        let dcpu = dl
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::CpuAndPowerLimits)
            .unwrap();
        assert_eq!(
            dcpu.body_rows
                .iter()
                .find(|(k, _, _)| k == "MSR / MMIO")
                .map(|(_, v, _)| v.as_str()),
            Some("MSR Unlocked (Available) / MMIO Locked (Unavailable)")
        );
        let dgpu = dl
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::GpuAndDisplay)
            .unwrap();
        assert_eq!(
            dgpu.body_rows
                .iter()
                .find(|(k, _, _)| k == "MUX")
                .map(|(_, v, _)| v.as_str()),
            Some("DDS Supported · BIOS Unsupported")
        );
        assert!(
            dgpu.body_rows
                .iter()
                .all(|(k, _, _)| k != "GPU Power Limit Range" && k != "Configured GPU Power Limit")
        );
        let dlight = dl
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::LightingAndEc)
            .unwrap();
        assert!(
            dlight
                .body_rows
                .iter()
                .all(|(k, _, _)| k != ctx.tr(StringKey::Diag_Label_EcFirmware))
        );
        assert_eq!(
            dlight
                .body_rows
                .iter()
                .find(|(k, _, _)| k == "Brightness")
                .map(|(_, v, _)| v.as_str()),
            Some("80%")
        );
        assert_eq!(
            dlight
                .body_rows
                .iter()
                .find(|(k, _, _)| k == ctx.tr(StringKey::Diag_Label_BacklightTimeout))
                .map(|(_, v, _)| v.as_str()),
            Some("30 s (EC: 60 s)")
        );

        // GPU & Display: separate GPU Power Limit Range and Configured GPU Power Limit, plus Current Refresh Rate.
        let gpu_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::GpuAndDisplay)
            .expect("GPU expander");
        assert_eq!(
            gpu_exp
                .body_rows
                .iter()
                .find(|(k, _, _)| k == "MUX")
                .map(|(_, v, _)| v.as_str()),
            Some("Supported")
        );
        assert!(
            gpu_exp
                .body_rows
                .iter()
                .all(|(k, _, _)| k != "BIOS MUX" && k != ctx.tr(StringKey::Diag_Label_DdsMux))
        );
        assert_eq!(
            gpu_exp
                .body_rows
                .iter()
                .find(|(k, _, _)| k == "GPU Power Limit Range")
                .map(|(_, v, _)| v.as_str()),
            Some("50-115 W")
        );
        assert_eq!(
            gpu_exp
                .body_rows
                .iter()
                .find(|(k, _, _)| k == "Configured GPU Power Limit")
                .map(|(_, v, _)| v.as_str()),
            Some("115 W")
        );
        let rates_h = gpu_exp
            .body_rows
            .iter()
            .find(|(k, _, _)| k == "Supported Refresh Rates")
            .map(|(_, _, rh)| *rh)
            .expect("Supported Refresh Rates row");
        assert_eq!(rates_h, VALUE_ROW_MIN_HEIGHT);
        assert_eq!(
            gpu_exp
                .body_rows
                .iter()
                .find(|(k, _, _)| k == ctx.tr(StringKey::Diag_CurrentRefresh))
                .map(|(_, v, _)| v.as_str()),
            Some("240 Hz")
        );
        let fans_exp = l
            .expanders
            .iter()
            .find(|e| e.section == DiagnosticsSection::FansAndThermal)
            .expect("Fans expander");
        assert_eq!(ctx.tr(fans_exp.title_key), "Fans");
        assert!(
            fans_exp
                .body_rows
                .iter()
                .all(|(k, _, _)| k != ctx.tr(StringKey::Diag_Label_VerifiedTemps))
        );

        // Scroll Fans & Thermal into the visible viewport (using ctx.max_work_height_dip,
        // matching handle_pointer_move) and verify header hover highlight.
        let (_, initial_l) = view.compute_layout(&ctx, ctx.max_work_height_dip);
        let fans_band_unscrolled = expander_header_band_rect(
            initial_l
                .expanders
                .iter()
                .find(|e| e.section == DiagnosticsSection::FansAndThermal)
                .unwrap()
                .card_rect,
        );
        view.scroll.scroll_y = (fans_band_unscrolled.y - initial_l.scroll_viewport.y).max(0.0);
        let (_, scrolled_l) = view.compute_layout(&ctx, ctx.max_work_height_dip);
        let fans_band = expander_header_band_rect(
            scrolled_l
                .expanders
                .iter()
                .find(|e| e.section == DiagnosticsSection::FansAndThermal)
                .unwrap()
                .card_rect,
        );
        assert!(
            scrolled_l
                .scroll_viewport
                .contains(DipPoint::new(fans_band.x + 8.0, fans_band.y + 4.0,))
        );
        assert!(
            view.handle_pointer_move(DipPoint::new(fans_band.x + 8.0, fans_band.y + 4.0), &ctx)
        );
        assert_eq!(
            view.hovered_id.as_deref(),
            Some("Diagnostics.ExpFansThermal")
        );
    }

    #[test]
    fn diagnostics_display_formatters_strip_jargon_and_device_ids() {
        assert_eq!(
            format_capability_detail_display("dGPU asleep (D4; not woken)"),
            "Asleep (not woken)"
        );
        assert_eq!(format_gpu_power_state_display("D3 (Asleep)"), "Asleep");
        assert_eq!(
            format_fan_backend_display("Software (WMI)", true),
            "Firmware & Software (WMI)"
        );
        assert_eq!(
            format_power_source_display("Barrel adapter"),
            "Barrel Adapter"
        );
        assert_eq!(
            format_intel_epo_display("Config header valid"),
            "Available"
        );
        assert_eq!(
            format_interfaces_display("MSR / MMIO (PreySenseDriver), Windows Power Plan (Boost Policy)"),
            "MSR / MMIO · Windows Power Plan"
        );
        assert_eq!(
            format_lighting_transports_display(
                "acer-hid-D3CDECC1FC09-21, acer-hid-D3CDECC1FC09-83, acer-hid-D3CDECC1FC09-65"
            ),
            "Acer HID (3 devices)"
        );
        assert_eq!(
            format_lighting_device_display(
                "Cover Logo (Logo) - 1 independently controlled LEDs • detected hardware effects"
            ),
            "Cover Logo · 1 LED · Hardware Effects"
        );
        assert_eq!(
            format_lighting_device_display(
                "Keyboard (Keyboard) - 4 zones • detected hardware effects"
            ),
            "Keyboard · 4 Zones · Hardware Effects"
        );
    }
}
