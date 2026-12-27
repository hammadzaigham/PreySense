//! Bridge connecting `preysense_overlay::HardwareOverlayManager` to
//! `preysense_config::ConfigurationStore` and `crate::app_state::AppState`.
//! Keeps the native overlay strictly lazy (`is_allocated() == false` during
//! tray-only operation) and releases its independent Direct2D device and ETW
//! session on stop/shutdown.

use std::sync::Arc;

use preysense_config::schema::ConfigurationStore;
use preysense_contracts::TelemetryDemand;
use preysense_overlay::{HardwareOverlayManager, OverlayDemandState};

/// Application-level overlay controller wrapping the lazy `HardwareOverlayManager`.
#[derive(Debug)]
pub struct OverlayServiceBridge {
    manager: HardwareOverlayManager,
}

impl OverlayServiceBridge {
    /// Creates a dormant overlay bridge backed by `store`.
    /// Allocates zero native windows, Direct2D renderers, or ETW sessions.
    pub fn new(store: Arc<ConfigurationStore>) -> Self {
        Self {
            manager: HardwareOverlayManager::with_store(store),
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
    /// Returns `TelemetryDemand::NONE` whenever the overlay is inactive.
    pub fn telemetry_demand(&self) -> TelemetryDemand {
        if self.manager.is_active() {
            TelemetryDemand::OVERLAY
        } else {
            TelemetryDemand::NONE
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

    pub fn refresh_appearance(&self) {
        self.manager.refresh_appearance();
    }

    pub fn reposition(&self, horizontal: &str, vertical: &str, persist: bool) {
        self.manager.reposition(horizontal, vertical, persist);
    }

    /// Explicitly tears down the overlay window, D2D device, and ETW session.
    pub fn shutdown(&self) {
        self.manager.shutdown();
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
        let (store, _) = ConfigurationStore::open(dir.join("preysense.json")).expect("open store");
        let bridge = OverlayServiceBridge::new(Arc::new(store));

        assert!(!bridge.is_allocated());
        assert!(!bridge.is_active());
        assert_eq!(bridge.telemetry_demand(), TelemetryDemand::NONE);

        bridge.reposition("Left", "Top", false);
        assert!(!bridge.is_allocated());
        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
