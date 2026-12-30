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
        "diagnostics" | "diag" => Some(WindowSurfaceId::Diagnostics),
        "fancurve" | "fans" => Some(WindowSurfaceId::FanCurve),
        "gameconfig" | "gameconfiguration" => Some(WindowSurfaceId::GameConfig),
        "gamediscovery" | "discovergames" => Some(WindowSurfaceId::GameDiscovery),
        "games" | "library" => Some(WindowSurfaceId::Games),
        "hotkeys" | "shortcuts" => Some(WindowSurfaceId::Hotkeys),
        "keyboard" | "lighting" | "rgb" => Some(WindowSurfaceId::Keyboard),
        "lightingsettings" => Some(WindowSurfaceId::LightingSettings),
        "metrics" | "overlay" | "overlaysettings" => Some(WindowSurfaceId::Metrics),
        "modesettings" | "tuning" => Some(WindowSurfaceId::ModeSettings),
        "modetoast" | "toast" => Some(WindowSurfaceId::ModeToast),
        "nativeecstageeditor" | "advancedstageeditor" | "stageeditor" => {
            Some(WindowSurfaceId::NativeEcStageEditor)
        }
        "personalization" => Some(WindowSurfaceId::Personalization),
        "quickgaming" | "gamelauncher" | "gametuning" => Some(WindowSurfaceId::QuickGaming),
        "settings" => Some(WindowSurfaceId::Settings),
        "tuningsettings" => Some(WindowSurfaceId::TuningSettings),
        "update" | "updates" => Some(WindowSurfaceId::Update),
        _ => None,
    }
}

/// Parses a theme name or alias into a canonical [`preysense_contracts::ApplicationTheme`].
pub fn parse_theme_name(raw: &str) -> Option<preysense_contracts::ApplicationTheme> {
    use preysense_contracts::ApplicationTheme;
    match raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_', ' '], "")
        .as_str()
    {
        "dark" => Some(ApplicationTheme::Dark),
        "light" => Some(ApplicationTheme::Light),
        "glass" => Some(ApplicationTheme::Glass),
        "charcoal" => Some(ApplicationTheme::Charcoal),
        "graphite" => Some(ApplicationTheme::Graphite),
        "midnight" => Some(ApplicationTheme::Midnight),
        "predator" => Some(ApplicationTheme::Predator),
        "nord" => Some(ApplicationTheme::Nord),
        "mocha" => Some(ApplicationTheme::Mocha),
        "dusk" => Some(ApplicationTheme::Dusk),
        "obsidian" => Some(ApplicationTheme::Obsidian),
        "ember" => Some(ApplicationTheme::Ember),
        "forest" => Some(ApplicationTheme::Forest),
        "paper" => Some(ApplicationTheme::Paper),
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
        "reducedMotion": cfg.general.reduced_motion.unwrap_or(false),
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

fn is_icon_only_layout_button(automation_id: &str, rect: preysense_ui::dpi::DipRect) -> bool {
    automation_id == "BtnClose"
        || automation_id.ends_with(".BtnClose")
        || automation_id == "BtnSettings"
        || automation_id.ends_with(".BtnSettings")
        || automation_id == "Games.BtnLibrarySettings"
        || automation_id == "GameConfiguration.RefreshArtworkButton"
        || (rect.width <= 38.0 && (rect.width - rect.height).abs() <= 4.5)
}

fn inspect_group1_layout(
    view: &dyn NativeView,
    ctx: &ViewContext,
    dpi: u32,
    renderer: &mut preysense_ui::renderer::DashboardRenderer,
    validate: bool,
    issues: &mut Vec<Value>,
) -> Value {
    use preysense_ui::dpi::{DipRect, DpiScale, PxPoint};
    use preysense_ui::renderer::{TextAlign, TextFormatKey, TextWeight, VerticalAlign};
    use preysense_ui::theme::TypographyTokens;
    use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

    let scale = DpiScale::uniform(dpi);
    let max_height_dip = (900.0 / scale.scale_y()).max(320.0);
    let frame = view.build_frame(ctx, max_height_dip);
    let surface = surface_name(view.surface_id());
    let win_rect = DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height);
    let clip_rect = frame.scroll_viewport.unwrap_or(win_rect);

    if validate {
        let mut store = UiaTreeStore::new(HWND::default(), 1);
        frame.sync_uia_store(
            &mut store,
            spec_for(view.surface_id()),
            PxPoint { x: 0, y: 0 },
            scale,
        );
        if let Err(err) = store.validate_integrity() {
            issues.push(json!({
                "kind": "uia_tree_integrity",
                "severity": "error",
                "surface": surface,
                "message": err,
            }));
        }
        if store.get(1).is_none() {
            issues.push(json!({
                "kind": "uia_missing_root",
                "severity": "error",
                "surface": surface,
            }));
        }
    }

    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Medium,
        ctx.locale.code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center);

    let mut elements = Vec::with_capacity(frame.controls.len());
    let mut interactive_rects: Vec<(&str, UiaControlKind, DipRect)> = Vec::new();
    let cache = renderer.text_cache_mut().ok();

    let mut cache_opt = cache;
    for (idx, c) in frame.controls.iter().enumerate() {
        let r = c.rect;
        let px = scale.dip_to_px_rect(r);
        let text_sample = c.value.as_deref().unwrap_or(c.name.as_str());
        let text_metrics = if !text_sample.is_empty()
            && matches!(
                c.kind,
                UiaControlKind::Button | UiaControlKind::Text | UiaControlKind::TabItem
            )
            && let Some(tc) = cache_opt.as_deref_mut()
            && let Ok((m, ov)) = tc.measure_text_with_overhangs(
                text_sample,
                &fmt,
                r.width.max(400.0),
                r.height.max(16.0),
                None,
            ) {
            if validate
                && matches!(c.kind, UiaControlKind::Button | UiaControlKind::TabItem)
                && !is_icon_only_layout_button(&c.automation_id, r)
                && !c.name.is_empty()
                && r.width >= 32.0
                && m.width > r.width + 2.0
            {
                issues.push(json!({
                    "kind": "text_overflow",
                    "severity": "warning",
                    "surface": surface,
                    "elementId": c.automation_id,
                    "measuredWidthDip": m.width,
                    "availableWidthDip": r.width,
                    "text": text_sample,
                }));
            }
            Some(json!({
                "widthDip": m.width,
                "heightDip": m.height,
                "lineCount": m.line_count,
                "overhang": {
                    "left": ov.left,
                    "top": ov.top,
                    "right": ov.right,
                    "bottom": ov.bottom,
                }
            }))
        } else {
            None
        };

        if validate {
            let invalid_rect = !r.x.is_finite()
                || !r.y.is_finite()
                || !r.width.is_finite()
                || !r.height.is_finite()
                || r.width < 0.0
                || r.height < 0.0;
            if invalid_rect {
                issues.push(json!({
                    "kind": "invalid_bounds",
                    "severity": "error",
                    "surface": surface,
                    "elementId": c.automation_id,
                    "bounds": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
                }));
            } else if !c.is_offscreen {
                let is_interactive = matches!(
                    c.kind,
                    UiaControlKind::Button
                        | UiaControlKind::CheckBox
                        | UiaControlKind::ComboBox
                        | UiaControlKind::Slider
                        | UiaControlKind::Edit
                        | UiaControlKind::PasswordEdit
                        | UiaControlKind::TabItem
                        | UiaControlKind::ListItem
                );
                if is_interactive && (r.width <= 0.0 || r.height <= 0.0) {
                    issues.push(json!({
                        "kind": "zero_size_interactive",
                        "severity": "error",
                        "surface": surface,
                        "elementId": c.automation_id,
                    }));
                }
                let is_close =
                    c.automation_id == "BtnClose" || c.automation_id.ends_with(".BtnClose");
                if !is_close && (r.x < -0.5 || r.right() > frame.window_size.width + 0.5) {
                    issues.push(json!({
                        "kind": "horizontal_overflow",
                        "severity": "error",
                        "surface": surface,
                        "elementId": c.automation_id,
                        "elementRight": r.right(),
                        "windowWidth": frame.window_size.width,
                    }));
                }
                if !is_close && (r.y < -0.5 || r.bottom() > frame.window_size.height + 0.5) {
                    issues.push(json!({
                        "kind": "vertical_overflow",
                        "severity": "error",
                        "surface": surface,
                        "elementId": c.automation_id,
                        "elementBottom": r.bottom(),
                        "windowHeight": frame.window_size.height,
                    }));
                }
                if is_interactive && c.is_enabled {
                    interactive_rects.push((c.automation_id.as_str(), c.kind, r));
                }
            }
        }

        let gap_prev_y = if idx > 0 {
            let prev = frame.controls[idx - 1].rect;
            if (prev.x - r.x).abs() < 2.0 && r.y >= prev.bottom() - 0.5 {
                Some(r.y - prev.bottom())
            } else {
                None
            }
        } else {
            None
        };

        elements.push(json!({
            "id": c.automation_id,
            "kind": format!("{:?}", c.kind),
            "name": c.name,
            "visible": true,
            "enabled": c.is_enabled,
            "renderBoundsDip": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            "hitBoundsDip": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            "uiaBoundsPx": { "x": px.left, "y": px.top, "w": px.width(), "h": px.height() },
            "clipBoundsDip": { "x": clip_rect.x, "y": clip_rect.y, "w": clip_rect.width, "h": clip_rect.height },
            "gapFromPrevDip": gap_prev_y,
            "textMetrics": text_metrics,
        }));
    }

    if validate {
        for i in 0..interactive_rects.len() {
            for j in (i + 1)..interactive_rects.len() {
                let (id_a, _, a) = interactive_rects[i];
                let (id_b, _, b) = interactive_rects[j];
                let ix = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
                let iy = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
                if ix > 1.0 && iy > 1.0 {
                    issues.push(json!({
                        "kind": "control_overlap",
                        "severity": "error",
                        "surface": surface,
                        "elementA": id_a,
                        "elementB": id_b,
                        "overlapDip": { "w": ix, "h": iy },
                    }));
                }
            }
        }
    }

    json!({
        "surface": surface,
        "dpi": dpi,
        "scale": scale.scale_x(),
        "windowSizeDip": { "w": frame.window_size.width, "h": frame.window_size.height },
        "contentHeightDip": frame.content_height,
        "elementCount": elements.len(),
        "elements": elements,
    })
}

fn find_uia_root_id(store: &preysense_ui::uia::UiaTreeStore, win_px: preysense_ui::dpi::PxRect) -> Option<u64> {
    const KNOWN_ROOT_IDS: &[u64] = &[
        1001, 1101, 1201, 1301, 1401, 1501, 1601, 1701, 1801, 1901, 2001, 2101, 2201,
    ];
    if let Some(hit) = store.hit_test_screen(
        f64::from(win_px.left) + 1.0,
        f64::from(win_px.top) + 1.0,
    ) {
        let mut cur = hit;
        let mut hops = 0usize;
        while let Some(parent) = store.get(cur).and_then(|n| n.parent_id) {
            cur = parent;
            hops += 1;
            if hops > 256 {
                break;
            }
        }
        return Some(cur);
    }
    KNOWN_ROOT_IDS
        .iter()
        .copied()
        .find(|&id| store.get(id).is_some_and(|n| n.parent_id.is_none()))
}

fn collect_uia_descendants<'a>(
    store: &'a preysense_ui::uia::UiaTreeStore,
    id: u64,
    seen: &mut std::collections::HashSet<u64>,
    out: &mut Vec<&'a preysense_ui::uia::UiaNodeSnapshot>,
) {
    let Some(node) = store.get(id) else {
        return;
    };
    for &cid in &node.child_ids {
        if !seen.insert(cid) {
            continue;
        }
        if let Some(child) = store.get(cid) {
            out.push(child);
            collect_uia_descendants(store, cid, seen, out);
        }
    }
}

fn inspect_hw_view_layout(
    surface_override: Option<&str>,
    view: &dyn crate::views_hw::HwViewSurface,
    ctx: &crate::views_hw::HwViewContext,
    dpi: u32,
    renderer: &mut preysense_ui::renderer::DashboardRenderer,
    validate: bool,
    issues: &mut Vec<Value>,
) -> Value {
    use preysense_ui::dpi::{DipRect, DpiScale, WORK_AREA_MARGIN_DIP, work_area_max_dip};
    use preysense_ui::renderer::{TextAlign, TextFormatKey, TextWeight, VerticalAlign};
    use preysense_ui::theme::TypographyTokens;
    use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

    let scale = DpiScale::uniform(dpi);
    let mut hw_ctx = ctx.clone();
    hw_ctx.dpi = scale;

    let spec = view.spec();
    let surface = surface_override.unwrap_or(spec.automation_id);
    let measured_h = view.measure_height_dip(&hw_ctx);
    let max_work = work_area_max_dip(hw_ctx.work_area, scale, WORK_AREA_MARGIN_DIP);
    let win_size = crate::views_hw::clamp_hw_window_size_to_work(spec, measured_h, max_work);
    let origin_px = scale.dip_to_px_rect(DipRect::new(0.0, 0.0, win_size.width, win_size.height));
    let clip_rect = DipRect::new(0.0, 0.0, win_size.width, win_size.height);

    let mut store = UiaTreeStore::new(HWND::default(), 0);
    view.register_uia(&mut store, &hw_ctx, origin_px);

    if validate && let Err(err) = store.validate_integrity() {
        issues.push(json!({
            "kind": "uia_tree_integrity",
            "severity": "error",
            "surface": surface,
            "message": err,
        }));
    }

    let root_id = find_uia_root_id(&store, origin_px);
    if validate && root_id.is_none() {
        issues.push(json!({
            "kind": "uia_missing_root",
            "severity": "error",
            "surface": surface,
        }));
    }

    let mut nodes = Vec::new();
    if let Some(rid) = root_id {
        let mut seen = std::collections::HashSet::new();
        seen.insert(rid);
        collect_uia_descendants(&store, rid, &mut seen, &mut nodes);
    }

    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Medium,
        hw_ctx.locale.code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center);

    let mut elements = Vec::with_capacity(nodes.len());
    let mut interactive_rects: Vec<(&str, UiaControlKind, DipRect)> = Vec::new();
    let mut cache_opt = renderer.text_cache_mut().ok();
    let mut prev_rect: Option<DipRect> = None;

    for node in &nodes {
        let r = scale.px_to_dip_rect(node.bounds_screen_px);
        let px = node.bounds_screen_px;
        let visible = !node.is_offscreen && px.width() > 0 && px.height() > 0;
        let is_close =
            node.automation_id == "BtnClose" || node.automation_id.ends_with(".BtnClose");
        let text_sample = node.value.as_deref().unwrap_or(node.name.as_str());
        let text_metrics = if visible
            && !text_sample.is_empty()
            && matches!(
                node.control_type,
                UiaControlKind::Button | UiaControlKind::Text | UiaControlKind::TabItem
            )
            && let Some(tc) = cache_opt.as_deref_mut()
            && let Ok((m, ov)) = tc.measure_text_with_overhangs(
                text_sample,
                &fmt,
                r.width.max(400.0),
                r.height.max(16.0),
                None,
            ) {
            if validate
                && matches!(
                    node.control_type,
                    UiaControlKind::Button | UiaControlKind::TabItem
                )
                && !is_icon_only_layout_button(&node.automation_id, r)
                && !node.name.is_empty()
                && r.width >= 32.0
                && m.width > r.width + 2.0
            {
                issues.push(json!({
                    "kind": "text_overflow",
                    "severity": "warning",
                    "surface": surface,
                    "elementId": node.automation_id,
                    "measuredWidthDip": m.width,
                    "availableWidthDip": r.width,
                    "text": text_sample,
                }));
            }
            Some(json!({
                "widthDip": m.width,
                "heightDip": m.height,
                "lineCount": m.line_count,
                "overhang": {
                    "left": ov.left,
                    "top": ov.top,
                    "right": ov.right,
                    "bottom": ov.bottom,
                }
            }))
        } else {
            None
        };

        if validate {
            let invalid_px = px.right < px.left || px.bottom < px.top;
            let invalid_rect = invalid_px
                || !r.x.is_finite()
                || !r.y.is_finite()
                || !r.width.is_finite()
                || !r.height.is_finite()
                || r.width < 0.0
                || r.height < 0.0;
            if invalid_rect {
                issues.push(json!({
                    "kind": "invalid_bounds",
                    "severity": "error",
                    "surface": surface,
                    "elementId": node.automation_id,
                    "bounds": {
                        "x": r.x,
                        "y": r.y,
                        "w": if invalid_px { scale.px_to_dip_x(px.right - px.left) } else { r.width },
                        "h": if invalid_px { scale.px_to_dip_y(px.bottom - px.top) } else { r.height },
                    },
                }));
            } else if visible && node.control_type != UiaControlKind::Group {
                if !is_close && (r.x < -0.5 || r.right() > win_size.width + 0.5) {
                    issues.push(json!({
                        "kind": "horizontal_overflow",
                        "severity": "error",
                        "surface": surface,
                        "elementId": node.automation_id,
                        "elementRight": r.right(),
                        "windowWidth": win_size.width,
                    }));
                }
                if !is_close && (r.y < -0.5 || r.bottom() > win_size.height + 0.5) {
                    issues.push(json!({
                        "kind": "vertical_overflow",
                        "severity": "error",
                        "surface": surface,
                        "elementId": node.automation_id,
                        "elementBottom": r.bottom(),
                        "windowHeight": win_size.height,
                    }));
                }
                let is_interactive = matches!(
                    node.control_type,
                    UiaControlKind::Button
                        | UiaControlKind::CheckBox
                        | UiaControlKind::ComboBox
                        | UiaControlKind::Slider
                        | UiaControlKind::Edit
                        | UiaControlKind::PasswordEdit
                        | UiaControlKind::TabItem
                        | UiaControlKind::ListItem
                );
                if is_interactive && node.is_enabled {
                    interactive_rects.push((node.automation_id.as_str(), node.control_type, r));
                }
            }
        }

        let gap_prev_y = if visible {
            let gap = prev_rect.and_then(|prev| {
                if (prev.x - r.x).abs() < 2.0 && r.y >= prev.bottom() - 0.5 {
                    Some(r.y - prev.bottom())
                } else {
                    None
                }
            });
            prev_rect = Some(r);
            gap
        } else {
            None
        };

        elements.push(json!({
            "id": node.automation_id,
            "kind": format!("{:?}", node.control_type),
            "name": node.name,
            "visible": visible,
            "enabled": node.is_enabled,
            "renderBoundsDip": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            "hitBoundsDip": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            "uiaBoundsPx": { "x": px.left, "y": px.top, "w": px.width(), "h": px.height() },
            "clipBoundsDip": { "x": clip_rect.x, "y": clip_rect.y, "w": clip_rect.width, "h": clip_rect.height },
            "gapFromPrevDip": gap_prev_y,
            "textMetrics": text_metrics,
        }));
    }

    if validate {
        for i in 0..interactive_rects.len() {
            for j in (i + 1)..interactive_rects.len() {
                let (id_a, _, a) = interactive_rects[i];
                let (id_b, _, b) = interactive_rects[j];
                let ix = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
                let iy = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
                if ix > 1.0 && iy > 1.0 {
                    issues.push(json!({
                        "kind": "control_overlap",
                        "severity": "error",
                        "surface": surface,
                        "elementA": id_a,
                        "elementB": id_b,
                        "overlapDip": { "w": ix, "h": iy },
                    }));
                }
            }
        }
    }

    json!({
        "surface": surface,
        "dpi": dpi,
        "scale": scale.scale_x(),
        "windowSizeDip": { "w": win_size.width, "h": win_size.height },
        "contentHeightDip": measured_h,
        "elementCount": elements.len(),
        "elements": elements,
    })
}

/// Dumps and optionally validates Direct2D/DirectWrite layout geometry for one or all surfaces.
pub fn build_layout_report_json(
    opts: &AppHostOptions,
    target: &str,
    dpi: u32,
    validate: bool,
) -> Result<Value, String> {
    build_layout_report_json_with_theme(opts, target, dpi, validate, None)
}

/// Dumps and optionally validates Direct2D/DirectWrite layout geometry under an optional theme override.
pub fn build_layout_report_json_with_theme(
    opts: &AppHostOptions,
    target: &str,
    dpi: u32,
    validate: bool,
    theme_override: Option<preysense_contracts::ApplicationTheme>,
) -> Result<Value, String> {
    let targets: Vec<WindowSurfaceId> = if target.eq_ignore_ascii_case("all") {
        ALL_WINDOW_SURFACES.iter().map(|s| s.id).collect()
    } else {
        vec![
            parse_surface_name(target)
                .ok_or_else(|| format!("Unknown window surface '{target}'."))?,
        ]
    };

    let temp = TempAgentWorkspace::create_for(opts, "layout")?;
    let isolated = temp.isolated_options(opts);
    let mut core = AppRuntimeCore::open(&isolated)?;
    core.set_reduced_motion_for_tools(true);
    if let Some(theme_kind) = theme_override {
        core.handle_view_action(crate::views::ViewAction::SetApplicationTheme(theme_kind));
    }
    let active_theme_name = format!("{:?}", core.state.theme);
    let theme = core.resolve_theme_for_tools();
    let locale = core.locale;
    let mut renderer = preysense_ui::renderer::DashboardRenderer::new(
        preysense_ui::renderer::RendererBackendMode::Software,
    );
    let mut surfaces = Vec::with_capacity(targets.len());
    let mut issues = Vec::new();

    for id in targets {
        let ctx = ViewContext::new(id, theme.clone(), locale);
        let is_group1 = matches!(
            id,
            WindowSurfaceId::Dashboard
                | WindowSurfaceId::Battery
                | WindowSurfaceId::Settings
                | WindowSurfaceId::Personalization
                | WindowSurfaceId::Hotkeys
                | WindowSurfaceId::Diagnostics
                | WindowSurfaceId::Update
                | WindowSurfaceId::CustomModalDialog
                | WindowSurfaceId::ModeToast
        );
        if is_group1 {
            core.open_window(id);
            if id == WindowSurfaceId::Battery {
                core.preload_battery_details_sync();
            }
            let out = match id {
                WindowSurfaceId::Dashboard => core.windows.dashboard.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Battery => core.windows.battery.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Settings => core.windows.settings.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Personalization => {
                    core.windows.personalization.as_ref().map(|w| {
                        w.with_view(|v| {
                            inspect_group1_layout(
                                v,
                                &ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    })
                }
                WindowSurfaceId::Hotkeys => core.windows.hotkeys.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Diagnostics => core.windows.diagnostics.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Update => core.windows.update.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::CustomModalDialog => {
                    core.windows.custom_modal.as_ref().map(|w| {
                        w.with_view(|v| {
                            inspect_group1_layout(
                                v,
                                &ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    })
                }
                WindowSurfaceId::ModeToast => core.windows.mode_toast.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_group1_layout(v, &ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                _ => None,
            }
            .unwrap_or_else(|| empty_surface_entry(id));
            if id == WindowSurfaceId::Dashboard {
                core.hide_dashboard();
            } else {
                core.windows
                    .close_surface(id, &mut core.state.window_coordinator);
            }
            surfaces.push(out);
        } else {
            let hw_ctx = crate::views_hw::HwViewContext {
                locale,
                theme: theme.clone(),
                temperature_unit: core.state.temperature_unit,
                backdrop: if theme.is_glass_active {
                    preysense_ui::window::BackdropMode::GlassAcrylic
                } else {
                    preysense_ui::window::BackdropMode::Solid
                },
                ..crate::views_hw::HwViewContext::default()
            };
            let needs_tuning =
                id == WindowSurfaceId::NativeEcStageEditor && opts.simulate.is_some();
            if needs_tuning {
                core.open_window(WindowSurfaceId::ModeSettings);
                if let Some(window) = &core.windows.mode_settings {
                    window.with_view_mut(|view| {
                        view.fans
                            .select_fan_method(preysense_contracts::FanControlMethod::NativeEc);
                    });
                }
            }
            core.open_window(id);
            let out = match id {
                WindowSurfaceId::ModeSettings => core.windows.mode_settings.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::FanCurve => core.windows.mode_settings.as_ref().map(|w| {
                    w.with_view(|ws| {
                        let standalone = ws.fans.to_standalone();
                        inspect_hw_view_layout(
                            Some(surface_name(id)),
                            &standalone,
                            &hw_ctx,
                            dpi,
                            &mut renderer,
                            validate,
                            &mut issues,
                        )
                    })
                }),
                WindowSurfaceId::TuningSettings => {
                    core.windows.tuning_settings.as_ref().map(|w| {
                        w.with_view(|v| {
                            inspect_hw_view_layout(
                                None,
                                v,
                                &hw_ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    })
                }
                WindowSurfaceId::NativeEcStageEditor => Some(
                    if let Some(w) = core.windows.native_ec_stage_editor.as_ref() {
                        w.with_view(|v| {
                            inspect_hw_view_layout(
                                None,
                                v,
                                &hw_ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    } else {
                        let unavailable = crate::views_hw::NativeEcStageEditorView::unavailable();
                        inspect_hw_view_layout(
                            None,
                            &unavailable,
                            &hw_ctx,
                            dpi,
                            &mut renderer,
                            validate,
                            &mut issues,
                        )
                    },
                ),
                WindowSurfaceId::Keyboard => core.windows.keyboard.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::LightingSettings => {
                    core.windows.lighting_settings.as_ref().map(|w| {
                        w.with_view(|v| {
                            inspect_hw_view_layout(
                                None,
                                v,
                                &hw_ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    })
                }
                WindowSurfaceId::Games => core.windows.games.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::GameConfig => core.windows.game_config.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::GameDiscovery => {
                    core.windows.game_discovery.as_ref().map(|w| {
                        w.with_view(|v| {
                            inspect_hw_view_layout(
                                None,
                                v,
                                &hw_ctx,
                                dpi,
                                &mut renderer,
                                validate,
                                &mut issues,
                            )
                        })
                    })
                }
                WindowSurfaceId::QuickGaming => core.windows.quick_gaming.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                WindowSurfaceId::Metrics => core.windows.metrics.as_ref().map(|w| {
                    w.with_view(|v| {
                        inspect_hw_view_layout(None, v, &hw_ctx, dpi, &mut renderer, validate, &mut issues)
                    })
                }),
                _ => None,
            }
            .unwrap_or_else(|| empty_surface_entry(id));
            core.windows
                .close_surface(id, &mut core.state.window_coordinator);
            if needs_tuning {
                core.windows.close_surface(
                    WindowSurfaceId::ModeSettings,
                    &mut core.state.window_coordinator,
                );
            }
            surfaces.push(out);
        }
    }
    core.shutdown();

    let error_count = issues
        .iter()
        .filter(|i| i.get("severity").and_then(Value::as_str) == Some("error"))
        .count();
    Ok(json!({
        "ok": !validate || error_count == 0,
        "version": preysense_defs::APP_VERSION,
        "theme": active_theme_name,
        "dpi": dpi,
        "issueCount": issues.len(),
        "errorCount": error_count,
        "issues": issues,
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
    let spec_ok = ALL_WINDOW_SURFACES.len() == 20;
    ok &= spec_ok;
    checks.push(
        json!({ "name": "window_specs_20", "passed": spec_ok, "count": ALL_WINDOW_SURFACES.len() }),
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
        assert_eq!(
            parse_surface_name("OverlaySettings"),
            Some(WindowSurfaceId::Metrics)
        );
        assert_eq!(parse_surface_name("NotARealWindow"), None);

        let (code, report) = run_selftest(Some(SimulatorScenario::Phn16s71));
        assert_eq!(code, 0);
        assert_eq!(report.get("ok").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn layout_validator_detects_overlap_overflow_and_zero_size_defects() {
        use crate::views::{ControlRecord, ViewAction, ViewFrame};
        use preysense_i18n::Locale;
        use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
        use preysense_ui::renderer::{Canvas, RenderError};
        use preysense_ui::theme::ThemeTokens;
        use preysense_ui::window::MouseButton;

        struct BrokenView;
        impl NativeView for BrokenView {
            fn surface_id(&self) -> WindowSurfaceId {
                WindowSurfaceId::Settings
            }
            fn title(&self, _ctx: &ViewContext) -> String {
                "Broken".to_owned()
            }
            fn build_frame(&self, _ctx: &ViewContext, _max_h: f32) -> ViewFrame {
                let mut f = ViewFrame::empty(DipSize::new(300.0, 200.0), "Broken");
                f.controls.push(ControlRecord::button(
                    10,
                    "A",
                    "A very long button label that overflows narrow bounds",
                    DipRect::new(10.0, 40.0, 40.0, 30.0),
                    true,
                ));
                // Overlaps A by 20x20.
                f.controls.push(ControlRecord::button(
                    11,
                    "B",
                    "B",
                    DipRect::new(30.0, 50.0, 60.0, 30.0),
                    true,
                ));
                // Zero-size interactive control.
                f.controls.push(ControlRecord::button(
                    12,
                    "Zero",
                    "Zero",
                    DipRect::new(10.0, 100.0, 0.0, 30.0),
                    true,
                ));
                // Extends past right window edge (300.0).
                f.controls.push(ControlRecord::button(
                    13,
                    "OffRight",
                    "Off",
                    DipRect::new(280.0, 140.0, 50.0, 30.0),
                    true,
                ));
                // Extends past bottom window edge (200.0).
                f.controls.push(ControlRecord::button(
                    14,
                    "OffBottom",
                    "Low",
                    DipRect::new(10.0, 185.0, 50.0, 30.0),
                    true,
                ));
                // Invalid negative & NaN bounds.
                f.controls.push(ControlRecord::button(
                    15,
                    "NegWidth",
                    "Neg",
                    DipRect::new(10.0, 110.0, -12.0, 30.0),
                    true,
                ));
                f.controls.push(ControlRecord::button(
                    16,
                    "NanBounds",
                    "NaN",
                    DipRect::new(f32::NAN, 110.0, 40.0, 30.0),
                    true,
                ));
                f
            }
            fn paint(
                &self,
                _canvas: &mut Canvas<'_>,
                _frame: &ViewFrame,
                _ctx: &ViewContext,
            ) -> Result<(), RenderError> {
                Ok(())
            }
            fn handle_pointer_move(&mut self, _pt: DipPoint, _ctx: &ViewContext) -> bool {
                false
            }
            fn handle_pointer_down(
                &mut self,
                _pt: DipPoint,
                _button: MouseButton,
                _ctx: &ViewContext,
            ) -> Vec<ViewAction> {
                Vec::new()
            }
            fn handle_pointer_up(
                &mut self,
                _pt: DipPoint,
                _button: MouseButton,
                _ctx: &ViewContext,
            ) -> Vec<ViewAction> {
                Vec::new()
            }
            fn handle_mouse_wheel(
                &mut self,
                _pt: DipPoint,
                _delta_notches: f32,
                _ctx: &ViewContext,
            ) -> bool {
                false
            }
            fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
                Vec::new()
            }
        }

        let ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut renderer = preysense_ui::renderer::DashboardRenderer::new(
            preysense_ui::renderer::RendererBackendMode::Software,
        );
        let mut issues = Vec::new();
        let _ = inspect_group1_layout(&BrokenView, &ctx, 96, &mut renderer, true, &mut issues);
        let kinds: Vec<&str> = issues
            .iter()
            .filter_map(|i| i.get("kind").and_then(Value::as_str))
            .collect();
        for expected in [
            "text_overflow",
            "control_overlap",
            "zero_size_interactive",
            "horizontal_overflow",
            "vertical_overflow",
            "invalid_bounds",
        ] {
            assert!(
                kinds.contains(&expected),
                "missing expected defect '{expected}' in {issues:?}"
            );
        }
        assert_eq!(
            issues
                .iter()
                .filter(|i| i["kind"].as_str() == Some("invalid_bounds"))
                .count(),
            2,
            "both negative-width and NaN bounds must be flagged: {issues:?}"
        );
    }

    #[test]
    fn layout_validator_catches_all_four_defect_classes_in_hw_views_and_group1_uia() {
        use crate::views::{ControlRecord, ViewAction, ViewFrame};
        use crate::views_hw::{HwViewAction, HwViewContext, HwViewSurface};
        use preysense_i18n::Locale;
        use preysense_ui::dpi::{DipPoint, DipRect, DipSize, PxRect};
        use preysense_ui::renderer::{Canvas, RenderError};
        use preysense_ui::theme::ThemeTokens;
        use preysense_ui::uia::{UiaControlKind, UiaNodeSnapshot, UiaTreeStore};
        use preysense_ui::window::MouseButton;

        // 1. Group-1 UIA tree integrity defect (duplicate control IDs).
        struct DuplicateIdGroup1View;
        impl NativeView for DuplicateIdGroup1View {
            fn surface_id(&self) -> WindowSurfaceId {
                WindowSurfaceId::Settings
            }
            fn title(&self, _ctx: &ViewContext) -> String {
                "Dup".to_owned()
            }
            fn build_frame(&self, _ctx: &ViewContext, _max_h: f32) -> ViewFrame {
                let mut f = ViewFrame::empty(DipSize::new(320.0, 200.0), "Dup");
                f.controls.push(ControlRecord::button(
                    42,
                    "A",
                    "A",
                    DipRect::new(10.0, 40.0, 80.0, 30.0),
                    true,
                ));
                f.controls.push(ControlRecord::button(
                    42,
                    "B",
                    "B",
                    DipRect::new(100.0, 40.0, 80.0, 30.0),
                    true,
                ));
                f
            }
            fn paint(
                &self,
                _canvas: &mut Canvas<'_>,
                _frame: &ViewFrame,
                _ctx: &ViewContext,
            ) -> Result<(), RenderError> {
                Ok(())
            }
            fn handle_pointer_move(&mut self, _pt: DipPoint, _ctx: &ViewContext) -> bool {
                false
            }
            fn handle_pointer_down(
                &mut self,
                _pt: DipPoint,
                _button: MouseButton,
                _ctx: &ViewContext,
            ) -> Vec<ViewAction> {
                Vec::new()
            }
            fn handle_pointer_up(
                &mut self,
                _pt: DipPoint,
                _button: MouseButton,
                _ctx: &ViewContext,
            ) -> Vec<ViewAction> {
                Vec::new()
            }
            fn handle_mouse_wheel(
                &mut self,
                _pt: DipPoint,
                _delta_notches: f32,
                _ctx: &ViewContext,
            ) -> bool {
                false
            }
            fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
                Vec::new()
            }
        }

        // 2. Group-2 HwViewSurface catching clipping/overflow, overlap, NaN/negative bounds,
        //    and UIA tree integrity/missing-root defects.
        enum HwBrokenMode {
            GeometryAndOverflow,
            BrokenUiaIntegrity,
            MissingUiaRoot,
        }

        struct BrokenHwView {
            mode: HwBrokenMode,
        }

        impl HwViewSurface for BrokenHwView {
            fn surface_id(&self) -> WindowSurfaceId {
                WindowSurfaceId::Settings
            }
            fn title(&self, _ctx: &HwViewContext) -> String {
                "BrokenHw".to_owned()
            }
            fn measure_height_dip(&self, _ctx: &HwViewContext) -> f32 {
                300.0
            }
            fn drain_actions(&mut self) -> Vec<HwViewAction> {
                Vec::new()
            }
            fn register_uia(
                &self,
                store: &mut UiaTreeStore,
                _ctx: &HwViewContext,
                origin_px: PxRect,
            ) {
                store.clear();
                let root_id = 1601;
                match self.mode {
                    HwBrokenMode::MissingUiaRoot => {}
                    HwBrokenMode::BrokenUiaIntegrity => {
                        store.set_root(root_id);
                        store.upsert(UiaNodeSnapshot {
                            id: root_id,
                            parent_id: None,
                            // Duplicate child ID + dangling missing child ID (9999).
                            child_ids: vec![1602, 1602, 9999],
                            automation_id: "Broken.Root".to_owned(),
                            name: "Broken".to_owned(),
                            help_text: String::new(),
                            control_type: UiaControlKind::Window,
                            bounds_screen_px: origin_px,
                            is_enabled: true,
                            is_offscreen: false,
                            is_keyboard_focusable: true,
                            has_keyboard_focus: false,
                            value: None,
                            is_read_only: true,
                            toggle_state: None,
                            range_value: None,
                            is_selected: None,
                        });
                        store.upsert(UiaNodeSnapshot {
                            id: 1602,
                            parent_id: Some(root_id),
                            child_ids: Vec::new(),
                            automation_id: "Broken.Child".to_owned(),
                            name: "Child".to_owned(),
                            help_text: String::new(),
                            control_type: UiaControlKind::Button,
                            bounds_screen_px: PxRect::new(10, 40, 100, 70),
                            is_enabled: true,
                            is_offscreen: false,
                            is_keyboard_focusable: true,
                            has_keyboard_focus: false,
                            value: None,
                            is_read_only: true,
                            toggle_state: None,
                            range_value: None,
                            is_selected: None,
                        });
                    }
                    HwBrokenMode::GeometryAndOverflow => {
                        store.set_root(root_id);
                        let child_ids = vec![1602, 1603, 1604, 1605];
                        store.upsert(UiaNodeSnapshot {
                            id: root_id,
                            parent_id: None,
                            child_ids,
                            automation_id: "Broken.Root".to_owned(),
                            name: "Broken".to_owned(),
                            help_text: String::new(),
                            control_type: UiaControlKind::Window,
                            bounds_screen_px: origin_px,
                            is_enabled: true,
                            is_offscreen: false,
                            is_keyboard_focusable: true,
                            has_keyboard_focus: false,
                            value: None,
                            is_read_only: true,
                            toggle_state: None,
                            range_value: None,
                            is_selected: None,
                        });
                        let mk = |id: u64, aid: &str, name: &str, rect: PxRect| UiaNodeSnapshot {
                            id,
                            parent_id: Some(root_id),
                            child_ids: Vec::new(),
                            automation_id: aid.to_owned(),
                            name: name.to_owned(),
                            help_text: String::new(),
                            control_type: UiaControlKind::Button,
                            bounds_screen_px: rect,
                            is_enabled: true,
                            is_offscreen: false,
                            is_keyboard_focusable: true,
                            has_keyboard_focus: false,
                            value: None,
                            is_read_only: true,
                            toggle_state: None,
                            range_value: None,
                            is_selected: None,
                        };
                        // Text overflow + overlaps 1603.
                        store.upsert(mk(
                            1602,
                            "Broken.TextOverflow",
                            "A very long localized label that exceeds narrow button bounds",
                            PxRect::new(10, 40, 50, 70),
                        ));
                        store.upsert(mk(
                            1603,
                            "Broken.Overlap",
                            "B",
                            PxRect::new(30, 50, 90, 80),
                        ));
                        // Negative width (invalid_bounds).
                        store.upsert(mk(
                            1604,
                            "Broken.NegWidth",
                            "Neg",
                            PxRect::new(50, 100, 30, 130),
                        ));
                        // Vertical + horizontal overflow past window bounds.
                        store.upsert(mk(
                            1605,
                            "Broken.Overflow",
                            "Out",
                            PxRect::new(450, 290, 520, 330),
                        ));
                    }
                }
            }
            fn draw(
                &self,
                _canvas: &mut Canvas<'_>,
                _bounds: DipRect,
                _ctx: &HwViewContext,
            ) -> Result<(), RenderError> {
                Ok(())
            }
        }

        let mut renderer = preysense_ui::renderer::DashboardRenderer::new(
            preysense_ui::renderer::RendererBackendMode::Software,
        );

        let g1_ctx = ViewContext::new(
            WindowSurfaceId::Settings,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut g1_issues = Vec::new();
        let _ = inspect_group1_layout(
            &DuplicateIdGroup1View,
            &g1_ctx,
            96,
            &mut renderer,
            true,
            &mut g1_issues,
        );
        assert!(
            g1_issues
                .iter()
                .any(|i| i["kind"].as_str() == Some("uia_tree_integrity")),
            "expected Group 1 UIA tree integrity error, got {g1_issues:?}"
        );

        let hw_ctx = HwViewContext::default();
        let mut geom_issues = Vec::new();
        let _ = inspect_hw_view_layout(
            Some("BrokenHw"),
            &BrokenHwView {
                mode: HwBrokenMode::GeometryAndOverflow,
            },
            &hw_ctx,
            96,
            &mut renderer,
            true,
            &mut geom_issues,
        );
        let geom_kinds: Vec<&str> = geom_issues
            .iter()
            .filter_map(|i| i["kind"].as_str())
            .collect();
        for expected in [
            "text_overflow",
            "control_overlap",
            "invalid_bounds",
            "horizontal_overflow",
            "vertical_overflow",
        ] {
            assert!(
                geom_kinds.contains(&expected),
                "missing expected HwView defect '{expected}' in {geom_issues:?}"
            );
        }

        let mut uia_issues = Vec::new();
        let _ = inspect_hw_view_layout(
            Some("BrokenHwUia"),
            &BrokenHwView {
                mode: HwBrokenMode::BrokenUiaIntegrity,
            },
            &hw_ctx,
            96,
            &mut renderer,
            true,
            &mut uia_issues,
        );
        assert!(
            uia_issues
                .iter()
                .any(|i| i["kind"].as_str() == Some("uia_tree_integrity")),
            "expected uia_tree_integrity in {uia_issues:?}"
        );

        let mut missing_root_issues = Vec::new();
        let _ = inspect_hw_view_layout(
            Some("BrokenHwRoot"),
            &BrokenHwView {
                mode: HwBrokenMode::MissingUiaRoot,
            },
            &hw_ctx,
            96,
            &mut renderer,
            true,
            &mut missing_root_issues,
        );
        assert!(
            missing_root_issues
                .iter()
                .any(|i| i["kind"].as_str() == Some("uia_missing_root")),
            "expected uia_missing_root in {missing_root_issues:?}"
        );
    }

    #[test]
    fn layout_validation_passes_across_5_dpis_and_multiple_themes() {
        use preysense_contracts::ApplicationTheme;
        use preysense_ui::theme::ThemeTokens;

        assert_eq!(parse_theme_name("glass"), Some(ApplicationTheme::Glass));
        assert_eq!(parse_theme_name("Dark"), Some(ApplicationTheme::Dark));
        assert_eq!(
            parse_theme_name("graphite"),
            Some(ApplicationTheme::Graphite)
        );
        assert_eq!(parse_theme_name("LIGHT"), Some(ApplicationTheme::Light));
        assert_eq!(parse_theme_name("not-a-theme"), None);

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: Default::default(),
            log_dir: None,
        };
        let themes = [
            ApplicationTheme::Glass,
            ApplicationTheme::Dark,
            ApplicationTheme::Graphite,
            ApplicationTheme::Light,
        ];
        let dpis = [96_u32, 120, 144, 168, 192];

        for theme in themes {
            let tokens = ThemeTokens::resolve(theme, None, None, theme == ApplicationTheme::Glass);
            if !tokens.is_glass_active {
                assert!(
                    tokens.text_primary.meets_wcag_aa(tokens.card_bg),
                    "theme {theme:?} text_primary vs card_bg contrast failed WCAG AA"
                );
                assert!(
                    tokens.text_primary.meets_wcag_aa(tokens.window_shell_bg),
                    "theme {theme:?} text_primary vs window_shell_bg contrast failed WCAG AA"
                );
            }
            for dpi in dpis {
                let report = build_layout_report_json_with_theme(&opts, "all", dpi, true, Some(theme))
                    .expect("build_layout_report_json_with_theme should succeed");
                assert_eq!(
                    report["ok"].as_bool(),
                    Some(true),
                    "theme {theme:?} dpi {dpi}: {report:?}"
                );
                assert_eq!(
                    report["errorCount"].as_u64(),
                    Some(0),
                    "theme {theme:?} dpi {dpi} errors: {:?}",
                    report["issues"]
                );
                assert_eq!(
                    report["issueCount"].as_u64(),
                    Some(0),
                    "theme {theme:?} dpi {dpi} issues: {:?}",
                    report["issues"]
                );
                let surfaces = report["surfaces"].as_array().expect("surfaces array");
                assert_eq!(surfaces.len(), ALL_WINDOW_SURFACES.len());
                for expected_id in [
                    "Dashboard.Window",
                    "Battery.Window",
                    "Settings.Window",
                    "Tuning.Window",
                    "Fans.Window",
                    "TuningSettings.Window",
                    "Fans.NativeAdvancedWindow",
                    "Lighting.Window",
                    "LightingSettings.Window",
                    "Games.Window",
                    "GameConfiguration.Window",
                    "GameDiscovery.Window",
                    "QuickGaming.Window",
                    "Overlay.Window",
                ] {
                    let entry = surfaces
                        .iter()
                        .find(|s| s["surface"].as_str() == Some(expected_id))
                        .unwrap_or_else(|| {
                            panic!("missing surface {expected_id} for {theme:?} at dpi {dpi}")
                        });
                    assert!(
                        entry["elementCount"].as_u64().unwrap_or(0) > 0,
                        "empty elementCount for {expected_id} ({theme:?}, {dpi}): {entry:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn layout_validation_inspects_all_group1_and_group2_surfaces_at_96_and_144_dpi() {
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: Default::default(),
            log_dir: None,
        };
        for dpi in [96_u32, 144_u32] {
            let report = build_layout_report_json(&opts, "all", dpi, true)
                .expect("build_layout_report_json should succeed");
            assert_eq!(report["ok"].as_bool(), Some(true), "dpi {dpi}: {report:?}");
            assert_eq!(
                report["errorCount"].as_u64(),
                Some(0),
                "dpi {dpi} errors: {:?}",
                report["issues"]
            );
            assert_eq!(
                report["issueCount"].as_u64(),
                Some(0),
                "dpi {dpi} issues: {:?}",
                report["issues"]
            );
            let surfaces = report["surfaces"].as_array().expect("surfaces array");
            assert_eq!(surfaces.len(), ALL_WINDOW_SURFACES.len());
            for expected_id in [
                "Tuning.Window",
                "Fans.Window",
                "TuningSettings.Window",
                "Fans.NativeAdvancedWindow",
                "Lighting.Window",
                "LightingSettings.Window",
                "Games.Window",
                "GameConfiguration.Window",
                "GameDiscovery.Window",
                "QuickGaming.Window",
                "Overlay.Window",
            ] {
                let entry = surfaces
                    .iter()
                    .find(|s| s["surface"].as_str() == Some(expected_id))
                    .unwrap_or_else(|| panic!("missing surface {expected_id} at dpi {dpi}"));
                assert!(
                    entry["elementCount"].as_u64().unwrap_or(0) > 0,
                    "empty elementCount for {expected_id} at dpi {dpi}: {entry:?}"
                );
            }
        }
    }
}
