use super::*;

impl ProductionHardwareBackend {
    /// A successful return identifies whether calibration is active. The saved
    /// charge preference must be left untouched during firmware reconciliation.
    pub fn reconcile_battery_settings(&self, saved: Option<bool>) -> Result<bool, HardwareBackendError> {
        let permit = self.wmi_lane.acquire(self.config.clock.as_ref())?;
        let Some(service) = self.subsystems.battery_service.as_ref() else {
            permit.complete_ok(self.monotonic_ms());
            return Err(HardwareBackendError::Unsupported("BatteryControl unavailable".into()));
        };
        let (reading, safe) = service.reconcile_live_firmware_state(false);
        let active = reading.state == BatteryHealthControlState::Calibration;
        if reading.state == BatteryHealthControlState::TemporarilyInaccessible {
            permit.complete_err(self.monotonic_ms());
            let detail = if reading.detail.trim().is_empty() {
                "Battery state unavailable".to_owned()
            } else {
                reading.detail
            };
            return Err(HardwareBackendError::TemporarilyUnavailable(detail));
        }
        if let Some(enabled) = saved.filter(|_| safe) {
            let expected = if enabled {BatteryHealthControlState::Optimized} else {BatteryHealthControlState::Full};
            if reading.state != expected && (!service.apply_battery_limit(BatteryChargeLimitMode::from_enabled(enabled))
                || service.reconcile_live_firmware_state(false).0.state != expected) {
                permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::Failed("Battery limit readback failed".into()));
            }
        }
        permit.complete_ok(self.monotonic_ms());
        Ok(active)
    }

    pub fn read_lcd_overdrive(&mut self) -> Result<Option<bool>, HardwareBackendError> {
        let output = self.exec_gaming_wmi(LcdOverdriveControl::<fn(&str,u64)->Option<u64>>::GET_PROFILE_METHOD, 0)?;
        let mut control = LcdOverdriveControl::new(|_,_| Some(output));
        Ok(control.try_get())
    }
}
