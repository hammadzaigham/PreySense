//! `BatteryWindow` view state matching `DESIGN.md`:
//! - Signed `0.0 W` precision (or `—` when unavailable).
//! - Battery Maintenance enables `Start Calibration` only when firmware
//!   `uFunctionList & 0x02` advertises support AND AC power is connected.
//! - Active calibration switches action to `Cancel Calibration` without fake progress bars.
//! - No editable charge-limit controls inside `BatteryWindow`.

use crate::formatting::format_signed_watts;
use preysense_contracts::PowerSourceKind;
use preysense_i18n::Locale;

pub const BATTERY_CALIBRATION_FUNCTION_BIT: u32 = 0x02;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalibrationActionState {
    Hidden,
    StartEnabled,
    StartDisabledNeedsAc,
    CancelActive,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryWindowInputs {
    pub charge_percent: Option<u8>,
    pub signed_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub function_list_flags: u32,
    pub calibration_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryWindowModel {
    pub percent_text: String,
    pub power_text: String,
    pub health_text: Option<String>,
    pub show_health_section: bool,
    pub calibration_action: CalibrationActionState,
}

pub fn build_battery_window_model(input: BatteryWindowInputs) -> BatteryWindowModel {
    let percent_text = input
        .charge_percent
        .map(|p| format!("{}%", p.min(100)))
        .unwrap_or_else(|| "—".to_string());
    let power_text = format_signed_watts(Locale::EnUs, input.signed_power_watts);
    let health_text = match (input.design_mwh, input.full_charge_mwh) {
        (Some(d), Some(f)) if d > 0 && f > 0 => {
            let pct = (f as f64) * 100.0 / (d as f64);
            Some(format!("{pct:.1}%"))
        }
        _ => None,
    };
    let show_health_section =
        health_text.is_some() || input.design_mwh.is_some() || input.cycle_count.is_some();

    let supported = (input.function_list_flags & BATTERY_CALIBRATION_FUNCTION_BIT) != 0;
    let calibration_action = if !supported {
        CalibrationActionState::Hidden
    } else if input.calibration_active {
        CalibrationActionState::CancelActive
    } else if input.power_source == PowerSourceKind::Ac {
        CalibrationActionState::StartEnabled
    } else {
        CalibrationActionState::StartDisabledNeedsAc
    };

    BatteryWindowModel {
        percent_text,
        power_text,
        health_text,
        show_health_section,
        calibration_action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_calibration_on_function_bit_and_ac_power() {
        let unsupported = build_battery_window_model(BatteryWindowInputs {
            charge_percent: Some(80),
            signed_power_watts: None,
            power_source: PowerSourceKind::Ac,
            design_mwh: None,
            full_charge_mwh: None,
            cycle_count: None,
            function_list_flags: 0,
            calibration_active: false,
        });
        assert_eq!(
            unsupported.calibration_action,
            CalibrationActionState::Hidden
        );
        assert!(!unsupported.show_health_section);
        assert_eq!(unsupported.power_text, "—");

        let on_batt = build_battery_window_model(BatteryWindowInputs {
            charge_percent: Some(60),
            signed_power_watts: Some(-15.2),
            power_source: PowerSourceKind::Battery,
            design_mwh: Some(90_000),
            full_charge_mwh: Some(85_500),
            cycle_count: Some(12),
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            calibration_active: false,
        });
        assert_eq!(
            on_batt.calibration_action,
            CalibrationActionState::StartDisabledNeedsAc
        );
        assert_eq!(on_batt.health_text.as_deref(), Some("95.0%"));
        assert_eq!(on_batt.power_text, "−15.2 W");

        let active = build_battery_window_model(BatteryWindowInputs {
            charge_percent: Some(99),
            signed_power_watts: Some(0.0),
            power_source: PowerSourceKind::Ac,
            design_mwh: Some(90_000),
            full_charge_mwh: Some(85_500),
            cycle_count: Some(12),
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            calibration_active: true,
        });
        assert_eq!(
            active.calibration_action,
            CalibrationActionState::CancelActive
        );
        assert_eq!(active.power_text, "0.0 W");

        let charging = build_battery_window_model(BatteryWindowInputs {
            charge_percent: Some(50),
            signed_power_watts: Some(42.3),
            power_source: PowerSourceKind::Ac,
            design_mwh: None,
            full_charge_mwh: None,
            cycle_count: None,
            function_list_flags: 0,
            calibration_active: false,
        });
        assert_eq!(charging.power_text, "+42.3 W");
    }
}
