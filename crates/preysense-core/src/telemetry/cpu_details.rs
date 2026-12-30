//! Overlay CPU detail math, demand helpers, and a bounded demand-driven clock worker.
//!
//! Observed PL1/PL2 follow `ProductionHardwareService.ResolveObservedCpuPowerLimits`:
//! the tighter enabled MSR/MMIO threshold. Active/effective clocks follow
//! `CpuTelemetryReader.SampleTopologyClocks` maxima. Per-core APERF/MPERF/TSC
//! sampling stays on one worker so the UI poll thread never pins processors.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use preysense_contracts::clock::Clock;
use preysense_contracts::{TransportDomain, TransportHealthTracker};
use preysense_driver::driver_abi::{CpuDriverBackend, DriverBackend};
use preysense_driver::msr::{
    CpuPowerLimitController, CpuTelemetryReader, IntelTccTempMasks, MmioPowerLimitsSnapshot,
    PowerLimitsSnapshot,
};

use super::TelemetryMetrics;

/// Active/effective package clocks reported to overlay consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CpuClockDetails {
    pub active_mhz: Option<i32>,
    pub effective_mhz: Option<i32>,
}

/// Latest completed clock sample tagged with the generation that produced it.
#[derive(Debug, Clone, Copy)]
struct ClockWorkerResult {
    generation: u64,
    captured_at_ns: u64,
    details: CpuClockDetails,
}

enum ClockWorkerMsg {
    Sample {
        generation: u64,
        include_effective: bool,
        driver: Arc<DriverBackend>,
        tracker: TransportHealthTracker,
        clock: Arc<dyn Clock>,
        masks: IntelTccTempMasks,
        known_tcc_width: bool,
        logical_count: usize,
    },
    Reset,
    Stop,
}

/// Single bounded worker that samples per-core clocks only when overlay demand asks.
pub(crate) struct CpuClockWorker {
    tx: Option<SyncSender<ClockWorkerMsg>>,
    join: Option<JoinHandle<()>>,
    latest: Arc<Mutex<Option<ClockWorkerResult>>>,
    generation: Arc<AtomicU64>,
    busy: Arc<AtomicBool>,
}

impl Default for CpuClockWorker {
    fn default() -> Self {
        Self {
            tx: None,
            join: None,
            latest: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(1)),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl CpuClockWorker {
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Drops in-flight and cached results after stop, suspend, or metric deselection.
    pub(crate) fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut latest) = self.latest.lock() {
            *latest = None;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(ClockWorkerMsg::Reset);
        }
    }

    pub(crate) fn latest(&self, now_ns: u64, max_age_ns: u64) -> Option<CpuClockDetails> {
        let generation = self.generation();
        let latest = self.latest.lock().ok()?;
        let sample = (*latest)?;
        if sample.generation != generation {
            return None;
        }
        if now_ns.saturating_sub(sample.captured_at_ns) > max_age_ns {
            return None;
        }
        Some(sample.details)
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub(crate) fn request_sample(
        &mut self,
        include_effective: bool,
        driver: Arc<DriverBackend>,
        tracker: TransportHealthTracker,
        clock: Arc<dyn Clock>,
        masks: IntelTccTempMasks,
        known_tcc_width: bool,
    ) {
        self.ensure_started();
        if self.busy.load(Ordering::Acquire) {
            return;
        }
        let Some(tx) = &self.tx else {
            return;
        };
        let msg = ClockWorkerMsg::Sample {
            generation: self.generation(),
            include_effective,
            driver,
            tracker,
            clock,
            masks,
            known_tcc_width,
            logical_count: preysense_driver::msr::active_logical_processor_count(),
        };
        match tx.try_send(msg) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    pub(crate) fn stop(&mut self) {
        self.invalidate();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(ClockWorkerMsg::Stop);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        self.busy.store(false, Ordering::Release);
    }

    fn ensure_started(&mut self) {
        if self.tx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel::<ClockWorkerMsg>(1);
        let latest = Arc::clone(&self.latest);
        let generation = Arc::clone(&self.generation);
        let busy = Arc::clone(&self.busy);
        let join = thread::Builder::new()
            .name("preysense-cpu-clocks".into())
            .spawn(move || {
                let mut reader: Option<CpuTelemetryReader> = None;
                let mut observed_gen: u64 = 0;
                while let Ok(msg) = rx.recv() {
                    match msg {
                        ClockWorkerMsg::Stop => break,
                        ClockWorkerMsg::Reset => {
                            if let Some(reader) = reader.as_ref() {
                                reader.reset_frequency_baselines();
                            }
                            if let Ok(mut slot) = latest.lock() {
                                *slot = None;
                            }
                        }
                        ClockWorkerMsg::Sample {
                            generation: requested,
                            include_effective,
                            driver,
                            tracker,
                            clock,
                            masks,
                            known_tcc_width,
                            logical_count,
                        } => {
                            busy.store(true, Ordering::Release);
                            if requested != generation.load(Ordering::Acquire) {
                                if let Some(reader) = reader.as_ref() {
                                    reader.reset_frequency_baselines();
                                }
                                busy.store(false, Ordering::Release);
                                continue;
                            }
                            if observed_gen != requested {
                                if let Some(reader) = reader.as_ref() {
                                    reader.reset_frequency_baselines();
                                }
                                observed_gen = requested;
                            }
                            let now_ms = clock.monotonic_nanos() / 1_000_000;
                            let Ok(permit) = tracker.try_acquire(TransportDomain::Driver, now_ms)
                            else {
                                busy.store(false, Ordering::Release);
                                continue;
                            };
                            let sampler = reader.get_or_insert_with(|| {
                                CpuTelemetryReader::new(Arc::clone(&clock), masks, known_tcc_width)
                            });
                            let details = sample_clock_details(
                                sampler,
                                driver.as_ref(),
                                include_effective,
                                logical_count,
                            );
                            permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
                            if requested == generation.load(Ordering::Acquire)
                                && let Ok(mut slot) = latest.lock()
                            {
                                *slot = Some(ClockWorkerResult {
                                    generation: requested,
                                    captured_at_ns: clock.monotonic_nanos(),
                                    details,
                                });
                            }
                            busy.store(false, Ordering::Release);
                        }
                    }
                }
            })
            .ok();
        if join.is_some() {
            self.tx = Some(tx);
            self.join = join;
        }
    }
}

impl Drop for CpuClockWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Picks the tighter enabled observed PL1/PL2 from MSR and optional MMIO snapshots.
pub(crate) fn resolve_observed_cpu_power_limits(
    msr: PowerLimitsSnapshot,
    mmio: MmioPowerLimitsSnapshot,
) -> (Option<i32>, Option<i32>) {
    (
        tightest_enabled(
            msr.pl1_watts,
            msr.success && msr.pl1_enabled,
            mmio.pl1_watts,
            mmio.success && mmio.pl1_enabled,
        ),
        tightest_enabled(
            msr.pl2_watts,
            msr.success && msr.pl2_enabled,
            mmio.pl2_watts,
            mmio.success && mmio.pl2_enabled,
        ),
    )
}

fn tightest_enabled(first: i32, use_first: bool, second: i32, use_second: bool) -> Option<i32> {
    let a = (use_first && first > 0).then_some(first);
    let b = (use_second && second > 0).then_some(second);
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

/// Overlay/package clocks are the maxima across sampled P-core and E-core values.
pub(crate) fn max_optional_mhz(a: Option<i32>, b: Option<i32>) -> Option<i32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

pub(crate) fn clock_details_from_topology(
    p_active: Option<i32>,
    e_active: Option<i32>,
    p_effective: Option<i32>,
    e_effective: Option<i32>,
    include_active: bool,
    include_effective: bool,
) -> CpuClockDetails {
    CpuClockDetails {
        active_mhz: include_active
            .then(|| max_optional_mhz(p_active, e_active))
            .flatten(),
        effective_mhz: include_effective
            .then(|| max_optional_mhz(p_effective, e_effective))
            .flatten(),
    }
}

fn sample_clock_details(
    reader: &CpuTelemetryReader,
    driver: &dyn CpuDriverBackend,
    include_effective: bool,
    logical_count: usize,
) -> CpuClockDetails {
    let (p_active, e_active, p_effective, e_effective) =
        reader.sample_topology_clocks(driver, include_effective, logical_count);
    clock_details_from_topology(
        p_active,
        e_active,
        p_effective,
        e_effective,
        true,
        include_effective,
    )
}

/// Metrics that require the CPU driver, EC, or MCHBAR. RAM, usage, FPS, and battery do not.
pub(crate) fn metrics_need_driver(metrics: TelemetryMetrics) -> bool {
    metrics.intersects(
        TelemetryMetrics::CPU_TEMPERATURE
            .union(TelemetryMetrics::CPU_FAN_RPM)
            .union(TelemetryMetrics::GPU_FAN_RPM)
            .union(TelemetryMetrics::CPU_CLOCK)
            .union(TelemetryMetrics::CPU_VOLTAGE)
            .union(TelemetryMetrics::CPU_POWER)
            .union(TelemetryMetrics::CPU_EFFECTIVE_CLOCK)
            .union(TelemetryMetrics::CPU_POWER_LIMIT)
            .union(TelemetryMetrics::CPU_THROTTLE_REASONS),
    )
}

pub(crate) fn metrics_need_gpu_sensors(metrics: TelemetryMetrics) -> bool {
    metrics.intersects(TelemetryMetrics::GPU_SENSORS)
}

pub(crate) fn metrics_need_cpu_clocks(metrics: TelemetryMetrics) -> bool {
    metrics.contains(TelemetryMetrics::CPU_CLOCK)
        || metrics.contains(TelemetryMetrics::CPU_EFFECTIVE_CLOCK)
}

#[cfg(test)]
pub(super) fn metrics_are_ram_or_fps_only(metrics: TelemetryMetrics) -> bool {
    let allowed = TelemetryMetrics::RAM_USAGE
        .union(TelemetryMetrics::RAM_SPEED)
        .union(TelemetryMetrics::FRAME_RATE);
    metrics.intersect(allowed) == metrics
}

/// Reads MSR `0x610` and cached/qualified MCHBAR MMIO limits without writing hardware.
pub(crate) fn read_observed_cpu_power_limits(
    driver: &dyn CpuDriverBackend,
    mchbar_base: Option<u64>,
) -> (Option<i32>, Option<i32>) {
    let msr = CpuPowerLimitController::read_msr_power_limits(driver);
    let mmio = mchbar_base
        .filter(|&base| base != 0)
        .map(|base| CpuPowerLimitController::read_mmio_power_limits(driver, base))
        .unwrap_or_default();
    resolve_observed_cpu_power_limits(msr, mmio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_driver::msr::{MSR_610_PL1_ENABLE_BIT, MSR_610_PL2_ENABLE_BIT};

    fn msr_limits(pl1: i32, pl2: i32, pl1_on: bool, pl2_on: bool) -> PowerLimitsSnapshot {
        PowerLimitsSnapshot {
            success: true,
            pl1_watts: pl1,
            pl2_watts: pl2,
            pl1_enabled: pl1_on,
            pl2_enabled: pl2_on,
            ..PowerLimitsSnapshot::default()
        }
    }

    fn mmio_limits(pl1: i32, pl2: i32, pl1_on: bool, pl2_on: bool) -> MmioPowerLimitsSnapshot {
        MmioPowerLimitsSnapshot {
            success: true,
            pl1_watts: pl1,
            pl2_watts: pl2,
            pl1_enabled: pl1_on,
            pl2_enabled: pl2_on,
            ..MmioPowerLimitsSnapshot::default()
        }
    }

    #[test]
    fn observed_limits_keep_tighter_enabled_msr_or_mmio() {
        let (pl1, pl2) = resolve_observed_cpu_power_limits(
            msr_limits(65, 90, true, true),
            mmio_limits(45, 80, true, true),
        );
        assert_eq!(pl1, Some(45));
        assert_eq!(pl2, Some(80));

        let (pl1, pl2) = resolve_observed_cpu_power_limits(
            msr_limits(55, 70, true, false),
            mmio_limits(40, 60, false, true),
        );
        assert_eq!(pl1, Some(55));
        assert_eq!(pl2, Some(60));

        let (pl1, pl2) = resolve_observed_cpu_power_limits(
            msr_limits(0, 90, true, true),
            MmioPowerLimitsSnapshot::default(),
        );
        assert_eq!(pl1, None);
        assert_eq!(pl2, Some(90));
        let _ = (MSR_610_PL1_ENABLE_BIT, MSR_610_PL2_ENABLE_BIT);
    }

    #[test]
    fn overlay_clocks_use_max_p_and_e_core_values() {
        let details =
            clock_details_from_topology(Some(4200), Some(3600), Some(2100), Some(1800), true, true);
        assert_eq!(details.active_mhz, Some(4200));
        assert_eq!(details.effective_mhz, Some(2100));

        let active_only = clock_details_from_topology(
            Some(4200),
            Some(4800),
            Some(2100),
            Some(2400),
            true,
            false,
        );
        assert_eq!(active_only.active_mhz, Some(4800));
        assert_eq!(active_only.effective_mhz, None);
    }

    #[test]
    fn ram_only_metrics_do_not_need_driver_or_gpu() {
        let ram = TelemetryMetrics::RAM_USAGE
            .union(TelemetryMetrics::RAM_SPEED)
            .union(TelemetryMetrics::FRAME_RATE);
        assert!(metrics_are_ram_or_fps_only(ram));
        assert!(!metrics_need_driver(ram));
        assert!(!metrics_need_gpu_sensors(ram));
        assert!(!metrics_need_cpu_clocks(ram));

        let clocks = TelemetryMetrics::CPU_EFFECTIVE_CLOCK;
        assert!(metrics_need_driver(clocks));
        assert!(metrics_need_cpu_clocks(clocks));
        assert!(!metrics_need_gpu_sensors(clocks));
        assert!(!metrics_are_ram_or_fps_only(clocks));
    }
}
