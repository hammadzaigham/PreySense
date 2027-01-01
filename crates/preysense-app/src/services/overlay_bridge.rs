//! Bridge connecting `preysense_overlay::HardwareOverlayManager` to
//! `preysense_config::ConfigurationStore` and `crate::app_state::AppState`.
//! Keeps the native overlay strictly lazy (`is_allocated() == false` during
//! tray-only operation) and releases its independent Direct2D device and ETW
//! session on stop/shutdown.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use preysense_config::schema::ConfigurationStore;
use preysense_contracts::TelemetryDemand;
use preysense_core::telemetry::{SystemMemoryMonitor, Win32MemoryStatusSource};
use preysense_overlay::{HardwareOverlayManager, OverlayDemandState, OverlayTelemetrySelection};

/// Application-level overlay controller wrapping the lazy `HardwareOverlayManager`.
#[derive(Debug)]
pub struct OverlayServiceBridge {
    manager: HardwareOverlayManager,
    memory_monitor: Mutex<SystemMemoryMonitor>,
    origin: Instant,
}

impl OverlayServiceBridge {
    /// Creates a dormant overlay bridge backed by `store`.
    /// Allocates zero native windows, Direct2D renderers, or ETW sessions.
    pub fn new(store: Arc<ConfigurationStore>) -> Self {
        Self {
            manager: HardwareOverlayManager::with_store(store),
            memory_monitor: Mutex::new(SystemMemoryMonitor::new()),
            origin: Instant::now(),
        }
    }

    pub fn is_allocated(&self) -> bool {
        self.manager.is_allocated()
    }

    pub fn is_active(&self) -> bool {
        self.manager.is_active()
    }

    pub fn is_showing(&self) -> bool {
        self.manager.is_showing()
    }

    /// Computes the `TelemetryDemand` bitflag contributed by the overlay.
    /// Returns `TelemetryDemand::NONE` whenever inactive or FPS-only.
    pub fn telemetry_demand(&self) -> TelemetryDemand {
        self.manager.telemetry_demand()
    }

    /// Returns the combined ETW FPS and hardware-telemetry demand snapshot.
    /// Returns `OverlayDemandState::INACTIVE` when stopped or unallocated.
    pub fn demand_state(&self) -> OverlayDemandState {
        self.manager.demand_state()
    }

    pub(crate) fn frame_telemetry(&self) -> preysense_overlay::FrameTelemetry {
        if self.demand_state().etw_fps_active {
            self.manager.sample_frame_telemetry()
        } else {
            Default::default()
        }
    }

    pub fn toggle(&self) -> Option<OverlayDemandState> {
        self.manager.toggle()
    }

    pub fn start(&self) -> OverlayDemandState {
        self.manager.start()
    }

    pub fn stop(&self) {
        self.manager.stop();
    }

    pub fn sync_running_state(&self) -> OverlayDemandState {
        self.manager.sync_running_state()
    }

    pub fn refresh_full_config(&self) {
        self.manager.refresh_full_config();
    }

    pub fn refresh_appearance(&self) {
        self.manager.refresh_appearance();
    }

    pub fn tick(&self) {
        self.manager.tick();
    }

    pub fn take_last_etw_error(&self) -> Option<u32> {
        self.manager.take_last_etw_error()
    }

    pub fn on_telemetry_snapshot(&self, snapshot: &preysense_contracts::TelemetrySnapshot) {
        let demand = self.manager.demand_state();
        if !demand.is_active() {
            return;
        }
        let mut mapped = if demand.telemetry_demand.is_empty() {
            preysense_overlay::OverlayTelemetrySnapshot::default()
        } else {
            preysense_overlay::OverlayTelemetrySnapshot::from(snapshot)
        };
        if demand
            .selected_metrics
            .contains(OverlayTelemetrySelection::RAM_USAGE)
        {
            let now_ns = self.origin.elapsed().as_nanos() as u64;
            if let Ok(mut mon) = self.memory_monitor.lock()
                && let Some(info) = mon.sample(now_ns, &mut Win32MemoryStatusSource)
            {
                mapped.ram_usage = Some(i32::from(info.used_percent));
                mapped.ram_used_mb = Some(info.used_mb.min(i32::MAX as u64) as i32);
            }
        }
        if demand
            .selected_metrics
            .contains(OverlayTelemetrySelection::RAM_SPEED)
        {
            mapped.ram_speed_mhz = crate::services::acer_model::cached_ram_speed_mhz();
        }
        if demand.etw_fps_active {
            let ft = self.manager.sample_frame_telemetry();
            if ft.frames_per_second.is_some() {
                mapped.frames_per_second = ft.frames_per_second;
            }
            if ft.frame_time_ms.is_some() {
                mapped.frame_time_ms = ft.frame_time_ms;
            }
            if ft.avg_frame_time_ms.is_some() {
                mapped.avg_frame_time_ms = ft.avg_frame_time_ms;
            }
            if ft.one_percent_low_fps.is_some() {
                mapped.one_percent_low_fps = ft.one_percent_low_fps;
            }
            if ft.point_one_percent_low_fps.is_some() {
                mapped.point_one_percent_low_fps = ft.point_one_percent_low_fps;
            }
            if ft.process_id.is_some() {
                mapped.frame_process_id = ft.process_id;
            }
        }
        self.manager.on_telemetry_snapshot(&mapped);
    }

    pub fn set_position_offset(&self, x: i32, y: i32) {
        self.manager.set_position_offset(x, y);
    }

    pub fn reposition(&self, horizontal: &str, vertical: &str, persist: bool) {
        self.manager.reposition(horizontal, vertical, persist);
    }

    /// Explicitly tears down the overlay window, D2D device, and ETW session.
    pub fn shutdown(&self) {
        self.manager.shutdown();
    }

    /// Waits for any queued background ETW start/stop operations to complete.
    /// Call on application exit after [`shutdown`](Self::shutdown) so no orphaned
    /// ETW session remains active.
    pub fn wait_for_pending_etw_ops(&self) {
        preysense_overlay::wait_for_pending_etw_ops();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn remains_unallocated_with_zero_telemetry_demand_until_started() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_overlay_bridge_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let store = ConfigurationStore::open(dir.join("preysense.json")).expect("open store");
        let bridge = OverlayServiceBridge::new(Arc::new(store));

        assert!(!bridge.is_allocated());
        assert!(!bridge.is_active());
        assert_eq!(bridge.telemetry_demand(), TelemetryDemand::NONE);
        assert_eq!(bridge.demand_state(), OverlayDemandState::INACTIVE);

        bridge.refresh_full_config();
        bridge.refresh_appearance();
        bridge.on_telemetry_snapshot(&preysense_contracts::TelemetrySnapshot::default());
        bridge.reposition("Left", "Top", false);
        assert!(!bridge.is_allocated());
        assert_eq!(bridge.telemetry_demand(), TelemetryDemand::NONE);
        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
