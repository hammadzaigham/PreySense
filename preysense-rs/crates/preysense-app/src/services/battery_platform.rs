//! Concrete `preysense_core::battery` platform adapters:
//! - `ConfigBatteryStore` persisting directly into `preysense_config::ConfigurationStore`
//!   (calibration methods never mutate `charge_limit_enabled`).
//! - `SystemBatterySleepGuard` wrapping Win32 `PowerCreateRequest` /
//!   `PowerSetRequest(PowerRequestSystemRequired)` / `PowerClearRequest` with RAII `Drop`.

use std::sync::Arc;

use preysense_config::schema::{ConfigurationStore, SparseField};
use preysense_core::battery::{BatteryConfigStore, BatterySleepGuard};
use preysense_platform::windows::Win32::Foundation::{CloseHandle, HANDLE};
use preysense_platform::windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
};
use preysense_platform::windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use preysense_platform::windows_core::HSTRING;

/// Adapts `ConfigurationStore` to `BatteryConfigStore` without mutating
/// `charge_limit_enabled` during calibration start/stop/event persistence.
#[derive(Clone, Debug)]
pub struct ConfigBatteryStore {
    store: Arc<ConfigurationStore>,
}

impl ConfigBatteryStore {
    pub fn new(store: Arc<ConfigurationStore>) -> Self {
        Self { store }
    }
}

impl BatteryConfigStore for ConfigBatteryStore {
    fn read_charge_limit_enabled(&self) -> Option<bool> {
        Some(self.store.snapshot().battery.charge_limit_enabled)
    }

    fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String> {
        self.store
            .update(|cfg| {
                cfg.battery.charge_limit_enabled = enabled;
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn read_calibration_in_progress(&self) -> Option<bool> {
        Some(self.store.snapshot().battery.calibration_in_progress)
    }

    fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String> {
        self.store
            .update(|cfg| {
                cfg.battery.calibration_in_progress = active;
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String> {
        let iso = format_unix_ms_iso(unix_ms);
        self.store
            .update(|cfg| {
                cfg.battery.last_calibrated_utc = SparseField::Value(iso);
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Formats Unix milliseconds as UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
pub fn format_unix_ms_iso(unix_ms: i64) -> String {
    let total_secs = unix_ms.div_euclid(1000);
    let days = total_secs.div_euclid(86_400);
    let sod = total_secs.rem_euclid(86_400);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// RAII Win32 `PowerCreateRequest` / `PowerRequestSystemRequired` guard.
/// Keeps the system awake only while Battery Calibration is actively running.
#[derive(Debug, Default)]
pub struct SystemBatterySleepGuard {
    handle_raw: Option<isize>,
}

impl BatterySleepGuard for SystemBatterySleepGuard {
    fn is_active(&self) -> bool {
        self.handle_raw.is_some()
    }

    fn acquire(&mut self) -> bool {
        if self.handle_raw.is_some() {
            return true;
        }
        let reason = HSTRING::from("PreySense battery calibration in progress");
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: preysense_platform::windows_core::PWSTR(
                    reason.as_ptr() as *mut u16
                ),
            },
        };
        // SAFETY: `reason` outlives `PowerCreateRequest`, which copies the UTF-16 string.
        let Ok(handle) = (unsafe { PowerCreateRequest(&context) }) else {
            return false;
        };
        if handle.is_invalid() {
            return false;
        }
        // SAFETY: `handle` is a valid power request handle created above.
        if unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) }.is_err() {
            // SAFETY: Close the handle we just created before returning failure.
            let _ = unsafe { CloseHandle(handle) };
            return false;
        }
        self.handle_raw = Some(handle.0 as isize);
        true
    }

    fn release(&mut self) {
        if let Some(raw) = self.handle_raw.take() {
            let handle = HANDLE(raw as *mut std::ffi::c_void);
            // SAFETY: `handle` was created and set by `acquire` and is cleared/closed once.
            let _ = unsafe { PowerClearRequest(handle, PowerRequestSystemRequired) };
            // SAFETY: `handle` is owned exclusively by this guard.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

impl Drop for SystemBatterySleepGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn formats_iso_utc_and_calibration_never_mutates_charge_limit() {
        assert_eq!(format_unix_ms_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_unix_ms_iso(1_704_067_200_000),
            "2024-01-01T00:00:00Z"
        );

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_bat_store_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let (store, _) = ConfigurationStore::open(dir.join("preysense.json")).expect("open store");
        let mut adapter = ConfigBatteryStore::new(Arc::new(store));

        adapter
            .write_charge_limit_enabled(false)
            .expect("disable charge limit");
        adapter
            .write_calibration_in_progress(true)
            .expect("mark calibration active");
        adapter
            .write_last_calibrated_unix_ms(1_704_067_200_000)
            .expect("record calibrated timestamp");

        assert_eq!(adapter.read_charge_limit_enabled(), Some(false));
        assert_eq!(adapter.read_calibration_in_progress(), Some(true));
        let _ = fs::remove_dir_all(&dir);
    }
}
