//! Presentation formatters matching `DESIGN.md` and `TemperatureDisplay.cs`:
//! - Sensors/profiles stay Celsius internally; Fahrenheit is display-only.
//! - Live power uses exactly one fractional digit (`0.0 W`, `45.3 W`, `-12.4 W`).
//! - Unavailable readings format as em dash (`—`), never fabricated zero.
//! - Lighting brightness sliders snap to 5% increments on UI adjustment.

use preysense_contracts::TemperatureUnit;

pub const EM_DASH: &str = "—";
pub const LIGHTING_BRIGHTNESS_STEP: u8 = 5;

pub fn celsius_to_fahrenheit(celsius: f64) -> f64 {
    celsius * 9.0 / 5.0 + 32.0
}

pub fn fahrenheit_to_celsius(fahrenheit: f64) -> f64 {
    (fahrenheit - 32.0) * 5.0 / 9.0
}

pub fn format_temperature(celsius: Option<f64>, unit: TemperatureUnit, allow_zero: bool) -> String {
    let Some(c) = celsius else {
        return EM_DASH.to_string();
    };
    if !c.is_finite() || c < 0.0 || (!allow_zero && c == 0.0) {
        return EM_DASH.to_string();
    }
    match unit {
        TemperatureUnit::Celsius => format!("{c:.0}°C"),
        TemperatureUnit::Fahrenheit => format!("{:.0}°F", celsius_to_fahrenheit(c)),
    }
}

pub fn format_temperature_diff(celsius_diff: f64, unit: TemperatureUnit) -> String {
    let scaled = match unit {
        TemperatureUnit::Celsius => celsius_diff,
        TemperatureUnit::Fahrenheit => celsius_diff * 9.0 / 5.0,
    };
    let rounded = (scaled * 10.0).round() / 10.0;
    let suffix = match unit {
        TemperatureUnit::Celsius => "°C",
        TemperatureUnit::Fahrenheit => "°F",
    };
    if (rounded.fract()).abs() < f64::EPSILON {
        format!("{rounded:.0}{suffix}")
    } else {
        format!("{rounded:.1}{suffix}")
    }
}

/// Formats live power readings with exactly one fractional digit (`45.0 W`, `-12.3 W`, or `—`).
pub fn format_live_power_watts(watts: Option<f64>) -> String {
    let Some(w) = watts else {
        return EM_DASH.to_string();
    };
    if !w.is_finite() {
        return EM_DASH.to_string();
    }
    // Avoid "-0.0 W" after rounding tiny negative residuals.
    let rounded = (w * 10.0).round() / 10.0;
    let normalized = if rounded == 0.0 { 0.0 } else { rounded };
    format!("{normalized:.1} W")
}

/// Formats RPM or falls back to em dash when unavailable.
pub fn format_rpm(rpm: Option<u32>) -> String {
    match rpm {
        Some(r) => format!("{r} RPM"),
        None => EM_DASH.to_string(),
    }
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
            format_temperature(Some(72.4), TemperatureUnit::Celsius, true),
            "72°C"
        );
        assert_eq!(
            format_temperature(Some(100.0), TemperatureUnit::Fahrenheit, true),
            "212°F"
        );
        assert_eq!(
            format_temperature_diff(10.0, TemperatureUnit::Fahrenheit),
            "18°F"
        );

        assert_eq!(format_live_power_watts(Some(45.0)), "45.0 W");
        assert_eq!(format_live_power_watts(Some(-0.02)), "0.0 W");
        assert_eq!(format_live_power_watts(Some(-14.26)), "-14.3 W");
        assert_eq!(format_live_power_watts(None), "—");
        assert_eq!(format_live_power_watts(Some(f64::NAN)), "—");

        assert_eq!(snap_lighting_brightness_percent(0), 0);
        assert_eq!(snap_lighting_brightness_percent(12), 10);
        assert_eq!(snap_lighting_brightness_percent(13), 15);
        assert_eq!(snap_lighting_brightness_percent(99), 100);
    }
}
