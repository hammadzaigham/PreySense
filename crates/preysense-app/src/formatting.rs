//! Presentation formatters delegating to `preysense_i18n` for locale-aware
//! decimal separators, em-dash (`—`) unavailable values, and `0.0 W` precision.

use preysense_contracts::TemperatureUnit;
use preysense_i18n::Locale;

pub use preysense_i18n::{EM_DASH, format_rpm, format_signed_watts, format_watts};
pub const LIGHTING_BRIGHTNESS_STEP: u8 = 5;

pub fn celsius_to_fahrenheit(celsius: f64) -> f64 {
    celsius * 9.0 / 5.0 + 32.0
}

pub fn format_temperature(celsius: Option<f64>, unit: TemperatureUnit, allow_zero: bool) -> String {
    let Some(c) = celsius else {
        return EM_DASH.to_string();
    };
    if !c.is_finite() || c < 0.0 || (!allow_zero && c == 0.0) {
        return EM_DASH.to_string();
    }
    let c = if c == 0.0 { 0.0 } else { c };
    preysense_i18n::format_temperature(Some(c), unit == TemperatureUnit::Fahrenheit)
}

pub fn format_temperature_diff(celsius_diff: f64, unit: TemperatureUnit) -> String {
    if !celsius_diff.is_finite() {
        return EM_DASH.to_string();
    }
    let scaled = match unit {
        TemperatureUnit::Celsius => celsius_diff,
        TemperatureUnit::Fahrenheit => celsius_diff * 9.0 / 5.0,
    };
    let mut rounded = (scaled * 10.0).round() / 10.0;
    if rounded == 0.0 {
        rounded = 0.0;
    }
    let suffix = match unit {
        TemperatureUnit::Celsius => " °C",
        TemperatureUnit::Fahrenheit => " °F",
    };
    if (rounded.fract()).abs() < f64::EPSILON {
        format!("{rounded:.0}{suffix}")
    } else {
        format!("{rounded:.1}{suffix}")
    }
}

pub fn format_live_power_watts(watts: Option<f64>) -> String {
    format_watts(Locale::EnUs, watts)
}

pub fn format_live_power_watts_localized(locale: Locale, watts: Option<f64>) -> String {
    format_watts(locale, watts)
}

/// Quantizes a user slider drag to 5% increments (internal 0–100% precision stays unrounded).
pub fn snap_lighting_brightness_percent(value: u8) -> u8 {
    let clamped = value.min(100);
    (((clamped as u16) + 2) / (LIGHTING_BRIGHTNESS_STEP as u16) * (LIGHTING_BRIGHTNESS_STEP as u16))
        .min(100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_temperatures_power_and_unavailable_readings() {
        assert_eq!(
            format_temperature(None, TemperatureUnit::Celsius, true),
            "—"
        );
        assert_eq!(
            format_temperature(Some(0.0), TemperatureUnit::Celsius, false),
            "—"
        );
        assert_eq!(
            format_temperature(Some(-0.0), TemperatureUnit::Celsius, true),
            "0 °C"
        );
        assert_eq!(
            format_temperature_diff(f64::NAN, TemperatureUnit::Celsius),
            "—"
        );
        assert_eq!(
            format_temperature_diff(-0.01, TemperatureUnit::Celsius),
            "0 °C"
        );
        assert_eq!(
            format_temperature(Some(100.0), TemperatureUnit::Fahrenheit, true),
            "212 °F"
        );
        assert_eq!(
            format_temperature_diff(10.0, TemperatureUnit::Fahrenheit),
            "18 °F"
        );
        assert_eq!(format_live_power_watts(Some(45.0)), "45.0 W");
        assert_eq!(
            format_live_power_watts_localized(Locale::FrFr, Some(45.3)),
            "45,3 W"
        );
        assert_eq!(format_live_power_watts(None), "—");
        assert_eq!(snap_lighting_brightness_percent(12), 10);
        assert_eq!(snap_lighting_brightness_percent(13), 15);
    }
}
