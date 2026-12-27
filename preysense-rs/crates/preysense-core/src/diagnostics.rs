//! Hardware diagnostics data model, probe contract, report builder, and PII
//! sanitization matching `HardwareDiagnosticsModels.cs`,
//! `HardwareDiagnosticsService.cs`, and `DiagnosticReportSanitizer.cs`.

use preysense_contracts::RuntimeCapabilityState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticCapabilityStatus {
    Supported,
    Unsupported,
    Unavailable,
    Unknown,
}

impl DiagnosticCapabilityStatus {
    pub const fn to_runtime_state(self) -> RuntimeCapabilityState {
        match self {
            Self::Supported => RuntimeCapabilityState::Available,
            Self::Unsupported => RuntimeCapabilityState::Unavailable,
            Self::Unavailable | Self::Unknown => RuntimeCapabilityState::TemporarilyInaccessible,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticCapabilityItem {
    pub key: String,
    pub status: DiagnosticCapabilityStatus,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryModePowerLimit {
    pub mode: String,
    pub pl1_watts: Option<i32>,
    pub pl2_watts: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CpuPowerDiagnosticsSection {
    pub configured_pl1_watts: Option<i32>,
    pub configured_pl2_watts: Option<i32>,
    pub configured_tau_seconds: Option<i32>,
    pub ec_requested_pl1_watts: Option<f64>,
    pub ec_requested_pl2_watts: Option<f64>,
    pub msr_pl1_watts: Option<i32>,
    pub msr_pl2_watts: Option<i32>,
    pub msr_locked: Option<bool>,
    pub mmio_pl1_watts: Option<i32>,
    pub mmio_pl2_watts: Option<i32>,
    pub mmio_locked: Option<bool>,
    pub cpu_boost_policy: Option<String>,
    pub software_pl1_range: Option<String>,
    pub software_pl2_range: Option<String>,
    pub software_tau_range: Option<String>,
    pub factory_mode_limits: Vec<FactoryModePowerLimit>,
    pub available_interfaces: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuDisplayDiagnosticsSection {
    pub current_gpu_mode: Option<String>,
    pub available_modes: Option<String>,
    pub gpu_power_range: Option<String>,
    pub factory_gpu_power_limit_watts: Option<i32>,
    pub configured_gpu_power_limit_watts: Option<i32>,
    pub enforced_gpu_power_limit_watts: Option<i32>,
    pub vbios_version: Option<String>,
    pub dds_capability: String,
    pub bios_mux_capability: String,
    pub display_panel: Option<String>,
    pub current_refresh_rate: Option<String>,
    pub supported_refresh_rates: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FansThermalDiagnosticsSection {
    pub fan_control_backend: Option<String>,
    pub factory_reference_source: Option<String>,
    pub cooling_variant: Option<String>,
    pub factory_max_cpu_rpm: Option<i32>,
    pub factory_max_gpu_rpm: Option<i32>,
    pub measured_max_cpu_rpm: Option<i32>,
    pub measured_max_gpu_rpm: Option<i32>,
    pub active_fan_stage: Option<i32>,
    pub current_cpu_rpm: Option<i32>,
    pub current_gpu_rpm: Option<i32>,
    pub supported_fan_modes: Option<String>,
    pub telemetry_backend: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatteryAcDiagnosticsSection {
    pub factory_adapter_watts: Option<i32>,
    pub configured_adapter_limit_watts: Option<i32>,
    pub raw_actp_code: Option<u8>,
    pub battery_charge_limit_percent: Option<i32>,
    pub design_capacity_mwh: Option<i32>,
    pub full_charge_capacity_mwh: Option<i32>,
    pub battery_health_percent: Option<f64>,
    pub battery_temperature_c: Option<f64>,
    pub battery_voltage_mv: Option<i32>,
    pub battery_current_ma: Option<i32>,
    pub cell_voltages_mv: Vec<i32>,
    pub cell_voltage_difference_mv: Option<i32>,
    pub cycle_count: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightingEcDiagnosticsSection {
    pub ec_chip_id: Option<String>,
    pub ec_firmware_version: Option<String>,
    pub ec_access_mechanism: Option<String>,
    pub lighting_devices: Vec<String>,
    pub supported_transports: Option<String>,
    pub ec_reported_brightness: Option<i32>,
    pub configured_rgb_brightness: Option<i32>,
    pub backlight_timeout_seconds: Option<i32>,
    pub ec_compatibility_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareDiagnosticsReport {
    pub manufacturer: String,
    pub model: String,
    pub bios_version: String,
    pub motherboard: String,
    pub ec_firmware_version: String,
    pub windows_version: String,
    pub preysense_version: String,
    pub cpu_model: String,
    pub gpu_models: Vec<String>,
    pub driver_status: String,
    pub active_performance_mode: String,
    pub power_source: String,
    pub capabilities: Vec<DiagnosticCapabilityItem>,
    pub runtime_warnings: Vec<String>,
    pub failures: Vec<String>,
    pub cpu_power: CpuPowerDiagnosticsSection,
    pub gpu_display: GpuDisplayDiagnosticsSection,
    pub fans_thermal: FansThermalDiagnosticsSection,
    pub battery_ac: BatteryAcDiagnosticsSection,
    pub lighting_ec: LightingEcDiagnosticsSection,
}

#[derive(Debug, Clone, Default)]
pub struct DiagnosticHardwareContext {
    pub active_performance_mode: Option<String>,
    pub power_source: Option<String>,
    pub configured_pl1_watts: Option<i32>,
    pub configured_pl2_watts: Option<i32>,
    pub configured_tau_seconds: Option<i32>,
    pub is_dds_hardware_supported: Option<bool>,
    pub is_bios_mux_hardware_supported: Option<bool>,
    pub fan_control_backend: Option<String>,
    pub configured_rgb_brightness: Option<i32>,
    pub backlight_timeout_seconds: Option<i32>,
    pub is_mock_hardware: bool,
}

pub trait HardwareDiagnosticsProbe {
    fn manufacturer(&self) -> String;
    fn model(&self) -> String;
    fn bios_version(&self) -> String;
    fn motherboard(&self) -> String;
    fn ec_firmware_version(&self) -> String;
    fn windows_version(&self) -> String;
    fn app_version(&self) -> String;
    fn cpu_model(&self) -> String;
    fn gpu_models(&self) -> Vec<String>;
    fn driver_status(&self) -> (bool, String, Option<String>);
    fn has_gaming_wmi(&self) -> Option<bool>;
    fn has_battery_wmi(&self) -> Option<bool>;
    fn has_nvidia_adapter(&self) -> bool;
    /// Must use passive OS power state (e.g., `CM_POWER_DATA`), never wake dGPU.
    fn nvidia_d_state(&self) -> Option<u32>;
    fn configured_battery_limit_percent(&self) -> i32;
    fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>);
    fn recent_errors(&self) -> Vec<String>;
}

pub fn is_runtime_warning(message: &str) -> bool {
    message.to_ascii_lowercase().contains("slow ec") || message.contains("[WRN]")
}

/// Summary of the trailing 5 steady-state tachometer samples matching `CompassFanRpmWindow.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RpmWindowSummary {
    pub sample_count: usize,
    pub median_rpm: i32,
    pub min_rpm: i32,
    pub max_rpm: i32,
}

impl RpmWindowSummary {
    pub const STEADY_SAMPLES: usize = 5;
    pub const MAX_SPREAD_RPM: i32 = 75;
    pub const MIN_RISE_RPM: i32 = 150;

    pub const fn is_stable(self) -> bool {
        self.max_rpm - self.min_rpm <= Self::MAX_SPREAD_RPM
    }

    pub fn summarize(samples: &[i32]) -> Option<Self> {
        if samples.len() < Self::STEADY_SAMPLES {
            return None;
        }
        let mut steady = [0i32; Self::STEADY_SAMPLES];
        steady.copy_from_slice(&samples[samples.len() - Self::STEADY_SAMPLES..]);
        steady.sort_unstable();
        Some(Self {
            sample_count: samples.len(),
            median_rpm: steady[Self::STEADY_SAMPLES / 2],
            min_rpm: steady[0],
            max_rpm: steady[Self::STEADY_SAMPLES - 1],
        })
    }

    pub fn has_repeatable_rise(
        baseline: Option<Self>,
        modified: Option<Self>,
        restored: Option<Self>,
    ) -> bool {
        let (Some(b), Some(m), Some(r)) = (baseline, modified, restored) else {
            return false;
        };
        b.is_stable()
            && m.is_stable()
            && r.is_stable()
            && (b.median_rpm - r.median_rpm).abs() <= Self::MAX_SPREAD_RPM
            && m.min_rpm - b.max_rpm.max(r.max_rpm) >= Self::MIN_RISE_RPM
    }
}

pub fn collect_diagnostics<P: HardwareDiagnosticsProbe>(
    probe: &P,
    ctx: &DiagnosticHardwareContext,
) -> HardwareDiagnosticsReport {
    let (driver_ok, driver_msg, driver_err) = probe.driver_status();
    let has_gaming = probe.has_gaming_wmi();
    let has_battery = probe.has_battery_wmi();
    let has_nv = probe.has_nvidia_adapter();
    let nv_d = if has_nv { probe.nvidia_d_state() } else { None };
    let (design_mwh, full_mwh, cycles) = probe.battery_health_mwh();
    let health_pct = match (design_mwh, full_mwh) {
        (Some(d), Some(f)) if d > 0 && f > 0 => Some((f as f64) * 100.0 / (d as f64)),
        _ => None,
    };

    let mut capabilities = vec![
        DiagnosticCapabilityItem {
            key: "embedded_controller".into(),
            status: match has_gaming {
                Some(true) => DiagnosticCapabilityStatus::Supported,
                Some(false) => DiagnosticCapabilityStatus::Unsupported,
                None => DiagnosticCapabilityStatus::Unknown,
            },
            details: None,
        },
        DiagnosticCapabilityItem {
            key: "cpu_power_limits".into(),
            status: if driver_ok {
                DiagnosticCapabilityStatus::Supported
            } else {
                DiagnosticCapabilityStatus::Unavailable
            },
            details: driver_err.clone(),
        },
        DiagnosticCapabilityItem {
            key: "battery_charge_limit".into(),
            status: match has_battery {
                Some(true) => DiagnosticCapabilityStatus::Supported,
                Some(false) => DiagnosticCapabilityStatus::Unsupported,
                None => DiagnosticCapabilityStatus::Unknown,
            },
            details: None,
        },
        DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: if has_nv {
                if nv_d == Some(1) {
                    DiagnosticCapabilityStatus::Supported
                } else {
                    DiagnosticCapabilityStatus::Unavailable
                }
            } else {
                DiagnosticCapabilityStatus::Unsupported
            },
            details: (has_nv && nv_d != Some(1))
                .then(|| "NVIDIA dGPU asleep/inactive (passive check)".into()),
        },
    ];
    if ctx.is_mock_hardware {
        capabilities.push(DiagnosticCapabilityItem {
            key: "hardware_mode".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("Simulated hardware backend".into()),
        });
    }

    let mut warnings = Vec::new();
    let mut failures = Vec::new();
    if let Some(err) = driver_err {
        failures.push(err);
    }
    for msg in probe.recent_errors() {
        if is_runtime_warning(&msg) {
            warnings.push(msg);
        } else {
            failures.push(msg);
        }
    }

    let gpu_models = probe.gpu_models();
    HardwareDiagnosticsReport {
        manufacturer: non_empty_or(probe.manufacturer(), "Unknown"),
        model: non_empty_or(probe.model(), "Unknown"),
        bios_version: non_empty_or(probe.bios_version(), "Unknown"),
        motherboard: non_empty_or(probe.motherboard(), "Unknown"),
        ec_firmware_version: non_empty_or(probe.ec_firmware_version(), "Unknown"),
        windows_version: non_empty_or(probe.windows_version(), "Unknown"),
        preysense_version: non_empty_or(probe.app_version(), "Unknown"),
        cpu_model: non_empty_or(probe.cpu_model(), "Unknown"),
        gpu_models: if gpu_models.is_empty() {
            vec!["Unknown".into()]
        } else {
            gpu_models
        },
        driver_status: driver_msg,
        active_performance_mode: ctx
            .active_performance_mode
            .clone()
            .unwrap_or_else(|| "Unknown".into()),
        power_source: ctx.power_source.clone().unwrap_or_else(|| "Unknown".into()),
        capabilities,
        runtime_warnings: warnings,
        failures,
        cpu_power: CpuPowerDiagnosticsSection {
            configured_pl1_watts: ctx.configured_pl1_watts,
            configured_pl2_watts: ctx.configured_pl2_watts,
            configured_tau_seconds: ctx.configured_tau_seconds,
            available_interfaces: if driver_ok {
                "MSR / MMIO (PreySenseDriver)".into()
            } else {
                "Unavailable".into()
            },
            ..Default::default()
        },
        gpu_display: GpuDisplayDiagnosticsSection {
            dds_capability: opt_bool_label(ctx.is_dds_hardware_supported).into(),
            bios_mux_capability: opt_bool_label(ctx.is_bios_mux_hardware_supported).into(),
            ..Default::default()
        },
        fans_thermal: FansThermalDiagnosticsSection {
            fan_control_backend: ctx.fan_control_backend.clone(),
            ..Default::default()
        },
        battery_ac: BatteryAcDiagnosticsSection {
            battery_charge_limit_percent: Some(probe.configured_battery_limit_percent()),
            design_capacity_mwh: design_mwh,
            full_charge_capacity_mwh: full_mwh,
            battery_health_percent: health_pct,
            cycle_count: cycles,
            ..Default::default()
        },
        lighting_ec: LightingEcDiagnosticsSection {
            ec_firmware_version: Some(non_empty_or(probe.ec_firmware_version(), "Unknown")),
            configured_rgb_brightness: ctx.configured_rgb_brightness,
            backlight_timeout_seconds: ctx.backlight_timeout_seconds,
            ..Default::default()
        },
    }
}

fn non_empty_or(s: String, fallback: &str) -> String {
    if s.trim().is_empty() {
        fallback.to_string()
    } else {
        s.trim().to_string()
    }
}

fn opt_bool_label(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "Supported",
        Some(false) => "Unsupported",
        None => "Unknown",
    }
}

pub fn format_diagnostics_markdown(report: &HardwareDiagnosticsReport) -> String {
    let mut out = String::new();
    out.push_str("# PreySense Hardware Diagnostics\n\n");
    out.push_str(&format!(
        "- Model: {} {} (BIOS {}, EC {})\n",
        report.manufacturer, report.model, report.bios_version, report.ec_firmware_version
    ));
    out.push_str(&format!("- Board: {}\n", report.motherboard));
    out.push_str(&format!("- OS: {}\n", report.windows_version));
    out.push_str(&format!("- PreySense: {}\n", report.preysense_version));
    out.push_str(&format!("- CPU: {}\n", report.cpu_model));
    out.push_str(&format!("- GPU: {}\n", report.gpu_models.join(", ")));
    out.push_str(&format!("- Driver: {}\n", report.driver_status));
    out.push_str(&format!(
        "- Mode / Power: {} / {}\n\n",
        report.active_performance_mode, report.power_source
    ));
    out.push_str("## Capabilities\n");
    for c in &report.capabilities {
        out.push_str(&format!(
            "- `{}`: {:?}{}\n",
            c.key,
            c.status,
            c.details
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default()
        ));
    }
    if !report.failures.is_empty() {
        out.push_str("\n## Failures\n");
        for f in &report.failures {
            out.push_str(&format!("- {f}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeProbe {
        nvidia_d: Option<u32>,
    }

    impl HardwareDiagnosticsProbe for FakeProbe {
        fn manufacturer(&self) -> String {
            "Acer".into()
        }
        fn model(&self) -> String {
            "Predator PHN16S-71".into()
        }
        fn bios_version(&self) -> String {
            "V1.10".into()
        }
        fn motherboard(&self) -> String {
            "FTYPE_ARX".into()
        }
        fn ec_firmware_version(&self) -> String {
            "1.08".into()
        }
        fn windows_version(&self) -> String {
            "Windows 11".into()
        }
        fn app_version(&self) -> String {
            "3.4.8.5".into()
        }
        fn cpu_model(&self) -> String {
            "Intel Core Ultra 9 275HX".into()
        }
        fn gpu_models(&self) -> Vec<String> {
            vec!["Intel Graphics".into(), "RTX 5070 Ti".into()]
        }
        fn driver_status(&self) -> (bool, String, Option<String>) {
            (true, "Running".into(), None)
        }
        fn has_gaming_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_battery_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_nvidia_adapter(&self) -> bool {
            true
        }
        fn nvidia_d_state(&self) -> Option<u32> {
            self.nvidia_d
        }
        fn configured_battery_limit_percent(&self) -> i32 {
            80
        }
        fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>) {
            (Some(90_000), Some(85_500), Some(42))
        }
        fn recent_errors(&self) -> Vec<String> {
            vec!["[WRN] Slow EC read".into(), "Missing descriptor".into()]
        }
    }

    #[test]
    fn separates_warnings_from_failures_and_respects_sleeping_dgpu() {
        let report = collect_diagnostics(
            &FakeProbe { nvidia_d: Some(4) },
            &DiagnosticHardwareContext::default(),
        );
        assert_eq!(report.runtime_warnings.len(), 1);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.battery_ac.battery_health_percent, Some(95.0));
        let gpu_cap = report
            .capabilities
            .iter()
            .find(|c| c.key == "gpu_power_limit")
            .unwrap();
        assert_eq!(gpu_cap.status, DiagnosticCapabilityStatus::Unavailable);
        assert!(format_diagnostics_markdown(&report).contains("PHN16S-71"));

        let base = RpmWindowSummary::summarize(&[2400, 2410, 2420, 2415, 2405]);
        let mod_w = RpmWindowSummary::summarize(&[2650, 2660, 2655, 2670, 2665]);
        let rest = RpmWindowSummary::summarize(&[2410, 2415, 2420, 2405, 2412]);
        assert!(RpmWindowSummary::has_repeatable_rise(base, mod_w, rest));
        assert!(!RpmWindowSummary::has_repeatable_rise(base, base, rest));
    }
}
