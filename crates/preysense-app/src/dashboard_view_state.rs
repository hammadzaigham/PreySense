//! Dashboard presentation contract matching `DESIGN.md`:
//! - Five GPU Mode tiles in canonical order: `Auto`, `Optimus`, `dGPU`, `iGPU Only`, `dGPU Only`.
//! - Navigation: combined `Tuning & Fans` (spans two first-row cells), `Lighting`, then `Games`, `Overlay`, `Settings`.
//! - Battery card pill with power source + signed `0.0 W` / em dash (`—`).

use crate::formatting::{format_rpm, format_signed_watts, format_temperature};
use crate::window_specs::WindowSurfaceId;
use preysense_contracts::{GpuModeTile, PowerMode, PowerSourceKind, TemperatureUnit};
use preysense_i18n::Locale;

pub const DASHBOARD_GPU_TILE_ORDER: [GpuModeTile; 5] = [
    GpuModeTile::Auto,
    GpuModeTile::Optimus,
    GpuModeTile::Dgpu,
    GpuModeTile::IgpuOnly,
    GpuModeTile::DgpuOnly,
];

pub const DASHBOARD_NAV_GRID: [(WindowSurfaceId, &str); 5] = [
    (WindowSurfaceId::Keyboard, "Nav_Lighting"),
    (WindowSurfaceId::Games, "Nav_Games"),
    (WindowSurfaceId::Metrics, "Nav_Overlay"),
    (WindowSurfaceId::ModeSettings, "Nav_Tuning"),
    (WindowSurfaceId::Settings, "Nav_Settings"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardHeaderModel {
    pub active_mode: PowerMode,
    pub cpu_temp_text: String,
    pub gpu_temp_text: String,
    pub cpu_rpm_text: String,
    pub gpu_rpm_text: String,
    pub battery_percent_text: String,
    pub battery_power_text: String,
    pub power_source: PowerSourceKind,
    pub update_dot_visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DashboardRawInputs {
    pub active_mode: PowerMode,
    pub cpu_temp_c: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub cpu_rpm: Option<u32>,
    pub gpu_rpm: Option<u32>,
    pub battery_percent: Option<u8>,
    pub battery_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
    pub unit: TemperatureUnit,
    pub update_available: bool,
}

pub fn build_dashboard_model(input: DashboardRawInputs) -> DashboardHeaderModel {
    let battery_percent_text = input
        .battery_percent
        .map(|p| format!("· {}%", p.min(100)))
        .unwrap_or_else(|| "· —".to_string());
    DashboardHeaderModel {
        active_mode: input.active_mode,
        cpu_temp_text: format_temperature(input.cpu_temp_c, input.unit, false),
        gpu_temp_text: format_temperature(input.gpu_temp_c, input.unit, false),
        cpu_rpm_text: format_rpm(input.cpu_rpm),
        gpu_rpm_text: format_rpm(input.gpu_rpm),
        battery_percent_text,
        battery_power_text: format_signed_watts(Locale::EnUs, input.battery_power_watts),
        power_source: input.power_source,
        update_dot_visible: input.update_available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_gpu_tile_order_nav_grid_and_em_dash_formatting() {
        assert_eq!(DASHBOARD_GPU_TILE_ORDER[0], GpuModeTile::Auto);
        assert_eq!(DASHBOARD_GPU_TILE_ORDER[4], GpuModeTile::DgpuOnly);
        assert_eq!(DASHBOARD_NAV_GRID.len(), 5);
        assert_eq!(DASHBOARD_NAV_GRID[0].0, WindowSurfaceId::Keyboard);
        assert_eq!(DASHBOARD_NAV_GRID[1].0, WindowSurfaceId::Games);
        assert_eq!(DASHBOARD_NAV_GRID[2].0, WindowSurfaceId::Metrics);
        assert_eq!(DASHBOARD_NAV_GRID[3].0, WindowSurfaceId::ModeSettings);
        assert_eq!(DASHBOARD_NAV_GRID[4].0, WindowSurfaceId::Settings);

        let model = build_dashboard_model(DashboardRawInputs {
            active_mode: PowerMode::Balanced,
            cpu_temp_c: Some(54.0),
            gpu_temp_c: None,
            cpu_rpm: Some(2400),
            gpu_rpm: None,
            battery_percent: Some(80),
            battery_power_watts: Some(-18.4),
            power_source: PowerSourceKind::Battery,
            unit: TemperatureUnit::Celsius,
            update_available: true,
        });
        assert_eq!(model.cpu_temp_text, "54 °C");
        assert_eq!(model.gpu_temp_text, "—");
        assert_eq!(model.gpu_rpm_text, "—");
        assert_eq!(model.battery_percent_text, "· 80%");
        assert_eq!(model.battery_power_text, "−18.4 W");
        assert!(model.update_dot_visible);
    }
}
