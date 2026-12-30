//! Demand-driven telemetry selection, monotonic CPU/RAM monitors, and
//! stale-expiring snapshot coordinator matching `TelemetryMetrics.cs`,
//! `CpuUsageMonitor.cs`, `SystemMemoryMonitor.cs`, and `TelemetryCoordinator.cs`.

use preysense_contracts::TelemetryDemand;

pub(crate) mod cpu_details;
pub mod display_return;

pub use display_return::{
    DISPLAY_RETURN_SAFETY_CEILING, DisplayReturnContext, DisplayReturnGuard, DisplayReturnRouting,
    DisplayReturnTransition, manual_mode_needs_display_return_protection,
    may_need_automatic_display_return,
};

pub const DEFAULT_MIN_CPU_SAMPLE_SECS: f64 = 0.5;
pub const DEFAULT_STALE_SNAPSHOT_SECS: f64 = 4.0;
pub const DEFAULT_MAX_THERMAL_STALENESS_SECS: f64 = 3.0;
pub const DEFAULT_SUSPEND_THRESHOLD_SECS: f64 = 15.0;
pub const DEFAULT_MIN_RAM_SAMPLE_SECS: f64 = 0.2;

/// Bitmask of specific hardware/frame metrics requested by active consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TelemetryMetrics(pub u32);

impl TelemetryMetrics {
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
    pub const GPU_HOTSPOT: Self = Self(1 << 16);
    pub const GPU_THROTTLE_REASONS: Self = Self(1 << 17);
    pub const GPU_POWER_LIMIT: Self = Self(1 << 18);
    pub const CPU_EFFECTIVE_CLOCK: Self = Self(1 << 19);
    pub const CPU_POWER_LIMIT: Self = Self(1 << 20);
    pub const GPU_MEMORY_TEMPERATURE: Self = Self(1 << 21);
    pub const GPU_ACTIVE_CLOCK: Self = Self(1 << 22);
    pub const FRAME_RATE: Self = Self(1 << 23);
    pub const CPU_THROTTLE_REASONS: Self = Self(1 << 25);
    pub const BATTERY_POWER: Self = Self(1 << 26);
    pub const EC_BATTERY_TEMPERATURE: Self = Self(1 << 27);
    pub const EC_HYBRID_THROTTLE: Self = Self(1 << 28);

    pub const TEMPERATURES: Self = Self(Self::CPU_TEMPERATURE.0 | Self::GPU_TEMPERATURE.0);
    pub(crate) const GPU_SENSORS: Self = Self(
        Self::GPU_TEMPERATURE.0 | Self::GPU_USAGE.0 | Self::GPU_POWER.0
            | Self::GPU_VOLTAGE.0 | Self::GPU_MEMORY.0 | Self::GPU_MEMORY_CLOCK.0
            | Self::GPU_ACTIVE_CLOCK.0 | Self::GPU_THROTTLE_REASONS.0
            | Self::GPU_POWER_LIMIT.0 | Self::GPU_MEMORY_TEMPERATURE.0 | Self::GPU_HOTSPOT.0,
    );
    pub const HARDWARE: Self = Self(
        0x007F_FFFF
            | Self::CPU_THROTTLE_REASONS.0
            | Self::BATTERY_POWER.0
            | Self::EC_BATTERY_TEMPERATURE.0
            | Self::EC_HYBRID_THROTTLE.0,
    );

    pub const MAIN_WINDOW_METRICS: Self = Self(
        Self::TEMPERATURES.0
            | Self::CPU_POWER.0
            | Self::GPU_POWER.0
            | Self::CPU_FAN_RPM.0
            | Self::GPU_FAN_RPM.0
            | Self::BATTERY_POWER.0,
    );
    pub const METRICS_WINDOW_METRICS: Self = Self(
        Self::CPU_POWER.0
            | Self::CPU_POWER_LIMIT.0
            | Self::CPU_THROTTLE_REASONS.0
            | Self::GPU_POWER.0
            | Self::GPU_POWER_LIMIT.0
            | Self::GPU_THROTTLE_REASONS.0,
    );

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersect(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn cpu_metric(name: &str) -> Self {
        match name {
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

    pub fn gpu_metric(name: &str) -> Self {
        match name {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemMemoryInfo {
    pub used_percent: u8,
    pub used_mb: u64,
    pub total_mb: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemMemoryRaw {
    pub memory_load_percent: u32,
    pub total_phys_bytes: u64,
    pub avail_phys_bytes: u64,
}

pub trait MemoryStatusSource {
    fn query_memory_status(&mut self) -> Option<SystemMemoryRaw>;
}

/// Reads aggregate Windows CPU times via `GetSystemTimes` (idle, kernel, user)
/// for zero-driver, zero-WMI `CpuUsageMonitor::sample_aggregate` updates.
pub fn read_system_cpu_times() -> Option<CoreTimeSample> {
    use preysense_platform::windows::Win32::Foundation::FILETIME;
    use preysense_platform::windows::Win32::System::Threading::GetSystemTimes;
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Output pointers refer to initialized stack `FILETIME` structs.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let to_i64 = |ft: FILETIME| -> i64 {
        (((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)) as i64
    };
    Some(CoreTimeSample {
        idle_time: to_i64(idle),
        kernel_time: to_i64(kernel),
        user_time: to_i64(user),
    })
}

/// Production Windows memory status source backed by `GlobalMemoryStatusEx`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32MemoryStatusSource;

impl MemoryStatusSource for Win32MemoryStatusSource {
    fn query_memory_status(&mut self) -> Option<SystemMemoryRaw> {
        use preysense_platform::windows::Win32::System::SystemInformation::{
            GlobalMemoryStatusEx, MEMORYSTATUSEX,
        };
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status.dwLength` is initialized to the exact struct size.
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some(SystemMemoryRaw {
            memory_load_percent: status.dwMemoryLoad,
            total_phys_bytes: status.ullTotalPhys,
            avail_phys_bytes: status.ullAvailPhys,
        })
    }
}

#[derive(Debug, Default)]
pub struct SystemMemoryMonitor {
    last_sample_ns: Option<u64>,
    cached: Option<SystemMemoryInfo>,
}

impl SystemMemoryMonitor {
    pub const fn new() -> Self {
        Self {
            last_sample_ns: None,
            cached: None,
        }
    }

    pub fn sample<S: MemoryStatusSource>(
        &mut self,
        now_ns: u64,
        source: &mut S,
    ) -> Option<SystemMemoryInfo> {
        if let (Some(info), Some(last)) = (self.cached, self.last_sample_ns)
            && now_ns >= last
            && (now_ns - last) as f64 / 1_000_000_000.0 < DEFAULT_MIN_RAM_SAMPLE_SECS
        {
            return Some(info);
        }
        let Some(raw) = source.query_memory_status() else {
            self.cached = None;
            return None;
        };
        let total_mb = raw.total_phys_bytes / (1024 * 1024);
        let avail_mb = raw.avail_phys_bytes / (1024 * 1024);
        let info = SystemMemoryInfo {
            used_percent: raw.memory_load_percent.min(100) as u8,
            used_mb: total_mb.saturating_sub(avail_mb),
            total_mb,
        };
        self.cached = Some(info);
        self.last_sample_ns = Some(now_ns);
        Some(info)
    }

    pub fn reset(&mut self) {
        self.last_sample_ns = None;
        self.cached = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreTimeSample {
    pub idle_time: i64,
    pub kernel_time: i64,
    pub user_time: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuUsageSnapshot {
    pub total_usage: u8,
    pub max_core_usage: Option<u8>,
    pub p_core_usage: Option<u8>,
    pub e_core_usage: Option<u8>,
    pub logical_processor_count: usize,
}

#[derive(Debug, Default)]
pub struct CpuUsageMonitor {
    last_timestamp_ns: Option<u64>,
    last_cores: Vec<CoreTimeSample>,
    last_aggregate: Option<CoreTimeSample>,
    cached: Option<CpuUsageSnapshot>,
    e_core_map: Vec<bool>,
}

impl CpuUsageMonitor {
    pub fn new(e_core_map: Vec<bool>) -> Self {
        Self {
            last_timestamp_ns: None,
            last_cores: Vec::new(),
            last_aggregate: None,
            cached: None,
            e_core_map,
        }
    }

    pub fn invalidate_baseline(&mut self) {
        self.last_timestamp_ns = None;
        self.last_cores.clear();
        self.last_aggregate = None;
        self.cached = None;
    }

    fn elapsed_secs(from_ns: u64, to_ns: u64) -> f64 {
        to_ns.saturating_sub(from_ns) as f64 / 1_000_000_000.0
    }

    pub fn sample_aggregate(
        &mut self,
        now_ns: u64,
        sample: CoreTimeSample,
    ) -> Option<CpuUsageSnapshot> {
        if let Some(last_ns) = self.last_timestamp_ns {
            let elapsed = Self::elapsed_secs(last_ns, now_ns);
            if elapsed > DEFAULT_SUSPEND_THRESHOLD_SECS {
                self.invalidate_baseline();
            } else if elapsed < DEFAULT_MIN_CPU_SAMPLE_SECS {
                return self.expire_if_stale(now_ns);
            }
        }
        let Some(prev) = self.last_aggregate else {
            self.last_aggregate = Some(sample);
            self.last_timestamp_ns = Some(now_ns);
            return None;
        };
        let idle = sample.idle_time.saturating_sub(prev.idle_time);
        let total = sample
            .kernel_time
            .saturating_sub(prev.kernel_time)
            .saturating_add(sample.user_time.saturating_sub(prev.user_time));
        self.last_aggregate = Some(sample);
        self.last_timestamp_ns = Some(now_ns);
        if total <= 0 {
            return self.expire_if_stale(now_ns);
        }
        let busy = total.saturating_sub(idle).max(0);
        let pct = ((busy as f64 / total as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        let snap = CpuUsageSnapshot {
            total_usage: pct,
            max_core_usage: None,
            p_core_usage: None,
            e_core_usage: None,
            logical_processor_count: self.e_core_map.len().max(1),
        };
        self.cached = Some(snap);
        Some(snap)
    }

    pub fn sample_per_core(
        &mut self,
        now_ns: u64,
        cores: &[CoreTimeSample],
    ) -> Option<CpuUsageSnapshot> {
        if cores.is_empty() {
            return None;
        }
        if let Some(last_ns) = self.last_timestamp_ns {
            let elapsed = Self::elapsed_secs(last_ns, now_ns);
            if elapsed > DEFAULT_SUSPEND_THRESHOLD_SECS {
                self.invalidate_baseline();
            } else if elapsed < DEFAULT_MIN_CPU_SAMPLE_SECS {
                return self.expire_if_stale(now_ns);
            }
        }
        if self.last_cores.len() != cores.len() {
            self.last_cores.clear();
            self.last_cores.extend_from_slice(cores);
            self.last_timestamp_ns = Some(now_ns);
            return None;
        }

        let mut total_busy = 0i128;
        let mut total_all = 0i128;
        let mut max_core = 0u8;
        let mut p_busy = 0i128;
        let mut p_all = 0i128;
        let mut e_busy = 0i128;
        let mut e_all = 0i128;
        let has_hybrid = !self.e_core_map.is_empty()
            && self.e_core_map.len() == cores.len()
            && self.e_core_map.iter().any(|&e| e)
            && self.e_core_map.iter().any(|&e| !e);

        for (idx, (&cur, &prev)) in cores.iter().zip(self.last_cores.iter()).enumerate() {
            let d_idle = cur.idle_time.saturating_sub(prev.idle_time) as i128;
            let d_total = cur.kernel_time.saturating_sub(prev.kernel_time) as i128
                + cur.user_time.saturating_sub(prev.user_time) as i128;
            if d_total <= 0 {
                continue;
            }
            let d_busy = (d_total - d_idle).clamp(0, d_total);
            let core_pct = ((d_busy as f64 / d_total as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8;
            max_core = max_core.max(core_pct);
            total_busy += d_busy;
            total_all += d_total;
            if has_hybrid {
                if self.e_core_map[idx] {
                    e_busy += d_busy;
                    e_all += d_total;
                } else {
                    p_busy += d_busy;
                    p_all += d_total;
                }
            }
        }

        self.last_cores.copy_from_slice(cores);
        self.last_timestamp_ns = Some(now_ns);
        if total_all <= 0 {
            return self.expire_if_stale(now_ns);
        }
        let to_pct = |busy: i128, all: i128| -> Option<u8> {
            (all > 0).then(|| {
                ((busy as f64 / all as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8
            })
        };
        let snap = CpuUsageSnapshot {
            total_usage: to_pct(total_busy, total_all).unwrap_or(0),
            max_core_usage: Some(max_core),
            p_core_usage: if has_hybrid {
                to_pct(p_busy, p_all)
            } else {
                None
            },
            e_core_usage: if has_hybrid {
                to_pct(e_busy, e_all)
            } else {
                None
            },
            logical_processor_count: cores.len(),
        };
        self.cached = Some(snap);
        Some(snap)
    }

    pub fn expire_if_stale(&mut self, now_ns: u64) -> Option<CpuUsageSnapshot> {
        if let Some(last_ns) = self.last_timestamp_ns
            && Self::elapsed_secs(last_ns, now_ns) > DEFAULT_STALE_SNAPSHOT_SECS
        {
            self.cached = None;
        }
        self.cached
    }
}

/// Computes the exact union of metrics needed by active `TelemetryDemand` flags.
/// Zero-demand consumers cause zero polling.
#[derive(Debug, Default)]
pub struct TelemetryDemandTracker {
    demand: TelemetryDemand,
    overlay_active: bool,
    overlay_metrics: TelemetryMetrics,
}

impl TelemetryDemandTracker {
    pub const fn new() -> Self {
        Self {
            demand: TelemetryDemand::NONE,
            overlay_active: false,
            overlay_metrics: TelemetryMetrics::NONE,
        }
    }

    pub fn set_consumer(&mut self, flag: TelemetryDemand, active: bool) {
        if active {
            self.demand = self.demand.union(flag);
        } else {
            self.demand = self.demand.without(flag);
        }
    }

    pub fn set_overlay(&mut self, active: bool, metrics: TelemetryMetrics) {
        self.overlay_active = active;
        self.overlay_metrics = metrics.intersect(TelemetryMetrics::HARDWARE);
    }

    pub(crate) fn matches_overlay_selection(&self, metrics: TelemetryMetrics) -> bool {
        self.overlay_active && self.overlay_metrics == metrics.intersect(TelemetryMetrics::HARDWARE)
    }

    pub(crate) fn has_overlay_selection(&self) -> bool {
        self.overlay_active
    }

    pub(crate) const fn demand(&self) -> TelemetryDemand {
        self.demand
    }

    /// Overlay metrics replace the legacy overlay fallback only after a selection is provided.
    /// Non-overlay consumers keep their existing metric unions either way.
    pub fn resolved_metrics(&self, demand: TelemetryDemand) -> TelemetryMetrics {
        let mut metrics = self.requested_metrics();
        if self.has_overlay_selection() {
            metrics = metrics.union(legacy_demand_metrics(
                demand.without(TelemetryDemand::OVERLAY),
            ));
            if demand.contains(TelemetryDemand::OVERLAY)
                || self.demand.contains(TelemetryDemand::OVERLAY)
            {
                metrics = metrics
                    .union(TelemetryMetrics::FRAME_RATE)
                    .union(self.overlay_metrics);
            }
        } else {
            metrics = metrics.union(legacy_demand_metrics(demand));
        }
        metrics
    }

    pub const fn has_active_demand(&self) -> bool {
        !self.demand.is_empty() || self.overlay_active
    }

    pub fn has_ui_demand(&self) -> bool {
        self.overlay_active
            || self.demand.contains(TelemetryDemand::MAIN_WINDOW)
            || self.demand.contains(TelemetryDemand::OVERLAY)
            || self.demand.contains(TelemetryDemand::FAN_WINDOW)
            || self.demand.contains(TelemetryDemand::METRICS_WINDOW)
            || self.demand.contains(TelemetryDemand::BATTERY_WINDOW)
    }

    pub fn has_fan_only_demand(&self) -> bool {
        self.has_active_demand() && !self.has_ui_demand()
    }

    pub fn requested_metrics(&self) -> TelemetryMetrics {
        let mut m = if self.overlay_active {
            TelemetryMetrics::FRAME_RATE
        } else {
            TelemetryMetrics::NONE
        };
        if self.demand.contains(TelemetryDemand::MAIN_WINDOW) {
            m = m.union(TelemetryMetrics::MAIN_WINDOW_METRICS);
        }
        if self.demand.contains(TelemetryDemand::METRICS_WINDOW) {
            m = m.union(TelemetryMetrics::METRICS_WINDOW_METRICS);
        }
        if self.demand.contains(TelemetryDemand::BATTERY_WINDOW) {
            m = m.union(TelemetryMetrics::BATTERY_POWER);
        }
        if self.demand.contains(TelemetryDemand::OVERLAY) {
            m = m.union(self.overlay_metrics);
        }
        if self.demand.contains(TelemetryDemand::FAN_WINDOW) {
            m = m
                .union(TelemetryMetrics::TEMPERATURES)
                .union(TelemetryMetrics::CPU_FAN_RPM)
                .union(TelemetryMetrics::GPU_FAN_RPM);
        }
        if self.demand.contains(TelemetryDemand::FAN_CONTROLLER) {
            m = m
                .union(TelemetryMetrics::TEMPERATURES)
                .union(TelemetryMetrics::CPU_POWER)
                .union(TelemetryMetrics::CPU_THROTTLE_REASONS);
        }
        m
    }
}

/// Legacy consumer unions used when overlay demand is active without an explicit selection.
pub fn legacy_demand_metrics(demand: TelemetryDemand) -> TelemetryMetrics {
    let mut m = TelemetryMetrics::NONE;
    if demand.contains(TelemetryDemand::MAIN_WINDOW) {
        m = m.union(TelemetryMetrics::MAIN_WINDOW_METRICS);
    }
    if demand.contains(TelemetryDemand::OVERLAY) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_POWER)
            .union(TelemetryMetrics::CPU_USAGE)
            .union(TelemetryMetrics::GPU_POWER);
    }
    if demand.contains(TelemetryDemand::FAN_CONTROLLER) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_POWER)
            .union(TelemetryMetrics::CPU_THROTTLE_REASONS);
    }
    if demand.contains(TelemetryDemand::FAN_WINDOW) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_FAN_RPM)
            .union(TelemetryMetrics::GPU_FAN_RPM);
    }
    if demand.contains(TelemetryDemand::METRICS_WINDOW) {
        m = m
            .union(TelemetryMetrics::METRICS_WINDOW_METRICS)
            .union(TelemetryMetrics::CPU_USAGE);
    }
    if demand.contains(TelemetryDemand::BATTERY_WINDOW) {
        m = m.union(TelemetryMetrics::BATTERY_POWER);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_hybrid_p_and_e_core_usage_and_rebaselines_after_suspend() {
        let mut mon = CpuUsageMonitor::new(vec![false, true]);
        assert!(
            mon.sample_per_core(
                0,
                &[
                    CoreTimeSample {
                        idle_time: 100,
                        kernel_time: 200,
                        user_time: 0
                    },
                    CoreTimeSample {
                        idle_time: 100,
                        kernel_time: 200,
                        user_time: 0
                    },
                ],
            )
            .is_none()
        );

        // 1 second later: P-core 80% busy, E-core 20% busy -> 50% total, 80% max.
        let snap = mon
            .sample_per_core(
                1_000_000_000,
                &[
                    CoreTimeSample {
                        idle_time: 120,
                        kernel_time: 280,
                        user_time: 20,
                    },
                    CoreTimeSample {
                        idle_time: 180,
                        kernel_time: 300,
                        user_time: 0,
                    },
                ],
            )
            .expect("should produce snapshot");
        assert_eq!(snap.total_usage, 50);
        assert_eq!(snap.max_core_usage, Some(80));
        assert_eq!(snap.p_core_usage, Some(80));
        assert_eq!(snap.e_core_usage, Some(20));

        // 20 seconds gap triggers suspend re-baseline (returns None instead of bogus spike).
        assert!(
            mon.sample_per_core(
                21_000_000_000,
                &[
                    CoreTimeSample {
                        idle_time: 900,
                        kernel_time: 1200,
                        user_time: 50
                    },
                    CoreTimeSample {
                        idle_time: 900,
                        kernel_time: 1200,
                        user_time: 50
                    },
                ],
            )
            .is_none()
        );
    }

    #[test]
    fn demand_tracker_stops_sampling_when_idle_and_separates_fan_only() {
        let mut dt = TelemetryDemandTracker::new();
        assert!(!dt.has_active_demand());
        assert!(dt.requested_metrics().is_empty());

        dt.set_consumer(TelemetryDemand::FAN_CONTROLLER, true);
        assert!(dt.has_fan_only_demand());
        assert!(
            dt.requested_metrics()
                .contains(TelemetryMetrics::TEMPERATURES)
        );
        assert!(!dt.requested_metrics().contains(TelemetryMetrics::GPU_POWER));

        dt.set_overlay(true, TelemetryMetrics::GPU_POWER);
        assert!(!dt.has_fan_only_demand());
        assert!(
            dt.requested_metrics()
                .contains(TelemetryMetrics::FRAME_RATE)
        );
    }

    #[test]
    fn overlay_selection_replaces_legacy_fallback_and_ram_only_skips_hardware() {
        let mut dt = TelemetryDemandTracker::new();
        dt.set_consumer(TelemetryDemand::OVERLAY, true);

        let legacy = dt.resolved_metrics(TelemetryDemand::OVERLAY);
        assert!(legacy.contains(TelemetryMetrics::CPU_POWER));
        assert!(legacy.contains(TelemetryMetrics::GPU_POWER));
        assert!(cpu_details::metrics_need_driver(legacy));
        assert!(cpu_details::metrics_need_gpu_sensors(legacy));

        dt.set_overlay(
            true,
            TelemetryMetrics::RAM_USAGE.union(TelemetryMetrics::RAM_SPEED),
        );
        let ram = dt.resolved_metrics(TelemetryDemand::OVERLAY);
        assert!(ram.contains(TelemetryMetrics::RAM_USAGE));
        assert!(ram.contains(TelemetryMetrics::FRAME_RATE));
        assert!(!ram.contains(TelemetryMetrics::CPU_POWER));
        assert!(!ram.contains(TelemetryMetrics::GPU_POWER));
        assert!(cpu_details::metrics_are_ram_or_fps_only(ram));
        assert!(!cpu_details::metrics_need_driver(ram));
        assert!(!cpu_details::metrics_need_gpu_sensors(ram));

        dt.set_overlay(true, TelemetryMetrics::CPU_EFFECTIVE_CLOCK);
        let clocks = dt.resolved_metrics(TelemetryDemand::OVERLAY);
        assert!(clocks.contains(TelemetryMetrics::CPU_EFFECTIVE_CLOCK));
        assert!(!clocks.contains(TelemetryMetrics::GPU_POWER));
        assert!(cpu_details::metrics_need_cpu_clocks(clocks));
        assert!(!cpu_details::metrics_need_gpu_sensors(clocks));

        dt.set_consumer(TelemetryDemand::FAN_CONTROLLER, true);
        let mixed = dt.resolved_metrics(
            TelemetryDemand::OVERLAY.union(TelemetryDemand::FAN_CONTROLLER),
        );
        assert!(mixed.contains(TelemetryMetrics::CPU_EFFECTIVE_CLOCK));
        assert!(mixed.contains(TelemetryMetrics::TEMPERATURES));
        assert!(mixed.contains(TelemetryMetrics::CPU_POWER));
        assert!(mixed.contains(TelemetryMetrics::CPU_THROTTLE_REASONS));
    }

    #[test]
    fn cpu_usage_monitor_reuses_last_cores_buffer() {
        let mut mon = CpuUsageMonitor::new(vec![false, true]);
        let s1 = [
            CoreTimeSample {
                idle_time: 100,
                kernel_time: 200,
                user_time: 0,
            },
            CoreTimeSample {
                idle_time: 100,
                kernel_time: 200,
                user_time: 0,
            },
        ];
        assert!(mon.sample_per_core(0, &s1).is_none());
        let ptr_before = mon.last_cores.as_ptr();
        let cap_before = mon.last_cores.capacity();

        let s2 = [
            CoreTimeSample {
                idle_time: 150,
                kernel_time: 300,
                user_time: 0,
            },
            CoreTimeSample {
                idle_time: 150,
                kernel_time: 300,
                user_time: 0,
            },
        ];
        assert!(mon.sample_per_core(1_000_000_000, &s2).is_some());
        assert_eq!(mon.last_cores.as_ptr(), ptr_before);
        assert_eq!(mon.last_cores.capacity(), cap_before);
    }

    #[test]
    fn system_memory_monitor_caches_clamps_and_clears_on_failure() {
        struct FakeMem(Option<SystemMemoryRaw>, usize);
        impl MemoryStatusSource for FakeMem {
            fn query_memory_status(&mut self) -> Option<SystemMemoryRaw> {
                self.1 += 1;
                self.0
            }
        }

        let mut src = FakeMem(
            Some(SystemMemoryRaw {
                memory_load_percent: 142,
                total_phys_bytes: 32 * 1024 * 1024 * 1024,
                avail_phys_bytes: 12 * 1024 * 1024 * 1024,
            }),
            0,
        );
        let mut mon = SystemMemoryMonitor::new();
        let first = mon.sample(1_000_000_000, &mut src).expect("sample");
        assert_eq!(first.used_percent, 100);
        assert_eq!(first.total_mb, 32 * 1024);
        assert_eq!(first.used_mb, 20 * 1024);
        assert_eq!(src.1, 1);

        // Within 200 ms interval: reuses cache without querying source.
        assert_eq!(mon.sample(1_100_000_000, &mut src), Some(first));
        assert_eq!(src.1, 1);

        // After 200 ms: queries again and clears cache on failure.
        src.0 = None;
        assert_eq!(mon.sample(1_250_000_000, &mut src), None);
        assert_eq!(src.1, 2);
    }

    #[test]
    fn read_system_cpu_times_returns_non_negative_counters() {
        let sample = read_system_cpu_times().expect("GetSystemTimes");
        assert!(sample.idle_time >= 0);
        assert!(sample.kernel_time >= 0);
        assert!(sample.user_time >= 0);
        assert!(sample.kernel_time + sample.user_time >= sample.idle_time);
    }
}
