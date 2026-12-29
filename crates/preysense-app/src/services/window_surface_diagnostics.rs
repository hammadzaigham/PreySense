//! Opt-in non-blocking surface, DPI, and backdrop diagnostic snapshot formatter
//! matching `PreySense.Frontend/Services/WindowSurfaceDiagnostics.cs`.
//!
//! Enable with environment variable `PREYSENSE_WINDOW_DIAG=1`.
//! All formatted strings pass through [`sanitize_diagnostic_text`] so personal
//! paths, usernames, machine names, serial numbers, GUIDs, and secrets never leak.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use preysense_config::logger::BoundedFileLogger;
use preysense_ui::dpi::DpiScale;
use preysense_ui::theme::Rgba;
use preysense_ui::window::{BackdropApplyReport, BackdropMode, WindowHost};

use crate::diagnostic_sanitizer::sanitize_diagnostic_text;

/// Environment variable controlling opt-in window surface diagnostics.
pub const WINDOW_DIAG_ENV_VAR: &str = "PREYSENSE_WINDOW_DIAG";

/// Returns `true` only when `PREYSENSE_WINDOW_DIAG` was set to exact `"1"` at startup.
/// Cached once per process (matching `WindowSurfaceDiagnostics.cs`) so disabled checks
/// allocate nothing and perform zero environment lookups.
pub fn is_enabled_from_env() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os(WINDOW_DIAG_ENV_VAR).is_some_and(|v| v == "1"))
}

/// Pure helper evaluating whether an env-var value enables surface diagnostics.
pub fn is_enabled_value(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Background brush summary captured for a native window surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowBackgroundKind {
    Solid(Rgba),
    None,
    Named(String),
}

/// Point-in-time window surface, DPI, and DWM backdrop diagnostic state.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowSurfaceSnapshot {
    pub phase: String,
    pub window_name: String,
    pub hwnd: isize,
    pub visible: bool,
    pub loaded: bool,
    pub opacity: f64,
    pub clear_color: Option<Rgba>,
    pub window_background: WindowBackgroundKind,
    pub width: f64,
    pub height: f64,
    pub topmost: bool,
    pub dpi: DpiScale,
    pub backdrop_mode: BackdropMode,
    pub backdrop_report: Option<BackdropApplyReport>,
}

/// Captures a non-blocking surface snapshot from a live [`WindowHost`].
pub fn capture_surface_snapshot_non_blocking(
    host: &WindowHost,
    phase: impl Into<String>,
    window_name: impl Into<String>,
    visible: bool,
    loaded: bool,
    opacity: f64,
    topmost: bool,
) -> WindowSurfaceSnapshot {
    let cfg = host.config();
    let size = host.client_size_px();
    let clear_color = if cfg.backdrop == BackdropMode::Solid {
        Some(cfg.solid_background)
    } else {
        Some(Rgba::TRANSPARENT)
    };
    let window_background = if cfg.backdrop == BackdropMode::Solid {
        WindowBackgroundKind::Solid(cfg.solid_background)
    } else {
        WindowBackgroundKind::Solid(Rgba::TRANSPARENT)
    };
    WindowSurfaceSnapshot {
        phase: phase.into(),
        window_name: window_name.into(),
        hwnd: host.hwnd().0 as isize,
        visible,
        loaded,
        opacity,
        clear_color,
        window_background,
        width: size.width as f64,
        height: size.height as f64,
        topmost,
        dpi: host.dpi(),
        backdrop_mode: cfg.backdrop,
        backdrop_report: Some(host.backdrop_report()),
    }
}

/// Formats an RGBA color as `#AARRGGBB` matching `WindowSurfaceDiagnostics.FormatColor`.
pub fn format_color_argb(color: Rgba) -> String {
    format!(
        "#{:02X}{:02X}{:02X}{:02X}",
        color.a, color.r, color.g, color.b
    )
}

/// Formats a sanitized `[WindowDiag]` line using current environment identifiers for redaction.
pub fn format_window_surface_diagnostic(snapshot: &WindowSurfaceSnapshot) -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok();
    let machine = std::env::var("COMPUTERNAME").ok();
    let profile = std::env::var("USERPROFILE").ok();
    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let app_data = std::env::var("APPDATA").ok();
    format_window_surface_diagnostic_with_context(
        snapshot,
        user.as_deref(),
        machine.as_deref(),
        profile.as_deref(),
        local_app_data.as_deref(),
        app_data.as_deref(),
    )
}

/// Formats a sanitized `[WindowDiag]` line using explicit redaction context (deterministic for tests).
pub fn format_window_surface_diagnostic_with_context(
    snapshot: &WindowSurfaceSnapshot,
    user_name: Option<&str>,
    machine_name: Option<&str>,
    user_profile_path: Option<&str>,
    local_app_data_path: Option<&str>,
    app_data_path: Option<&str>,
) -> String {
    let clear = snapshot
        .clear_color
        .map_or_else(|| "n/a".to_owned(), format_color_argb);
    let bg = match &snapshot.window_background {
        WindowBackgroundKind::Solid(c) => format_color_argb(*c),
        WindowBackgroundKind::None => "null".to_owned(),
        WindowBackgroundKind::Named(name) => name.clone(),
    };
    let backdrop_mode = match snapshot.backdrop_mode {
        BackdropMode::Solid => "Solid",
        BackdropMode::GlassAcrylic => "GlassAcrylic",
        BackdropMode::Mica => "Mica",
        BackdropMode::MicaAlt => "MicaAlt",
    };
    let material = match snapshot.backdrop_report {
        Some(r) if r.material_applied => "applied",
        Some(r) if r.fell_back_to_solid => "fallback-solid",
        Some(_) => "solid",
        None => "n/a",
    };
    let rounded = snapshot
        .backdrop_report
        .map_or("n/a", |r| if r.rounded_corners { "true" } else { "false" });
    let dark = snapshot
        .backdrop_report
        .map_or("n/a", |r| if r.dark_mode { "true" } else { "false" });

    let raw = format!(
        "[WindowDiag] {} name={} hwnd=0x{:X} visible={} loaded={} opacity={} clear={} windowBg={} size={}x{} topmost={} dpi={}x{}({:.2}x/{:.2}x) backdrop={} material={} rounded={} dark={}",
        snapshot.phase,
        snapshot.window_name,
        snapshot.hwnd as usize,
        snapshot.visible,
        snapshot.loaded,
        format_opacity(snapshot.opacity),
        clear,
        bg,
        format_dim(snapshot.width),
        format_dim(snapshot.height),
        snapshot.topmost,
        snapshot.dpi.dpi_x,
        snapshot.dpi.dpi_y,
        snapshot.dpi.scale_x(),
        snapshot.dpi.scale_y(),
        backdrop_mode,
        material,
        rounded,
        dark,
    );
    sanitize_diagnostic_text(
        &raw,
        user_name,
        machine_name,
        user_profile_path,
        local_app_data_path,
        app_data_path,
    )
}

/// Returns a formatted diagnostic line only when `enabled` is `true`.
pub fn format_window_surface_diagnostic_if_enabled(
    enabled: bool,
    snapshot: &WindowSurfaceSnapshot,
) -> Option<String> {
    enabled.then(|| format_window_surface_diagnostic(snapshot))
}

/// Formats a sanitized failure line when surface inspection fails.
pub fn format_window_surface_error(phase: &str, message: &str) -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok();
    let machine = std::env::var("COMPUTERNAME").ok();
    let profile = std::env::var("USERPROFILE").ok();
    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let app_data = std::env::var("APPDATA").ok();
    let raw = format!("[WindowDiag] {phase} failed: {message}");
    sanitize_diagnostic_text(
        &raw,
        user.as_deref(),
        machine.as_deref(),
        profile.as_deref(),
        local_app_data.as_deref(),
        app_data.as_deref(),
    )
}

/// Weak reference to the active app logger for opt-in `PREYSENSE_WINDOW_DIAG=1` output.
static DIAG_LOGGER: Mutex<Option<Weak<BoundedFileLogger>>> = Mutex::new(None);

/// Installs the active [`BoundedFileLogger`] for opt-in surface diagnostics without
/// extending its lifetime. No-op work when `PREYSENSE_WINDOW_DIAG` is unset.
pub fn install_logger(logger: Arc<BoundedFileLogger>) {
    if !is_enabled_from_env() {
        return;
    }
    if let Ok(mut slot) = DIAG_LOGGER.lock() {
        *slot = Some(Arc::downgrade(&logger));
    }
}

/// Captures and logs a sanitized `[WindowDiag]` line only when `PREYSENSE_WINDOW_DIAG=1`
/// and a live logger is installed. Zero allocations and zero syscalls when disabled.
pub fn log_host_snapshot_if_enabled(
    host: &WindowHost,
    phase: &str,
    window_name: &str,
    visible: bool,
    loaded: bool,
    opacity: f64,
    topmost: bool,
) -> bool {
    if !is_enabled_from_env() {
        return false;
    }
    let Some(logger) = DIAG_LOGGER
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(Weak::upgrade))
    else {
        return false;
    };
    let snap = capture_surface_snapshot_non_blocking(
        host,
        phase,
        window_name,
        visible,
        loaded,
        opacity,
        topmost,
    );
    record_surface_diagnostic(&logger, true, &snap)
}

/// Enqueues a sanitized diagnostic snapshot onto the non-blocking [`BoundedFileLogger`]
/// using lazy formatting so disabled diagnostics allocate nothing.
pub fn record_surface_diagnostic(
    logger: &BoundedFileLogger,
    enabled: bool,
    snapshot: &WindowSurfaceSnapshot,
) -> bool {
    if !enabled {
        return false;
    }
    logger.debug_lazy(|| format_window_surface_diagnostic(snapshot));
    true
}

fn format_opacity(value: f64) -> String {
    if !value.is_finite() {
        return "NaN".to_owned();
    }
    let normalized = if value == 0.0 { 0.0 } else { value };
    let text = format!("{normalized:.3}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_dim(value: f64) -> String {
    if !value.is_finite() {
        "0".to_owned()
    } else {
        let rounded = value.round();
        let normalized = if rounded == 0.0 { 0.0 } else { rounded };
        format!("{normalized:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_config::logger::{LogLevel, LoggerConfig};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sample_snapshot() -> WindowSurfaceSnapshot {
        WindowSurfaceSnapshot {
            phase: "Show".to_owned(),
            window_name: "DashboardView".to_owned(),
            hwnd: 0x0012_34AB,
            visible: true,
            loaded: true,
            opacity: 0.5,
            clear_color: Some(Rgba::from_rgb(0x18, 0x18, 0x18)),
            window_background: WindowBackgroundKind::Solid(Rgba::from_rgb(0x20, 0x20, 0x24)),
            width: 440.4,
            height: 519.6,
            topmost: false,
            dpi: DpiScale::uniform(144),
            backdrop_mode: BackdropMode::GlassAcrylic,
            backdrop_report: Some(BackdropApplyReport {
                rounded_corners: true,
                dark_mode: true,
                material_applied: false,
                fell_back_to_solid: true,
            }),
        }
    }

    #[test]
    fn env_flag_matches_exact_one() {
        assert!(is_enabled_value(Some("1")));
        assert!(!is_enabled_value(Some("0")));
        assert!(!is_enabled_value(Some("true")));
        assert!(!is_enabled_value(Some(" 1")));
        assert!(!is_enabled_value(Some("")));
        assert!(!is_enabled_value(None));
    }

    #[test]
    fn formats_surface_dpi_backdrop_and_redacts_pii() {
        let snap = sample_snapshot();
        let line = format_window_surface_diagnostic(&snap);
        assert!(line.contains("[WindowDiag] Show name=DashboardView hwnd=0x1234AB"));
        assert!(line.contains("visible=true loaded=true opacity=0.5"));
        assert!(line.contains("clear=#FF181818 windowBg=#FF202024 size=440x520 topmost=false"));
        assert!(line.contains("dpi=144x144(1.50x/1.50x)"));
        assert!(
            line.contains("backdrop=GlassAcrylic material=fallback-solid rounded=true dark=true")
        );

        let mut leaky = snap;
        leaky.phase = r"Init C:\Users\Alice\PreySense".to_owned();
        leaky.window_name = "AliceHost".to_owned();
        leaky.window_background = WindowBackgroundKind::Named(
            "Serial Number: NX99887766 {12345678-1234-1234-1234-123456789abc}".to_owned(),
        );
        leaky.opacity = f64::NAN;
        leaky.width = f64::INFINITY;
        leaky.height = -0.0;
        leaky.clear_color = None;
        leaky.backdrop_report = None;

        let sanitized = format_window_surface_diagnostic_with_context(
            &leaky,
            Some("Alice"),
            Some("AliceHost"),
            Some(r"C:\Users\Alice"),
            None,
            None,
        );
        assert!(!sanitized.contains("Alice"));
        assert!(!sanitized.contains("AliceHost"));
        assert!(!sanitized.contains("NX99887766"));
        assert!(!sanitized.contains("12345678-1234-1234-1234-123456789abc"));
        assert!(sanitized.contains("opacity=NaN clear=n/a"));
        assert!(sanitized.contains("size=0x0"));
        assert!(sanitized.contains("material=n/a"));

        let err = format_window_surface_error(
            r"Init C:\Users\Bob\app",
            "Serial Number: SN55443322 {87654321-4321-4321-4321-210987654321}",
        );
        assert!(!err.contains("Bob"));
        assert!(!err.contains("SN55443322"));
        assert!(!err.contains("87654321-4321-4321-4321-210987654321"));
    }

    #[test]
    fn records_non_blocking_only_when_enabled() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_win_diag_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let logger = BoundedFileLogger::new(LoggerConfig::new(&dir));
        logger.set_minimum_level(LogLevel::Debug);
        let snap = sample_snapshot();

        assert!(!record_surface_diagnostic(&logger, false, &snap));
        assert!(!logger.is_worker_started());

        assert!(record_surface_diagnostic(&logger, true, &snap));
        logger.shutdown();

        let text = fs::read_to_string(logger.active_log_path()).expect("read log");
        assert!(text.contains("[WindowDiag] Show name=DashboardView"));
        let _ = fs::remove_dir_all(&dir);
    }
}
