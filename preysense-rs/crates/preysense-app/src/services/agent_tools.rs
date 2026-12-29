//! Zero-overhead developer and agent automation helpers (CLI-only, no IPC/HTTP/daemons):
//! - Case-insensitive `WindowSurfaceId` parsing.
//! - Redacted JSON `--dump-state` snapshot (no secrets, serials, device IDs, or personal paths).
//! - Headless `--dump-ui-tree=<surface|all>` descriptor dump.
//! - Fast non-destructive `--selftest` suite.
//! - On-demand software Direct2D `--render-bmp=<surface|all>` capture via `WM_PRINTCLIENT`.

use std::fs;
use std::path::Path;

use preysense_config::schema::PreySenseConfigV5;
use preysense_i18n::{Locale, StringKey};
use preysense_platform::windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, SelectObject,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, SendMessageW, WM_PRINTCLIENT,
};
use preysense_ui::dpi::enable_per_monitor_v2_dpi_awareness;
use serde_json::{Value, json};

use crate::app_host::{AppHostOptions, AppRuntimeCore, sanitize_local_text};
use crate::services::battery_platform::read_live_battery_details;
use crate::services::display_platform::read_active_display_summary;
use crate::services::simulator::SimulatorScenario;
use crate::views::common::{NativeView, ViewContext};
use crate::window_specs::{ALL_WINDOW_SURFACES, WindowSurfaceId, spec_for};

/// Parses a surface name or alias into a canonical [`WindowSurfaceId`].
pub fn parse_surface_name(raw: &str) -> Option<WindowSurfaceId> {
    let norm = raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_', ' ', '.'], "");
    match norm.as_str() {
        "dashboard" | "main" | "mainwindow" => Some(WindowSurfaceId::Dashboard),
        "battery" | "batterywindow" => Some(WindowSurfaceId::Battery),
        "custommodaldialog" | "modal" | "confirmation" => Some(WindowSurfaceId::CustomModalDialog),
        "customtheme" | "theme" => Some(WindowSurfaceId::CustomTheme),
        "diagnostics" | "diag" => Some(WindowSurfaceId::Diagnostics),
        "fancurve" | "fans" => Some(WindowSurfaceId::FanCurve),
        "fansettings" => Some(WindowSurfaceId::FanSettings),
        "gameconfig" | "gameconfiguration" => Some(WindowSurfaceId::GameConfig),
        "gamediscovery" | "discovergames" => Some(WindowSurfaceId::GameDiscovery),
        "games" | "library" => Some(WindowSurfaceId::Games),
        "hotkeys" | "shortcuts" => Some(WindowSurfaceId::Hotkeys),
        "keyboard" | "lighting" | "rgb" => Some(WindowSurfaceId::Keyboard),
        "lightingsettings" => Some(WindowSurfaceId::LightingSettings),
        "metrics" | "overlay" => Some(WindowSurfaceId::Metrics),
        "modesettings" | "tuning" => Some(WindowSurfaceId::ModeSettings),
        "modetoast" | "toast" => Some(WindowSurfaceId::ModeToast),
        "nativeecstageeditor" | "advancedstageeditor" | "stageeditor" => {
            Some(WindowSurfaceId::NativeEcStageEditor)
        }
        "overlaysettings" => Some(WindowSurfaceId::OverlaySettings),
        "personalization" => Some(WindowSurfaceId::Personalization),
        "quickgaming" | "gamelauncher" | "gametuning" => Some(WindowSurfaceId::QuickGaming),
        "settings" => Some(WindowSurfaceId::Settings),
        "tuningsettings" => Some(WindowSurfaceId::TuningSettings),
        "update" | "updates" => Some(WindowSurfaceId::Update),
        _ => None,
    }
}

/// Canonical CLI name for a [`WindowSurfaceId`].
pub fn surface_name(id: WindowSurfaceId) -> &'static str {
    spec_for(id).automation_id
}

struct TempAgentWorkspace {
    dir: std::path::PathBuf,
}

impl TempAgentWorkspace {
    fn create_for(opts: &AppHostOptions, tag: &str) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "preysense_agent_{tag}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if opts.config_path.is_file() {
            fs::copy(&opts.config_path, dir.join("preysense.json")).map_err(|e| e.to_string())?;
        }
        Ok(Self { dir })
    }

    fn isolated_options(&self, opts: &AppHostOptions) -> AppHostOptions {
        AppHostOptions {
            start_minimized: opts.start_minimized,
            simulate: opts.simulate,
            config_path: self.dir.join("preysense.json"),
            log_dir: Some(self.dir.clone()),
        }
    }
}

impl Drop for TempAgentWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Produces a redacted read-only JSON state snapshot suitable for debugging and agents.
/// Contains zero secrets, tokens, serial numbers, device IDs, or personal file paths.
pub fn build_redacted_state_json(opts: &AppHostOptions) -> Value {
    let temp = match TempAgentWorkspace::create_for(opts, "state") {
        Ok(t) => t,
        Err(err) => {
            return json!({
                "ok": false,
                "error": sanitize_local_text(&err),
                "version": preysense_defs::APP_VERSION,
            });
        }
    };
    let isolated = temp.isolated_options(opts);
    let core = match AppRuntimeCore::open(&isolated) {
        Ok(c) => c,
        Err(err) => {
            return json!({
                "ok": false,
                "error": sanitize_local_text(&err),
                "version": preysense_defs::APP_VERSION,
            });
        }
    };
    let cfg = core.store.shared_snapshot();
    let battery = if opts.simulate.is_some() {
        Value::Null
    } else {
        let b = read_live_battery_details();
        json!({
            "hasBattery": b.has_battery,
            "chargePercent": b.charge_percent,
            "powerSource": format!("{:?}", b.power_source),
            "isCharging": b.is_charging,
            "isDischarging": b.is_discharging,
            "designMwh": b.design_mwh,
            "fullChargeMwh": b.full_charge_mwh,
            "remainingMwh": b.remaining_mwh,
            "cycleCount": b.cycle_count,
            "voltageMv": b.voltage_mv,
            "currentMa": b.current_ma,
            "signedPowerWatts": b.signed_power_watts,
            "temperatureC": b.temperature_c,
            "manufacturer": b.manufacturer,
            "model": b.model,
            "chemistry": b.chemistry,
        })
    };
    let display = if opts.simulate.is_some() {
        Value::Null
    } else {
        let d = read_active_display_summary();
        json!({
            "adapterName": d.adapter_name,
            "currentRefreshHz": d.current_refresh_hz,
            "refreshRatesHz": d.refresh_rates_hz,
        })
    };
    let hints = json!({
        "hasFingerprint": !cfg.discovery_hints.firmware_fingerprint.is_empty(),
        "lightingDeviceTabs": cfg.discovery_hints.lighting_device_tabs,
        "keyboardZoneCount": cfg.discovery_hints.keyboard_zone_count,
        "supportedPowerModes": cfg.discovery_hints.supported_power_modes,
    });
    let out = json!({
        "ok": true,
        "version": preysense_defs::APP_VERSION,
        "simulate": opts.simulate.map(|s| format!("{s:?}")),
        "schemaVersion": cfg.schema_version,
        "locale": core.locale.code(),
        "theme": format!("{:?}", core.state.theme),
        "temperatureUnit": format!("{:?}", core.state.temperature_unit),
        "activeMode": format!("{:?}", core.state.active_mode),
        "powerSource": format!("{:?}", core.state.power_source),
        "chargeLimitEnabled": cfg.battery.charge_limit_enabled,
        "reducedMotion": cfg.general.extra.get("ReducedMotion").and_then(Value::as_bool).unwrap_or(false),
        "debugLogging": cfg.general.debug_logging,
        "gameProfileCount": cfg.games.profiles.len(),
        "discoveryHints": hints,
        "battery": battery,
        "display": display,
        "windowSurfaceCount": ALL_WINDOW_SURFACES.len(),
    });
    drop(core);
    out
}

#[inline(never)]
fn serialize_group1_controls(view: &dyn NativeView, ctx: &ViewContext) -> Value {
    let frame = view.build_frame(ctx, 900.0);
    let controls: Vec<Value> = frame
        .controls
        .iter()
        .map(|c| {
            let mut obj = serde_json::Map::with_capacity(6);
            obj.insert("id".to_owned(), Value::String(c.automation_id.clone()));
            obj.insert("name".to_owned(), Value::String(c.name.clone()));
            obj.insert("type".to_owned(), Value::String(format!("{:?}", c.kind)));
            obj.insert("enabled".to_owned(), Value::Bool(c.is_enabled));
            obj.insert(
                "value".to_owned(),
                c.value.clone().map_or(Value::Null, Value::String),
            );
            let mut bounds = serde_json::Map::with_capacity(4);
            bounds.insert("x".to_owned(), json!(c.rect.x));
            bounds.insert("y".to_owned(), json!(c.rect.y));
            bounds.insert("w".to_owned(), json!(c.rect.width));
            bounds.insert("h".to_owned(), json!(c.rect.height));
            obj.insert("bounds".to_owned(), Value::Object(bounds));
            Value::Object(obj)
        })
        .collect();
    json!({
        "surface": surface_name(view.surface_id()),
        "title": frame.uia_root_name,
        "width": frame.window_size.width,
        "height": frame.window_size.height,
        "controlCount": controls.len(),
        "controls": controls,
    })
}

fn empty_surface_entry(id: WindowSurfaceId) -> Value {
    json!({ "surface": spec_for(id).automation_id, "controls": [] })
}

/// Dumps deterministic UIA control descriptors for one surface or all 23 surfaces.
pub fn build_ui_tree_json(opts: &AppHostOptions, target: &str) -> Result<Value, String> {
    let targets: Vec<WindowSurfaceId> = if target.eq_ignore_ascii_case("all") {
        ALL_WINDOW_SURFACES.iter().map(|s| s.id).collect()
    } else {
        let id = parse_surface_name(target)
            .ok_or_else(|| format!("Unknown window surface '{target}'."))?;
        vec![id]
    };

    let temp = TempAgentWorkspace::create_for(opts, "uitree")?;
    let isolated = temp.isolated_options(opts);
    let mut core = AppRuntimeCore::open(&isolated)?;
    core.set_reduced_motion_for_tools(true);
    let theme = core.resolve_theme_for_tools();
    let locale = core.locale;
    let mut surfaces = Vec::with_capacity(targets.len());

    for id in targets {
        let spec = spec_for(id);
        let ctx = ViewContext::new(id, theme.clone(), locale);
        let is_group1 = matches!(
            id,
            WindowSurfaceId::Dashboard
                | WindowSurfaceId::Battery
                | WindowSurfaceId::Settings
                | WindowSurfaceId::Personalization
                | WindowSurfaceId::CustomTheme
                | WindowSurfaceId::Hotkeys
                | WindowSurfaceId::Diagnostics
                | WindowSurfaceId::Update
                | WindowSurfaceId::CustomModalDialog
                | WindowSurfaceId::ModeToast
        );
        let entry = if is_group1 {
            core.open_window(id);
            if id == WindowSurfaceId::Battery {
                core.preload_battery_details_sync();
            }
            let out = match id {
                WindowSurfaceId::Dashboard => core
                    .windows
                    .dashboard
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Battery => core
                    .windows
                    .battery
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Settings => core
                    .windows
                    .settings
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Personalization => core
                    .windows
                    .personalization
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::CustomTheme => core
                    .windows
                    .custom_theme
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Hotkeys => core
                    .windows
                    .hotkeys
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Diagnostics => core
                    .windows
                    .diagnostics
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::Update => core
                    .windows
                    .update
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::CustomModalDialog => core
                    .windows
                    .custom_modal
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                WindowSurfaceId::ModeToast => core
                    .windows
                    .mode_toast
                    .as_ref()
                    .map(|w| w.with_view(|v| serialize_group1_controls(v, &ctx))),
                _ => None,
            }
            .unwrap_or_else(|| empty_surface_entry(id));
            if id == WindowSurfaceId::Dashboard {
                core.hide_dashboard();
            } else {
                core.windows
                    .close_surface(id, &mut core.state.window_coordinator);
            }
            out
        } else {
            json!({
                "surface": spec.automation_id,
                "group": format!("{:?}", spec.group),
                "widthDip": spec.width_dip,
                "heightDip": spec.height_dip,
                "showInTaskbar": spec.show_in_taskbar,
                "note": format!("Group-2 HwView surface {id:?}; inspect live controls via UI Automation."),
            })
        };
        surfaces.push(entry);
    }
    core.shutdown();
    Ok(json!({
        "ok": true,
        "version": preysense_defs::APP_VERSION,
        "surfaces": surfaces,
    }))
}

/// Runs fast non-destructive self-checks and returns `(exit_code, json_report)`.
pub fn run_selftest(simulate: Option<SimulatorScenario>) -> (i32, Value) {
    let mut checks = Vec::new();
    let mut ok = true;

    // 1. Config default round-trip (parse via Value to avoid duplicate StrRead Deserialize visitor)
    let cfg = PreySenseConfigV5::default();
    let cfg_ok = cfg
        .to_pretty_json()
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| serde_json::from_value::<PreySenseConfigV5>(v).ok())
        .is_some_and(|p| p == cfg);
    ok &= cfg_ok;
    checks.push(json!({ "name": "config_roundtrip", "passed": cfg_ok }));

    // 2. All 7 locales resolve key labels cleanly
    let mut locale_ok = true;
    for loc in Locale::ALL {
        if preysense_i18n::get(loc, StringKey::Battery).is_empty()
            || preysense_i18n::get(loc, StringKey::Quit).is_empty()
        {
            locale_ok = false;
        }
    }
    ok &= locale_ok;
    checks.push(json!({ "name": "locales_7", "passed": locale_ok, "count": Locale::ALL.len() }));

    // 3. Window specs count
    let spec_ok = ALL_WINDOW_SURFACES.len() == 23;
    ok &= spec_ok;
    checks.push(
        json!({ "name": "window_specs_23", "passed": spec_ok, "count": ALL_WINDOW_SURFACES.len() }),
    );

    // 4. Optional live read-only probes
    if simulate.is_none() {
        let bat = read_live_battery_details();
        let disp = read_active_display_summary();
        checks.push(json!({
            "name": "live_battery_readonly",
            "passed": true,
            "hasBattery": bat.has_battery,
            "model": bat.model,
            "chemistry": bat.chemistry,
            "fullChargeMwh": bat.full_charge_mwh,
            "cycleCount": bat.cycle_count,
        }));
        checks.push(json!({
            "name": "live_display_readonly",
            "passed": disp.adapter_name.is_some(),
            "adapter": disp.adapter_name,
            "refreshHz": disp.current_refresh_hz,
        }));
    } else {
        checks.push(json!({
            "name": "simulate_mode",
            "passed": true,
            "scenario": format!("{simulate:?}"),
        }));
    }

    (
        if ok { 0 } else { 1 },
        json!({
            "ok": ok,
            "version": preysense_defs::APP_VERSION,
            "checks": checks,
        }),
    )
}

fn dump_hwnd_bmp(hwnd: HWND, out_path: &Path) -> Result<(), String> {
    let mut cr = RECT::default();
    // SAFETY: Valid HWND and stack RECT.
    unsafe {
        let _ = GetClientRect(hwnd, &mut cr);
    }
    let w = (cr.right - cr.left).max(1);
    let h = (cr.bottom - cr.top).max(1);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: Renders the in-process Direct2D window cleanly via WM_PRINTCLIENT into a 32-bpp DIB.
    let bmp = unsafe {
        let hdc = CreateCompatibleDC(None);
        let hbmp = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| e.to_string())?;
        let old = SelectObject(hdc, hbmp.into());
        let _ = SendMessageW(
            hwnd,
            WM_PRINTCLIENT,
            Some(WPARAM(hdc.0 as usize)),
            Some(LPARAM(4)),
        );
        let pixel_bytes = (w * h * 4) as usize;
        let pixels = std::slice::from_raw_parts(bits as *const u8, pixel_bytes);
        let file_size = (54 + pixel_bytes) as u32;
        let mut bmp = Vec::with_capacity(file_size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&file_size.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&w.to_le_bytes());
        bmp.extend_from_slice(&h.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
        bmp.extend_from_slice(&[0u8; 16]);
        bmp.extend_from_slice(pixels);
        SelectObject(hdc, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc);
        bmp
    };
    fs::write(out_path, bmp).map_err(|e| e.to_string())
}

/// Renders one or all native Direct2D surfaces headlessly into BMP files inside `out_dir`.
pub fn render_surfaces_bmp(
    opts: &AppHostOptions,
    target: &str,
    out_dir: &Path,
) -> Result<Value, String> {
    let _ = enable_per_monitor_v2_dpi_awareness();
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let targets: Vec<WindowSurfaceId> = if target.eq_ignore_ascii_case("all") {
        ALL_WINDOW_SURFACES.iter().map(|s| s.id).collect()
    } else {
        vec![
            parse_surface_name(target)
                .ok_or_else(|| format!("Unknown window surface '{target}'."))?,
        ]
    };

    let temp = TempAgentWorkspace::create_for(opts, "render")?;
    let isolated = temp.isolated_options(opts);
    let mut core = AppRuntimeCore::open(&isolated)?;
    core.set_reduced_motion_for_tools(true);
    let mut written = Vec::new();
    for id in targets {
        // The editor borrows its qualified draft from Tuning. In simulation,
        // select that draft in the view only, without dispatching a fan edit.
        let needs_tuning = id == WindowSurfaceId::NativeEcStageEditor && opts.simulate.is_some();
        if needs_tuning {
            core.open_window(WindowSurfaceId::ModeSettings);
            if let Some(window) = &core.windows.mode_settings {
                window.with_view_mut(|view| {
                    view.fans.select_fan_method(preysense_contracts::FanControlMethod::NativeEc);
                });
            }
        }
        core.open_window(id);
        let hwnd = core.hwnd_for_surface(id).ok_or_else(|| {
            format!(
                "Surface '{}' failed to create a native window handle.",
                surface_name(id)
            )
        })?;
        let file_name = format!("{}.bmp", surface_name(id).replace('.', "_"));
        let path = out_dir.join(&file_name);
        dump_hwnd_bmp(hwnd, &path)?;
        written.push(file_name);
        if id == WindowSurfaceId::Dashboard {
            core.hide_dashboard();
        } else {
            core.windows
                .close_surface(id, &mut core.state.window_coordinator);
        }
        if needs_tuning {
            core.windows.close_surface(
                WindowSurfaceId::ModeSettings,
                &mut core.state.window_coordinator,
            );
        }
    }
    core.shutdown();
    Ok(json!({
        "ok": true,
        "count": written.len(),
        "files": written,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_stage_capture_opens_its_parent_and_respects_capabilities() {
        let mut opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: Default::default(),
            log_dir: None,
        };
        let temp = TempAgentWorkspace::create_for(&opts, "stage-test").unwrap();
        let report = render_surfaces_bmp(&opts, "stageeditor", &temp.dir).unwrap();
        assert_eq!(report["count"], 1);
        let image = fs::read(temp.dir.join(report["files"][0].as_str().unwrap())).unwrap();
        assert!(image.starts_with(b"BM"));
        opts.simulate = Some(SimulatorScenario::UnsupportedLaptop);
        assert!(render_surfaces_bmp(&opts, "stageeditor", &temp.dir).is_err());
    }

    #[test]
    fn parses_surface_aliases_and_runs_selftest() {
        assert_eq!(
            parse_surface_name("Dashboard"),
            Some(WindowSurfaceId::Dashboard)
        );
        assert_eq!(
            parse_surface_name("AdvancedStageEditor"),
            Some(WindowSurfaceId::NativeEcStageEditor)
        );
        assert_eq!(
            parse_surface_name("Lighting"),
            Some(WindowSurfaceId::Keyboard)
        );
        assert_eq!(
            parse_surface_name("Overlay"),
            Some(WindowSurfaceId::Metrics)
        );
        assert_eq!(parse_surface_name("NotARealWindow"), None);

        let (code, report) = run_selftest(Some(SimulatorScenario::Phn16s71));
        assert_eq!(code, 0);
        assert_eq!(report.get("ok").and_then(Value::as_bool), Some(true));
    }
}
