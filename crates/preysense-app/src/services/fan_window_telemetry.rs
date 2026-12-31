//! Demand-driven snapshot and throttling adapter for the fan curve window,
//! matching `PreySense.Frontend/Services/FanWindowTelemetry.cs`.
//!
//! Zero polling or background threads: callers only receive snapshots while
//! the fan window is visible and `TelemetryDemand::FAN_WINDOW` is asserted.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use preysense_contracts::{
    TelemetryDemand, TelemetryFreshness, TelemetrySnapshot, TemperatureUnit,
};
use preysense_core::telemetry::{TelemetryDemandTracker, TelemetryMetrics};

use crate::formatting::{EM_DASH, format_rpm, format_temperature};

/// Minimum valid Celsius reading displayed in fan curve readouts (`> 0`).
pub const MIN_VALID_TEMP_C: i32 = 1;
/// Maximum valid Celsius reading displayed in fan curve readouts (`<= 125`).
pub const MAX_VALID_TEMP_C: i32 = 125;

/// Consumer sink notified when `FanWindowTelemetry` acquires or releases demand.
pub trait TelemetryDemandSink: Send + Sync {
    fn set_demand(&self, flag: TelemetryDemand, active: bool);
}

impl<T: TelemetryDemandSink + ?Sized> TelemetryDemandSink for Arc<T> {
    fn set_demand(&self, flag: TelemetryDemand, active: bool) {
        (**self).set_demand(flag, active);
    }
}

impl TelemetryDemandSink for Mutex<TelemetryDemandTracker> {
    fn set_demand(&self, flag: TelemetryDemand, active: bool) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_consumer(flag, active);
    }
}

/// Pre-formatted CPU/GPU thermal and fan-speed readout labels for the fan window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedFanReadout {
    pub cpu_temperature: String,
    pub cpu_fan: String,
    pub gpu_temperature: String,
    pub gpu_fan: String,
}

/// Returns all em-dash (`—`) placeholders when no valid snapshot is available.
pub fn format_fan_readout_unavailable() -> FormattedFanReadout {
    FormattedFanReadout {
        cpu_temperature: EM_DASH.to_owned(),
        cpu_fan: EM_DASH.to_owned(),
        gpu_temperature: EM_DASH.to_owned(),
        gpu_fan: EM_DASH.to_owned(),
    }
}

/// Formats CPU/GPU temperature and fan RPM fields from a [`TelemetrySnapshot`],
/// respecting explicit freshness and valid sensor bounds (0 RPM is valid).
pub fn format_fan_readout(
    snapshot: &TelemetrySnapshot,
    unit: TemperatureUnit,
) -> FormattedFanReadout {
    let fmt_temp = |freshness: TelemetryFreshness, value: Option<i32>| -> String {
        if freshness == TelemetryFreshness::Unavailable {
            return EM_DASH.to_owned();
        }
        match value {
            Some(c) if (MIN_VALID_TEMP_C..=MAX_VALID_TEMP_C).contains(&c) => {
                format_temperature(Some(c as f64), unit, false)
            }
            _ => EM_DASH.to_owned(),
        }
    };
    let fmt_rpm = |freshness: TelemetryFreshness, value: Option<u32>| -> String {
        if freshness == TelemetryFreshness::Unavailable {
            EM_DASH.to_owned()
        } else {
            format_rpm(value)
        }
    };

    FormattedFanReadout {
        cpu_temperature: fmt_temp(
            snapshot.cpu.temp_celsius.freshness,
            snapshot.cpu.temp_celsius.value,
        ),
        cpu_fan: fmt_rpm(snapshot.fans.cpu_rpm.freshness, snapshot.fans.cpu_rpm.value),
        gpu_temperature: fmt_temp(
            snapshot.gpu.temp_celsius.freshness,
            snapshot.gpu.temp_celsius.value,
        ),
        gpu_fan: fmt_rpm(snapshot.fans.gpu_rpm.freshness, snapshot.fans.gpu_rpm.value),
    }
}

type SnapshotCallback = Arc<dyn Fn(&TelemetrySnapshot) + Send + Sync>;

struct InnerState {
    visible: bool,
    disposed: bool,
    last_notified_demand: bool,
    min_interval_ns: Option<u64>,
    last_emitted_ns: Option<u64>,
    latest: Option<TelemetrySnapshot>,
    callback: Option<SnapshotCallback>,
}

/// Demand-gated, optionally throttled telemetry adapter for the fan curve window.
pub struct FanWindowTelemetry {
    demand_sink: Option<Arc<dyn TelemetryDemandSink>>,
    demand_lock: Mutex<()>,
    state: Mutex<InnerState>,
}

impl core::fmt::Debug for FanWindowTelemetry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FanWindowTelemetry")
            .field("visible", &self.is_visible())
            .field("demand", &self.telemetry_demand())
            .field("has_demand_sink", &self.demand_sink.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for FanWindowTelemetry {
    fn default() -> Self {
        Self::standalone()
    }
}

impl FanWindowTelemetry {
    /// Creates an adapter backed by a demand sink (e.g. `Arc<Mutex<TelemetryDemandTracker>>`).
    pub fn new(demand_sink: Arc<dyn TelemetryDemandSink>) -> Self {
        Self {
            demand_sink: Some(demand_sink),
            demand_lock: Mutex::new(()),
            state: Mutex::new(InnerState {
                visible: false,
                disposed: false,
                last_notified_demand: false,
                min_interval_ns: None,
                last_emitted_ns: None,
                latest: None,
                callback: None,
            }),
        }
    }

    /// Creates a standalone adapter without an external demand sink.
    pub fn standalone() -> Self {
        Self {
            demand_sink: None,
            demand_lock: Mutex::new(()),
            state: Mutex::new(InnerState {
                visible: false,
                disposed: false,
                last_notified_demand: false,
                min_interval_ns: None,
                last_emitted_ns: None,
                latest: None,
                callback: None,
            }),
        }
    }

    /// Configures an optional minimum spacing between forwarded snapshots.
    /// Zero or `None` disables throttling and forwards at the producer's sampling rate.
    pub fn with_min_interval(self, interval: Option<Duration>) -> Self {
        self.set_min_interval(interval);
        self
    }

    pub fn set_min_interval(&self, interval: Option<Duration>) {
        let min_ns = interval
            .filter(|d| !d.is_zero())
            .map(|d| d.as_nanos().min(u64::MAX as u128) as u64);
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .min_interval_ns = min_ns;
    }

    pub fn is_visible(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).visible
    }

    pub fn is_disposed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disposed
    }

    /// Returns `TelemetryDemand::FAN_WINDOW` when visible, or `TelemetryDemand::NONE` when idle.
    pub fn telemetry_demand(&self) -> TelemetryDemand {
        if self.is_visible() {
            TelemetryDemand::FAN_WINDOW
        } else {
            TelemetryDemand::NONE
        }
    }

    /// Returns the minimal metric bitmask required by the fan window right now.
    pub fn requested_metrics(&self) -> TelemetryMetrics {
        if self.is_visible() {
            TelemetryMetrics::TEMPERATURES
                .union(TelemetryMetrics::CPU_FAN_RPM)
                .union(TelemetryMetrics::GPU_FAN_RPM)
        } else {
            TelemetryMetrics::NONE
        }
    }

    /// Updates fan-window visibility and asserts/releases `TelemetryDemand::FAN_WINDOW`.
    /// Returns `true` if the visibility state changed.
    pub fn set_visible(&self, visible: bool) -> bool {
        let (changed, needs_sync) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let effective = visible && !st.disposed;
            let changed = st.visible != effective;
            if changed {
                st.visible = effective;
                if !effective {
                    st.last_emitted_ns = None;
                    st.latest = None;
                }
            }
            (changed, st.last_notified_demand != st.visible)
        };
        if needs_sync {
            self.sync_demand();
        }
        changed
    }

    fn sync_demand(&self) {
        let Some(sink) = &self.demand_sink else {
            return;
        };
        let _notify_guard = self.demand_lock.lock().unwrap_or_else(|e| e.into_inner());
        let target = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.last_notified_demand == st.visible {
                return;
            }
            st.visible
        };
        let mut guard = DemandUnwindGuard {
            state: &self.state,
            target,
            completed: false,
        };
        sink.set_demand(TelemetryDemand::FAN_WINDOW, target);
        guard.completed = true;
    }

    pub fn set_on_snapshot<F>(&self, callback: F)
    where
        F: Fn(&TelemetrySnapshot) + Send + Sync + 'static,
    {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .callback = Some(Arc::new(callback));
    }

    pub fn clear_on_snapshot(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .callback = None;
    }

    pub fn latest_snapshot(&self) -> Option<TelemetrySnapshot> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .latest
            .clone()
    }

    /// Forwards a snapshot using `snapshot.captured_at_ns` for throttling.
    /// Returns `true` when accepted and delivered.
    pub fn on_snapshot(&self, snapshot: &TelemetrySnapshot) -> bool {
        self.on_snapshot_at(snapshot, snapshot.captured_at_ns)
    }

    /// Forwards a snapshot using an explicit monotonic `now_ns` timestamp for throttling.
    /// Returns `true` when accepted and delivered.
    pub fn on_snapshot_at(&self, snapshot: &TelemetrySnapshot, now_ns: u64) -> bool {
        let cb = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.visible || st.disposed {
                return false;
            }
            if let (Some(min_ns), Some(last_ns)) = (st.min_interval_ns, st.last_emitted_ns)
                && now_ns >= last_ns
                && now_ns.saturating_sub(last_ns) < min_ns
            {
                return false;
            }
            st.last_emitted_ns = Some(now_ns);
            st.latest = Some(snapshot.clone());
            st.callback.clone()
        };
        if let Some(cb) = cb {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(snapshot)));
        }
        true
    }

    /// Releases demand, clears cached snapshot and callback, and prevents future activation.
    pub fn dispose(&self) {
        let needs_sync = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.disposed {
                st.disposed = true;
                st.visible = false;
                st.callback = None;
                st.latest = None;
                st.last_emitted_ns = None;
            }
            st.last_notified_demand
        };
        if needs_sync {
            self.sync_demand();
        }
    }
}

struct DemandUnwindGuard<'a> {
    state: &'a Mutex<InnerState>,
    target: bool,
    completed: bool,
}

impl Drop for DemandUnwindGuard<'_> {
    fn drop(&mut self) {
        // On unwind during acquire (`target == true`), record `true` so `dispose()`
        // still attempts an idempotent release; on unwind during release, leave `true`
        // so `dispose()` retries.
        if self.completed || self.target {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .last_notified_demand = self.target;
        }
    }
}

impl Drop for FanWindowTelemetry {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::TelemetrySample;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn make_snapshot(
        seq: u64,
        ts_ns: u64,
        cpu_c: i32,
        gpu_c: i32,
        cpu_rpm: u32,
        gpu_rpm: u32,
    ) -> TelemetrySnapshot {
        let mut s = TelemetrySnapshot {
            sequence: seq,
            captured_at_ns: ts_ns,
            ..Default::default()
        };
        s.cpu.temp_celsius = TelemetrySample::fresh(cpu_c, ts_ns);
        s.gpu.temp_celsius = TelemetrySample::fresh(gpu_c, ts_ns);
        s.fans.cpu_rpm = TelemetrySample::fresh(cpu_rpm, ts_ns);
        s.fans.gpu_rpm = TelemetrySample::fresh(gpu_rpm, ts_ns);
        s
    }

    #[test]
    fn demand_gating_throttles_when_visible_and_is_idle_when_hidden() {
        let tracker = Arc::new(Mutex::new(TelemetryDemandTracker::new()));
        let sink: Arc<dyn TelemetryDemandSink> = tracker.clone();
        let adapter =
            FanWindowTelemetry::new(sink).with_min_interval(Some(Duration::from_millis(500)));

        let delivered = Arc::new(AtomicUsize::new(0));
        let d = Arc::clone(&delivered);
        adapter.set_on_snapshot(move |_| {
            d.fetch_add(1, Ordering::Relaxed);
        });

        assert!(!adapter.is_visible());
        assert_eq!(adapter.telemetry_demand(), TelemetryDemand::NONE);
        assert!(adapter.requested_metrics().is_empty());
        assert!(!tracker.lock().unwrap().has_active_demand());

        let s1 = make_snapshot(1, 1_000_000_000, 62, 58, 2200, 0);
        assert!(!adapter.on_snapshot(&s1));
        assert_eq!(delivered.load(Ordering::Relaxed), 0);
        assert!(adapter.latest_snapshot().is_none());

        assert!(adapter.set_visible(true));
        assert!(!adapter.set_visible(true)); // idempotent
        assert_eq!(adapter.telemetry_demand(), TelemetryDemand::FAN_WINDOW);
        assert!(
            adapter
                .requested_metrics()
                .contains(TelemetryMetrics::TEMPERATURES)
        );
        assert!(tracker.lock().unwrap().has_ui_demand());

        assert!(adapter.on_snapshot(&s1));
        assert_eq!(delivered.load(Ordering::Relaxed), 1);

        // Within 500 ms throttle window -> dropped.
        let s2 = make_snapshot(2, 1_499_999_999, 63, 59, 2300, 1200);
        assert!(!adapter.on_snapshot(&s2));
        assert_eq!(delivered.load(Ordering::Relaxed), 1);

        // At 500 ms -> delivered.
        let s3 = make_snapshot(3, 1_500_000_000, 64, 60, 2400, 1500);
        assert!(adapter.on_snapshot(&s3));
        assert_eq!(delivered.load(Ordering::Relaxed), 2);
        assert_eq!(adapter.latest_snapshot().unwrap().sequence, 3);

        // Backwards timestamp resets cleanly without stalling permanently.
        let s4 = make_snapshot(4, 100, 65, 61, 2500, 1600);
        assert!(adapter.on_snapshot(&s4));
        assert_eq!(delivered.load(Ordering::Relaxed), 3);

        // Hiding drops demand and clears cached snapshot.
        assert!(adapter.set_visible(false));
        assert!(!tracker.lock().unwrap().has_active_demand());
        assert!(adapter.latest_snapshot().is_none());
        assert!(!adapter.on_snapshot(&s3));

        // Panic in subscriber is isolated.
        adapter.set_on_snapshot(|_| panic!("isolated telemetry callback panic"));
        assert!(adapter.set_visible(true));
        assert!(adapter.on_snapshot_at(&s3, 2_000_000_000));

        adapter.dispose();
        assert!(!adapter.is_visible());
        assert!(!adapter.set_visible(true));
        assert!(!tracker.lock().unwrap().has_active_demand());
    }

    #[test]
    fn formats_valid_zero_rpm_and_rejects_invalid_temperatures() {
        let mut s = make_snapshot(1, 1, 70, 100, 0, 3400);
        assert_eq!(
            format_fan_readout(&s, TemperatureUnit::Celsius),
            FormattedFanReadout {
                cpu_temperature: "70 °C".to_owned(),
                cpu_fan: "0 RPM".to_owned(),
                gpu_temperature: "100 °C".to_owned(),
                gpu_fan: "3400 RPM".to_owned(),
            }
        );
        assert_eq!(
            format_fan_readout(&s, TemperatureUnit::Fahrenheit),
            FormattedFanReadout {
                cpu_temperature: "158 °F".to_owned(),
                cpu_fan: "0 RPM".to_owned(),
                gpu_temperature: "212 °F".to_owned(),
                gpu_fan: "3400 RPM".to_owned(),
            }
        );

        s.cpu.temp_celsius = TelemetrySample::fresh(0, 1);
        s.gpu.temp_celsius = TelemetrySample::fresh(126, 1);
        s.fans.gpu_rpm = TelemetrySample::unavailable(1);
        assert_eq!(
            format_fan_readout(&s, TemperatureUnit::Celsius),
            FormattedFanReadout {
                cpu_temperature: EM_DASH.to_owned(),
                cpu_fan: "0 RPM".to_owned(),
                gpu_temperature: EM_DASH.to_owned(),
                gpu_fan: EM_DASH.to_owned(),
            }
        );

        let unavail = format_fan_readout_unavailable();
        assert_eq!(unavail.cpu_temperature, EM_DASH);
        assert_eq!(unavail.cpu_fan, EM_DASH);
        assert_eq!(unavail.gpu_temperature, EM_DASH);
        assert_eq!(unavail.gpu_fan, EM_DASH);
    }

    #[test]
    fn demand_acquire_release_stays_balanced_under_double_dispose_and_concurrency() {
        #[derive(Default)]
        struct CountingSink {
            acquires: AtomicUsize,
            releases: AtomicUsize,
            active: std::sync::atomic::AtomicBool,
        }

        impl TelemetryDemandSink for CountingSink {
            fn set_demand(&self, flag: TelemetryDemand, active: bool) {
                assert_eq!(flag, TelemetryDemand::FAN_WINDOW);
                if active {
                    self.acquires.fetch_add(1, Ordering::AcqRel);
                } else {
                    self.releases.fetch_add(1, Ordering::AcqRel);
                }
                self.active.store(active, Ordering::Release);
            }
        }

        // Disposing a never-shown adapter issues zero sink calls.
        let idle_sink = Arc::new(CountingSink::default());
        let idle = FanWindowTelemetry::new(idle_sink.clone());
        idle.dispose();
        idle.dispose();
        drop(idle);
        assert_eq!(idle_sink.acquires.load(Ordering::Acquire), 0);
        assert_eq!(idle_sink.releases.load(Ordering::Acquire), 0);

        // Concurrent set_visible(true) vs dispose() never leaks FAN_WINDOW demand.
        for _ in 0..64 {
            let sink = Arc::new(CountingSink::default());
            let adapter = Arc::new(FanWindowTelemetry::new(sink.clone()));
            let a1 = Arc::clone(&adapter);
            let a2 = Arc::clone(&adapter);
            let t1 = std::thread::spawn(move || {
                a1.set_visible(true);
            });
            let t2 = std::thread::spawn(move || {
                a2.dispose();
                a2.dispose();
            });
            t1.join().unwrap();
            t2.join().unwrap();
            drop(adapter);

            assert!(!sink.active.load(Ordering::Acquire));
            assert_eq!(
                sink.acquires.load(Ordering::Acquire),
                sink.releases.load(Ordering::Acquire)
            );
        }
    }
}
