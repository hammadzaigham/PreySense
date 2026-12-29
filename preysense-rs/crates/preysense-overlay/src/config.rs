//! Overlay configuration helpers, coupled metric slot definitions, and
//! demand-driven telemetry selection flags.
//!
//! Mirrors `PreySense.Overlay/AppConfig.cs`,
//! `PreySense.Core/Configuration/OverlayMetricCoupling.cs`, and
//! `PreySense.Core/Services/TelemetryMetrics.cs`.

use preysense_config::schema::{
    ConfigurationStore, MAX_OVERLAY_SLOTS, OverlayOrientation, OverlayPreferences, OverlaySlot,
    default_overlay_slots,
};
use preysense_contracts::TelemetryDemand;

/// Maximum number of coupled metric columns supported in the overlay HUD.
pub const MAX_METRIC_SLOTS: usize = MAX_OVERLAY_SLOTS;

/// One user-visible metric choice mapped to paired CPU and GPU sensor keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OverlayMetricCouple {
    pub id: &'static str,
    pub label: &'static str,
    pub cpu_metric: &'static str,
    pub gpu_metric: &'static str,
}

impl OverlayMetricCouple {
    pub fn supports_graph(self) -> bool {
        !matches!(self.id, "None" | "PerfCap")
    }
}

/// Canonical list of all coupled metric definitions (`OverlayMetricCoupling.All`).
pub const ALL_METRIC_COUPLES: [OverlayMetricCouple; 11] = [
    OverlayMetricCouple {
        id: "None",
        label: "None",
        cpu_metric: "None",
        gpu_metric: "None",
    },
    OverlayMetricCouple {
        id: "Usage",
        label: "Usg",
        cpu_metric: "Usage",
        gpu_metric: "Usage",
    },
    OverlayMetricCouple {
        id: "Temperature",
        label: "Tmp",
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
    },
    // One clock couple: CPU wall-time effective clock + live GPU graphics clock.
    OverlayMetricCouple {
        id: "Clock",
        label: "Clk",
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
    },
    OverlayMetricCouple {
        id: "Voltage",
        label: "Vlt",
        cpu_metric: "Voltage",
        gpu_metric: "Voltage",
    },
    OverlayMetricCouple {
        id: "Power",
        label: "Pwr",
        cpu_metric: "Power",
        gpu_metric: "Power",
    },
    // Limits only (not live power).
    OverlayMetricCouple {
        id: "Power Limit",
        label: "Lmt",
        cpu_metric: "Power Limit",
        gpu_metric: "Power Limit",
    },
    OverlayMetricCouple {
        id: "PerfCap",
        label: "Cap",
        cpu_metric: "Throttle Reason",
        gpu_metric: "PerfCap Reason",
    },
    OverlayMetricCouple {
        id: "Memory",
        label: "Mem",
        cpu_metric: "Memory",
        gpu_metric: "Memory",
    },
    OverlayMetricCouple {
        id: "Memory Speed",
        label: "MemClk",
        cpu_metric: "Memory Speed",
        gpu_metric: "Memory Speed",
    },
    OverlayMetricCouple {
        id: "Fan Speed",
        label: "Fan",
        cpu_metric: "Fan Speed",
        gpu_metric: "Fan Speed",
    },
];

/// Coupling, normalization, and 2-band layout expansion helpers.
#[derive(Debug, Clone, Copy, Default)]
pub struct OverlayMetricCoupling;

impl OverlayMetricCoupling {
    /// Resolves a slot to its canonical metric couple.
    pub fn resolve(slot: &OverlaySlot) -> OverlayMetricCouple {
        let cpu = normalize_raw(&slot.cpu_metric);
        let gpu = normalize_raw(&slot.gpu_metric);
        if cpu == "None" && gpu == "None" {
            return ALL_METRIC_COUPLES[0];
        }

        if let Some(exact) = ALL_METRIC_COUPLES
            .iter()
            .copied()
            .find(|c| c.id != "None" && c.cpu_metric == cpu && c.gpu_metric == gpu)
        {
            return exact;
        }

        // Complete a known couple when only one side is set.
        if matches!(gpu, "Power Limit" | "PerfCap Reason" | "Clock")
            && let Some(by_gpu) = ALL_METRIC_COUPLES
                .iter()
                .copied()
                .find(|c| c.gpu_metric == gpu)
        {
            return by_gpu;
        }
        if matches!(cpu, "Effective Clock" | "Throttle Reason" | "Power Limit")
            && let Some(by_cpu) = ALL_METRIC_COUPLES
                .iter()
                .copied()
                .find(|c| c.cpu_metric == cpu)
        {
            return by_cpu;
        }

        if cpu != "None" {
            return ALL_METRIC_COUPLES
                .iter()
                .copied()
                .find(|c| c.cpu_metric == cpu)
                .unwrap_or(ALL_METRIC_COUPLES[0]);
        }
        ALL_METRIC_COUPLES
            .iter()
            .copied()
            .find(|c| c.gpu_metric == gpu)
            .unwrap_or(ALL_METRIC_COUPLES[0])
    }

    pub fn apply(slot: &mut OverlaySlot, couple: OverlayMetricCouple) {
        slot.cpu_metric = couple.cpu_metric.to_owned();
        slot.gpu_metric = couple.gpu_metric.to_owned();
    }

    /// Normalizes coupled metric slots into a sequential column list (max 8).
    /// Obsolete `Battery Temp` and `Hybrid Throttle` slots are discarded.
    pub fn normalize_to_coupled(slots: &[OverlaySlot]) -> Vec<OverlaySlot> {
        let mut sequential = Vec::with_capacity(slots.len().min(MAX_METRIC_SLOTS));
        for slot in slots {
            if is_obsolete_metric(&slot.cpu_metric) || is_obsolete_metric(&slot.gpu_metric) {
                continue;
            }
            let couple = Self::resolve(slot);
            sequential.push(OverlaySlot {
                row: Some(0),
                column: Some(sequential.len() as i32),
                cpu_metric: couple.cpu_metric.to_owned(),
                gpu_metric: couple.gpu_metric.to_owned(),
                show_graph: slot.show_graph,
            });
            if sequential.len() == MAX_METRIC_SLOTS {
                break;
            }
        }
        if sequential.is_empty() {
            return default_overlay_slots();
        }
        sequential
    }

    /// Expands coupled slots into the 2-band device layout used by the renderer.
    /// Horizontal: CPU row 0 / GPU row 1. Vertical: CPU col 0 / GPU col 1.
    pub fn expand_for_layout(
        coupled: &[OverlaySlot],
        orientation: OverlayOrientation,
        show_cpu: bool,
        show_gpu: bool,
    ) -> Vec<OverlaySlot> {
        if !show_cpu && !show_gpu {
            return Vec::new();
        }

        let normalized = Self::normalize_to_coupled(coupled);
        let mut expanded = Vec::with_capacity(normalized.len() * 2);
        let horizontal = orientation == OverlayOrientation::Horizontal;
        let gpu_row = if horizontal && show_cpu { 1 } else { 0 };
        let gpu_col = if !horizontal && show_cpu { 1 } else { 0 };

        for (i, slot) in normalized.iter().enumerate() {
            let idx = i as i32;
            let show_graph = slot.show_graph && Self::resolve(slot).supports_graph();
            if show_cpu {
                expanded.push(OverlaySlot {
                    row: Some(if horizontal { 0 } else { idx }),
                    column: Some(if horizontal { idx } else { 0 }),
                    cpu_metric: slot.cpu_metric.clone(),
                    gpu_metric: "None".to_owned(),
                    show_graph,
                });
            }
            if show_gpu {
                expanded.push(OverlaySlot {
                    row: Some(if horizontal { gpu_row } else { idx }),
                    column: Some(if horizontal { idx } else { gpu_col }),
                    cpu_metric: "None".to_owned(),
                    gpu_metric: slot.gpu_metric.clone(),
                    show_graph,
                });
            }
        }
        expanded
    }
}

fn is_obsolete_metric(metric: &str) -> bool {
    matches!(metric, "Battery Temp" | "Hybrid Throttle")
}

fn normalize_raw(metric: &str) -> &str {
    let trimmed = metric.trim();
    if trimmed.is_empty() { "None" } else { trimmed }
}

/// Bitmask mirroring `PreySense.Core.Services.TelemetryMetrics` so an FPS-only
/// overlay never copies or requests hardware sensors belonging to other windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OverlayTelemetrySelection(pub u32);

impl OverlayTelemetrySelection {
    pub const NONE: Self = Self(0);
    pub const CPU_TEMPERATURE: Self = Self(1 << 0);
    pub const CPU_FAN_RPM: Self = Self(1 << 1);
    pub const GPU_TEMPERATURE: Self = Self(1 << 2);
    pub const GPU_FAN_RPM: Self = Self(1 << 3);
    pub const CPU_USAGE: Self = Self(1 << 4);
    pub const CPU_CLOCK: Self = Self(1 << 5);
    pub const CPU_VOLTAGE: Self = Self(1 << 6);
    pub const CPU_POWER: Self = Self(1 << 7);
    pub const RAM_USAGE: Self = Self(1 << 8);
    pub const RAM_SPEED: Self = Self(1 << 9);
    pub const GPU_USAGE: Self = Self(1 << 10);
    pub const GPU_VOLTAGE: Self = Self(1 << 12);
    pub const GPU_POWER: Self = Self(1 << 13);
    pub const GPU_MEMORY: Self = Self(1 << 14);
    pub const GPU_MEMORY_CLOCK: Self = Self(1 << 15);
    pub const GPU_THROTTLE_REASONS: Self = Self(1 << 17);
    pub const GPU_POWER_LIMIT: Self = Self(1 << 18);
    pub const CPU_EFFECTIVE_CLOCK: Self = Self(1 << 19);
    pub const CPU_POWER_LIMIT: Self = Self(1 << 20);
    pub const GPU_ACTIVE_CLOCK: Self = Self(1 << 22);
    pub const FRAME_RATE: Self = Self(1 << 23);
    pub const CPU_THROTTLE_REASONS: Self = Self(1 << 25);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn from_cpu_metric(metric: &str) -> Self {
        match metric {
            "Temperature" => Self::CPU_TEMPERATURE,
            "Fan Speed" => Self::CPU_FAN_RPM,
            "Usage" => Self::CPU_USAGE,
            "Effective Clock" => Self::CPU_EFFECTIVE_CLOCK,
            "Voltage" => Self::CPU_VOLTAGE,
            "Power" => Self::CPU_POWER,
            "Power Limit" => Self::CPU_POWER_LIMIT,
            "PerfCap Reason" | "Throttle Reason" => Self::CPU_THROTTLE_REASONS,
            "Memory" => Self::RAM_USAGE,
            "Memory Speed" => Self::RAM_SPEED,
            _ => Self::NONE,
        }
    }

    pub fn from_gpu_metric(metric: &str) -> Self {
        match metric {
            "Temperature" => Self::GPU_TEMPERATURE,
            "Fan Speed" => Self::GPU_FAN_RPM,
            "Usage" => Self::GPU_USAGE,
            "Clock" => Self::GPU_ACTIVE_CLOCK,
            "Voltage" => Self::GPU_VOLTAGE,
            "Power" => Self::GPU_POWER,
            "Power Limit" => Self::GPU_POWER_LIMIT,
            "PerfCap Reason" => Self::GPU_THROTTLE_REASONS,
            "Memory" => Self::GPU_MEMORY,
            "Memory Speed" => Self::GPU_MEMORY_CLOCK,
            _ => Self::NONE,
        }
    }

    pub fn from_expanded_slots(slots: &[OverlaySlot]) -> Self {
        let mut mask = Self::NONE;
        for slot in slots {
            mask = mask
                .union(Self::from_cpu_metric(&slot.cpu_metric))
                .union(Self::from_gpu_metric(&slot.gpu_metric));
        }
        mask
    }
}

/// Demand snapshot published by `HardwareOverlay` to the core telemetry coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverlayDemandState {
    pub etw_fps_active: bool,
    pub telemetry_demand: TelemetryDemand,
    pub selected_metrics: OverlayTelemetrySelection,
}

impl OverlayDemandState {
    pub const INACTIVE: Self = Self {
        etw_fps_active: false,
        telemetry_demand: TelemetryDemand::NONE,
        selected_metrics: OverlayTelemetrySelection::NONE,
    };

    pub const fn is_active(self) -> bool {
        self.etw_fps_active || !self.telemetry_demand.is_empty()
    }
}

/// Thin adapter mirroring `PreySense.Overlay/AppConfig.cs` backed by `OverlayPreferences`
/// and `ConfigurationStore` (no duplicate config file or global mutable state).
#[derive(Debug, Clone, Copy, Default)]
pub struct AppConfig;

impl AppConfig {
    /// Applies a named integer overlay setting (`overlay`, `overlay_show_fps`,
    /// `overlay_scale_percent`, `overlay_alpha`, `overlay_text_alpha`).
    pub fn set_int(prefs: &mut OverlayPreferences, name: &str, value: i32) -> bool {
        match name {
            "overlay" => prefs.enabled = value == 1,
            "overlay_show_fps" => prefs.show_fps = value == 1,
            "overlay_scale_percent" => prefs.scale_percent = value.clamp(50, 200) as u32,
            "overlay_alpha" => prefs.background_opacity_percent = value.clamp(0, 100) as u32,
            "overlay_text_alpha" => prefs.text_opacity_percent = value.clamp(0, 100) as u32,
            _ => return false,
        }
        true
    }

    pub fn load_overlay_slots(prefs: &OverlayPreferences) -> Vec<OverlaySlot> {
        prefs.slots.clone()
    }

    pub fn save_overlay_slots(prefs: &mut OverlayPreferences, slots: Vec<OverlaySlot>) {
        prefs.slots = slots;
        prefs.normalize_slots();
    }

    pub const fn is_overlay(prefs: &OverlayPreferences) -> bool {
        prefs.enabled
    }

    pub const fn should_run_overlay(prefs: &OverlayPreferences) -> bool {
        Self::is_overlay(prefs)
    }

    pub fn set_in_store(
        store: &ConfigurationStore,
        name: &str,
        value: i32,
    ) -> Result<bool, preysense_config::schema::ConfigError> {
        let mut applied = false;
        store.update(|cfg| {
            applied = Self::set_int(&mut cfg.overlay, name, value);
        })?;
        Ok(applied)
    }

    pub fn save_slots_in_store(
        store: &ConfigurationStore,
        slots: Vec<OverlaySlot>,
    ) -> Result<(), preysense_config::schema::ConfigError> {
        let _ = store.update(|cfg| {
            Self::save_overlay_slots(&mut cfg.overlay, slots);
        })?;
        Ok(())
    }

    pub fn load_slots_from_store(store: &ConfigurationStore) -> Vec<OverlaySlot> {
        store.read(|cfg| cfg.overlay.slots.clone())
    }

    pub fn is_overlay_enabled(store: &ConfigurationStore) -> bool {
        store.read(|cfg| cfg.overlay.enabled)
    }
}
