//! `Fans.Window` — FanCurveWindow (width 560, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3):
//! - Coupled CPU/GPU thermal stages sharing one cooling profile.
//! - Fixed **0–100°C** horizontal axis on both Software and Firmware graphs.
//! - **0 RPM allowed on every fan** (zero artificial minimum RPM clamps).
//! - **Software**: no mandatory zero-RPM anchor; first point freely editable and
//!   removable while >= 1 other point remains; visual flat lead-in from 0°C;
//!   hysteresis (0–5°C) and EMA response level (Fast / Balanced / Smooth) settings.
//! - **Firmware**: Stage 0 vertical-only non-deletable diamond handle at 0°C;
//!   Stages 1–10 editable; **Stage 11 excluded from main graph** (edited only
//!   via `Advanced Stage Editor` button -> `native_ec_stage_editor`).
//! - Top-right `X` close only; 2-action footer (Reset / Save).
//! - The curve editor stays visible in Auto and Max so layout does not jump;
//!   those modes mute and disable the panel (no pointer, keyboard, or UIA writes).
//! - Slider-only models reveal boost sliders under Custom.
//! - `embedded` hides the local title bar and profile selector for the merged
//!   Tuning workspace.

mod firmware;

use super::mode_settings::{
    DropdownPopup, card_row, draw_animated_chevron, segment_at, slider_header, switch_rect,
};
use super::tuning_settings::{draw_index_slider, finish_slider};
use preysense_contracts::{FanControlMethod, FanControlMode, PowerMode};
use preysense_core::fans::references::CompalFanCurve;
use preysense_core::fans::types::{
    DISABLED_TRIP_CELSIUS as CORE_DISABLED_TRIP_CELSIUS, FactoryFanTable, FanBoostReference,
    FanCurveProfile as CoreFanCurveProfile, FanHardwareCapabilities, SoftwareCoolingPoint,
};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, DiscreteHeadroomTable, FanCurveCanvas, FanCurveMode, FanGraphPoint,
    InteractionState, LabeledTabSwitcher, RectangularSwitch, SegmentedTabs, SettingDropdownRow,
    SettingSliderRow, SettingSwitchRow, Tooltip, TooltipMotionState, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, dip_rect_to_screen_px,
    draw_localized_title_bar, finish_uia_root, power_mode_from_index, power_mode_label,
    power_mode_to_index, push_close_button_uia, push_uia_node, standard_content_rect,
};

const NODE_PROFILE_POPUP: u64 = 0x3200;
const NODE_FAN_SETTINGS_REVEAL: u64 = 0x3211;
const NODE_FAN_PROFILE_COMBO: u64 = 0x3240;
const NODE_FAN_MODE_TABS: u64 = 0x3242;
const NODE_FAN_SENSOR_TABS: u64 = 0x3243;
const NODE_FAN_METHOD_SW: u64 = 0x3245;
const NODE_FAN_COOLBOOST_SW: u64 = 0x3246;
const NODE_CURVE_RESET: u64 = 0x3247;
const NODE_CURVE_RESET_TIP: u64 = 0x3248;
const NODE_FAN_HANDLE_CPU_BASE: u64 = 0x3300;
const NODE_FAN_HANDLE_GPU_BASE: u64 = 0x3400;

/// Derives coordinated default Software cooling points from a verified factory fan table,
/// matching C# `FanCurveProfile.CreateDefaultSoftwareCoolingPoints`.
///
/// Preserves 0 RPM allowed, coupled CPU/GPU stages, and non-zero-anchored Software points.
pub fn create_default_software_cooling_points(
    factory_table: Option<&FactoryFanTable>,
    capabilities: Option<&FanHardwareCapabilities>,
) -> Vec<SoftwareCoolingPoint> {
    let generic = || {
        CoreFanCurveProfile::GENERIC_DEFAULT_TEMPS
            .into_iter()
            .map(|t| SoftwareCoolingPoint {
                cpu_temp_c: t,
                gpu_temp_c: t,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            })
            .collect::<Vec<_>>()
    };

    let Some(table) = factory_table else {
        return generic();
    };
    if table.layout.uses_factory_boost() {
        let mut union = BTreeSet::new();
        for t in table.get_editable_control_temperatures(false) {
            union.insert(t);
        }
        for t in table.get_editable_control_temperatures(true) {
            union.insert(t);
        }
        if union.is_empty() {
            return generic();
        }
        return union
            .into_iter()
            .map(|t| SoftwareCoolingPoint {
                cpu_temp_c: t,
                gpu_temp_c: t,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            })
            .collect();
    }

    let cpu_thresholds = table.get_editable_control_temperatures(false);
    let gpu_thresholds = table.get_editable_control_temperatures(true);
    if cpu_thresholds.is_empty() || gpu_thresholds.is_empty() {
        return generic();
    }

    let build_channel = |thresholds: &[i32], gpu: bool| -> Vec<(i32, i32)> {
        let min_rpm = capabilities.map_or(0, |c| c.selectable_software_min_rpm(gpu));
        let max_rpm = capabilities
            .map(|c| c.for_factory_table(table).selectable_max_rpm(gpu))
            .filter(|&m| m > 0)
            .unwrap_or_else(|| table.max_rpm(gpu).max(1));
        let clamp_rpm = |rpm: i32| rpm.clamp(min_rpm, max_rpm);

        let mut samples = BTreeMap::new();
        let anchor_temp = (thresholds[0] - 1).max(1);
        samples.insert(anchor_temp, clamp_rpm(table.factory_target_rpm(0, gpu)));

        for (i, &threshold) in thresholds.iter().enumerate().skip(1) {
            let rpm = if i == thresholds.len() - 1 {
                table.get_selectable_rpm_range(threshold, gpu).0
            } else {
                table.get_selectable_rpm_range(threshold - 1, gpu).0
            };
            samples.insert(threshold, clamp_rpm(rpm));
        }

        if thresholds.len() == 1 {
            let threshold = thresholds[0];
            let rpm = table.get_selectable_rpm_range(threshold, gpu).0;
            samples.insert(threshold, clamp_rpm(rpm));
        }

        samples.into_iter().collect()
    };

    let cpu = build_channel(&cpu_thresholds, false);
    let gpu = build_channel(&gpu_thresholds, true);
    let count = ((CORE_DISABLED_TRIP_CELSIUS - 1) as usize).min(cpu.len().max(gpu.len()));
    let mut result: Vec<SoftwareCoolingPoint> = Vec::with_capacity(count);
    for i in 0..count {
        let upper = CORE_DISABLED_TRIP_CELSIUS - count as i32 + i as i32;
        let cpu_idx = i.min(cpu.len() - 1);
        let gpu_idx = i.min(gpu.len() - 1);
        let min_cpu = if i == 0 {
            1
        } else {
            result[i - 1].cpu_temp_c + 1
        };
        let min_gpu = if i == 0 {
            1
        } else {
            result[i - 1].gpu_temp_c + 1
        };
        let cpu_temp = cpu[cpu_idx].0.clamp(min_cpu, upper);
        let gpu_temp = gpu[gpu_idx].0.clamp(min_gpu, upper);
        let cpu_rpm = cpu[cpu_idx].1;
        let gpu_rpm = gpu[gpu_idx].1;
        let cooling_percent = table
            .estimate_absolute_boost_percent(cpu_rpm, false)
            .max(table.estimate_absolute_boost_percent(gpu_rpm, true));
        result.push(SoftwareCoolingPoint {
            cpu_temp_c: cpu_temp,
            gpu_temp_c: gpu_temp,
            cooling_percent,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(cpu_rpm),
            gpu_target_rpm: Some(gpu_rpm),
        });
    }
    result
}

/// Ten equal divisions match the temperature grid. Only the labels round to whole RPM.
const RPM_DIVISIONS: usize = 10;

fn rpm_grid(max_y: i32) -> impl Iterator<Item = (f32, i32)> {
    (0..=RPM_DIVISIONS).map(move |i| {
        let fraction = i as f32 / RPM_DIVISIONS as f32;
        (fraction, (max_y as f32 * fraction).round() as i32)
    })
}

/// Extracts stepped dashed factory reference points from a verified `FactoryFanTable`
/// matching C# `FanCurveWindow.SyncCurve`.
pub fn discrete_headroom_from_rom(rom: &CompalFanCurve, gpu: bool) -> DiscreteHeadroomTable {
    let mut rpm_at_step = [[0i32; 11]; 101];
    for (t, row) in rpm_at_step.iter_mut().enumerate() {
        for (step, slot) in row.iter_mut().enumerate() {
            *slot = rom.estimate_target_rpm_at_temp(t as i32, (step as i32) * 10, gpu);
        }
    }
    DiscreteHeadroomTable::new(rpm_at_step)
}

fn rom_factory_points(rom: &CompalFanCurve, gpu: bool) -> Vec<FanGraphPoint> {
    rom.temperatures(gpu)
        .into_iter()
        .zip(rom.targets(gpu))
        .enumerate()
        .map(|(i, (temp, rpm))| FanGraphPoint::software(i as i32, temp, rpm))
        .collect()
}

fn rom_default_graph_points(rom: &CompalFanCurve, gpu: bool) -> Vec<FanGraphPoint> {
    rom.create_default_points()
        .into_iter()
        .enumerate()
        .map(|(i, pt)| {
            let temp = pt.temperature(gpu);
            let rpm = rom.estimate_target_rpm_at_temp(temp, 0, gpu);
            FanGraphPoint::software(i as i32, temp, rpm)
        })
        .collect()
}

fn factory_points_from_table(table: &FactoryFanTable, gpu: bool) -> Vec<FanGraphPoint> {
    let mut pts = Vec::new();
    let lead_in = table.factory_target_rpm(0, gpu).max(0);
    pts.push(FanGraphPoint::software(0, 0, lead_in));
    let last_normal = table.last_normal_stage_index();
    for i in 1..=last_normal {
        let rise = if gpu {
            table.stages[i - 1].gpu_rise_c
        } else {
            table.stages[i - 1].cpu_rise_c
        };
        if rise >= CORE_DISABLED_TRIP_CELSIUS {
            break;
        }
        pts.push(FanGraphPoint::software(
            i as i32,
            rise.clamp(0, 100),
            table.factory_target_rpm(i, gpu).max(0),
        ));
    }
    pts
}

fn software_points_to_graph_points(
    points: &[SoftwareCoolingPoint],
    gpu: bool,
) -> Vec<FanGraphPoint> {
    let mut graph: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, pt)| {
            let temp = pt.temperature(gpu).clamp(0, 100);
            let value = pt.target_rpm(gpu).unwrap_or_else(|| pt.demand(gpu)).max(0);
            FanGraphPoint::software(i as i32, temp, value)
        })
        .collect();
    // Generated absolute-RPM rows repeat the shorter channel's final target
    // to pair it with the remaining stages on the other sensor.
    if points.first().is_some_and(|p| p.target_rpm(gpu).is_some()) {
        trim_stage_padding(&mut graph);
    }
    graph
}

fn trim_stage_padding(points: &mut Vec<FanGraphPoint>) {
    while points.len() > 2 {
        let last = points[points.len() - 1];
        let prev = points[points.len() - 2];
        if last.value != prev.value || last.temperature_c != prev.temperature_c + 1 {
            break;
        }
        points.pop();
    }
}

/// Align the runtime stages without adding handles to the editor.
pub(crate) fn pair_software_stages(curve: &mut Vec<(i32, i32)>, count: usize) {
    while curve.len() < count {
        let Some(&(temp, rpm)) = curve.last() else { return };
        if temp < 126 {
            curve.push((temp + 1, rpm));
        } else if let Some(i) = curve.windows(2).position(|w| w[1].0 - w[0].0 > 1) {
            let (a, x) = curve[i];
            let (b, y) = curve[i + 1];
            let step = (f64::from(y - x) / f64::from(b - a)).round() as i32;
            curve.insert(i + 1, (a + 1, x + step));
        } else if curve[0].0 > 0 {
            curve.insert(0, (curve[0].0 - 1, curve[0].1));
        } else {
            break;
        }
    }
}

/// Renders `FanCurveCanvas` with clean uniform RPM Y-axis ticks (preserving `max_y` ceiling)
/// and stepped dashed factory reference curves matching C# `WpfFanCurveControl`.
fn draw_fan_curve_graph(
    graph: &FanCurveCanvas,
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    theme: &ThemeTokens,
    locale: &str,
    motion: Option<(&MotionEngine, u64)>,
) -> Result<(), RenderError> {
    const TEMP_LABELS: [&str; 11] = [
        "0", "10°C", "20°C", "30°C", "40°C", "50°C", "60°C", "70°C", "80°C", "90°C", "100°C",
    ];
    const PCT_TICKS: [i32; 6] = [0, 20, 40, 60, 80, 100];

    let plot = graph.plot_rect(bounds);
    let max_y = graph.max_y();
    let label_fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CHART_LABEL,
        TextWeight::Normal,
        locale,
    )
    .with_tabular(true)
    .with_align(TextAlign::Trailing, VerticalAlign::Center);
    let x_fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CHART_LABEL,
        TextWeight::Normal,
        locale,
    )
    .with_tabular(true)
    .with_align(TextAlign::Center, VerticalAlign::Top);

    // Clean uniform Y-axis gridlines & labels preserving exact `max_y` ceiling.
    match graph.mode {
        FanCurveMode::Software { use_rpm: false, .. } => {
            for pct in PCT_TICKS {
                let y = graph.value_to_y(plot, pct);
                canvas.draw_line(
                    DipPoint::new(plot.x, y),
                    DipPoint::new(plot.right(), y),
                    theme.separator,
                    1.0,
                    false,
                )?;
                if pct == 0 {
                    continue;
                }
                let label_rect =
                    DipRect::new(bounds.x, y - 7.0, (plot.x - bounds.x - 8.0).max(0.0), 14.0);
                canvas.draw_text(
                    &format!("{pct}%"),
                    label_rect,
                    &label_fmt,
                    theme.text_secondary,
                    None,
                )?;
            }
        }
        _ => {
            for (fraction, rpm) in rpm_grid(max_y) {
                let y = plot.bottom() - fraction * plot.height;
                canvas.draw_line(
                    DipPoint::new(plot.x, y),
                    DipPoint::new(plot.right(), y),
                    theme.separator,
                    1.0,
                    false,
                )?;
                if rpm == 0 {
                    continue;
                }
                let label_rect =
                    DipRect::new(bounds.x, y - 7.0, (plot.x - bounds.x - 8.0).max(0.0), 14.0);
                canvas.draw_text(
                    &rpm.to_string(),
                    label_rect,
                    &label_fmt,
                    theme.text_secondary,
                    None,
                )?;
            }
        }
    }

    // Fixed 0–100°C horizontal temperature axis.
    for (step_idx, &temp_label) in TEMP_LABELS.iter().enumerate() {
        let temp = (step_idx as i32) * 10;
        let x = graph.temp_to_x(plot, temp);
        canvas.draw_line(
            DipPoint::new(x, plot.y),
            DipPoint::new(x, plot.bottom()),
            theme.separator,
            1.0,
            false,
        )?;
        // One shared zero sits diagonally outside the axes, clear of a 0 RPM handle;
        // 100°C centers on the right plot boundary inside the dedicated right gutter.
        let (label, fmt) = if step_idx == 0 {
            let zero_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CHART_LABEL,
                TextWeight::Normal,
                locale,
            )
            .with_tabular(true)
            .with_align(TextAlign::Trailing, VerticalAlign::Top);
            canvas.draw_text(
                temp_label,
                DipRect::new(
                    bounds.x,
                    plot.bottom() + 8.0,
                    (plot.x - bounds.x - 8.0).max(0.0),
                    14.0,
                ),
                &zero_fmt,
                theme.text_secondary,
                None,
            )?;
            continue;
        } else {
            if step_idx == 9 && plot.width / 10.0 < 30.0 {
                continue;
            }
            (
                DipRect::new(x - 18.0, plot.bottom() + 8.0, 36.0, 14.0),
                &x_fmt,
            )
        };
        canvas.draw_text(temp_label, label, fmt, theme.text_secondary, None)?;
    }

    // Dashed stepped factory reference curve (+ shaded floor when below-factory is restricted).
    let factory_visible: Vec<FanGraphPoint> = graph
        .factory_points
        .iter()
        .copied()
        .filter(|p| graph.is_plottable(p))
        .collect();
    if !factory_visible.is_empty() {
        canvas.push_clip(plot);
        let mut segments: Vec<(f32, f32, f32)> = Vec::with_capacity(factory_visible.len() + 1);
        let mut cur_x = plot.x;
        let lead_rpm = graph
            .lead_in_factory_rpm
            .unwrap_or(factory_visible[0].value);
        let lead_y = graph.value_to_y(plot, lead_rpm);
        let mut cur_y = lead_y;
        for pt in &factory_visible {
            let next_x = if pt.is_lead_in {
                plot.x
            } else {
                graph.temp_to_x(plot, pt.temperature_c)
            };
            if next_x > cur_x {
                segments.push((cur_x, next_x, cur_y));
            }
            cur_x = next_x;
            cur_y = graph.value_to_y(plot, pt.value);
        }
        if cur_x < plot.right() {
            segments.push((cur_x, plot.right(), cur_y));
        }

        if graph.restrict_below_factory {
            let shade = theme.text_secondary.with_alpha(0x18);
            for &(x0, x1, y) in &segments {
                let h = (plot.bottom() - y).max(0.0);
                if h > 0.5 && x1 > x0 {
                    canvas.fill_rect(DipRect::new(x0, y, x1 - x0, h), shade)?;
                }
            }
        }

        let mut dashed = Vec::with_capacity(segments.len() * 2);
        for &(x0, x1, y) in &segments {
            dashed.push(DipPoint::new(x0, y));
            dashed.push(DipPoint::new(x1, y));
        }
        if dashed.len() >= 2 {
            canvas.draw_polyline(&dashed, theme.text_secondary.with_alpha(0x91), 1.5, true)?;
        }
        canvas.pop_clip();
    }

    // Active curve + handles inside generous plot clip.
    let clip = DipRect::new(
        plot.x - 10.0,
        plot.y - 10.0,
        plot.width + 20.0,
        plot.height + 20.0,
    );
    canvas.push_clip(clip);

    if graph.discrete_headroom.is_some() {
        let active_line = graph.build_discrete_curve_polyline(plot, graph.max_y());
        if active_line.len() >= 2 {
            canvas.draw_polyline(&active_line, theme.accent, 2.25, false)?;
        }
    } else {
        let mut visible_pts = graph.points.iter().filter(|p| graph.is_plottable(p));
        if let Some(first_pt) = visible_pts.next() {
            let mut active_line = Vec::with_capacity(graph.points.len() * 2 + 2);
            let first = graph.point_position(plot, first_pt);
            match graph.mode {
                FanCurveMode::Firmware => {
                    active_line.push(first);
                    let mut prev = first;
                    for p in visible_pts {
                        let cur = graph.point_position(plot, p);
                        active_line.push(DipPoint::new(cur.x, prev.y));
                        active_line.push(cur);
                        prev = cur;
                    }
                    active_line.push(DipPoint::new(plot.right(), prev.y));
                }
                FanCurveMode::Software { linear, .. } => {
                    // Visual flat lead-in from 0°C to the first point (no "Initial" marker).
                    active_line.push(DipPoint::new(plot.x, first.y));
                    active_line.push(first);
                    let mut prev = first;
                    for p in visible_pts {
                        let cur = graph.point_position(plot, p);
                        if !linear {
                            active_line.push(DipPoint::new(cur.x, prev.y));
                        }
                        active_line.push(cur);
                        prev = cur;
                    }
                    if prev.x < plot.right() {
                        active_line.push(DipPoint::new(plot.right(), prev.y));
                    }
                }
            }
            if active_line.len() >= 2 {
                canvas.draw_polyline(&active_line, theme.accent, 2.25, false)?;
            }
        }
    }

    for p in &graph.points {
        if !graph.is_plottable(p) {
            continue;
        }
        let pos = graph.handle_position(plot, p);
        let selected = graph.selected_stage == Some(p.stage);
        let emphasis = graph.handle_emphasis(p.stage, motion);
        let active = graph.active_stage == Some(p.stage);
        if p.is_lead_in {
            let r = 4.5 + 1.0 * emphasis;
            let diamond = [
                DipPoint::new(pos.x, pos.y - r),
                DipPoint::new(pos.x + r, pos.y),
                DipPoint::new(pos.x, pos.y + r),
                DipPoint::new(pos.x - r, pos.y),
                DipPoint::new(pos.x, pos.y - r),
            ];
            if active {
                canvas.stroke_ellipse(pos, r + 4.5, r + 4.5, theme.text_primary, 1.0)?;
            }
            if emphasis > 0.01 {
                let halo_a = (emphasis * 255.0).round().clamp(0.0, 255.0) as u8;
                canvas.stroke_ellipse(
                    pos,
                    r + 2.0 + 1.0 * emphasis,
                    r + 2.0 + 1.0 * emphasis,
                    theme.accent.with_alpha(halo_a),
                    if selected { 1.5 } else { 1.0 },
                )?;
            }
            canvas.draw_polyline(&diamond, theme.accent, 2.0, false)?;
        } else {
            let r = 4.5 + 1.0 * emphasis;
            if active {
                canvas.stroke_ellipse(pos, 9.0, 9.0, theme.text_primary, 1.0)?;
            }
            if emphasis > 0.01 {
                let halo_r = 6.5 + 1.5 * emphasis;
                let halo_a = (emphasis * 255.0).round().clamp(0.0, 255.0) as u8;
                canvas.stroke_ellipse(
                    pos,
                    halo_r,
                    halo_r,
                    theme.accent.with_alpha(halo_a),
                    if selected { 1.5 } else { 1.0 },
                )?;
            }
            canvas.fill_ellipse(pos, r, r, theme.accent)?;
        }
    }
    canvas.pop_clip();

    // Selected / hovered point readout badge (`N°C · … RPM` / `%`).
    if let Some(sel_stage) = graph.selected_stage.or(graph.hover_stage)
        && let Some(sel_pt) = graph
            .points
            .iter()
            .find(|p| p.stage == sel_stage && graph.is_plottable(p))
    {
        let text = graph.format_point_readout(sel_pt);
        let badge_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CHART_LABEL,
            TextWeight::Medium,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Center, VerticalAlign::Center);
        let est_w = (text.chars().count() as f32 * 6.5 + 16.0).clamp(64.0, 180.0);
        let bh = 18.0;
        let anchor = graph.handle_position(plot, sel_pt);
        let bx = (anchor.x - est_w * 0.5)
            .clamp(plot.x + 2.0, (plot.right() - est_w - 2.0).max(plot.x + 2.0));
        let by = if anchor.y - bh - 12.0 >= plot.y {
            anchor.y - bh - 12.0
        } else {
            (anchor.y + 12.0).min(plot.bottom() - bh - 2.0)
        };
        let br = DipRect::new(bx, by, est_w, bh);
        canvas.fill_rounded_rect(br, RadiiTokens::TELEMETRY_PILL, theme.elevated_card_bg)?;
        canvas.stroke_rounded_rect(br, RadiiTokens::TELEMETRY_PILL, theme.separator, 1.0)?;
        canvas.draw_text(&text, br, &badge_fmt, theme.text_primary, None)?;
    }

    Ok(())
}

/// Active tab inside `Custom` fan editor (`CPU Fan` / `GPU Fan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanSensorTab {
    #[default]
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanSlider {
    CpuBoost,
    GpuBoost,
    Hysteresis,
    Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanHit {
    Profile,
    Item(usize),
    Mode(FanControlMode),
    Sensor(FanSensorTab),
    ResetCurves,
    Graph,
    Advanced,
    Settings,
    Method(FanControlMethod),
    ResponseStop(u8),
    CoolBoost,
    Slider(FanSlider),
    Footer(usize),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FanSlots {
    pub controls: DipRect,
    pub clip: DipRect,
    pub right: DipRect,
}

impl FanSlots {
    pub fn contains(self, pt: DipPoint) -> bool {
        self.clip.contains(pt) && self.controls.contains(pt)
    }
}

struct FanLayout {
    viewport: EditorViewport,
    top: DipRect,
    profile: DipRect,
    modes: DipRect,
    editor: DipRect,
    sensors: DipRect,
    reset_curves: DipRect,
    graph: DipRect,
    advanced: DipRect,
    settings: DipRect,
    settings_clip: DipRect,
    settings_header: DipRect,
    gear: DipRect,
    heading: DipRect,
    method_row: DipRect,
    method_tabs: DipRect,
    response_labels: [DipRect; 3],
    coolboost: DipRect,
    tracks: [(FanSlider, DipRect); 4],
}

impl FanLayout {
    fn track(&self, id: FanSlider) -> DipRect {
        self.tracks
            .iter()
            .find(|(target, _)| *target == id)
            .expect("every fan slider has a layout slot")
            .1
    }
}

const MAX_CURVE_UNDO_STEPS: usize = 64;

#[derive(Debug, Clone)]
struct FanCurveUndoEntry {
    sensor_tab: FanSensorTab,
    points: Vec<FanGraphPoint>,
    selected_stage: Option<i32>,
    unsaved_custom_draft: bool,
    reset: Option<Box<CurveResetUndo>>,
}

#[derive(Debug, Clone)]
struct CurveResetUndo {
    other_points: Vec<FanGraphPoint>,
    firmware_draft: Option<FactoryFanTable>,
    firmware_reset_pending: bool,
}

#[derive(Debug, Clone)]
struct GraphDrag {
    before: FanCurveUndoEntry,
    graph: DipRect,
    origin: DipPoint,
    last: DipPoint,
    moved: bool,
    snap: bool,
}

/// View state for `Fans.Window` (`FanCurveWindow`).
#[derive(Debug, Clone)]
pub struct FanCurveView {
    pub title_bar: WindowTitleBar,
    pub selected_mode: PowerMode,
    pub profile_dropdown: SettingDropdownRow,
    pub fan_mode: FanControlMode,
    pub fan_method: FanControlMethod,
    pub supports_native_ec: bool,
    pub supports_software_curve: bool,
    pub supports_coolboost: bool,
    pub coolboost_enabled: bool,
    pub settings_expanded: bool,
    /// When true, the merged Tuning workspace owns the title bar and profile selector.
    pub embedded: bool,
    /// Keeps an unsaved Custom fan tab selection across same-mode snapshot refreshes.
    pub unsaved_custom_draft: bool,
    method_switch_width: f32,
    pub(super) slots: std::cell::Cell<Option<FanSlots>>,

    // Coupled CPU/GPU editing state (one cooling profile)
    pub sensor_tab: FanSensorTab,
    pub cpu_canvas: FanCurveCanvas,
    pub gpu_canvas: FanCurveCanvas,

    // WMI-only boost sliders (0–100%, 0 allowed)
    pub cpu_boost_slider: SettingSliderRow,
    pub gpu_boost_slider: SettingSliderRow,

    // Software-only settings
    pub hysteresis_slider: SettingSliderRow,
    pub response_slider: SettingSliderRow,

    pub error_text: Option<String>,
    factory_table: Option<FactoryFanTable>,
    firmware_draft: Option<FactoryFanTable>,
    firmware_reset_pending: bool,
    factory_tables_by_mode: [Option<FactoryFanTable>; 5],
    factory_capabilities: Option<FanHardwareCapabilities>,
    rom_curve: Option<CompalFanCurve>,
    rom_curves_by_mode: [Option<CompalFanCurve>; 5],
    default_curve_hydrated: bool,
    // The inactive method owns a separate paired draft for this performance mode.
    other_curve: Option<[Vec<FanGraphPoint>; 2]>,
    hover: Option<FanHit>,
    pressed: Option<FanHit>,
    graph_focused: bool,
    last_click: Option<(Instant, DipPoint)>,
    graph_drag: Option<GraphDrag>,
    undo_stack: Vec<FanCurveUndoEntry>,
    redo_stack: Vec<FanCurveUndoEntry>,
    reset_tip: TooltipMotionState,
    scroll_y: f32,
    motion: MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl Default for FanCurveView {
    fn default() -> Self {
        Self::new()
    }
}

impl FanCurveView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::fans::WINDOW);

        let default_pts = create_default_software_cooling_points(None, None);
        let mut cpu_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6800,
        );
        cpu_canvas.restrict_below_factory = false;
        cpu_canvas.points = software_points_to_graph_points(&default_pts, false);
        let mut gpu_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6400,
        );
        gpu_canvas.restrict_below_factory = false;
        gpu_canvas.points = software_points_to_graph_points(&default_pts, true);

        let mut cpu_boost_slider = SettingSliderRow::new("", 0.0, 100.0, 50.0);
        cpu_boost_slider.unit = "%".to_string();
        cpu_boost_slider.drag_snap_step = 1.0;
        cpu_boost_slider.automation_id = "Fans.CpuBoost".to_string();

        let mut gpu_boost_slider = SettingSliderRow::new("", 0.0, 100.0, 50.0);
        gpu_boost_slider.unit = "%".to_string();
        gpu_boost_slider.drag_snap_step = 1.0;
        gpu_boost_slider.automation_id = "Fans.GpuBoost".to_string();

        let mut hysteresis_slider = SettingSliderRow::new("", 0.0, 5.0, 3.0);
        hysteresis_slider.unit = "°C".to_string();
        hysteresis_slider.drag_snap_step = 1.0;
        hysteresis_slider.automation_id = "Fans.HysteresisSlider".to_string();

        let mut response_slider = SettingSliderRow::new("", 0.0, 2.0, 1.0);
        response_slider.drag_snap_step = 1.0;
        response_slider.automation_id = "Fans.FanResponseSlider".to_string();

        let profile_dropdown = SettingDropdownRow {
            title: String::new(),
            state_text: String::new(),
            is_overridden: false,
            items: Vec::new(),
            selected_index: power_mode_to_index(PowerMode::Balanced),
            min_dropdown_width: 180.0,
            popup_open: false,
            can_reset: false,
            state: Default::default(),
            automation_id: "Fans.ProfileRow".to_string(),
        };

        let mut view = Self {
            title_bar,
            selected_mode: PowerMode::Balanced,
            profile_dropdown,
            fan_mode: FanControlMode::Auto,
            fan_method: FanControlMethod::Software,
            supports_native_ec: true,
            supports_software_curve: true,
            supports_coolboost: false,
            coolboost_enabled: false,
            settings_expanded: false,
            embedded: false,
            unsaved_custom_draft: false,
            method_switch_width: 148.0,
            slots: Default::default(),
            sensor_tab: FanSensorTab::Cpu,
            cpu_canvas,
            gpu_canvas,
            cpu_boost_slider,
            gpu_boost_slider,
            hysteresis_slider,
            response_slider,
            error_text: None,
            factory_table: None,
            firmware_draft: None,
            firmware_reset_pending: false,
            factory_tables_by_mode: [None, None, None, None, None],
            factory_capabilities: None,
            rom_curve: None,
            rom_curves_by_mode: [None, None, None, None, None],
            default_curve_hydrated: false,
            other_curve: None,
            hover: None,
            pressed: None,
            graph_focused: false,
            last_click: None,
            graph_drag: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            reset_tip: TooltipMotionState::new(NODE_CURVE_RESET_TIP),
            scroll_y: 0.0,
            motion: MotionEngine::default(),
            pending_actions: Vec::new(),
        };
        view.sync_locale(&HwViewContext::default());
        view
    }

    /// Applies verified fan capability flags. Unknown or missing capabilities hide
    /// curve editors instead of inventing Software/Firmware support.
    ///
    /// Mapping:
    /// - `supports_native_ec` = `firmware_table_supported`
    /// - `supports_software_curve` = `absolute_rpm_supported` and at least one of
    ///   hybrid absolute, native-table software, or firmware table
    /// - slider-only editor when both curve flags are false
    /// - `supports_coolboost` is independent (`IsCoolBoostSupported` / APGE 0x0007)
    pub fn apply_hardware_capabilities(
        &mut self,
        caps: Option<&FanHardwareCapabilities>,
        supports_coolboost: bool,
    ) {
        self.supports_native_ec = caps.is_some_and(|c| c.firmware_table_supported);
        self.supports_software_curve = caps.is_some_and(|c| {
            c.absolute_rpm_supported
                && (c.hybrid_absolute_software_supported
                    || c.native_table_software_supported
                    || c.firmware_table_supported)
        });
        self.supports_coolboost = supports_coolboost;
        if self.inline_coolboost() {
            self.settings_expanded = false;
        }
        if !self.supports_native_ec && self.fan_method == FanControlMethod::NativeEc {
            self.fan_method = FanControlMethod::Software;
        }
        if !self.supports_software_curve
            && self.supports_native_ec
            && self.fan_method == FanControlMethod::Software
        {
            self.fan_method = FanControlMethod::NativeEc;
        }
        if self.supports_software_curve || self.supports_native_ec {
            self.select_fan_method_silent(self.fan_method);
        }
    }

    pub fn set_coolboost_enabled(&mut self, enabled: bool) {
        let prev = self.coolboost_enabled;
        if prev != enabled {
            self.coolboost_enabled = enabled;
            if self.supports_coolboost {
                self.motion.trigger_switch_progress(
                    NODE_FAN_COOLBOOST_SW,
                    prev,
                    enabled,
                    Instant::now(),
                );
            }
        }
    }

    // On layouts without a custom ceiling the last row is an editable target.
    fn sync_editable_limits(&mut self) {
        let ceilings = self.firmware_draft.as_ref().filter(|table| {
            self.fan_method == FanControlMethod::NativeEc
                && table.layout.terminal_permissions.is_terminal_custom_ceiling
        });
        for (gpu, canvas) in [(false, &mut self.cpu_canvas), (true, &mut self.gpu_canvas)] {
            canvas.max_editable_y = Some(ceilings.map_or(canvas.max_rpm, |t| t.max_rpm(gpu)));
        }
    }

    fn select_fan_method_silent(&mut self, method: FanControlMethod) {
        let supported = match method {
            FanControlMethod::Software => self.supports_software_curve,
            FanControlMethod::NativeEc => self.supports_native_ec,
        };
        if !supported {
            return;
        }
        self.fan_method = method;
        let canvas_mode = match method {
            FanControlMethod::Software => FanCurveMode::Software {
                use_rpm: true,
                linear: self.rom_curve.is_none(),
            },
            FanControlMethod::NativeEc => FanCurveMode::Firmware,
        };
        let restrict = method == FanControlMethod::Software
            && (self
                .factory_table
                .as_ref()
                .is_some_and(|t| t.layout.uses_factory_boost())
                || self.rom_curve.is_some());
        self.sync_editable_limits();
        for canvas in [&mut self.cpu_canvas, &mut self.gpu_canvas] {
            canvas.mode = canvas_mode;
            canvas.restrict_below_factory = restrict;
            canvas.end_drag();
            canvas.selected_stage = None;
            canvas.hover_stage = None;
            canvas.active_stage = None;
        }
        self.graph_drag = None;
        self.last_click = None;
    }

    /// Updates reduced-motion preference; when enabled, all reveal/popup tracks snap
    /// immediately with zero active timers.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion
            .set_animations_allowed(animations_allowed_for(reduced));
    }

    /// Hydrates read-only dashed factory reference curves (and optional max RPM ceilings)
    /// from the coordinator (`app_host.rs`).
    pub fn set_factory_points(
        &mut self,
        cpu_points: Vec<FanGraphPoint>,
        gpu_points: Vec<FanGraphPoint>,
        max_cpu_rpm: Option<i32>,
        max_gpu_rpm: Option<i32>,
    ) {
        self.cpu_canvas.factory_points = cpu_points;
        self.gpu_canvas.factory_points = gpu_points;
        if let Some(max_cpu) = max_cpu_rpm.filter(|&m| m > 0) {
            self.cpu_canvas.max_rpm = max_cpu;
        }
        if let Some(max_gpu) = max_gpu_rpm.filter(|&m| m > 0) {
            self.gpu_canvas.max_rpm = max_gpu;
        }
        self.sync_editable_limits();
    }

    /// Hydrates factory reference curves and reset defaults from a verified `FactoryFanTable`.
    pub fn set_factory_table(
        &mut self,
        table: Option<&FactoryFanTable>,
        capabilities: Option<&FanHardwareCapabilities>,
    ) {
        self.factory_table = table.cloned();
        self.factory_capabilities = capabilities.cloned();
        if let Some(t) = table {
            let effective_caps = capabilities.map(|c| c.for_factory_table(t));
            let max_cpu = effective_caps
                .as_ref()
                .map(|c| c.selectable_max_rpm(false))
                .filter(|&m| m > 0)
                .unwrap_or_else(|| t.max_cpu_rpm().max(1000));
            let max_gpu = effective_caps
                .as_ref()
                .map(|c| c.selectable_max_rpm(true))
                .filter(|&m| m > 0)
                .unwrap_or_else(|| t.max_gpu_rpm().max(1000));
            let cpu_ref = factory_points_from_table(t, false);
            let gpu_ref = factory_points_from_table(t, true);
            self.set_factory_points(cpu_ref, gpu_ref, Some(max_cpu), Some(max_gpu));
            self.cpu_canvas.lead_in_factory_rpm = Some(t.factory_target_rpm(0, false));
            self.gpu_canvas.lead_in_factory_rpm = Some(t.factory_target_rpm(0, true));
            self.cpu_canvas.discrete_headroom = None;
            self.gpu_canvas.discrete_headroom = None;
            let restrict =
                self.fan_method == FanControlMethod::Software && t.layout.uses_factory_boost();
            self.cpu_canvas.restrict_below_factory = restrict;
            self.gpu_canvas.restrict_below_factory = restrict;
            // Replace the initial placeholder 0 RPM software curve once a verified factory
            // table arrives, without overwriting any user-authored 0 RPM curve later.
            let is_placeholder_zero = self.fan_method == FanControlMethod::Software
                && !self.default_curve_hydrated
                && self.cpu_canvas.points.iter().all(|p| p.value == 0)
                && self.gpu_canvas.points.iter().all(|p| p.value == 0);
            if is_placeholder_zero {
                let defaults = create_default_software_cooling_points(Some(t), capabilities);
                if defaults
                    .iter()
                    .any(|p| p.cpu_target_rpm.unwrap_or(0) > 0 || p.gpu_target_rpm.unwrap_or(0) > 0)
                {
                    self.cpu_canvas.points = software_points_to_graph_points(&defaults, false);
                    self.gpu_canvas.points = software_points_to_graph_points(&defaults, true);
                    self.default_curve_hydrated = true;
                }
            }
        } else if self.rom_curve.is_none() {
            self.cpu_canvas.factory_points.clear();
            self.gpu_canvas.factory_points.clear();
            self.cpu_canvas.lead_in_factory_rpm = None;
            self.gpu_canvas.lead_in_factory_rpm = None;
            self.cpu_canvas.discrete_headroom = None;
            self.gpu_canvas.discrete_headroom = None;
            self.cpu_canvas.restrict_below_factory = false;
            self.gpu_canvas.restrict_below_factory = false;
        }
    }

    /// Hydrates factory reference tables across all 5 power modes so the dashed
    /// factory overlay on the main graph renders the active mode's exact curve.
    pub fn set_factory_tables_by_mode(
        &mut self,
        tables: [Option<FactoryFanTable>; 5],
        capabilities: Option<&FanHardwareCapabilities>,
    ) {
        let active_idx = power_mode_to_index(self.selected_mode);
        let active_table = tables.get(active_idx).and_then(|t| t.clone());
        self.factory_tables_by_mode = tables;
        self.set_factory_table(active_table.as_ref(), capabilities);
    }

    /// Hydrates Compal ROM-only reference curve + 10%-headroom discrete quantization
    /// (`PHN16-72` & `PT314-51s`). Points cannot be dragged below the ROM curve and
    /// strictly snap to achievable 10% headroom increments.
    pub fn set_rom_curve(&mut self, rom: Option<&CompalFanCurve>) {
        self.rom_curve = rom.cloned();
        if self.factory_table.is_some() {
            return;
        }
        if let Some(rom) = rom {
            self.supports_software_curve = true;
            self.supports_native_ec = false;
            self.fan_method = FanControlMethod::Software;
            let max_cpu = rom.max_rpm(false).max(1000);
            let max_gpu = rom.max_rpm(true).max(1000);
            self.set_factory_points(
                rom_factory_points(rom, false),
                rom_factory_points(rom, true),
                Some(max_cpu),
                Some(max_gpu),
            );
            self.cpu_canvas.lead_in_factory_rpm = Some(0);
            self.gpu_canvas.lead_in_factory_rpm = Some(0);
            self.cpu_canvas.discrete_headroom = Some(discrete_headroom_from_rom(rom, false));
            self.gpu_canvas.discrete_headroom = Some(discrete_headroom_from_rom(rom, true));
            self.cpu_canvas.restrict_below_factory = true;
            self.gpu_canvas.restrict_below_factory = true;
            self.select_fan_method_silent(FanControlMethod::Software);
            let is_placeholder_zero = !self.default_curve_hydrated
                && self.cpu_canvas.points.iter().all(|p| p.value == 0)
                && self.gpu_canvas.points.iter().all(|p| p.value == 0);
            if is_placeholder_zero {
                self.cpu_canvas.points = rom_default_graph_points(rom, false);
                self.gpu_canvas.points = rom_default_graph_points(rom, true);
                self.default_curve_hydrated = true;
            }
        } else {
            self.cpu_canvas.factory_points.clear();
            self.gpu_canvas.factory_points.clear();
            self.cpu_canvas.lead_in_factory_rpm = None;
            self.gpu_canvas.lead_in_factory_rpm = None;
            self.cpu_canvas.discrete_headroom = None;
            self.gpu_canvas.discrete_headroom = None;
            self.cpu_canvas.restrict_below_factory = false;
            self.gpu_canvas.restrict_below_factory = false;
        }
    }

    /// Hydrates Compal ROM reference curves across all 5 power modes.
    pub fn set_rom_curves_by_mode(&mut self, curves: [Option<CompalFanCurve>; 5]) {
        let active_idx = power_mode_to_index(self.selected_mode);
        let active_rom = curves.get(active_idx).and_then(|c| c.clone());
        self.rom_curves_by_mode = curves;
        self.set_rom_curve(active_rom.as_ref());
    }

    fn software_points(
        &self,
        fan: &preysense_config::schema::ModeFanProfile,
    ) -> [Vec<FanGraphPoint>; 2] {
        let mut graphs = self.software_rows(fan);
        if fan.software_curve.is_some()
            && let Some(value) = fan.software_curve_anchors.as_ref()
            && let Ok((gpu, temps)) = serde_json::from_value::<(bool, Vec<i32>)>(value.clone())
        {
            let graph = &mut graphs[usize::from(gpu)];
            if !temps.is_empty() && temps.len() < graph.len()
                && temps.windows(2).all(|w| w[0] < w[1])
                && temps.iter().all(|t| graph.binary_search_by_key(t, |p| p.temperature_c).is_ok())
            {
                graph.retain(|p| temps.binary_search(&p.temperature_c).is_ok());
                for (i, p) in graph.iter_mut().enumerate() {
                    p.stage = i as i32;
                }
            }
        }
        graphs
    }

    fn software_rows(
        &self,
        fan: &preysense_config::schema::ModeFanProfile,
    ) -> [Vec<FanGraphPoint>; 2] {
        if let Some(table) = fan.software_curve.as_ref()
            && let Ok(points) = preysense_config::schema::unpack_software_curve(table)
            && !points.is_empty()
        {
            if let Some(rom) = self.rom_curve.as_ref()
                && self.factory_table.is_none()
            {
                return [false, true].map(|gpu| {
                    points
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let temp = i32::from(if gpu { p.gpu_temp_c } else { p.cpu_temp_c });
                            let boost = match if gpu {
                                p.gpu_target_rpm
                            } else {
                                p.cpu_target_rpm
                            } {
                                Some(rpm) => {
                                    rom.estimate_boost_percent_at_temp(temp, i32::from(rpm), gpu)
                                }
                                None => {
                                    let raw = if gpu {
                                        p.gpu_cooling_percent.unwrap_or(p.cooling_percent)
                                    } else {
                                        p.cooling_percent
                                    };
                                    (i32::from(raw).clamp(0, 100) / 10) * 10
                                }
                            };
                            let rpm = rom.estimate_target_rpm_at_temp(temp, boost, gpu);
                            FanGraphPoint::software(i as i32, temp, rpm)
                        })
                        .collect()
                });
            }
            if points
                .iter()
                .all(|p| p.cpu_target_rpm.is_some() && p.gpu_target_rpm.is_some())
            {
                return [false, true].map(|gpu| {
                    let mut graph: Vec<_> = points
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let (temp, rpm) = if gpu {
                                (p.gpu_temp_c, p.gpu_target_rpm)
                            } else {
                                (p.cpu_temp_c, p.cpu_target_rpm)
                            };
                            FanGraphPoint::software(
                                i as i32,
                                i32::from(temp),
                                i32::from(rpm.unwrap()),
                            )
                        })
                        .collect();
                    if let Some(table) = self.factory_table.as_ref()
                        && !table.layout.uses_factory_boost()
                        && fan.software_curve_anchors.is_none()
                    {
                        let stages = table.get_editable_control_temperatures(gpu).len();
                        let paired = table.get_editable_control_temperatures(!gpu).len();
                        if graph.len() == paired && stages < paired && stages >= 2 {
                            let last = graph[stages - 1];
                            if graph[stages..].iter().enumerate().all(|(i, p)| {
                                p.temperature_c == last.temperature_c + i as i32 + 1
                                    && p.value == last.value
                            }) {
                                graph.truncate(stages);
                            }
                        }
                    }
                    graph
                });
            }
            if let Some(factory) = self.factory_table.as_ref() {
                return [false, true].map(|gpu| {
                    points
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let temp = i32::from(if gpu { p.gpu_temp_c } else { p.cpu_temp_c });
                            let demand = i32::from(if gpu {
                                p.gpu_cooling_percent.unwrap_or(p.cooling_percent)
                            } else {
                                p.cooling_percent
                            });
                            let rpm = factory.estimate_target_rpm_at_temp(temp, demand, gpu);
                            FanGraphPoint::software(i as i32, temp, rpm)
                        })
                        .collect()
                });
            }
        }
        if let Some(rom) = self.rom_curve.as_ref()
            && self.factory_table.is_none()
        {
            return [
                rom_default_graph_points(rom, false),
                rom_default_graph_points(rom, true),
            ];
        }
        let defaults = create_default_software_cooling_points(
            self.factory_table.as_ref(),
            self.factory_capabilities.as_ref(),
        );
        [false, true].map(|gpu| software_points_to_graph_points(&defaults, gpu))
    }

    fn firmware_points(&self) -> [Vec<FanGraphPoint>; 2] {
        [false, true].map(|gpu| {
            let mut points = match &self.firmware_draft {
                Some(table) => factory_points_from_table(table, gpu),
                None if gpu => self.gpu_canvas.factory_points.clone(),
                None => self.cpu_canvas.factory_points.clone(),
            };
            if let Some(first) = points.first_mut().filter(|p| p.stage == 0) {
                *first = FanGraphPoint::firmware_lead_in(first.value);
            }
            points
        })
    }

    /// Replace both drafts so no edit can leak across performance modes.
    pub(crate) fn load_profile_points(&mut self, fan: &preysense_config::schema::ModeFanProfile) {
        self.other_curve = None;
        self.clear_curve_history();
        self.firmware_reset_pending = false;
        self.firmware_draft = self.firmware_table(fan.native_stages.as_ref());
        if !self.curve_editor_supported() {
            return;
        }
        let mut software = self
            .supports_software_curve
            .then(|| self.software_points(fan));
        let mut firmware = self.supports_native_ec.then(|| self.firmware_points());
        let active = match self.fan_method {
            FanControlMethod::Software => software.take(),
            FanControlMethod::NativeEc => firmware.take(),
        };
        if let Some(points) = active {
            [self.cpu_canvas.points, self.gpu_canvas.points] = points;
            self.other_curve = software.or(firmware);
            self.default_curve_hydrated = self.factory_table.is_some() || self.rom_curve.is_some();
            self.select_fan_method_silent(self.fan_method);
        }
    }

    pub fn reset_to_factory_defaults(&mut self) {
        self.load_profile_points(&Default::default());
        if !self.curve_editor_supported() {
            self.cpu_boost_slider.set_value_from_code(0.0);
            self.gpu_boost_slider.set_value_from_code(0.0);
            return;
        }
        self.hysteresis_slider
            .set_value_from_code(f64::from(CoreFanCurveProfile::DEFAULT_HYSTERESIS_CELSIUS));
        self.response_slider.set_value_from_code(1.0);
    }

    pub fn response_label(&self, ctx: &HwViewContext) -> &'static str {
        Self::response_label_for(self.response_slider.draft_value.round() as i32, ctx)
    }

    fn response_label_for(index: i32, ctx: &HwViewContext) -> &'static str {
        match index {
            0 => ctx.tr(StringKey::Fan_Response_Fast),
            2 => ctx.tr(StringKey::Fan_Response_Smooth),
            _ => ctx.tr(StringKey::Balanced),
        }
    }

    pub fn active_canvas(&self) -> &FanCurveCanvas {
        match self.sensor_tab {
            FanSensorTab::Cpu => &self.cpu_canvas,
            FanSensorTab::Gpu => &self.gpu_canvas,
        }
    }

    pub fn active_canvas_mut(&mut self) -> &mut FanCurveCanvas {
        match self.sensor_tab {
            FanSensorTab::Cpu => &mut self.cpu_canvas,
            FanSensorTab::Gpu => &mut self.gpu_canvas,
        }
    }

    pub fn select_fan_mode(&mut self, mode: FanControlMode) {
        self.fan_mode = mode;
        self.unsaved_custom_draft = mode == FanControlMode::Custom;
        self.pending_actions.push(HwViewAction::SelectFanMode(mode));
    }

    pub fn select_fan_method(&mut self, method: FanControlMethod) {
        let supported = match method {
            FanControlMethod::Software => self.supports_software_curve,
            FanControlMethod::NativeEc => self.supports_native_ec,
        };
        if !supported || self.fan_method == method {
            return;
        }
        let [cpu, gpu] = self.other_curve.take().unwrap_or_else(|| match method {
            FanControlMethod::Software => self.software_points(&Default::default()),
            FanControlMethod::NativeEc => self.firmware_points(),
        });
        self.other_curve = Some([
            std::mem::replace(&mut self.cpu_canvas.points, cpu),
            std::mem::replace(&mut self.gpu_canvas.points, gpu),
        ]);
        self.clear_curve_history();
        self.select_fan_method_silent(method);
        self.pending_actions
            .push(HwViewAction::SelectFanMethod(method));
    }

    pub fn select_profile_index(&mut self, index: usize) {
        let mode = power_mode_from_index(index);
        self.selected_mode = mode;
        self.profile_dropdown.selected_index = power_mode_to_index(mode);
        self.pending_actions
            .push(HwViewAction::SelectPerformanceMode(mode));
    }

    pub fn open_advanced_stage_editor(&mut self) {
        if !self.show_advanced_editor() {
            return;
        }
        self.pending_actions
            .push(HwViewAction::OpenNativeEcStageEditor);
    }

    fn capture_curve_undo(&self) -> FanCurveUndoEntry {
        let active = self.active_canvas();
        FanCurveUndoEntry {
            sensor_tab: self.sensor_tab,
            points: active.points.clone(),
            selected_stage: active.selected_stage,
            unsaved_custom_draft: self.unsaved_custom_draft,
            reset: None,
        }
    }

    fn clear_curve_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    fn push_curve_undo(&mut self, entry: FanCurveUndoEntry) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_CURVE_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(entry);
    }

    // Exchange snapshots in place so a two-fan reset is one reversible edit.
    fn swap_curve_edit(&mut self, entry: &mut FanCurveUndoEntry) {
        self.sensor_tab = entry.sensor_tab;
        std::mem::swap(
            &mut self.unsaved_custom_draft,
            &mut entry.unsaved_custom_draft,
        );
        if let Some(reset) = &mut entry.reset {
            let other = match self.sensor_tab {
                FanSensorTab::Cpu => &mut self.gpu_canvas,
                FanSensorTab::Gpu => &mut self.cpu_canvas,
            };
            std::mem::swap(&mut other.points, &mut reset.other_points);
            if self.fan_method == FanControlMethod::NativeEc {
                std::mem::swap(&mut self.firmware_draft, &mut reset.firmware_draft);
                std::mem::swap(
                    &mut self.firmware_reset_pending,
                    &mut reset.firmware_reset_pending,
                );
            }
            self.sync_editable_limits();
        }
        let active = self.active_canvas_mut();
        active.end_drag();
        std::mem::swap(&mut active.points, &mut entry.points);
        std::mem::swap(&mut active.selected_stage, &mut entry.selected_stage);
        active.hover_stage = None;
        self.graph_drag = None;
        self.last_click = None;
    }

    pub fn undo_last_curve_edit(&mut self) -> bool {
        let Some(mut entry) = self.undo_stack.pop() else {
            return false;
        };
        self.swap_curve_edit(&mut entry);
        self.redo_stack.push(entry);
        true
    }

    fn redo_curve_edit(&mut self) -> bool {
        let Some(mut entry) = self.redo_stack.pop() else {
            return false;
        };
        self.swap_curve_edit(&mut entry);
        self.undo_stack.push(entry);
        true
    }

    pub(super) fn curve_has_focus(&self) -> bool {
        self.graph_focused
            && self.graph_editable()
            && !self.settings_expanded
            && !self.profile_dropdown.popup_open
    }

    fn curve_shortcut(&mut self, vk: u16, ctrl: bool, shift: bool, ctx: &HwViewContext) -> bool {
        if !ctx.can_write_hardware || !self.curve_has_focus() {
            return false;
        }
        let software = self.fan_method == FanControlMethod::Software;
        if self.pressed == Some(FanHit::Graph)
            && (vk == 0x1b || vk == 0x08 || (ctrl && vk == 0x5a && !shift))
        {
            self.cancel_press();
            self.last_click = None;
            return true;
        }
        if self.pressed.is_some() {
            return false;
        }
        match (ctrl, shift, vk) {
            (true, false, 0x5a) => self.undo_last_curve_edit(),
            (true, true, 0x5a) | (true, false, 0x59) => self.redo_curve_edit(),
            (false, false, 0x08) if !software => self.undo_last_curve_edit(),
            (false, false, 0x08 | 0x2e) => self
                .active_canvas()
                .selected_stage
                .is_some_and(|stage| self.remove_point(stage)),
            (false, false, 0x1b) => self.active_canvas_mut().selected_stage.take().is_some(),
            (false, false, 0x25 | 0x27) => {
                self.active_canvas_mut().navigate_point(vk == 0x27)
            }
            (false, true, 0x25 | 0x27) => {
                let before = self.capture_curve_undo();
                if !self.active_canvas_mut().nudge_selected_temp(vk == 0x27) {
                    return false;
                }
                if before.points != self.active_canvas().points {
                    self.push_curve_undo(before);
                    self.unsaved_custom_draft = true;
                }
                true
            }
            (false, false, 0x24 | 0x23) => {
                self.active_canvas_mut().select_edge_point(vk == 0x23)
            }
            (false, false, 0x26 | 0x28) => {
                let before = self.capture_curve_undo();
                if !self.active_canvas_mut().nudge_selected(vk == 0x26) {
                    return false;
                }
                if before.points != self.active_canvas().points {
                    self.push_curve_undo(before);
                    self.unsaved_custom_draft = true;
                }
                true
            }
            (false, false, 0x2d) => {
                if software {
                    self.insert_midpoint_software_point()
                } else {
                    self.insert_midpoint_firmware_point()
                }
            }
            _ => false,
        }
    }

    fn insert_midpoint_software_point(&mut self) -> bool {
        let Some((temp, value)) = self.midpoint_insert_candidate(false) else {
            return false;
        };
        if !self.add_software_point(temp, value) {
            return false;
        }
        if let Some(pt) = self
            .active_canvas()
            .points
            .iter()
            .find(|p| p.temperature_c == temp)
        {
            let stage = pt.stage;
            self.active_canvas_mut().selected_stage = Some(stage);
        }
        true
    }

    fn insert_midpoint_firmware_point(&mut self) -> bool {
        if !self.can_add_firmware_point() {
            return false;
        }
        let Some((temp, value)) = self.midpoint_insert_candidate(true) else {
            return false;
        };
        let undo = self.capture_curve_undo();
        if !self.active_canvas_mut().add_firmware_point(temp, value) {
            return false;
        }
        self.push_curve_undo(undo);
        self.unsaved_custom_draft = true;
        true
    }

    fn midpoint_insert_candidate(&self, firmware: bool) -> Option<(i32, i32)> {
        let canvas = self.active_canvas();
        let temp_points: Vec<FanGraphPoint> = canvas
            .points
            .iter()
            .copied()
            .filter(|p| canvas.is_plottable(p) && (!firmware || !p.is_lead_in))
            .collect();
        let min_allowed = i32::from(firmware);
        let preferred = if temp_points.len() < 2 {
            60
        } else {
            let sel = canvas.selected_stage;
            let idx = temp_points.iter().position(|p| Some(p.stage) == sel);
            let pair = match idx {
                Some(i) if i + 1 < temp_points.len() => (temp_points[i], temp_points[i + 1]),
                _ => (temp_points[0], temp_points[1]),
            };
            (pair.0.temperature_c + pair.1.temperature_c) / 2
        };
        let occupied = |t: i32| {
            temp_points.iter().any(|p| p.temperature_c == t)
        };
        let target_temp = if !occupied(preferred) && (min_allowed..=100).contains(&preferred) {
            Some(preferred)
        } else {
            // Find any open integer gap between consecutive points (matching NativeFanStageGraph Insert).
            temp_points
                .windows(2)
                .find_map(|w| {
                    let mid = (w[0].temperature_c + w[1].temperature_c) / 2;
                    (w[1].temperature_c - w[0].temperature_c >= 2 && !occupied(mid)).then_some(mid)
                })
                .or_else(|| {
                    (min_allowed..=100).find(|&t| !occupied(t))
                })
        }?;
        let (_, value) = canvas.insertion_point(target_temp, false);
        Some((target_temp, value))
    }

    pub fn add_software_point(&mut self, temp_c: i32, rpm: i32) -> bool {
        let undo = self.capture_curve_undo();
        let added = self
            .active_canvas_mut()
            .add_software_point(temp_c, rpm.max(0));
        if added {
            self.push_curve_undo(undo);
            self.unsaved_custom_draft = true;
        }
        added
    }

    pub fn remove_point(&mut self, stage: i32) -> bool {
        if self.fan_method == FanControlMethod::NativeEc {
            if !self.can_edit_firmware_structure() {
                return false;
            }
            let max_stage = self
                .firmware_draft
                .as_ref()
                .map_or(11, |t| t.layout.writable_record_count);
            if stage < 1 || stage as usize >= max_stage {
                return false;
            }
        }
        let undo = self.capture_curve_undo();
        let active = self.active_canvas_mut();
        if !active.remove_point(stage) {
            return false;
        }
        active.selected_stage = None;
        active.hover_stage = None;
        for (index, point) in active.points.iter_mut().enumerate() {
            point.stage = index as i32;
        }
        self.push_curve_undo(undo);
        self.unsaved_custom_draft = true;
        true
    }

    fn can_reset_curves(&self, ctx: &HwViewContext) -> bool {
        self.embedded
            && ctx.can_write_hardware
            && self.graph_editable()
            && match self.fan_method {
                FanControlMethod::Software => {
                    self.factory_table.is_some() || self.rom_curve.is_some()
                }
                FanControlMethod::NativeEc => self.firmware_draft.is_some(),
            }
    }

    // This is a paired graph edit. Keep the other method, response settings and
    // tuning overrides intact, and let the shared Save button commit the draft.
    fn reset_curve_draft(&mut self) {
        self.graph_focused = true;
        let mut undo = self.capture_curve_undo();
        let previous_firmware = match self.fan_method {
            FanControlMethod::Software => None,
            FanControlMethod::NativeEc => {
                let Some(factory) = self.firmware_table(None) else {
                    return;
                };
                self.firmware_draft.replace(factory)
            }
        };
        let [cpu, gpu] = match self.fan_method {
            FanControlMethod::Software => self.software_points(&Default::default()),
            FanControlMethod::NativeEc => self.firmware_points(),
        };
        if cpu == self.cpu_canvas.points
            && gpu == self.gpu_canvas.points
            && (previous_firmware.is_none() || previous_firmware == self.firmware_draft)
        {
            return;
        }
        undo.reset = Some(Box::new(CurveResetUndo {
            other_points: match self.sensor_tab {
                FanSensorTab::Cpu => std::mem::take(&mut self.gpu_canvas.points),
                FanSensorTab::Gpu => std::mem::take(&mut self.cpu_canvas.points),
            },
            firmware_draft: previous_firmware,
            firmware_reset_pending: self.firmware_reset_pending,
        }));
        self.push_curve_undo(undo);
        self.firmware_reset_pending |= self.fan_method == FanControlMethod::NativeEc;
        self.cpu_canvas.points = cpu;
        self.gpu_canvas.points = gpu;
        self.select_fan_method_silent(self.fan_method);
        self.unsaved_custom_draft = true;
    }

    pub fn click_reset(&mut self) {
        self.unsaved_custom_draft = false;
        self.clear_curve_history();
        self.reset_to_factory_defaults();
        self.pending_actions
            .push(HwViewAction::ResetFanProfile(self.selected_mode));
    }

    pub fn click_save(&mut self) {
        self.queue_save();
    }

    pub(super) fn queue_save(&mut self) -> bool {
        let native_stages = if self.fan_mode == FanControlMode::Custom {
            let Ok(stages) = self.checked_firmware_draft() else {
                return false;
            };
            stages
        } else {
            None
        };
        self.unsaved_custom_draft = false;
        self.clear_curve_history();
        let curves = self.supports_software_curve || self.supports_native_ec;
        let collect = |canvas: &FanCurveCanvas| {
            canvas.points.iter()
                .filter(|p| curves && if self.fan_method == FanControlMethod::Software {
                    (0..=126).contains(&p.temperature_c)
                } else {
                    canvas.is_plottable(p)
                })
                .map(|p| (p.temperature_c, p.value.max(0)))
                .collect()
        };
        let cpu_curve = collect(&self.cpu_canvas);
        let gpu_curve = collect(&self.gpu_canvas);
        self.pending_actions.push(HwViewAction::SaveFanProfile {
            mode: self.selected_mode,
            fan_mode: self.fan_mode,
            method: self.fan_method,
            cpu_boost_pct: self.cpu_boost_slider.draft_value.round() as u8,
            gpu_boost_pct: self.gpu_boost_slider.draft_value.round() as u8,
            cpu_curve,
            gpu_curve,
            native_stages,
            hysteresis_c: self.hysteresis_slider.draft_value.round() as u8,
            response_level: self.response_slider.draft_value.round() as u8,
        });
        true
    }

    fn footer_surface(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Fans.ResetButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Fans.SaveButton".to_string();
        let mut buttons = vec![reset, save];
        for (i, button) in buttons.iter_mut().enumerate() {
            let disabled = !ctx.can_write_hardware;
            button.state.disabled = disabled;
            button.state.hovered = !disabled && self.hover == Some(FanHit::Footer(i));
            button.state.pressed = !disabled && self.pressed == Some(FanHit::Footer(i));
        }
        WindowFooterSurface { buttons }
    }

    const TOP_CARD_HEIGHT: f32 = 2.0 * SpacingTokens::CARD_PADDING + 42.0 + 38.0;
    const GEAR_GAP: f32 = 10.0;
    const INLINE_COOLBOOST_GAP: f32 = 10.0;
    const INLINE_COOLBOOST_HEIGHT: f32 = 28.0;
    const MUTED_EDITOR_OPACITY: f32 = 0.48;

    fn reveal_for(&self, node_id: u64, expanded: bool, animated: bool) -> f32 {
        if animated {
            self.motion.reveal_progress(node_id, expanded)
        } else if expanded {
            1.0
        } else {
            0.0
        }
    }

    fn show_custom_method_row(&self) -> bool {
        self.supports_native_ec
    }

    fn show_software_settings(&self) -> bool {
        self.supports_software_curve && self.fan_method == FanControlMethod::Software
    }

    fn inline_coolboost(&self) -> bool {
        false
    }

    fn show_fan_settings_card(&self) -> bool {
        !self.embedded
            && (self.show_custom_method_row()
                || self.show_software_settings()
                || self.supports_coolboost)
    }

    pub(super) fn curve_editor_supported(&self) -> bool {
        self.supports_software_curve || self.supports_native_ec
    }

    fn editor_interactive(&self) -> bool {
        self.fan_mode == FanControlMode::Custom
    }

    fn body_top(&self) -> f32 {
        if self.embedded { 0.0 } else { Self::BODY_TOP }
    }

    fn top_card_height(&self) -> f32 {
        if self.embedded {
            let coolboost = if self.inline_coolboost() {
                Self::INLINE_COOLBOOST_GAP + Self::INLINE_COOLBOOST_HEIGHT
            } else {
                0.0
            };
            SpacingTokens::CARD_PADDING + 22.0 + 8.0 + 38.0 + coolboost + SpacingTokens::CARD_PADDING
        } else {
            Self::TOP_CARD_HEIGHT
        }
    }

    fn graph_height(&self) -> f32 {
        if self.embedded { 372.0 } else { 340.0 }
    }

    const EDITOR_INNER_PAD: f32 = 14.0;
    const SELECTOR_CHART_GAP: f32 = 10.0;
    const SELECTOR_HEIGHT: f32 = SpacingTokens::COMPACT_SELECTION_HEIGHT;

    fn editor_height(&self) -> f32 {
        if !self.curve_editor_supported() && !self.editor_interactive() {
            return 0.0;
        }
        let rows = if self.curve_editor_supported() {
            let advanced = self.show_advanced_editor();
            Self::SELECTOR_HEIGHT + Self::SELECTOR_CHART_GAP + self.graph_height()
                + if advanced {
                    8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
                } else {
                    0.0
                }
        } else {
            22.0 + 30.0 + 8.0 + 22.0 + 30.0
        };
        let pad = if self.curve_editor_supported() {
            Self::EDITOR_INNER_PAD
        } else {
            SpacingTokens::CARD_PADDING
        };
        2.0 * pad + rows
    }

    pub(super) fn left_height(&self) -> f32 {
        let sliders = if self.curve_editor_supported() || !self.editor_interactive() {
            0.0
        } else {
            self.editor_height() - SpacingTokens::CARD_PADDING
        };
        self.top_card_height() + sliders
    }

    fn fan_settings_body_height(&self) -> f32 {
        if !self.show_fan_settings_card() {
            return 0.0;
        }
        let mut h = 8.0;
        if self.show_custom_method_row() {
            h += 44.0;
        }
        if self.show_software_settings() {
            // Hysteresis (58 DIP) + Fan Response header/track/ticks/labels (78 DIP)
            h += 58.0 + 78.0;
        }
        if self.supports_coolboost {
            h += 34.0;
        }
        h + SpacingTokens::CARD_PADDING
    }

    fn fan_settings_card_height_for(&self, animated: bool) -> f32 {
        if !self.show_fan_settings_card() {
            return 0.0;
        }
        let p = self.reveal_for(NODE_FAN_SETTINGS_REVEAL, self.settings_expanded, animated);
        50.0 + self.fan_settings_body_height() * p
    }

    fn fan_settings_card_height(&self) -> f32 {
        self.fan_settings_card_height_for(false)
    }

    /// Returns a standalone `Fans.Window` copy of this view for headless layout inspection.
    pub(crate) fn to_standalone(&self) -> Self {
        let mut copy = self.clone();
        copy.embedded = false;
        copy.slots.set(None);
        copy
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        let longest = [
            StringKey::Fan_Method_Software,
            StringKey::Fan_Method_NativeEc,
        ]
        .into_iter()
        .map(|key| ctx.tr(key).chars().count())
        .max()
        .unwrap_or(0);
        self.method_switch_width = (148.0 + longest.saturating_sub(8) as f32 * 10.0).min(216.0);
        self.profile_dropdown.selected_index = power_mode_to_index(self.selected_mode);
        self.profile_dropdown.title = ctx.tr(StringKey::Profile_Mode).to_string();
        self.profile_dropdown.items = PowerMode::ALL
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        self.cpu_boost_slider.title = ctx.tr(StringKey::CPU_Fan_Boost).to_string();
        self.gpu_boost_slider.title = ctx.tr(StringKey::GPU_Fan_Boost).to_string();
        self.hysteresis_slider.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
        self.response_slider.title = ctx.tr(StringKey::Fan_Response).to_string();
    }

    fn layout(&self, bounds: DipRect) -> FanLayout {
        self.layout_for(bounds, false)
    }

    #[cfg(test)]
    pub(super) fn graph_rect(&self, bounds: DipRect) -> DipRect {
        self.layout(bounds).graph
    }

    fn layout_for(&self, bounds: DipRect, animated: bool) -> FanLayout {
        use FanSlider::*;
        let slots = self.slots.get();
        let bounds = slots.map_or(bounds, |s| s.right);
        let viewport = self.viewport(bounds);
        let pad = SpacingTokens::CARD_PADDING;
        let top = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            self.top_card_height(),
        );
        let profile = if self.embedded {
            DipRect::ZERO
        } else {
            card_row(top, pad, 34.0)
        };
        let top = slots.map_or(top, |s| s.controls);
        let modes = if self.embedded {
            card_row(top, pad + 22.0 + 8.0, 38.0)
        } else {
            card_row(top, self.top_card_height() - pad - 38.0, 38.0)
        };
        let inline_coolboost_rect = if self.inline_coolboost() {
            card_row(
                top,
                modes.bottom() - top.y + Self::INLINE_COOLBOOST_GAP,
                Self::INLINE_COOLBOOST_HEIGHT,
            )
        } else {
            DipRect::ZERO
        };
        let mut y = top.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        let mut section = |visible: bool, height: f32| {
            if !visible || height <= 0.0 {
                return DipRect::ZERO;
            }
            let card = standard_content_rect(bounds, y, height);
            y = card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
            card
        };
        let editor = match slots {
            Some(_) if self.curve_editor_supported() => DipRect::new(
                bounds.x,
                viewport.rect.y - viewport.scroll.scroll_y,
                (bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.right).max(0.0),
                self.editor_height().min(viewport.rect.height).max(220.0),
            ),
            Some(_) => DipRect::new(
                top.x,
                if self.inline_coolboost() {
                    inline_coolboost_rect.bottom()
                } else {
                    modes.bottom()
                },
                top.width,
                self.editor_height(),
            ),
            None => section(true, self.editor_height()),
        };
        let embedded_gear_with_tabs =
            self.embedded && self.curve_editor_supported() && self.show_fan_settings_card();
        let gear = if embedded_gear_with_tabs {
            let gear_size = 28.0;
            DipRect::new(
                (top.right() - pad - gear_size).max(top.x + pad),
                top.y + pad - 3.0,
                gear_size,
                gear_size,
            )
        } else {
            DipRect::ZERO
        };
        let mut heading = card_row(top, pad, 22.0);
        if !gear.is_empty() {
            heading.width = (gear.x - 6.0 - heading.x).max(0.0);
        }
        let (sensors, reset_curves, graph) = if self.curve_editor_supported() {
            let inner_pad = Self::EDITOR_INNER_PAD;
            let inner_w = (editor.width - inner_pad * 2.0).max(0.0);
            let mut sensors = DipRect::new(
                editor.x + inner_pad,
                editor.y + inner_pad,
                inner_w,
                Self::SELECTOR_HEIGHT,
            );
            let reset = if self.embedded {
                let side = sensors.height;
                let reset = DipRect::new(sensors.right() - side, sensors.y, side, side);
                sensors.width = (inner_w - side - SpacingTokens::CONTROL_GAP).max(0.0);
                reset
            } else {
                DipRect::ZERO
            };
            let graph_y = sensors.bottom() + Self::SELECTOR_CHART_GAP;
            let mut graph = DipRect::new(
                editor.x + inner_pad,
                graph_y,
                inner_w,
                self.graph_height(),
            );
            if self.embedded {
                // Size the plot itself (excluding RPM and temperature label gutters),
                // clamped to the available editor height so the X-axis and bottom padding never clip.
                let advanced_reserve = if self.show_advanced_editor() {
                    8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
                } else {
                    0.0
                };
                let max_graph_h =
                    (editor.bottom() - inner_pad - graph.y - advanced_reserve).max(160.0);
                graph.height = self.graph_height().min(max_graph_h);
            }
            (sensors, reset, graph)
        } else {
            (DipRect::ZERO, DipRect::ZERO, DipRect::ZERO)
        };
        let advanced = if self.curve_editor_supported() {
            let inner_pad = Self::EDITOR_INNER_PAD;
            DipRect::new(
                editor.x + inner_pad,
                graph.bottom() + 8.0,
                (editor.width - inner_pad * 2.0).max(0.0),
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            )
        } else {
            DipRect::ZERO
        };
        let settings = section(
            self.show_fan_settings_card(),
            self.fan_settings_card_height_for(animated),
        );
        let settings_clip = slots.map_or(viewport.rect, |s| s.clip.union(viewport.rect));
        let settings = if let Some(s) = slots {
            if self.settings_expanded && self.show_fan_settings_card() {
                let width = s.controls.width.min(416.0);
                let height = 40.0 + self.fan_settings_body_height();
                let below = gear.bottom() + Self::GEAR_GAP;
                let above = gear.y - height - Self::GEAR_GAP;
                let y = if below + height <= settings_clip.bottom() {
                    below
                } else {
                    above
                };
                let x = gear.right() - width;
                DipRect::new(
                    x.clamp(
                        settings_clip.x + pad,
                        (settings_clip.right() - pad - width).max(settings_clip.x + pad),
                    ),
                    y.clamp(
                        settings_clip.y,
                        (settings_clip.bottom() - height).max(settings_clip.y),
                    ),
                    width,
                    height,
                )
            } else {
                DipRect::ZERO
            }
        } else {
            settings
        };
        let settings_header = DipRect::new(
            settings.x,
            settings.y,
            settings.width,
            if self.embedded { 40.0 } else { 50.0 },
        );
        let mut sy = settings_header.height + 8.0;
        let (method_row, method_tabs) = if self.show_custom_method_row() {
            let row = card_row(settings, sy, 34.0);
            let tabs_w = self.method_switch_width.min(row.width * 0.56).max(128.0);
            let tabs = DipRect::new(row.right() - tabs_w, row.y, tabs_w, row.height);
            sy += 44.0;
            (row, tabs)
        } else {
            (DipRect::ZERO, DipRect::ZERO)
        };
        let (hyst_track, resp_track, response_labels) = if self.show_software_settings() {
            let hyst = card_row(settings, sy + 22.0, 30.0);
            sy += 58.0;
            let resp = card_row(settings, sy + 22.0, 30.0);
            let third = resp.width / 3.0;
            let labels_y = resp.bottom() + 4.0;
            let labels = [
                DipRect::new(resp.x, labels_y, third, 18.0),
                DipRect::new(resp.x + third, labels_y, third, 18.0),
                DipRect::new(resp.x + third * 2.0, labels_y, third, 18.0),
            ];
            sy += 78.0;
            (hyst, resp, labels)
        } else {
            (DipRect::ZERO, DipRect::ZERO, [DipRect::ZERO; 3])
        };
        let coolboost = if self.inline_coolboost() {
            inline_coolboost_rect
        } else if self.supports_coolboost {
            card_row(settings, sy, 28.0)
        } else {
            DipRect::ZERO
        };
        let tracks = [
            (CpuBoost, card_row(editor, pad + 22.0, 30.0)),
            (GpuBoost, card_row(editor, pad + 82.0, 30.0)),
            (Hysteresis, hyst_track),
            (Response, resp_track),
        ];
        FanLayout {
            viewport,
            top,
            profile,
            modes,
            editor,
            sensors,
            reset_curves,
            graph,
            advanced,
            settings,
            settings_clip,
            settings_header,
            gear,
            heading,
            method_row,
            method_tabs,
            response_labels,
            coolboost,
            tracks,
        }
    }

    fn popup(&self, l: &FanLayout) -> DropdownPopup {
        DropdownPopup::new(
            self.profile_dropdown.combo_rect(l.profile),
            l.viewport.rect,
            PowerMode::ALL.len(),
        )
    }

    fn graph_editable(&self) -> bool {
        self.fan_mode == FanControlMode::Custom
            && match self.fan_method {
                FanControlMethod::Software => self.supports_software_curve,
                FanControlMethod::NativeEc => self.supports_native_ec,
            }
    }

    fn slider_enabled(&self, id: FanSlider) -> bool {
        let boosts = self.fan_mode == FanControlMode::Custom
            && !self.supports_software_curve
            && !self.supports_native_ec;
        let software = self.settings_expanded
            && self.fan_method == FanControlMethod::Software
            && self.supports_software_curve;
        match id {
            FanSlider::CpuBoost => boosts && !self.cpu_boost_slider.state.disabled,
            FanSlider::GpuBoost => boosts && !self.gpu_boost_slider.state.disabled,
            FanSlider::Hysteresis => software && !self.hysteresis_slider.state.disabled,
            FanSlider::Response => software && !self.response_slider.state.disabled,
        }
    }

    fn slider_mut(&mut self, id: FanSlider) -> &mut SettingSliderRow {
        match id {
            FanSlider::CpuBoost => &mut self.cpu_boost_slider,
            FanSlider::GpuBoost => &mut self.gpu_boost_slider,
            FanSlider::Hysteresis => &mut self.hysteresis_slider,
            FanSlider::Response => &mut self.response_slider,
        }
    }

    fn hit(&self, pt: DipPoint, l: &FanLayout, ctx: &HwViewContext) -> Option<FanHit> {
        use FanHit::*;
        if !self.embedded && self.profile_dropdown.popup_open {
            return self
                .popup(l)
                .hit(pt)
                .filter(|_| ctx.can_write_hardware)
                .map(Item);
        }
        if !self.embedded && ctx.can_write_hardware && l.viewport.footer.contains(pt) {
            return self
                .footer_surface(ctx)
                .action_rects(l.viewport.footer)
                .iter()
                .position(|r| r.contains(pt))
                .map(Footer);
        }
        if let Some(slots) = self.slots.get() {
            let gear_clip = slots.clip;
            if self.show_fan_settings_card() && gear_clip.contains(pt) && l.gear.contains(pt) {
                return Some(Settings);
            }
            if self.settings_expanded {
                if !l.settings_clip.contains(pt)
                    || !l.settings.contains(pt)
                    || !ctx.can_write_hardware
                {
                    return None;
                }
                return self.hit_settings(pt, l);
            }
            if !slots.contains(pt)
                && !(self.curve_editor_supported() && l.viewport.rect.contains(pt))
            {
                return None;
            }
        } else if !l.viewport.rect.contains(pt) {
            return None;
        }
        let sensor =
            |row| segment_at(row, 2, pt).map(|i| [FanSensorTab::Cpu, FanSensorTab::Gpu][i]);
        if !self.embedded
            && self.show_fan_settings_card()
            && l.settings.contains(pt)
            && l.settings_header.contains(pt)
        {
            return Some(Settings);
        }
        if self.editor_interactive()
            && self.curve_editor_supported()
            && let Some(tab) = sensor(l.sensors)
        {
            return Some(Sensor(tab));
        }
        if !ctx.can_write_hardware {
            return None;
        }
        if l.reset_curves.contains(pt) && self.can_reset_curves(ctx) {
            return Some(ResetCurves);
        }
        if !self.embedded
            && !self.profile_dropdown.state.disabled
            && self.profile_dropdown.combo_rect(l.profile).contains(pt)
        {
            return Some(Profile);
        }
        if let Some(i) = segment_at(l.modes, 3, pt) {
            return Some(Mode(
                [
                    FanControlMode::Auto,
                    FanControlMode::Max,
                    FanControlMode::Custom,
                ][i],
            ));
        }
        if self.inline_coolboost() && switch_rect(l.coolboost).contains(pt) {
            return Some(CoolBoost);
        }
        if self.graph_editable() {
            if l.graph.contains(pt) {
                return Some(Graph);
            }
            if self.show_advanced_editor() && l.advanced.contains(pt) {
                return Some(Advanced);
            }
        }
        if self.settings_expanded && l.settings.contains(pt) {
            return self.hit_settings(pt, l);
        }
        l.tracks
            .iter()
            .find(|(id, r)| {
                matches!(id, FanSlider::CpuBoost | FanSlider::GpuBoost)
                    && r.contains(pt)
                    && self.slider_enabled(*id)
            })
            .map(|(id, _)| Slider(*id))
    }

    fn hit_settings(&self, pt: DipPoint, l: &FanLayout) -> Option<FanHit> {
        use FanHit::*;
        {
            if self.show_custom_method_row()
                && self.supports_software_curve
                && l.method_tabs.contains(pt)
            {
                let method = if pt.x < l.method_tabs.center_x() {
                    FanControlMethod::Software
                } else {
                    FanControlMethod::NativeEc
                };
                let supported = match method {
                    FanControlMethod::Software => self.supports_software_curve,
                    FanControlMethod::NativeEc => self.supports_native_ec,
                };
                if supported {
                    return Some(Method(method));
                }
            }
            if self.slider_enabled(FanSlider::Response)
                && let Some(stop) = l.response_labels.iter().position(|r| r.contains(pt))
            {
                return Some(ResponseStop(stop as u8));
            }
            if self.supports_coolboost && switch_rect(l.coolboost).contains(pt) {
                return Some(CoolBoost);
            }
        }
        l.tracks
            .iter()
            .find(|(id, r)| {
                r.contains(pt)
                    && self.slider_enabled(*id)
                    && matches!(id, FanSlider::Hysteresis | FanSlider::Response)
            })
            .map(|(id, _)| Slider(*id))
    }

    fn close_profile_popup(&mut self) {
        if self.profile_dropdown.popup_open {
            self.profile_dropdown.popup_open = false;
            self.motion
                .trigger_popup_open(NODE_PROFILE_POPUP, false, Instant::now());
        }
    }

    fn activate(&mut self, hit: FanHit) {
        use FanHit::*;
        let now = Instant::now();
        match hit {
            Profile => {
                self.profile_dropdown.popup_open = true;
                self.motion
                    .trigger_popup_open(NODE_PROFILE_POPUP, true, now);
            }
            Item(i) => {
                self.close_profile_popup();
                if self.selected_mode != PowerMode::ALL[i] {
                    self.select_profile_index(i);
                }
            }
            Mode(mode) => {
                if self.fan_mode != mode {
                    self.select_fan_mode(mode);
                }
            }
            Sensor(tab) => {
                self.last_click = None;
                self.sensor_tab = tab;
            }
            ResetCurves => self.reset_curve_draft(),
            Advanced => self.open_advanced_stage_editor(),
            Settings => {
                self.settings_expanded = !self.settings_expanded;
                self.motion.trigger_content_reveal(
                    NODE_FAN_SETTINGS_REVEAL,
                    self.settings_expanded,
                    now,
                );
            }
            Method(method) => {
                if self.fan_method != method {
                    self.select_fan_method(method);
                }
            }
            ResponseStop(stop) => {
                let clamped = stop.min(2);
                let prev = self.response_slider.committed_value.round() as u8;
                self.response_slider.set_value_from_code(f64::from(clamped));
                if clamped != prev {
                    self.pending_actions
                        .push(HwViewAction::SetFanResponseLevel(clamped));
                }
            }
            CoolBoost => {
                let prev = self.coolboost_enabled;
                let next = !prev;
                self.coolboost_enabled = next;
                self.motion
                    .trigger_switch_progress(NODE_FAN_COOLBOOST_SW, prev, next, now);
                self.pending_actions
                    .push(HwViewAction::SetCoolBoost(next));
            }
            Footer(0) => self.click_reset(),
            Footer(1) => self.click_save(),
            Footer(_) | Graph | Slider(_) => {}
        }
    }

    fn graph_press(&mut self, graph: DipRect, pt: DipPoint) {
        let snap = super::common::is_shift_held();
        let prev_sel = self.active_canvas().selected_stage;
        let prev_hover = self.active_canvas().hover_stage;
        let canvas = self.active_canvas_mut();
        if canvas.begin_drag(graph, pt) {
            self.graph_drag = Some(GraphDrag {
                before: self.capture_curve_undo(),
                graph,
                origin: pt,
                last: pt,
                moved: false,
                snap,
            });
            let (c, motion, base) = match self.sensor_tab {
                FanSensorTab::Cpu => (&self.cpu_canvas, &mut self.motion, NODE_FAN_HANDLE_CPU_BASE),
                FanSensorTab::Gpu => (&self.gpu_canvas, &mut self.motion, NODE_FAN_HANDLE_GPU_BASE),
            };
            c.sync_handle_motion(
                motion,
                base,
                prev_sel,
                prev_hover,
                Instant::now(),
            );
            self.last_click = None;
            return;
        }
        let next_sel = self.active_canvas().selected_stage;
        if next_sel != prev_sel {
            let (c, motion, base) = match self.sensor_tab {
                FanSensorTab::Cpu => (&self.cpu_canvas, &mut self.motion, NODE_FAN_HANDLE_CPU_BASE),
                FanSensorTab::Gpu => (&self.gpu_canvas, &mut self.motion, NODE_FAN_HANDLE_GPU_BASE),
            };
            c.sync_handle_motion(
                motion,
                base,
                prev_sel,
                prev_hover,
                Instant::now(),
            );
        }
        let canvas = self.active_canvas_mut();
        let plot = canvas.plot_rect(graph);
        if canvas.mode == FanCurveMode::Firmware || !plot.contains(pt) {
            self.last_click = None;
            return;
        }
        if let Some((last, origin)) = self.last_click.take()
            && last.elapsed().as_millis() <= 500
            && (origin.x - pt.x).abs() <= 4.0
            && (origin.y - pt.y).abs() <= 4.0
        {
            let canvas = self.active_canvas();
            let (temp, value) = canvas.insertion_point(canvas.x_to_temp(plot, pt.x), snap);
            self.add_software_point(temp, value);
        } else {
            self.last_click = Some((Instant::now(), pt));
        }
    }

    fn drag_graph(&mut self, pt: DipPoint) -> bool {
        let Some(drag) = &mut self.graph_drag else {
            return false;
        };
        drag.last = pt;
        drag.moved |= (pt.x - drag.origin.x).abs() >= 4.0 || (pt.y - drag.origin.y).abs() >= 4.0;
        if !drag.moved {
            return false;
        }
        let (graph, snap) = (drag.graph, drag.snap);
        let moved = self.active_canvas_mut().drag_to(graph, pt, snap).is_some();
        if moved {
            self.unsaved_custom_draft = true;
        }
        moved
    }

    fn change_snap(&mut self, snap: bool, ctx: &HwViewContext) -> bool {
        if !ctx.can_write_hardware || !self.graph_editable() {
            return false;
        }
        let Some(drag) = &mut self.graph_drag else {
            return false;
        };
        if drag.snap == snap {
            return false;
        }
        drag.snap = snap;
        let last = drag.last;
        self.drag_graph(last)
    }

    fn cancel_press(&mut self) {
        match self.pressed.take() {
            Some(FanHit::Slider(id)) => {
                let slider = self.slider_mut(id);
                slider.cancel_drag();
            }
            Some(FanHit::Graph) => {
                if let Some(mut drag) = self.graph_drag.take() {
                    self.swap_curve_edit(&mut drag.before);
                }
                self.active_canvas_mut().end_drag();
            }
            _ => {}
        }
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 8.0;

    fn body_height(&self) -> f32 {
        if self.embedded {
            return self.editor_height();
        }
        let mut h = self.top_card_height();
        h += SpacingTokens::MAIN_SECTION_MARGIN + self.editor_height();
        if self.show_fan_settings_card() {
            h += SpacingTokens::MAIN_SECTION_MARGIN + self.fan_settings_card_height();
        }
        h
    }

    fn draw_coolboost_switch(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        ctx: &HwViewContext,
        state: InteractionState,
    ) -> Result<(), RenderError> {
        let sw = SettingSwitchRow {
            title: ctx.tr(StringKey::CoolBoost).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.coolboost_enabled,
                on_text: None,
                off_text: None,
                state,
                automation_id: "Fans.CoolBoostSwitch".to_string(),
            },
        };
        sw.draw_with_motion(
            canvas,
            rect,
            &ctx.theme,
            ctx.locale_code(),
            &self.motion,
            NODE_FAN_COOLBOOST_SW,
        )
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, self.body_top(), self.body_height(), self.scroll_y)
    }

    fn method_switch(&self, hover: Option<FanHit>, ctx: &HwViewContext) -> RectangularSwitch {
        RectangularSwitch {
            off_text: Some(ctx.tr(StringKey::Fan_Method_Software).to_owned()),
            on_text: Some(ctx.tr(StringKey::Fan_Method_NativeEc).to_owned()),
            checked: self.fan_method == FanControlMethod::NativeEc,
            state: InteractionState {
                hovered: matches!(hover, Some(FanHit::Method(_))),
                pressed: matches!(self.pressed, Some(FanHit::Method(_))),
                disabled: !ctx.can_write_hardware
                    || !self.supports_software_curve
                    || !self.supports_native_ec,
                keyboard_focused: false,
            },
            automation_id: "Fans.CustomMethod".into(),
        }
    }

    fn sync_tab_motions(&mut self, bounds: DipRect, ctx: &HwViewContext) {
        let now = Instant::now();
        let l = self.layout(bounds);
        let dis_modes = !ctx.can_write_hardware;
        let selected = match self.fan_mode {
            FanControlMode::Auto => 0,
            FanControlMode::Max => 1,
            FanControlMode::Custom => 2,
        };
        let states = [
            FanControlMode::Auto,
            FanControlMode::Max,
            FanControlMode::Custom,
        ]
        .map(|m| InteractionState {
            hovered: !dis_modes && self.hover == Some(FanHit::Mode(m)),
            pressed: !dis_modes && self.pressed == Some(FanHit::Mode(m)),
            disabled: dis_modes,
            keyboard_focused: false,
        });
        SegmentedTabs::sync_motion_states(
            &mut self.motion,
            l.modes,
            SpacingTokens::SEGMENTED_TAB_GAP,
            NODE_FAN_MODE_TABS,
            selected,
            &states,
            ctx.theme.button_main,
            &ctx.theme,
            now,
        );
        if self.curve_editor_supported() {
            let dis_sensor = !self.editor_interactive() || !ctx.can_write_hardware;
            let sw = LabeledTabSwitcher {
                left_text: String::new(),
                right_text: String::new(),
                left_icon: None,
                right_icon: None,
                selected_index: usize::from(self.sensor_tab == FanSensorTab::Gpu),
                left_state: InteractionState {
                    hovered: !dis_sensor && self.hover == Some(FanHit::Sensor(FanSensorTab::Cpu)),
                    pressed: !dis_sensor && self.pressed == Some(FanHit::Sensor(FanSensorTab::Cpu)),
                    disabled: dis_sensor,
                    keyboard_focused: false,
                },
                right_state: InteractionState {
                    hovered: !dis_sensor && self.hover == Some(FanHit::Sensor(FanSensorTab::Gpu)),
                    pressed: !dis_sensor && self.pressed == Some(FanHit::Sensor(FanSensorTab::Gpu)),
                    disabled: dis_sensor,
                    keyboard_focused: false,
                },
            };
            sw.sync_motion(&mut self.motion, l.sensors, NODE_FAN_SENSOR_TABS, &ctx.theme, now);
        }
    }

    fn animate_hover_change(
        &mut self,
        prev: Option<FanHit>,
        next: Option<FanHit>,
        ctx: &HwViewContext,
    ) {
        let now = Instant::now();
        self.reset_tip.set_target(
            &mut self.motion,
            (next == Some(FanHit::ResetCurves)).then_some(NODE_CURVE_RESET),
            now,
        );
        for hit in [prev, next].into_iter().flatten() {
            let st = |h: Option<FanHit>, dis: bool| InteractionState {
                hovered: !dis && h == Some(hit),
                pressed: !dis && self.pressed == Some(hit),
                disabled: dis,
                keyboard_focused: false,
            };
            match hit {
                FanHit::Profile if !self.embedded => {
                    let dis = !ctx.can_write_hardware || self.profile_dropdown.state.disabled;
                    let mut dd = self.profile_dropdown.clone();
                    dd.state = st(next, dis);
                    dd.animate_interaction(
                        &mut self.motion,
                        NODE_FAN_PROFILE_COMBO,
                        st(prev, dis),
                        &ctx.theme,
                        now,
                    );
                }
                FanHit::Mode(_) | FanHit::Sensor(_) => {}
                FanHit::ResetCurves => {
                    let mut button = Button::new("", ButtonVariant::IconOnly);
                    button.state = st(next, false);
                    button.animate_interaction(
                        &mut self.motion,
                        NODE_CURVE_RESET,
                        st(prev, false),
                        &ctx.theme,
                        now,
                    );
                }
                FanHit::Method(_) => {
                    // The two click targets share a single labeled track.
                    let was_inside = matches!(prev, Some(FanHit::Method(_)));
                    let inside = matches!(next, Some(FanHit::Method(_)));
                    if was_inside == inside {
                        continue;
                    }
                    let sw = self.method_switch(next, ctx);
                    let before = InteractionState {
                        hovered: was_inside,
                        ..sw.state
                    };
                    if self.embedded {
                        let from = sw.target_popup_track_bg(sw.checked, before, &ctx.theme);
                        let to = sw.target_popup_track_bg(sw.checked, sw.state, &ctx.theme);
                        if from != to {
                            self.motion
                                .trigger_hover_color(NODE_FAN_METHOD_SW, from, to, now);
                        }
                    } else {
                        sw.animate_interaction(
                            &mut self.motion,
                            NODE_FAN_METHOD_SW,
                            sw.checked,
                            before,
                            &ctx.theme,
                            now,
                        );
                    }
                }
                FanHit::CoolBoost => {
                    let dis = !ctx.can_write_hardware;
                    let sw = RectangularSwitch {
                        checked: self.coolboost_enabled,
                        on_text: None,
                        off_text: None,
                        state: st(next, dis),
                        automation_id: String::new(),
                    };
                    sw.animate_interaction(
                        &mut self.motion,
                        NODE_FAN_COOLBOOST_SW,
                        self.coolboost_enabled,
                        st(prev, dis),
                        &ctx.theme,
                        now,
                    );
                }
                _ => {}
            }
        }
    }
}

impl HwViewSurface for FanCurveView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::FanCurve
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Fans).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        EditorViewport::height(self.body_top(), self.body_height()).min(ctx.max_work_height_dip())
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        let l = self.layout(bounds);
        if self.curve_editor_supported()
            && self.graph_editable()
            && ctx.can_write_hardware
            && !self.settings_expanded
            && (self.embedded || !self.profile_dropdown.popup_open)
            && (self.active_canvas().is_dragging()
                || (l.viewport.rect.contains(pt)
                    && l.graph.contains(pt)
                    && self.active_canvas().hit_test_handle(l.graph, pt).is_some()))
        {
            return Some(preysense_ui::window::CursorKind::Hand);
        }
        match self.hit(pt, &l, ctx)? {
            FanHit::Graph => None,
            _ => Some(preysense_ui::window::CursorKind::Hand),
        }
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds);
        match self.pressed {
            Some(FanHit::Graph) => {
                if !ctx.can_write_hardware || !self.graph_editable() {
                    self.cancel_press();
                    return true;
                }
                return self.drag_graph(pt);
            }
            Some(FanHit::Slider(id)) => {
                if !ctx.can_write_hardware || !self.slider_enabled(id) {
                    self.cancel_press();
                    return true;
                }
                let slider = self.slider_mut(id);
                let old = slider.draft_value;
                return slider.drag_to_x(l.track(id), pt.x, Instant::now()) != old;
            }
            _ => {}
        }
        let hit = self.hit(pt, &l, ctx);
        let stage = if hit == Some(FanHit::Graph) {
            self.active_canvas().hit_test_handle(l.graph, pt)
        } else {
            None
        };
        let prev_stage = self.active_canvas().hover_stage;
        let prev_sel = self.active_canvas().selected_stage;
        let changed = std::mem::replace(&mut self.active_canvas_mut().hover_stage, stage) != stage;
        if changed {
            let (canvas, motion, base) = match self.sensor_tab {
                FanSensorTab::Cpu => (&self.cpu_canvas, &mut self.motion, NODE_FAN_HANDLE_CPU_BASE),
                FanSensorTab::Gpu => (&self.gpu_canvas, &mut self.motion, NODE_FAN_HANDLE_GPU_BASE),
            };
            canvas.sync_handle_motion(
                motion,
                base,
                prev_sel,
                prev_stage,
                Instant::now(),
            );
        }
        let prev = std::mem::replace(&mut self.hover, hit);
        if prev != hit {
            self.animate_hover_change(prev, hit, ctx);
        }
        self.sync_tab_motions(bounds, ctx);
        prev != hit || changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let l = self.layout(bounds);
        let hit = self.hit(pt, &l, ctx);
        if self.embedded
            && self.settings_expanded
            && !l.settings.contains(pt)
            && hit != Some(FanHit::Settings)
        {
            self.cancel_pointer();
            return true;
        }
        if button == MouseButton::Right {
            if self.pressed.is_some() {
                return false;
            }
            if !self.embedded && self.profile_dropdown.popup_open {
                self.close_profile_popup();
                return true;
            }
            let removed = self.editor_interactive()
                && hit == Some(FanHit::Graph)
                && self
                    .active_canvas()
                    .hit_test_handle(l.graph, pt)
                    .is_some_and(|stage| self.remove_point(stage));
            if removed {
                self.graph_focused = true;
            }
            return removed;
        }
        self.cancel_press();
        self.graph_focused = matches!(hit, Some(FanHit::Graph | FanHit::Sensor(_)));
        if !self.graph_focused {
            self.last_click = None;
        }
        self.hover = hit;
        self.pressed = hit;
        match hit {
            Some(FanHit::Graph) => self.graph_press(l.graph, pt),
            Some(FanHit::Slider(id)) => {
                self.slider_mut(id)
                    .drag_to_x(l.track(id), pt.x, Instant::now());
            }
            None => {
                if !self.embedded && self.profile_dropdown.popup_open {
                    self.close_profile_popup();
                    return true;
                }
                return false;
            }
            _ => {}
        }
        self.sync_tab_motions(bounds, ctx);
        true
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left || self.pressed.is_none() {
            return false;
        }
        self.handle_pointer_move(pt, bounds, ctx);
        match self.pressed.take() {
            Some(FanHit::Graph) => {
                self.active_canvas_mut().end_drag();
                if let Some(drag) = self.graph_drag.take() {
                    if self.active_canvas().points != drag.before.points {
                        self.push_curve_undo(drag.before);
                    } else {
                        self.unsaved_custom_draft = drag.before.unsaved_custom_draft;
                    }
                }
            }
            Some(FanHit::Slider(id)) => {
                if let Some(value) = finish_slider(self.slider_mut(id)) {
                    match id {
                        FanSlider::Hysteresis => self
                            .pending_actions
                            .push(HwViewAction::SetFanHysteresis(value.round() as u8)),
                        FanSlider::Response => self
                            .pending_actions
                            .push(HwViewAction::SetFanResponseLevel(value.round() as u8)),
                        FanSlider::CpuBoost | FanSlider::GpuBoost => {}
                    }
                }
            }
            Some(hit) if self.hover == Some(hit) => self.activate(hit),
            _ => self.close_profile_popup(),
        }
        if matches!(self.hover, Some(FanHit::Method(_))) {
            // Changing method can resize the popup and move the switch away from the pointer.
            self.handle_pointer_move(pt, bounds, ctx);
        } else {
            self.hover = self.hit(pt, &self.layout(bounds), ctx);
        }
        self.sync_tab_motions(bounds, ctx);
        true
    }

    fn handle_pointer_leave(&mut self) {
        self.reset_tip.set_target(&mut self.motion, None, Instant::now());
        self.motion.cancel_node(NODE_CURVE_RESET);
        self.motion.cancel_node(NODE_FAN_METHOD_SW);
        SegmentedTabs::cancel_segment_interactions(&mut self.motion, NODE_FAN_MODE_TABS, 3);
        SegmentedTabs::cancel_segment_interactions(&mut self.motion, NODE_FAN_SENSOR_TABS, 2);
        self.hover = None;
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        if vk == 0x1B && !self.embedded && self.profile_dropdown.popup_open {
            self.close_profile_popup();
            self.cancel_press();
            return true;
        }
        if vk == 0x1B && self.embedded && self.settings_expanded {
            self.settings_expanded = false;
            self.motion
                .trigger_content_reveal(NODE_FAN_SETTINGS_REVEAL, false, Instant::now());
            return true;
        }
        if matches!(vk, 0x10 | 0xa0 | 0xa1) {
            return self.change_snap(true, ctx);
        }
        self.curve_shortcut(
            vk,
            super::common::is_ctrl_held(),
            super::common::is_shift_held(),
            ctx,
        )
    }

    fn handle_key_up(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        matches!(vk, 0x10 | 0xa0 | 0xa1) && self.change_snap(false, ctx)
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.cancel_press();
        if self.embedded {
            self.settings_expanded = false;
        }
        self.handle_pointer_leave();
        self.graph_focused = false;
        self.last_click = None;
        self.close_profile_popup();
        self.cpu_canvas.hover_stage = None;
        self.gpu_canvas.hover_stage = None;
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.pressed.is_some() {
            return false;
        }
        self.hover = None;
        self.last_click = None;
        if !self.embedded && self.profile_dropdown.popup_open {
            self.close_profile_popup();
            return true;
        }
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1201;
        let mut children = Vec::new();
        let layout = self.layout(DipRect::new(
            0.0,
            0.0,
            ctx.dpi.px_to_dip_x(origin_px.width()),
            ctx.dpi.px_to_dip_y(origin_px.height()),
        ));
        let screen = |rect| dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        let body = |rect: DipRect| {
            let clip = match self.slots.get() {
                Some(s) if rect.x < s.right.x || !self.curve_editor_supported() => s.clip,
                _ => layout.viewport.rect,
            };
            screen(rect.intersect(clip).unwrap_or(DipRect::ZERO))
        };
        let footer = self
            .footer_surface(ctx)
            .action_rects(layout.viewport.footer);
        let modes = SegmentedTabs::new(vec![String::new(); 3]).segment_rects(layout.modes);
        if self.embedded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1230,
                "Fans.ControlHeading",
                ctx.tr(StringKey::Fan_Control),
                UiaControlKind::Text,
                body(layout.heading),
                true,
                None,
                None,
                None,
                None,
            );
        }
        if !self.embedded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1202,
                "Fans.ProfileRow",
                ctx.tr(StringKey::Profile_Mode),
                UiaControlKind::ComboBox,
                body(self.profile_dropdown.combo_rect(layout.profile)),
                ctx.can_write_hardware && !self.profile_dropdown.state.disabled,
                Some(power_mode_label(self.selected_mode, ctx).to_string()),
                None,
                None,
                None,
            );
        }
        for (i, (id, key, mode)) in [
            ("Fans.AutoOption", StringKey::Auto, FanControlMode::Auto),
            ("Fans.MaxOption", StringKey::Max, FanControlMode::Max),
            (
                "Fans.CustomOption",
                StringKey::Custom,
                FanControlMode::Custom,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1203 + i as u64,
                id,
                ctx.tr(key),
                UiaControlKind::TabItem,
                body(modes[i]),
                ctx.can_write_hardware,
                None,
                None,
                None,
                Some(self.fan_mode == mode),
            );
        }
        let editor_enabled = ctx.can_write_hardware && self.editor_interactive();
        if self.inline_coolboost() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1227,
                "Fans.CoolBoostSwitch",
                ctx.tr(StringKey::CoolBoost),
                UiaControlKind::CheckBox,
                body(switch_rect(layout.coolboost)),
                ctx.can_write_hardware,
                None,
                Some(self.coolboost_enabled),
                None,
                None,
            );
        }
        if self.curve_editor_supported() {
            let tabs_id = if self.fan_method == FanControlMethod::NativeEc {
                "Fans.FirmwareFanTabs"
            } else {
                "Fans.FanTabs"
            };
            push_uia_node(
                store,
                root_id,
                &mut children,
                1210,
                tabs_id,
                ctx.tr(StringKey::CPU_Fan),
                UiaControlKind::Tab,
                body(layout.sensors),
                editor_enabled,
                None,
                None,
                None,
                None,
            );
            for (index, (key, sensor)) in [
                (StringKey::CPU_Fan, FanSensorTab::Cpu),
                (StringKey::GPU_Fan, FanSensorTab::Gpu),
            ]
            .into_iter()
            .enumerate()
            {
                let width = layout.sensors.width * 0.5;
                let rect = DipRect::new(
                    layout.sensors.x + width * index as f32,
                    layout.sensors.y,
                    width,
                    layout.sensors.height,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1223 + index as u64,
                    &format!("{tabs_id}.{index}"),
                    ctx.tr(key),
                    UiaControlKind::TabItem,
                    body(rect),
                    editor_enabled,
                    None,
                    None,
                    None,
                    Some(self.sensor_tab == sensor),
                );
            }
            if self.embedded {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1231,
                    "Fans.ResetCurvesButton",
                    ctx.tr(StringKey::Reset_Fan_Curves),
                    UiaControlKind::Button,
                    body(layout.reset_curves),
                    self.can_reset_curves(ctx),
                    None,
                    None,
                    None,
                    None,
                );
            }
            if self.show_advanced_editor() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1211,
                    "Fans.OpenNativeAdvancedButton",
                    ctx.tr(StringKey::Advanced_Stage_Editor),
                    UiaControlKind::Button,
                    body(layout.advanced),
                    editor_enabled,
                    None,
                    None,
                    None,
                    None,
                );
            }
        } else if self.editor_interactive() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1212,
                "Fans.CpuBoost",
                ctx.tr(StringKey::CPU_Fan_Boost),
                UiaControlKind::Slider,
                body(layout.track(FanSlider::CpuBoost)),
                editor_enabled && self.slider_enabled(FanSlider::CpuBoost),
                Some(self.cpu_boost_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.cpu_boost_slider.draft_value,
                    min: 0.0,
                    max: 100.0,
                    small_change: 1.0,
                    large_change: 5.0,
                }),
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1213,
                "Fans.GpuBoost",
                ctx.tr(StringKey::GPU_Fan_Boost),
                UiaControlKind::Slider,
                body(layout.track(FanSlider::GpuBoost)),
                editor_enabled && self.slider_enabled(FanSlider::GpuBoost),
                Some(self.gpu_boost_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.gpu_boost_slider.draft_value,
                    min: 0.0,
                    max: 100.0,
                    small_change: 1.0,
                    large_change: 5.0,
                }),
                None,
            );
        }
        if self.settings_expanded && !layout.settings.is_empty() {
            let settings_body = |rect: DipRect| {
                screen(
                    rect.intersect(layout.settings_clip)
                        .unwrap_or(DipRect::ZERO),
                )
            };
            if self.show_custom_method_row() {
                let half = layout.method_tabs.width / 2.0;
                let segs = [0.0, half].map(|x| {
                    DipRect::new(
                        layout.method_tabs.x + x,
                        layout.method_tabs.y,
                        half,
                        layout.method_tabs.height,
                    )
                });
                for (i, (id, key, method, supported)) in [
                    (
                        "Fans.SoftwareMethodOption",
                        StringKey::Fan_Method_Software,
                        FanControlMethod::Software,
                        self.supports_software_curve,
                    ),
                    (
                        "Fans.NativeEcMethodOption",
                        StringKey::Fan_Method_NativeEc,
                        FanControlMethod::NativeEc,
                        self.supports_native_ec,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1225 + i as u64,
                        id,
                        ctx.tr(key),
                        UiaControlKind::TabItem,
                        settings_body(segs[i]),
                        ctx.can_write_hardware && self.supports_software_curve && supported,
                        None,
                        None,
                        None,
                        Some(self.fan_method == method),
                    );
                }
            }
            if self.show_software_settings() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1214,
                    "Fans.HysteresisSlider",
                    ctx.tr(StringKey::Temperature_Hysteresis),
                    UiaControlKind::Slider,
                    settings_body(layout.track(FanSlider::Hysteresis)),
                    ctx.can_write_hardware && self.slider_enabled(FanSlider::Hysteresis),
                    Some(self.hysteresis_slider.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: self.hysteresis_slider.draft_value,
                        min: self.hysteresis_slider.min,
                        max: self.hysteresis_slider.max,
                        small_change: 1.0,
                        large_change: 1.0,
                    }),
                    None,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1215,
                    "Fans.FanResponseSlider",
                    ctx.tr(StringKey::Fan_Response),
                    UiaControlKind::Slider,
                    settings_body(layout.track(FanSlider::Response)),
                    ctx.can_write_hardware && self.slider_enabled(FanSlider::Response),
                    Some(self.response_label(ctx).to_string()),
                    None,
                    Some(UiaRangeState {
                        value: self.response_slider.draft_value,
                        min: self.response_slider.min,
                        max: self.response_slider.max,
                        small_change: 1.0,
                        large_change: 1.0,
                    }),
                    None,
                );
            }
            if self.supports_coolboost && !self.inline_coolboost() {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1227,
                    "Fans.CoolBoostSwitch",
                    ctx.tr(StringKey::CoolBoost),
                    UiaControlKind::CheckBox,
                    settings_body(switch_rect(layout.coolboost)),
                    ctx.can_write_hardware,
                    None,
                    Some(self.coolboost_enabled),
                    None,
                    None,
                );
            }
        }
        if self.show_fan_settings_card() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1220,
                "Fans.ExpanderSettings",
                ctx.tr(StringKey::Fan_Settings),
                UiaControlKind::Button,
                body(if self.embedded {
                    layout.gear
                } else {
                    layout.settings_header
                }),
                true,
                None,
                Some(self.settings_expanded),
                None,
                None,
            );
        }
        if !self.embedded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1221,
                "Fans.ResetButton",
                ctx.tr(StringKey::Reset),
                UiaControlKind::Button,
                screen(footer[0]),
                ctx.can_write_hardware,
                None,
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1222,
                "Fans.SaveButton",
                ctx.tr(StringKey::Save),
                UiaControlKind::Button,
                screen(footer[1]),
                ctx.can_write_hardware,
                None,
                None,
                None,
                None,
            );
            push_close_button_uia(
                store,
                root_id,
                &mut children,
                automation_ids::fans::WINDOW,
                ctx,
                origin_px,
            );
            finish_uia_root(
                store,
                root_id,
                automation_ids::fans::WINDOW,
                &self.title(ctx),
                origin_px,
                children,
            );
        } else {
            store.upsert(preysense_ui::uia::UiaNodeSnapshot {
                id: root_id,
                parent_id: Some(super::tuning_workspace::ROOT_UIA_ID),
                child_ids: children,
                automation_id: "Fans.Pane".to_string(),
                name: self.title(ctx),
                help_text: String::new(),
                control_type: UiaControlKind::Group,
                bounds_screen_px: origin_px,
                is_enabled: true,
                is_offscreen: false,
                is_keyboard_focusable: false,
                has_keyboard_focus: false,
                value: None,
                is_read_only: true,
                toggle_state: None,
                range_value: None,
                is_selected: None,
            });
        }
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
        if !self.embedded {
            let bar = DipRect::new(
                bounds.x,
                bounds.y,
                bounds.width,
                SpacingTokens::TITLE_BAR_HEIGHT,
            );
            draw_localized_title_bar(
                &self.title_bar,
                canvas,
                bar,
                theme,
                loc,
                ctx.tr(StringKey::Fans),
            )?;
        }

        // Profile + Auto/Max/Custom
        let l = self.layout_for(bounds, true);
        let viewport = &l.viewport;
        let state_for = |hit, disabled: bool| InteractionState {
            hovered: !disabled && self.hover == Some(hit),
            pressed: !disabled && self.pressed == Some(hit),
            disabled,
            keyboard_focused: false,
        };
        let left_clip = self.slots.get().map_or(viewport.rect, |s| s.clip);
        canvas.push_clip(left_clip);
        let top_card = l.top;
        canvas.fill_rounded_rect(top_card, RadiiTokens::CARD, theme.card_bg)?;
        let card = l.editor;
        let mut profile = self.profile_dropdown.clone();
        profile.state = state_for(
            FanHit::Profile,
            !ctx.can_write_hardware || self.profile_dropdown.state.disabled,
        );
        if !self.embedded {
            profile.draw_with_motion(
                canvas,
                l.profile,
                theme,
                loc,
                &self.motion,
                NODE_FAN_PROFILE_COMBO,
            )?;
        } else {
            let header = l.heading;
            super::common::draw_section_heading_with_icon(
                canvas,
                header,
                "Lucide.Fan",
                ctx.tr(StringKey::Fan_Control),
                theme.text_primary,
                theme,
                loc,
            )?;
        }
        let mut tabs = SegmentedTabs::new(vec![
            ctx.tr(StringKey::Auto).to_string(),
            ctx.tr(StringKey::Max).to_string(),
            ctx.tr(StringKey::Custom).to_string(),
        ]);
        tabs.selected_index = match self.fan_mode {
            FanControlMode::Auto => 0,
            FanControlMode::Max => 1,
            FanControlMode::Custom => 2,
        };
        tabs.states = [
            FanControlMode::Auto,
            FanControlMode::Max,
            FanControlMode::Custom,
        ]
        .map(|mode| state_for(FanHit::Mode(mode), !ctx.can_write_hardware))
        .to_vec();
        tabs.draw_with_motion(
            canvas,
            l.modes,
            theme,
            loc,
            &self.motion,
            NODE_FAN_MODE_TABS,
        )?;
        if self.inline_coolboost() {
            self.draw_coolboost_switch(
                canvas,
                l.coolboost,
                ctx,
                state_for(FanHit::CoolBoost, !ctx.can_write_hardware),
            )?;
        }
        if self.embedded && self.curve_editor_supported() && self.show_fan_settings_card() {
            let mut gear = Button::new("", ButtonVariant::IconOnly);
            gear.icon_key = Some("Lucide.Settings");
            gear.automation_id = "Fans.SettingsGear".to_string();
            gear.state = state_for(FanHit::Settings, false);
            gear.state.hovered |= self.settings_expanded;
            gear.draw(canvas, l.gear, theme, loc)?;
        }
        canvas.pop_clip();
        canvas.push_clip(if self.curve_editor_supported() {
            viewport.rect
        } else {
            left_clip
        });
        if !self.embedded || self.curve_editor_supported() {
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        }

        let muted = !self.editor_interactive();
        let opacity_pushed = muted
            && self.curve_editor_supported()
            && canvas.push_opacity_layer(card, Self::MUTED_EDITOR_OPACITY);
        let editor_disabled = muted || !ctx.can_write_hardware;
        if self.curve_editor_supported() {
            let switch = LabeledTabSwitcher {
                left_text: ctx.tr(StringKey::CPU_Fan).to_string(),
                right_text: ctx.tr(StringKey::GPU_Fan).to_string(),
                left_icon: Some("Lucide.Cpu"),
                right_icon: Some("Lucide.CircuitBoard"),
                selected_index: usize::from(self.sensor_tab == FanSensorTab::Gpu),
                left_state: state_for(FanHit::Sensor(FanSensorTab::Cpu), editor_disabled),
                right_state: state_for(FanHit::Sensor(FanSensorTab::Gpu), editor_disabled),
            };
            switch.draw_with_motion(
                canvas,
                l.sensors,
                theme,
                loc,
                &self.motion,
                NODE_FAN_SENSOR_TABS,
            )?;
            if self.embedded {
                let mut reset = Button::new("", ButtonVariant::IconOnly);
                reset.icon_key = Some("Lucide.RotateCcw");
                reset.state = state_for(FanHit::ResetCurves, !self.can_reset_curves(ctx));
                reset.draw_with_motion(
                    canvas,
                    l.reset_curves,
                    theme,
                    loc,
                    &self.motion,
                    NODE_CURVE_RESET,
                )?;
            }
            let handle_base = match self.sensor_tab {
                FanSensorTab::Cpu => NODE_FAN_HANDLE_CPU_BASE,
                FanSensorTab::Gpu => NODE_FAN_HANDLE_GPU_BASE,
            };
            draw_fan_curve_graph(
                self.active_canvas(),
                canvas,
                l.graph,
                theme,
                loc,
                Some((&self.motion, handle_base)),
            )?;
            if self.show_advanced_editor() {
                let mut adv = Button::new(
                    ctx.tr(StringKey::Advanced_Stage_Editor),
                    ButtonVariant::Standard,
                );
                adv.icon_key = Some("Lucide.ChevronRight");
                adv.automation_id = "Fans.AdvancedStageEditor".to_string();
                adv.state = state_for(FanHit::Advanced, editor_disabled);
                adv.draw(canvas, l.advanced, theme, loc)?;
            }
        } else if self.editor_interactive() {
            for (id, slider) in [
                (FanSlider::CpuBoost, &self.cpu_boost_slider),
                (FanSlider::GpuBoost, &self.gpu_boost_slider),
            ] {
                let mut slider = slider.clone();
                slider.automation_id = match id {
                    FanSlider::CpuBoost => "Fans.SliderCpuBoost",
                    FanSlider::GpuBoost => "Fans.SliderGpuBoost",
                    FanSlider::Hysteresis => "Fans.SliderHysteresis",
                    FanSlider::Response => "Fans.SliderResponse",
                }
                .to_string();
                slider.state = state_for(
                    FanHit::Slider(id),
                    editor_disabled || !self.slider_enabled(id),
                );
                let track = l.track(id);
                slider.draw(canvas, slider_header(track), track, theme, loc)?;
            }
        }
        if opacity_pushed {
            canvas.pop_opacity_layer();
        }

        let progress = self.reset_tip.progress(&self.motion);
        if progress > 0.005
            && self.can_reset_curves(ctx)
            && viewport.rect.intersect(l.reset_curves).is_some()
        {
            let max_width = (viewport.rect.width - 32.0).clamp(180.0, 320.0);
            let mut tip = Tooltip {
                text: ctx.tr(StringKey::Reset_Fan_Curves).to_string(),
                anchor: DipPoint::default(),
            };
            let size = tip.measure_size(canvas, max_width, loc)?;
            tip.anchor = Tooltip::anchor_below_or_above(
                l.reset_curves,
                size,
                viewport.rect,
                viewport.rect.y + Tooltip::TARGET_GAP,
            );
            tip.draw_animated(canvas, max_width, theme, loc, progress)?;
        }
        canvas.pop_clip();
        let settings_p = self.reveal_for(NODE_FAN_SETTINGS_REVEAL, self.settings_expanded, true);
        let draw_settings_card =
            self.show_fan_settings_card() && !l.settings.is_empty() && (!self.embedded || settings_p > 0.001);
        if self.embedded && draw_settings_card {
            preysense_ui::controls::DropdownPopup::draw_shadow(
                canvas,
                l.settings,
                theme,
                settings_p,
            )?;
        }
        canvas.push_clip(l.settings_clip);
        // Collapsible Fan Settings card (Custom Fan Control method / Hysteresis / Fan Response / CoolBoost)
        if draw_settings_card {
            let settings_card = l.settings;
            canvas.push_clip(settings_card);
            if self.embedded {
                canvas.fill_rounded_rect(settings_card, RadiiTokens::POPUP, theme.popup_bg)?;
            } else {
                canvas.fill_rounded_rect(settings_card, RadiiTokens::CARD, theme.card_bg)?;
            }
            let srw = settings_card.width - pad * 2.0;
            if !self.embedded {
                if self.pressed == Some(FanHit::Settings) {
                    canvas.fill_rounded_rect(
                        l.settings_header
                            .inset(preysense_ui::dpi::Thickness::uniform(4.0)),
                        RadiiTokens::CONTROL,
                        theme.button_second,
                    )?;
                } else if self.hover == Some(FanHit::Settings) {
                    canvas.fill_rounded_rect(
                        l.settings_header
                            .inset(preysense_ui::dpi::Thickness::uniform(4.0)),
                        RadiiTokens::CONTROL,
                        theme.button_hover,
                    )?;
                }
                draw_animated_chevron(
                    canvas,
                    DipRect::new(
                        settings_card.x + pad,
                        l.settings_header.center_y() - 7.0,
                        14.0,
                        14.0,
                    ),
                    settings_p,
                    theme.text_muted,
                )?;
            } else {
                preysense_ui::controls::ThemedIcon::stroke("Lucide.Fan").draw(
                    canvas,
                    DipRect::new(
                        settings_card.x + pad,
                        l.settings_header.center_y() - 7.0,
                        14.0,
                        14.0,
                    ),
                    theme.text_primary,
                )?;
            }
            let shdr_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                ctx.tr(StringKey::Fan_Settings),
                DipRect::new(
                    settings_card.x + pad + 20.0,
                    l.settings_header.center_y() - 12.0,
                    srw - 20.0,
                    24.0,
                ),
                &shdr_fmt,
                theme.text_primary,
                None,
            )?;
            if settings_p > 0.001 {
                let sy = l.settings_header.bottom();
                let clip_h = (settings_card.bottom() - sy).max(0.0);
                let tx = preysense_ui::controls::CollapsibleSection::push_body_transition(
                    canvas,
                    DipRect::new(settings_card.x, sy, settings_card.width, clip_h),
                    settings_p,
                );
                super::common::draw_separator(canvas, settings_card.x + pad, sy, srw, theme)?;

                if self.show_custom_method_row() {
                    let lbl_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_BODY,
                        TextWeight::Medium,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    let lbl_rect = DipRect::new(
                        l.method_row.x,
                        l.method_row.y,
                        (l.method_tabs.x - l.method_row.x - 10.0).max(0.0),
                        l.method_row.height,
                    );
                    let lbl_color = if ctx.can_write_hardware {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    };
                    canvas.draw_text(
                        ctx.tr(StringKey::Custom_Fan_Control),
                        lbl_rect,
                        &lbl_fmt,
                        lbl_color,
                        None,
                    )?;
                    let method_tabs = self.method_switch(self.hover, ctx);
                    if self.embedded {
                        method_tabs.draw_on_popup_with_motion(
                            canvas,
                            l.method_tabs,
                            theme,
                            loc,
                            &self.motion,
                            NODE_FAN_METHOD_SW,
                        )?;
                    } else {
                        method_tabs.draw_with_motion(
                            canvas,
                            l.method_tabs,
                            theme,
                            loc,
                            &self.motion,
                            NODE_FAN_METHOD_SW,
                        )?;
                    }
                }

                if self.show_software_settings() {
                    let mut hyst = self.hysteresis_slider.clone();
                    hyst.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
                    hyst.automation_id = "Fans.SliderHysteresis".to_string();
                    hyst.state = state_for(
                        FanHit::Slider(FanSlider::Hysteresis),
                        !ctx.can_write_hardware || !self.slider_enabled(FanSlider::Hysteresis),
                    );
                    let track = l.track(FanSlider::Hysteresis);
                    hyst.draw(canvas, slider_header(track), track, theme, loc)?;

                    let mut resp = self.response_slider.clone();
                    resp.title = ctx.tr(StringKey::Fan_Response).to_string();
                    resp.automation_id = "Fans.SliderResponse".to_string();
                    let resp_disabled =
                        !ctx.can_write_hardware || !self.slider_enabled(FanSlider::Response);
                    resp.state = state_for(FanHit::Slider(FanSlider::Response), resp_disabled);
                    let resp_idx = resp.draft_value.round().clamp(0.0, 2.0) as u8;
                    let resp_label = Self::response_label_for(i32::from(resp_idx), ctx);
                    let track = l.track(FanSlider::Response);
                    draw_index_slider(canvas, ctx, &resp, slider_header(track), track, resp_label)?;

                    // Discrete stop ticks at 0, 1, 2 aligned to exact slider rail thumb centers.
                    let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
                    let rail_left = track.x + inset;
                    let rail_width = (track.width - inset * 2.0).max(0.0);
                    let tick_y = track.bottom() - 2.0;
                    for stop in 0..3u8 {
                        let cx = rail_left + rail_width * (f32::from(stop) / 2.0);
                        let is_selected = stop == resp_idx;
                        let tick_color = if resp_disabled {
                            theme.text_muted.with_alpha(120)
                        } else if is_selected {
                            theme.accent
                        } else {
                            theme.text_muted
                        };
                        canvas.fill_rounded_rect(
                            DipRect::new(cx - 1.0, tick_y, 2.0, 5.0),
                            1.0,
                            tick_color,
                        )?;
                    }

                    // Clickable stop labels ("Fast", "Balanced", "Smooth") underneath each stop.
                    let stop_aligns = [
                        (0u8, TextAlign::Leading),
                        (1u8, TextAlign::Center),
                        (2u8, TextAlign::Trailing),
                    ];
                    for (stop, align) in stop_aligns {
                        let is_selected = stop == resp_idx;
                        let is_hovered =
                            !resp_disabled && self.hover == Some(FanHit::ResponseStop(stop));
                        let fg = if resp_disabled {
                            theme.text_muted
                        } else if is_selected || is_hovered {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        };
                        let fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CAPTION,
                            if is_selected {
                                TextWeight::SemiBold
                            } else {
                                TextWeight::Normal
                            },
                            loc,
                        )
                        .with_align(align, VerticalAlign::Center);
                        canvas.draw_text(
                            Self::response_label_for(i32::from(stop), ctx),
                            l.response_labels[usize::from(stop)],
                            &fmt,
                            fg,
                            None,
                        )?;
                    }
                }

                if self.supports_coolboost && !self.inline_coolboost() {
                    self.draw_coolboost_switch(
                        canvas,
                        l.coolboost,
                        ctx,
                        state_for(FanHit::CoolBoost, !ctx.can_write_hardware),
                    )?;
                }
                preysense_ui::controls::CollapsibleSection::pop_body_transition(canvas, tx);
            }
            canvas.pop_clip();
        }

        canvas.pop_clip();
        if !self.embedded {
            let progress = self
                .motion
                .popup_progress(NODE_PROFILE_POPUP, profile.popup_open);
            if profile.popup_open || progress > 0.001 {
                let hover = if profile.popup_open
                    && let Some(FanHit::Item(i)) = self.hover
                {
                    Some(i)
                } else {
                    None
                };
                self.popup(&l)
                    .draw_animated(canvas, ctx, &profile, hover, progress)?;
            }
        }
        if !self.embedded || self.curve_editor_supported() {
            viewport.draw_scrollbar(canvas, theme)?;
        }
        if self.embedded {
            return Ok(());
        }
        self.footer_surface(ctx)
            .draw(canvas, viewport.footer, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::views_hw::mode_settings::click;

    #[test]
    fn wmi_custom_boost_sliders_save_without_placeholder_curves() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.fan_mode = FanControlMode::Custom;
        v.supports_software_curve = false;
        v.supports_native_ec = false;
        let bounds = DipRect::new(0.0, 0.0, 560.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        let cpu = l.track(FanSlider::CpuBoost);
        let gpu = l.track(FanSlider::GpuBoost);
        click(&mut v, bounds, DipRect::new(cpu.x, cpu.y, 10.0, cpu.height));
        click(
            &mut v,
            bounds,
            DipRect::new(gpu.right() - 10.0, gpu.y, 10.0, gpu.height),
        );
        assert!(v.drain_actions().is_empty());
        let save = v.footer_surface(&ctx).action_rects(l.viewport.footer)[1];
        click(&mut v, bounds, save);
        assert!(
            matches!(v.drain_actions().as_slice(),[HwViewAction::SaveFanProfile{cpu_boost_pct:0,gpu_boost_pct:100,cpu_curve,gpu_curve,..}] if cpu_curve.is_empty() && gpu_curve.is_empty())
        );
    }
    #[test]
    fn profile_width_and_uia_follow_the_interactive_rectangles() {
        let mut view = FanCurveView::new();
        let ctx = HwViewContext::default();
        let origin = PxRect::new(40, 90, 600, 990);
        view.profile_dropdown
            .items
            .push("A long translated fan performance profile".to_owned());
        let layout = view.layout(DipRect::new(0.0, 0.0, 560.0, 900.0));
        let combo = view.profile_dropdown.combo_rect(layout.profile);
        assert!(combo.width > 180.0);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, origin);
        assert_eq!(
            store.get(1202).unwrap().bounds_screen_px,
            dip_rect_to_screen_px(combo, origin, ctx.dpi)
        );
        assert!(
            store.get(1203).unwrap().bounds_screen_px.right
                <= store.get(1204).unwrap().bounds_screen_px.left
        );
        assert!(
            store.get(1221).unwrap().bounds_screen_px.right
                < store.get(1222).unwrap().bounds_screen_px.left
        );
    }

    #[test]
    fn custom_graph_drag_and_save_use_same_profile_and_rendered_coordinates() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.cpu_canvas.points = vec![
            FanGraphPoint::software(0, 45, 0),
            FanGraphPoint::software(1, 65, 2800),
            FanGraphPoint::software(2, 85, 5800),
        ];
        v.gpu_canvas.points = vec![
            FanGraphPoint::software(0, 45, 0),
            FanGraphPoint::software(1, 65, 2600),
            FanGraphPoint::software(2, 85, 5400),
        ];
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        let combo = v.profile_dropdown.combo_rect(l.profile);
        click(&mut v, bounds, combo);
        assert!(v.profile_dropdown.popup_open);
        let first = DipRect::new(
            combo.x,
            combo.bottom() + 4.0,
            combo.width,
            SpacingTokens::DROPDOWN_HEIGHT,
        );
        click(&mut v, bounds, first);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectPerformanceMode(PowerMode::Eco)]
        );
        let modes = l.modes;
        click(
            &mut v,
            bounds,
            DipRect::new(
                modes.right() - modes.width / 3.0,
                modes.y,
                modes.width / 3.0,
                modes.height,
            ),
        );
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectFanMode(FanControlMode::Custom)]
        );
        let l = v.layout(bounds);
        let plot = v.cpu_canvas.plot_rect(l.graph);
        let start = v.cpu_canvas.handle_position(plot, &v.cpu_canvas.points[0]);
        let end = DipPoint::new(
            v.cpu_canvas.temp_to_x(plot, 20),
            v.cpu_canvas.value_to_y(plot, 1700),
        );
        assert!(v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
        assert!(v.handle_pointer_move(end, bounds, &ctx));
        assert_eq!(v.cpu_canvas.points[0], FanGraphPoint::software(0, 20, 1700));
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert!(v.drain_actions().is_empty());
        let save = v.footer_surface(&ctx).action_rects(l.viewport.footer)[1];
        click(&mut v, bounds, save);
        assert!(
            matches!(v.drain_actions().as_slice(),[HwViewAction::SaveFanProfile{mode:PowerMode::Eco,fan_mode:FanControlMode::Custom,cpu_curve,..}] if cpu_curve[0]==(20,1700))
        );
        assert!(v.handle_pointer_down(end, MouseButton::Right, bounds, &ctx));
        assert_eq!(v.cpu_canvas.points.len(), 2);
        assert_eq!(v.gpu_canvas.points.len(), 3);
        let new_point = DipPoint::new(
            v.cpu_canvas.temp_to_x(plot, 75),
            v.cpu_canvas.value_to_y(plot, 3400),
        );
        for _ in 0..2 {
            v.handle_pointer_down(new_point, MouseButton::Left, bounds, &ctx);
            v.handle_pointer_up(new_point, MouseButton::Left, bounds, &ctx);
        }
        // As in C#, insertion preserves the current curve regardless of pointer height.
        assert_eq!(v.cpu_canvas.points[1], FanGraphPoint::software(1, 75, 4300));
        assert_eq!(v.gpu_canvas.points[1], FanGraphPoint::software(1, 65, 2600));
        click(
            &mut v,
            bounds,
            DipRect::new(
                l.sensors.center_x(),
                l.sensors.y,
                l.sensors.width / 2.0,
                l.sensors.height,
            ),
        );
        assert_eq!(v.sensor_tab, FanSensorTab::Gpu);
    }

    #[test]
    fn graph_shortcuts_snap_restore_deselect_and_edit_only_the_focused_curve() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.fan_mode = FanControlMode::Custom;
        let original = FanGraphPoint::software(0, 34, 1250);
        view.cpu_canvas.points = vec![original, FanGraphPoint::software(1, 80, 4000)];
        view.gpu_canvas.points = view.cpu_canvas.points.clone();
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let graph = view.layout(bounds).graph;
        let plot = view.cpu_canvas.plot_rect(graph);
        let start = view.cpu_canvas.handle_position(plot, &original);
        let end = DipPoint::new(
            view.cpu_canvas.temp_to_x(plot, 47),
            view.cpu_canvas.value_to_y(plot, 1900),
        );
        assert!(!view.handle_key_down(0x27, &ctx));
        assert!(view.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
        view.change_snap(false, &ctx);
        assert!(view.handle_pointer_move(end, bounds, &ctx));
        let free = view.cpu_canvas.points[0];
        assert!(view.handle_key_down(0x10, &ctx));
        assert_eq!(
            view.cpu_canvas.points[0],
            FanGraphPoint::software(0, 50, 2040)
        );
        assert!(view.handle_key_up(0x10, &ctx));
        assert_eq!(view.cpu_canvas.points[0], free);
        assert!(view.handle_key_down(0x1b, &ctx));
        view.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_eq!(view.cpu_canvas.points[0], original);
        assert_eq!(view.cpu_canvas.selected_stage, Some(0));
        assert!(view.handle_key_down(0x1b, &ctx));
        assert_eq!(view.cpu_canvas.selected_stage, None);
        assert!(view.handle_key_down(0x27, &ctx));
        assert_eq!(view.cpu_canvas.selected_stage, Some(0));
        assert!(view.handle_key_down(0x26, &ctx));
        assert_eq!(view.cpu_canvas.points[0].value, 1300);
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.cpu_canvas.points[0], original);
        assert_eq!(view.gpu_canvas.points[0], original);
        assert!(view.handle_key_down(0x2e, &ctx));
        assert_eq!(view.cpu_canvas.points.len(), 1);
        assert_eq!(view.gpu_canvas.points.len(), 2);
        assert_eq!(view.gpu_canvas.points[0], original);
        // Ctrl+Z undoes the most recent edit (restoring the deleted point).
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.cpu_canvas.points.len(), 2);
        assert_eq!(view.cpu_canvas.points[0], original);
        assert_eq!(view.cpu_canvas.selected_stage, Some(0));
        assert!(!view.curve_shortcut(0x5a, true, false, &ctx));
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn software_delete_and_cancel_respect_focus_and_keep_redo_until_an_edit() {
        let mut ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.fan_mode = FanControlMode::Custom;
        let point = FanGraphPoint::software(0, 40, 1500);
        view.cpu_canvas.points = vec![point, FanGraphPoint::software(1, 80, 4000)];
        view.cpu_canvas.selected_stage = Some(0);
        assert!(!view.curve_shortcut(0x08, false, false, &ctx));
        view.graph_focused = true;
        assert!(view.curve_shortcut(0x08, false, false, &ctx));
        assert_eq!(view.cpu_canvas.points.len(), 1);
        ctx.can_write_hardware = false;
        assert!(!view.curve_shortcut(0x5a, true, false, &ctx));
        ctx.can_write_hardware = true;
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));

        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let plot = view.cpu_canvas.plot_rect(view.layout(bounds).graph);
        let start = view.cpu_canvas.handle_position(plot, &point);
        let end = DipPoint::new(start.x + 20.0, start.y - 15.0);
        assert!(view.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_move(end, bounds, &ctx));
        assert!(view.curve_shortcut(0x1b, false, false, &ctx));
        assert_eq!(view.cpu_canvas.points[0], point);
        assert!(view.curve_shortcut(0x59, true, false, &ctx));
        assert_eq!(view.cpu_canvas.points.len(), 1);
        assert!(view.undo_last_curve_edit());
        view.load_profile_points(&Default::default());
        assert!(!view.redo_curve_edit());
    }

    #[test]
    fn history_undoes_right_click_delete_add_and_drag_across_tabs() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.fan_mode = FanControlMode::Custom;
        let p0 = FanGraphPoint::software(0, 40, 1500);
        let p1 = FanGraphPoint::software(1, 80, 4000);
        view.cpu_canvas.points = vec![p0, p1];
        view.gpu_canvas.points = vec![p0, p1];
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let graph = view.layout(bounds).graph;
        let plot = view.cpu_canvas.plot_rect(graph);

        // Right-click deleting a point focuses the graph so Ctrl+Z undoes immediately.
        let p0_pos = view.cpu_canvas.handle_position(plot, &p0);
        assert!(view.handle_pointer_down(p0_pos, MouseButton::Right, bounds, &ctx));
        assert_eq!(view.cpu_canvas.points.len(), 1);
        assert!(view.unsaved_custom_draft);
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.cpu_canvas.points, vec![p0, p1]);
        assert!(!view.unsaved_custom_draft);

        // Dragging a point records one undo step regardless of multiple moves.
        let mid = DipPoint::new(
            view.cpu_canvas.temp_to_x(plot, 50),
            view.cpu_canvas.value_to_y(plot, 2100),
        );
        let end = DipPoint::new(
            view.cpu_canvas.temp_to_x(plot, 55),
            view.cpu_canvas.value_to_y(plot, 2500),
        );
        assert!(view.handle_pointer_down(p0_pos, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_move(mid, bounds, &ctx));
        assert!(view.handle_pointer_move(end, bounds, &ctx));
        view.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_ne!(view.cpu_canvas.points[0], p0);

        // Adding a point on GPU then switching back to CPU and undoing restores tab & points.
        view.sensor_tab = FanSensorTab::Gpu;
        assert!(view.add_software_point(60, 2600));
        assert_eq!(view.gpu_canvas.points.len(), 3);
        view.sensor_tab = FanSensorTab::Cpu;
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.sensor_tab, FanSensorTab::Gpu);
        assert_eq!(view.gpu_canvas.points, vec![p0, p1]);
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.sensor_tab, FanSensorTab::Cpu);
        assert_eq!(view.cpu_canvas.points, vec![p0, p1]);
        assert!(!view.curve_shortcut(0x5a, true, false, &ctx));

        // Ctrl+Y replays the CPU drag, Ctrl+Shift+Z replays the GPU addition.
        assert!(view.curve_shortcut(0x59, true, false, &ctx));
        assert_eq!(view.sensor_tab, FanSensorTab::Cpu);
        assert_ne!(view.cpu_canvas.points[0], p0);
        assert!(view.curve_shortcut(0x5a, true, true, &ctx));
        assert_eq!(view.sensor_tab, FanSensorTab::Gpu);
        assert_eq!(view.gpu_canvas.points.len(), 3);
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));
        assert!(view.remove_point(0));
        assert!(!view.curve_shortcut(0x59, true, false, &ctx));
        assert!(view.curve_shortcut(0x5a, true, false, &ctx));

        // Saving clears both history stacks.
        view.click_save();
        assert!(!view.curve_shortcut(0x59, true, false, &ctx));
        assert!(!view.curve_shortcut(0x5a, true, false, &ctx));
    }

    #[test]
    fn firmware_pointer_preserves_stage_zero_and_opens_editor() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.fan_mode = FanControlMode::Custom;
        v.select_fan_method(FanControlMethod::NativeEc);
        v.drain_actions();
        v.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(2200),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        let plot = v.cpu_canvas.plot_rect(l.graph);
        let first = v.cpu_canvas.handle_position(plot, &v.cpu_canvas.points[0]);
        let end = DipPoint::new(plot.right(), plot.bottom());
        v.handle_pointer_down(first, MouseButton::Left, bounds, &ctx);
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_eq!(v.cpu_canvas.points[0], FanGraphPoint::firmware_lead_in(0));
        assert!(!v.handle_key_down(0x2e, &ctx));
        assert_eq!(
            v.cpu_canvas
                .hit_test_handle(l.graph, DipPoint::new(plot.right(), plot.y)),
            None
        );
        click(&mut v, bounds, l.advanced);
        assert_eq!(v.drain_actions(), [HwViewAction::OpenNativeEcStageEditor]);
    }

    #[test]
    fn fan_settings_emit_on_release() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.supports_coolboost = true;
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        click(&mut v, bounds, l.settings_header);
        assert!(v.handle_mouse_wheel(DipPoint::new(100.0, 300.0), -20.0, bounds, &ctx));
        let l = v.layout(bounds);
        for id in [FanSlider::Hysteresis, FanSlider::Response] {
            let r = l.track(id);
            let pt = DipPoint::new(r.x + 1.0, r.center_y());
            v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx);
            let end = DipPoint::new(r.right(), r.center_y());
            v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        }
        click(&mut v, bounds, switch_rect(l.coolboost));
        let reset = v.footer_surface(&ctx).action_rects(l.viewport.footer)[0];
        click(&mut v, bounds, reset);
        assert_eq!(
            v.drain_actions(),
            [
                HwViewAction::SetFanHysteresis(5),
                HwViewAction::SetFanResponseLevel(2),
                HwViewAction::SetCoolBoost(true),
                HwViewAction::ResetFanProfile(PowerMode::Balanced)
            ]
        );
    }
    #[test]
    fn enforces_0_rpm_fixed_0_100c_stage_0_lock_and_stage_11_exclusion() {
        let mut view = FanCurveView::new();
        assert_eq!(view.spec().width_dip, 560);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.spec().automation_id, automation_ids::fans::WINDOW);

        // Software allows 0 RPM and fixed 0-100C X-axis.
        assert_eq!(view.cpu_canvas.plot_min_celsius(), 0);
        assert_eq!(view.cpu_canvas.plot_max_celsius(), 100);
        assert_eq!(view.cpu_canvas.points[0].value, 0);
        assert!(view.add_software_point(55, 0));
        // Removing Software first point succeeds while another remains.
        assert!(view.remove_point(0));

        // Switch to Firmware: Stage 0 non-deletable, Stage 11 excluded from main graph.
        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(0),
            FanGraphPoint::firmware_stage(1, 50, 2200),
            FanGraphPoint::firmware_stage(10, 95, 6200),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        assert!(!view.remove_point(0));
        assert!(!view.cpu_canvas.is_plottable(&view.cpu_canvas.points[3]));
        view.open_advanced_stage_editor();
        assert!(
            view.drain_actions()
                .iter()
                .any(|a| matches!(a, HwViewAction::OpenNativeEcStageEditor))
        );
    }

    #[test]
    fn save_excludes_stage_11_from_curve_payload_and_preserves_0_rpm() {
        let mut view = FanCurveView::new();
        view.select_fan_mode(FanControlMode::Custom);
        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(0),
            FanGraphPoint::firmware_stage(1, 50, 0),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        view.click_save();
        let saved = view
            .drain_actions()
            .into_iter()
            .find_map(|a| match a {
                HwViewAction::SaveFanProfile { cpu_curve, .. } => Some(cpu_curve),
                _ => None,
            })
            .expect("SaveFanProfile emitted");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].1, 0);
        assert_eq!(saved[1].1, 0);
    }

    #[test]
    fn save_keeps_software_pairs_aligned_above_100c() {
        let mut view = FanCurveView::new();
        view.supports_software_curve = true;
        view.fan_method = FanControlMethod::Software;
        view.cpu_canvas.points = vec![
            FanGraphPoint::software(0, 50, 1000),
            FanGraphPoint::software(1, 105, 3000),
            FanGraphPoint::software(2, 110, 4000),
        ];
        view.gpu_canvas.points = vec![
            FanGraphPoint::software(0, 45, 900),
            FanGraphPoint::software(1, 80, 2500),
            FanGraphPoint::software(2, 90, 3500),
        ];
        view.click_save();
        let (cpu, gpu) = view
            .drain_actions()
            .into_iter()
            .find_map(|a| match a {
                HwViewAction::SaveFanProfile {
                    cpu_curve,
                    gpu_curve,
                    ..
                } => Some((cpu_curve, gpu_curve)),
                _ => None,
            })
            .expect("SaveFanProfile emitted");
        assert_eq!(cpu, vec![(50, 1000), (105, 3000), (110, 4000)]);
        assert_eq!(gpu, vec![(45, 900), (80, 2500), (90, 3500)]);
    }

    #[test]
    fn gates_native_ec_method_and_editor_on_capability_and_locks_stage_0() {
        let mut view = FanCurveView::new();
        view.supports_native_ec = false;
        view.select_fan_method(FanControlMethod::NativeEc);
        assert_eq!(view.fan_method, FanControlMethod::Software);
        view.open_advanced_stage_editor();
        assert!(view.drain_actions().is_empty());

        view.supports_native_ec = true;
        view.open_advanced_stage_editor(); // blocked while still in Software mode
        assert!(view.drain_actions().is_empty());

        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint {
                stage: 0,
                temperature_c: 0,
                value: 1500,
                is_lead_in: false,
            },
            FanGraphPoint::firmware_stage(1, 50, 2200),
        ];
        assert!(!view.remove_point(0));
    }

    #[test]
    fn discovery_quiet_shows_only_real_stages_on_each_channel() {
        use preysense_core::fans::references::DiscoveryFanReference;
        for group in 0..4 {
            let table = DiscoveryFanReference::get_factory_table(PowerMode::Quiet.to_wmi_byte(), group).unwrap();
            let mut view = FanCurveView::new();
            view.set_factory_table(Some(&table), None);
            let [cpu, gpu] = view.software_points(&Default::default());
            assert_eq!(cpu.len(), table.get_editable_control_temperatures(false).len());
            assert_eq!(gpu.len(), table.get_editable_control_temperatures(true).len());
            assert!(cpu.len() < gpu.len());
        }
    }

    #[test]
    fn default_software_cooling_points_and_clean_rpm_ticks_match_contract() {
        // Generic defaults match C# FanCurveProfile.GenericDefaultTemperatures ([50,60,70,80,90], 0% / 0 RPM).
        let generic = create_default_software_cooling_points(None, None);
        assert_eq!(generic.len(), 5);
        assert_eq!(
            generic.iter().map(|p| p.cpu_temp_c).collect::<Vec<_>>(),
            vec![50, 60, 70, 80, 90]
        );
        assert!(generic.iter().all(|p| p.cooling_percent == 0));

        // Verified PHN16S-71 EC 1.08 factory table produces coupled points with 0 RPM lead-in allowed.
        let table = preysense_core::fans::references::FactoryFanReference::get_table(1, 0)
            .expect("PHN16S-71 Balanced table");
        let caps = FanHardwareCapabilities::phn16s71_ec108();
        let pts = create_default_software_cooling_points(Some(&table), Some(&caps));
        assert!(pts.len() >= 4);
        assert_eq!(pts[0].cpu_target_rpm, Some(0));
        assert_eq!(pts[0].gpu_target_rpm, Some(0));
        assert!(pts.windows(2).all(|w| w[0].cpu_temp_c < w[1].cpu_temp_c));
        assert!(pts.windows(2).all(|w| w[0].gpu_temp_c < w[1].gpu_temp_c));
    }

    #[test]
    fn rpm_sections_are_equal_for_every_ceiling() {
        for ceiling in [3000, 6000, 6100, 6400, 6800, 6733] {
            let ticks: Vec<_> = rpm_grid(ceiling).collect();
            assert_eq!(ticks.first(), Some(&(0.0, 0)));
            assert_eq!(ticks.last(), Some(&(1.0, ceiling)));
            for pair in ticks.windows(2) {
                assert!((pair[1].0 - pair[0].0 - 0.1).abs() < 0.00001);
                assert!(((pair[1].1 - pair[0].1) as f32 - ceiling as f32 / 10.0).abs() < 1.0);
            }
        }
    }

    #[test]
    fn factory_table_sets_real_component_max_rpm_across_families() {
        use preysense_core::fans::references::{
            CompassFanReference, DiscoveryFanReference, FactoryFanReference, MacanFanReference,
        };
        let mut view = FanCurveView::new();

        // PHN16S-71 Variant 0 and Variant 1 resolve from table terminal ceilings.
        for (variant, exp_cpu, exp_gpu) in [(0, 6800, 6400), (1, 4850, 4900)] {
            let table = FactoryFanReference::get_table(PowerMode::Turbo.to_wmi_byte(), variant)
                .unwrap();
            view.set_factory_table(
                Some(&table),
                Some(&FanHardwareCapabilities::phn16s71_ec108()),
            );
            assert_eq!(view.cpu_canvas.max_rpm, exp_cpu);
            assert_eq!(view.gpu_canvas.max_rpm, exp_gpu);
            assert_eq!(view.cpu_canvas.max_editable_y, Some(exp_cpu));
            assert_eq!(view.gpu_canvas.max_editable_y, Some(exp_gpu));
        }

        // PHN16-73 Macan groups resolve their distinct real ceilings.
        for (group, exp_cpu, exp_gpu) in [
            (0, 6350, 6150),
            (1, 6400, 6150),
            (2, 5100, 5150),
            (3, 5070, 5120),
        ] {
            let table =
                MacanFanReference::get_factory_table(PowerMode::Turbo.to_wmi_byte(), group)
                    .unwrap();
            view.set_factory_table(
                Some(&table),
                Some(&FanHardwareCapabilities::phn1673_ec108()),
            );
            assert_eq!(view.cpu_canvas.max_rpm, exp_cpu);
            assert_eq!(view.gpu_canvas.max_rpm, exp_gpu);
        }

        // Compass (PHN16-71 ZGRJ) Balanced preserves 6436/6100 instead of 3350/3400.
        let compass =
            FactoryFanReference::create_compass_table(PowerMode::Balanced.to_wmi_byte(), None)
                .unwrap();
        view.set_factory_table(
            Some(&compass),
            Some(&FanHardwareCapabilities::phn1671_ec105()),
        );
        assert_eq!(
            view.cpu_canvas.max_rpm,
            CompassFanReference::MAX_DEFENSIBLE_CPU_RPM
        );
        assert_eq!(
            view.gpu_canvas.max_rpm,
            CompassFanReference::MAX_DEFENSIBLE_GPU_RPM
        );

        // Discovery Quiet preserves 5900/6100.
        let discovery =
            DiscoveryFanReference::get_factory_table(PowerMode::Quiet.to_wmi_byte(), 0).unwrap();
        view.set_factory_table(
            Some(&discovery),
            Some(&FanHardwareCapabilities::discovery_ec106()),
        );
        assert_eq!(view.cpu_canvas.max_rpm, DiscoveryFanReference::MAX_CPU_RPM);
        assert_eq!(view.gpu_canvas.max_rpm, DiscoveryFanReference::MAX_GPU_RPM);
    }

    #[test]
    fn method_switch_keeps_paired_drafts_separate_until_profile_reload() {
        let mut view = FanCurveView::new();
        let table = preysense_core::fans::references::FactoryFanReference::get_table(1, 0).unwrap();
        view.set_factory_table(
            Some(&table),
            Some(&FanHardwareCapabilities::phn16s71_ec108()),
        );
        view.load_profile_points(&Default::default());
        view.cpu_canvas.points[0] = FanGraphPoint::software(0, 29, 1550);
        view.gpu_canvas.points[0] = FanGraphPoint::software(0, 33, 1850);
        view.cpu_canvas.selected_stage = Some(0);
        view.select_fan_method(FanControlMethod::NativeEc);
        assert_eq!(view.cpu_canvas.selected_stage, None);
        assert_eq!(
            view.cpu_canvas.points[0],
            FanGraphPoint::firmware_lead_in(0)
        );
        view.gpu_canvas.points[0].value = 900;
        view.select_fan_method(FanControlMethod::Software);
        assert_eq!(
            view.cpu_canvas.points[0],
            FanGraphPoint::software(0, 29, 1550)
        );
        assert_eq!(
            view.gpu_canvas.points[0],
            FanGraphPoint::software(0, 33, 1850)
        );
        view.select_fan_method(FanControlMethod::NativeEc);
        assert_eq!(
            view.gpu_canvas.points[0],
            FanGraphPoint::firmware_lead_in(900)
        );
        view.load_profile_points(&Default::default());
        assert_eq!(
            view.gpu_canvas.points[0],
            FanGraphPoint::firmware_lead_in(0)
        );
        view.select_fan_method(FanControlMethod::Software);
        assert_ne!(
            view.cpu_canvas.points[0],
            FanGraphPoint::software(0, 29, 1550)
        );
    }

    #[test]
    fn embedded_reset_is_one_undoable_fan_edit_until_the_workspace_saves() {
        use preysense_core::fans::references::FactoryFanReference;
        let ctx = HwViewContext::default();
        let mut view = crate::views_hw::TuningWorkspace::new();
        view.set_motion_allowed(false);
        view.tuning.set_pl1_manual(Some(85));
        let table =
            FactoryFanReference::create_compass_table(PowerMode::Balanced.to_wmi_byte(), None)
                .unwrap();
        view.fans
            .set_factory_table(Some(&table), Some(&FanHardwareCapabilities::phn1671_ec105()));
        view.fans.fan_mode = FanControlMode::Custom;
        view.fans.load_profile_points(&Default::default());
        view.fans.hysteresis_slider.set_value_from_code(4.0);
        view.fans.response_slider.set_value_from_code(2.0);
        view.fans.sensor_tab = FanSensorTab::Gpu;
        let cpu = view.fans.cpu_canvas.points.clone();
        let gpu = view.fans.gpu_canvas.points.clone();
        let firmware = view.fans.other_curve.clone();
        view.fans.cpu_canvas.points[0].value = 3210;
        view.fans.gpu_canvas.points[0].value = 3160;

        let origin = PxRect::new(0, 0, 1056, 800);
        let bounds = ctx.client_bounds(origin);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, origin);
        store.validate_integrity().unwrap();
        let reset = view.fans.layout(bounds).reset_curves;
        assert_eq!(
            store.hit_test_screen(reset.center_x().into(), reset.center_y().into()),
            Some(1231)
        );
        click(&mut view, bounds, reset);
        assert_eq!(view.fans.reset_tip.progress(&view.fans.motion), 1.0);
        assert!(view.drain_actions().is_empty());
        assert!(view.fans.unsaved_custom_draft);
        assert_eq!(view.fans.sensor_tab, FanSensorTab::Gpu);
        assert_eq!(view.fans.cpu_canvas.points, cpu);
        assert_eq!(view.fans.gpu_canvas.points, gpu);
        assert_eq!(view.fans.other_curve, firmware);
        assert_eq!(view.tuning.pl1_row.watts, Some(85));
        assert!(view.fans.curve_shortcut(0x5a, true, false, &ctx));
        assert_eq!(view.fans.cpu_canvas.points[0].value, 3210);
        assert_eq!(view.fans.gpu_canvas.points[0].value, 3160);
        assert!(!view.fans.unsaved_custom_draft);

        assert!(view.fans.curve_shortcut(0x59, true, false, &ctx));
        assert_eq!(view.fans.cpu_canvas.points, cpu);
        assert_eq!(view.fans.gpu_canvas.points, gpu);
        let save = store.get(1021).unwrap().bounds_screen_px;
        click(&mut view, bounds, ctx.dpi.px_to_dip_rect(save));
        assert_eq!(view.fans.reset_tip.progress(&view.fans.motion), 0.0);
        assert!(matches!(view.drain_actions().as_slice(), [
            HwViewAction::SaveTuningProfile { pl1_watts: Some(85), .. },
            HwViewAction::SaveFanProfile {
                method: FanControlMethod::Software, fan_mode: FanControlMode::Custom,
                hysteresis_c: 4, response_level: 2, cpu_curve, gpu_curve, ..
            }
        ] if cpu_curve[0].1 == cpu[0].value && gpu_curve[0].1 == gpu[0].value));
    }

    #[test]
    fn firmware_reset_saves_factory_stages_and_undo_restores_previous_draft() {
        for profile in preysense_core::fans::FanHardwareProfileRegistry::all_profiles() {
            if let Some(table) = profile.get_factory_table(PowerMode::Balanced.to_wmi_byte(), 0) {
                check_firmware_reset(table, profile.capabilities);
            }
        }
    }

    fn check_firmware_reset(table: FactoryFanTable, caps: FanHardwareCapabilities) {
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.fan_mode = FanControlMode::Custom;
        view.fan_method = FanControlMethod::NativeEc;
        view.set_factory_table(Some(&table), Some(&caps));
        view.load_profile_points(&Default::default());
        if !table.layout.terminal_permissions.is_terminal_custom_ceiling {
            for canvas in [&view.cpu_canvas, &view.gpu_canvas] {
                assert_eq!(canvas.max_editable_y, Some(canvas.max_rpm));
            }
        }
        view.cpu_canvas.points[0].value += 1;
        let saved = view.packed_firmware_draft().unwrap();
        view.reload_firmware(&preysense_config::schema::ModeFanProfile {
            native_stages: Some(*saved),
            ..Default::default()
        });
        let previous = view.firmware_draft.clone();
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let reset = view.layout(bounds).reset_curves;
        click(&mut view, bounds, reset);
        assert_eq!(view.firmware_draft.as_ref(), Some(&table));
        assert!(view.undo_last_curve_edit());
        assert_eq!(view.firmware_draft, previous);
        assert!(view.packed_firmware_draft().is_none());
        click(&mut view, bounds, reset);
        view.click_save();
        let actions = view.drain_actions();
        let [HwViewAction::SaveFanProfile { native_stages: Some(saved), .. }] = actions.as_slice()
        else {
            panic!("missing factory stages")
        };
        // Some factory references omit the diagnostic raw_hex string.
        // Compare the encoded records, including protected fields and ceilings.
        let encoded = |t: &FactoryFanTable| {
            preysense_core::fans::NativeFanTableBinaryCodec::encode_stages(
                &t.stages,
                t.layout.record_count,
                t.layout.record_size,
                t.layout.table_size_bytes(),
                t.layout.has_filter_flag,
            )
        };
        let reloaded = view.firmware_table(Some(saved)).unwrap();
        assert_eq!(
            encoded(&reloaded),
            encoded(&table),
            "{}",
            table.layout.layout_id
        );
    }

    #[test]
    fn embedded_reset_matches_localized_uia_bounds_and_write_access() {
        use preysense_core::fans::references::FactoryFanReference;
        use preysense_ui::dpi::DpiScale;
        let mut view = crate::views_hw::TuningWorkspace::new();
        let table = FactoryFanReference::get_table(view.selected_mode().to_wmi_byte(), 0).unwrap();
        view.fans
            .set_factory_table(Some(&table), Some(&FanHardwareCapabilities::phn16s71_ec108()));
        for dpi in [96, 120, 144, 168, 192].map(DpiScale::uniform) {
            let origin = dpi.dip_to_px_rect(DipRect::new(40.0, 32.0, 1056.0, 800.0));
            for locale in preysense_i18n::Locale::ALL {
                for (mode, can_write_hardware) in [
                    (FanControlMode::Auto, true),
                    (FanControlMode::Max, true),
                    (FanControlMode::Custom, false),
                    (FanControlMode::Custom, true),
                ] {
                    view.fans.fan_mode = mode;
                    let ctx = HwViewContext {
                        dpi,
                        locale,
                        can_write_hardware,
                        ..Default::default()
                    };
                    let mut store = UiaTreeStore::new(Default::default(), 1);
                    view.register_uia(&mut store, &ctx, origin);
                    let node = store.get(1231).unwrap();
                    let layout = view.fans.layout(ctx.client_bounds(origin));
                    let reset = layout.reset_curves;
                    let pt = DipPoint::new(reset.center_x(), reset.center_y());
                    let enabled = can_write_hardware && mode == FanControlMode::Custom;
                    assert_eq!(node.name, ctx.tr(StringKey::Reset_Fan_Curves));
                    assert_eq!(node.is_enabled, enabled);
                    assert_eq!(node.bounds_screen_px, dip_rect_to_screen_px(reset, origin, dpi));
                    let gpu = store.get(1224).unwrap();
                    assert!(gpu.bounds_screen_px.right < node.bounds_screen_px.left);
                    assert_eq!(
                        view.fans.hit(pt, &layout, &ctx),
                        enabled.then_some(FanHit::ResetCurves)
                    );
                }
            }
        }
    }

    #[test]
    fn embedded_curve_plot_fills_card_width_and_aligns_with_sensor_switch() {
        let mut view = FanCurveView::new();
        view.embedded = true;
        for width in [353.0, 404.0, 548.0, 780.0, 1000.0] {
            let right = DipRect::new(480.0, 112.0, width, 580.0);
            view.slots.set(Some(FanSlots {
                controls: DipRect::ZERO,
                clip: DipRect::ZERO,
                right,
            }));
            let l = view.layout(right);
            let plot = view.active_canvas().plot_rect(l.graph);
            assert!(
                (l.sensors.x - l.graph.x).abs() < 0.5,
                "CPU/GPU selector and chart container should align horizontally at width {width}"
            );
            assert!(
                (l.reset_curves.right() - l.graph.right()).abs() < 0.5,
                "reset button and chart container right edges should align at width {width}"
            );
            assert_eq!(l.reset_curves.x - l.sensors.right(), SpacingTokens::CONTROL_GAP);
            assert_eq!(l.reset_curves.width, l.sensors.height);
            assert_eq!(l.reset_curves.height, l.sensors.height);
            assert!((l.sensors.x - l.editor.x - 14.0).abs() < 0.5);
            assert!((l.editor.right() - l.reset_curves.right() - 14.0).abs() < 0.5);
            assert!((l.graph.y - l.sensors.bottom() - 10.0).abs() < 0.5);
            assert!(plot.right() <= l.graph.right() - 15.5);
            assert!(l.gear.is_empty());
            assert!(l.graph.bottom() <= l.editor.bottom() - 13.5);
        }
    }

    #[test]
    fn fan_method_hover_uses_one_labeled_track_across_both_halves() {
        use preysense_ui::motion::{AnimatedProperty, TrackKey};
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.set_motion_allowed(true);
        let left = Some(FanHit::Method(FanControlMethod::Software));
        let right = Some(FanHit::Method(FanControlMethod::NativeEc));
        let sw = view.method_switch(left, &ctx);
        assert!(sw.has_option_labels());
        let key = TrackKey::new(NODE_FAN_METHOD_SW, AnimatedProperty::Background);
        let rest = sw.target_popup_track_bg(sw.checked, InteractionState::default(), &ctx.theme);
        let hover = sw.target_popup_track_bg(sw.checked, sw.state, &ctx.theme);
        assert_ne!(rest, hover);
        view.animate_hover_change(None, left, &ctx);
        assert_eq!(view.motion.current_color(key), Some(rest));
        view.poll_motion(Instant::now() + std::time::Duration::from_millis(200));
        for _ in 0..4 {
            view.animate_hover_change(left, right, &ctx);
            view.animate_hover_change(right, left, &ctx);
            assert_eq!(view.motion.active_count(), 0);
        }
        view.animate_hover_change(left, None, &ctx);
        assert_eq!(view.motion.current_color(key), Some(hover));
        view.handle_pointer_leave();
        assert!(view.next_deadline().is_none());
    }

    #[test]
    fn method_selector_response_stops_factory_setter_and_expander_motion_work() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.motion.set_animations_allowed(true);
        let table = preysense_core::fans::references::FactoryFanReference::get_table(1, 0)
            .expect("PHN16S-71 Balanced table");
        let caps = FanHardwareCapabilities::phn16s71_ec108();
        assert!(v.cpu_canvas.points.iter().all(|p| p.value == 0));
        v.set_factory_table(Some(&table), Some(&caps));
        assert!(!v.cpu_canvas.factory_points.is_empty());
        assert!(!v.gpu_canvas.factory_points.is_empty());
        assert!(
            v.cpu_canvas.points.iter().any(|p| p.value > 0),
            "default software curve should hydrate from factory RPM table instead of staying flat 0%"
        );
        assert!(v.gpu_canvas.points.iter().any(|p| p.value > 0));
        // Once hydrated, subsequent factory syncs must preserve an explicit user 0 RPM curve.
        for p in &mut v.cpu_canvas.points {
            p.value = 0;
        }
        for p in &mut v.gpu_canvas.points {
            p.value = 0;
        }
        v.set_factory_table(Some(&table), Some(&caps));
        assert!(v.cpu_canvas.points.iter().all(|p| p.value == 0));

        let bounds = DipRect::new(0.0, 0.0, 560.0, 960.0);

        // Expand Fan Settings -> animates smoothly over 165ms ease-out, then settles idle.
        let l = v.layout(bounds);
        click(&mut v, bounds, l.settings_header);
        assert!(v.settings_expanded);
        assert!(v.next_deadline().is_some());
        assert!(v.poll_motion(Instant::now() + std::time::Duration::from_millis(200)));
        assert!(v.next_deadline().is_none());

        // Fan Response label is friendly ("Balanced", never "1 · Balanced") and stop labels are clickable.
        assert_eq!(v.response_label(&ctx), ctx.tr(StringKey::Balanced));
        let l = v.layout(bounds);
        click(&mut v, bounds, l.response_labels[0]);
        assert_eq!(v.response_label(&ctx), ctx.tr(StringKey::Fan_Response_Fast));
        click(&mut v, bounds, l.response_labels[2]);
        assert_eq!(
            v.response_label(&ctx),
            ctx.tr(StringKey::Fan_Response_Smooth)
        );
        assert_eq!(
            v.drain_actions(),
            [
                HwViewAction::SetFanResponseLevel(0),
                HwViewAction::SetFanResponseLevel(2),
            ]
        );

        // Click Firmware segment in Custom Fan Control selector inside Fan Settings.
        let fw_seg = DipRect::new(
            l.method_tabs.center_x() + 2.0,
            l.method_tabs.y,
            l.method_tabs.width * 0.5 - 2.0,
            l.method_tabs.height,
        );
        click(&mut v, bounds, fw_seg);
        assert_eq!(v.fan_method, FanControlMethod::NativeEc);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectFanMethod(FanControlMethod::NativeEc)]
        );

        // Reduced motion snaps Fan Settings collapse immediately with zero timers.
        v.set_reduced_motion(true);
        let l = v.layout(bounds);
        click(&mut v, bounds, l.settings_header);
        assert!(!v.settings_expanded);
        assert!(v.next_deadline().is_none());

        // Read-only context blocks hover/press/click on disabled controls.
        let ro = HwViewContext {
            can_write_hardware: false,
            ..HwViewContext::default()
        };
        let l = v.layout(bounds);
        let sw_seg = DipPoint::new(l.method_tabs.x + 8.0, l.method_tabs.center_y());
        assert!(!v.handle_pointer_down(sw_seg, MouseButton::Left, bounds, &ro));
        assert!(v.drain_actions().is_empty());
    }

    #[test]
    fn auto_and_max_keep_editor_footprint_but_block_curve_interaction_and_uia_writes() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.fan_mode = FanControlMode::Custom;
        let custom_h = view.measure_height_dip(&ctx);
        let bounds = DipRect::new(0.0, 0.0, 560.0, custom_h.max(900.0));
        let custom_layout = view.layout(bounds);
        assert!(!custom_layout.editor.is_empty());
        assert!(!custom_layout.graph.is_empty());

        for mode in [FanControlMode::Auto, FanControlMode::Max] {
            view.fan_mode = mode;
            assert_eq!(view.measure_height_dip(&ctx), custom_h);
            let layout = view.layout(bounds);
            assert_eq!(layout.editor.height, custom_layout.editor.height);
            assert_eq!(layout.graph.height, custom_layout.graph.height);

            let plot = view.cpu_canvas.plot_rect(layout.graph);
            let handle = view
                .cpu_canvas
                .handle_position(plot, &view.cpu_canvas.points[0]);
            assert!(!view.handle_pointer_down(handle, MouseButton::Left, bounds, &ctx));
            assert!(!view.handle_pointer_down(
                DipPoint::new(layout.sensors.x + 8.0, layout.sensors.center_y()),
                MouseButton::Left,
                bounds,
                &ctx
            ));
            assert!(!view.handle_key_down(0x2e, &ctx));
            assert!(view.drain_actions().is_empty());

            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 560, 900));
            let tabs = store.get(1210).expect("fan tabs stay registered");
            assert!(!tabs.is_enabled);
            let cpu_tab = store.get(1223).expect("CPU tab stays registered");
            assert!(!cpu_tab.is_enabled);
        }
    }

    #[test]
    fn slider_only_panel_shows_boost_sliders_without_inventing_curves() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        let slider_only = FanHardwareCapabilities {
            model: "Generic",
            ec_version: "1.0",
            max_cpu_rpm: 0,
            max_gpu_rpm: 0,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: false,
            absolute_rpm_supported: false,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: false,
            firmware_table_supported: false,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: false,
        };
        view.apply_hardware_capabilities(Some(&slider_only), false);
        assert!(!view.supports_software_curve);
        assert!(!view.supports_native_ec);
        assert!(!view.supports_coolboost);
        view.fan_mode = FanControlMode::Auto;
        let auto_h = view.measure_height_dip(&ctx);
        let bounds = DipRect::new(0.0, 0.0, 560.0, auto_h.max(720.0));
        let auto_layout = view.layout(bounds);
        assert!(auto_layout.graph.is_empty());
        assert!(auto_layout.editor.is_empty());

        view.fan_mode = FanControlMode::Custom;
        assert!(view.measure_height_dip(&ctx) > auto_h);
        let custom_layout = view.layout(bounds);
        assert!(!custom_layout.editor.is_empty());

        let cpu = custom_layout.track(FanSlider::CpuBoost);
        click(
            &mut view,
            bounds,
            DipRect::new(cpu.x, cpu.y, 10.0, cpu.height),
        );
        assert!(view.drain_actions().is_empty());

        view.fan_mode = FanControlMode::Max;
        let max_layout = view.layout(bounds);
        let gpu = max_layout.track(FanSlider::GpuBoost);
        assert!(!view.handle_pointer_down(
            DipPoint::new(gpu.center_x(), gpu.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 560, 720));
        assert!(store.get(1212).is_none());
        assert!(store.get(1213).is_none());
        assert!(store.get(1210).is_none());
    }

    #[test]
    fn hardware_capability_flags_follow_verified_firmware_and_coolboost() {
        let mut view = FanCurveView::new();
        view.apply_hardware_capabilities(Some(&FanHardwareCapabilities::phn16s71_ec108()), true);
        assert!(view.supports_software_curve);
        assert!(view.supports_native_ec);
        assert!(view.supports_coolboost);

        view.apply_hardware_capabilities(None, false);
        assert!(!view.supports_software_curve);
        assert!(!view.supports_native_ec);
        assert!(!view.supports_coolboost);
    }

    #[test]
    fn embedded_fans_omit_title_profile_and_close_button() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.embedded = true;
        let standalone = {
            let other = FanCurveView::new();
            other.measure_height_dip(&ctx)
        };
        assert!(view.measure_height_dip(&ctx) < standalone);
        let bounds = DipRect::new(0.0, 0.0, 540.0, 800.0);
        let layout = view.layout(bounds);
        assert!(layout.profile.is_empty());
        assert!(!layout.modes.is_empty());

        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(10, 20, 550, 820));
        assert!(store.get(1202).is_none());
        assert!(store.get(1291).is_none());
        assert_eq!(store.get(1201).unwrap().automation_id, "Fans.Pane");
        assert!(!view.handle_key_down(0x1b, &ctx));
        assert!(view.drain_actions().is_empty());

        view.embedded = false;
        view.profile_dropdown.popup_open = true;
        assert!(view.handle_key_down(0x1b, &ctx));
        assert!(!view.profile_dropdown.popup_open);
    }

    #[test]
    fn compal_rom_curve_hydrates_stepped_10_percent_graph_and_blocks_below_rom_edits() {
        let rom = CompalFanCurve::for_unidentified_neo(PowerMode::Balanced.to_wmi_byte())
            .expect("PHN16-72 Balanced ROM");
        let mut view = FanCurveView::new();
        view.selected_mode = PowerMode::Balanced;
        view.fan_mode = FanControlMode::Custom;
        view.apply_hardware_capabilities(None, false);
        view.set_factory_tables_by_mode([None, None, None, None, None], None);
        view.set_rom_curves_by_mode([
            CompalFanCurve::for_unidentified_neo(PowerMode::Eco.to_wmi_byte()),
            CompalFanCurve::for_unidentified_neo(PowerMode::Quiet.to_wmi_byte()),
            Some(rom.clone()),
            CompalFanCurve::for_unidentified_neo(PowerMode::Performance.to_wmi_byte()),
            CompalFanCurve::for_unidentified_neo(PowerMode::Turbo.to_wmi_byte()),
        ]);

        assert!(view.supports_software_curve);
        assert!(!view.supports_native_ec);
        assert_eq!(
            view.cpu_canvas.mode,
            FanCurveMode::Software {
                use_rpm: true,
                linear: false
            }
        );
        assert_eq!(view.cpu_canvas.lead_in_factory_rpm, Some(0));
        assert!(view.cpu_canvas.restrict_below_factory);
        assert!(view.cpu_canvas.discrete_headroom.is_some());
        assert_eq!(
            view.cpu_canvas.factory_points.len(),
            rom.temperatures(false).len()
        );

        // Loading a saved headroom-boost config reconstructs exact 10%-step RPMs.
        let saved = preysense_config::schema::ModeFanProfile {
            software_curve: Some(
                preysense_config::schema::pack_software_curve(&[
                    preysense_config::schema::V4SoftwareCoolingPoint {
                        cpu_temp_c: 42,
                        gpu_temp_c: 55,
                        cooling_percent: 0,
                        gpu_cooling_percent: Some(0),
                        cpu_target_rpm: None,
                        gpu_target_rpm: None,
                    },
                    preysense_config::schema::V4SoftwareCoolingPoint {
                        cpu_temp_c: 60,
                        gpu_temp_c: 65,
                        cooling_percent: 10,
                        gpu_cooling_percent: Some(20),
                        cpu_target_rpm: None,
                        gpu_target_rpm: None,
                    },
                ])
                .expect("pack rom curve"),
            ),
            ..Default::default()
        };
        view.load_profile_points(&saved);
        assert_eq!(
            view.cpu_canvas.points[0].value,
            rom.estimate_target_rpm_at_temp(42, 0, false)
        );
        assert_eq!(
            view.cpu_canvas.points[1].value,
            rom.estimate_target_rpm_at_temp(60, 10, false)
        );
        assert_eq!(
            view.gpu_canvas.points[1].value,
            rom.estimate_target_rpm_at_temp(65, 20, true)
        );

        // Dragging 60°C handle all the way down cannot go below the ROM floor at 60°C.
        let bounds = DipRect::new(0.0, 0.0, 560.0, 420.0);
        let plot = view.cpu_canvas.plot_rect(bounds);
        let handle = view
            .cpu_canvas
            .point_position(plot, &view.cpu_canvas.points[1]);
        assert!(view.cpu_canvas.begin_drag(bounds, handle));
        let clamped = view
            .cpu_canvas
            .drag_to(bounds, DipPoint::new(handle.x, plot.bottom()), false)
            .unwrap();
        assert_eq!(clamped.value, rom.estimate_target_rpm_at_temp(60, 0, false));
    }

    #[test]
    fn sensor_tab_switch_triggers_centralized_indicator_slide() {
        let ctx = HwViewContext::default();
        let mut view = FanCurveView::new();
        view.set_motion_allowed(true);
        view.fan_mode = FanControlMode::Custom;
        let bounds = DipRect::new(0.0, 0.0, 560.0, view.measure_height_dip(&ctx));
        let l = view.layout(bounds);
        let cpu_pt = DipPoint::new(l.sensors.x + 8.0, l.sensors.center_y());
        let gpu_pt = DipPoint::new(l.sensors.right() - 8.0, l.sensors.center_y());

        // First hover seeds centralized indicator without entrance jump.
        view.handle_pointer_move(cpu_pt, bounds, &ctx);
        assert!(view.motion.indicator_x(NODE_FAN_SENSOR_TABS).is_none());

        // Clicking GPU Fan switches tab and slides indicator across the switcher.
        assert!(view.handle_pointer_down(gpu_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(gpu_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.sensor_tab, FanSensorTab::Gpu);
        assert!(view.motion.indicator_x(NODE_FAN_SENSOR_TABS).is_some());
    }
}
