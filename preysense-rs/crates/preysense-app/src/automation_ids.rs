//! Canonical UI Automation identifiers matching the C# XAML oracle so
//! existing UI automation scripts (`tools/ui/UiAutomation.ps1`) and accessibility
//! tooling stay stable across the Rust rewrite.

pub mod dashboard {
    pub const WINDOW: &str = "Dashboard.Window";
    pub const MODE_ECO: &str = "BtnModeEco";
    pub const MODE_QUIET: &str = "BtnModeQuiet";
    pub const MODE_BALANCED: &str = "BtnModeBalanced";
    pub const MODE_PERFORMANCE: &str = "BtnModePerformance";
    pub const MODE_TURBO: &str = "BtnModeTurbo";
    pub const BATTERY_DETAILS: &str = "Dashboard.BatteryDetails";
    pub const BATTERY_POWER_VALUE: &str = "Dashboard.BatteryPowerValue";
    pub const BATTERY_LEVEL_BAR: &str = "Dashboard.BatteryLevelBar";
    pub const NAV_TUNING: &str = "BtnNavMode";
    pub const NAV_FANS: &str = "BtnNavFans";
    pub const NAV_LIGHTING: &str = "BtnNavLighting";
    pub const NAV_GAMES: &str = "BtnNavGames";
    pub const NAV_OVERLAY: &str = "BtnNavMetrics";
    pub const NAV_SETTINGS: &str = "BtnSettings";
}

pub mod settings {
    pub const WINDOW: &str = "Settings.Window";
    pub const UPDATE_FREQUENCY: &str = "Settings.UpdateCheckFrequency";
    pub const USB_CHARGING_SLIDER: &str = "Settings.UsbChargingSlider";
    pub const PERSONALIZATION: &str = "Settings.Personalization";
    pub const HOTKEYS: &str = "Settings.Hotkeys";
    pub const HARDWARE_DIAGNOSTICS: &str = "Settings.HardwareDiagnostics";
    pub const CHECK_UPDATES: &str = "BtnCheckUpdates";
    pub const QUIT: &str = "BtnSettingsQuit";
}

pub mod personalization {
    pub const WINDOW: &str = "Personalization.Window";
    pub const LANGUAGE: &str = "Settings.Language";
    pub const TEMPERATURE_UNIT: &str = "Settings.TemperatureUnit";
    pub const THEME: &str = "Settings.Theme";
}

pub mod hotkeys {
    pub const WINDOW: &str = "Hotkeys.Window";
    pub const MODE_KEY_BEHAVIOR: &str = "Hotkeys.ModeKeyBehavior";
}

pub mod battery {
    pub const WINDOW: &str = "Battery.Window";
    pub const LAST_CALIBRATED: &str = "Battery.LastCalibrated";
    pub const START_CALIBRATION: &str = "Battery.StartCalibration";
    pub const STOP_CALIBRATION: &str = "Battery.StopCalibration";
}

pub mod confirmation {
    pub const WINDOW: &str = "Confirmation.Window";
    pub const WARNING_PANEL: &str = "Confirmation.WarningPanel";
    pub const WARNING_TITLE: &str = "Confirmation.WarningTitle";
    pub const WARNING_MESSAGE: &str = "Confirmation.WarningMessage";
    pub const WARNING_ITEMS: &str = "Confirmation.WarningItemsList";
    pub const CANCEL: &str = "Confirmation.CancelButton";
    pub const CONFIRM: &str = "Confirmation.ConfirmButton";
}

pub mod tuning {
    pub const WINDOW: &str = "Tuning.Window";
    pub const SETTINGS_WINDOW: &str = "TuningSettings.Window";
}

pub mod fans {
    pub const WINDOW: &str = "Fans.Window";
    pub const NATIVE_ADVANCED_WINDOW: &str = "Fans.NativeAdvancedWindow";
    pub const SETTINGS_WINDOW: &str = "FanSettings.Window";
}

pub mod lighting {
    pub const WINDOW: &str = "Lighting.Window";
    pub const SETTINGS_WINDOW: &str = "LightingSettings.Window";
}

pub mod games {
    pub const WINDOW: &str = "Games.Window";
    pub const DISCOVERY_WINDOW: &str = "GameDiscovery.Window";
    pub const CONFIG_WINDOW: &str = "GameConfiguration.Window";
    pub const CONFIG_TAB_GENERAL: &str = "GameConfiguration.TabGeneralRadio";
    pub const QUICK_GAMING_WINDOW: &str = "QuickGaming.Window";
}

pub mod overlay {
    pub const METRICS_WINDOW: &str = "Overlay.Window";
    pub const SETTINGS_WINDOW: &str = "OverlaySettings.Window";
}

pub mod diagnostics {
    pub const WINDOW: &str = "Diagnostics.Window";
}

pub mod update {
    pub const WINDOW: &str = "Update.Window";
}
