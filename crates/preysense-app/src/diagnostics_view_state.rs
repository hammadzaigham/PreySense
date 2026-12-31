//! `DiagnosticsWindow` collapsible section state matching `DESIGN.md`:
//! - `SystemInformation` expanded by default; all other 7 collapsed.
//! - `InitializationFailures` auto-expands when failures exist.
//! - Expansion state is preserved across refreshes.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticsSection {
    SystemInformation,
    CpuAndPowerLimits,
    FactoryModeLimits,
    GpuAndDisplay,
    FansAndThermal,
    BatteryAndAcAdapter,
    LightingAndEc,
    InitializationFailures,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsExpansionState {
    pub system_information: bool,
    pub cpu_and_power_limits: bool,
    pub factory_mode_limits: bool,
    pub gpu_and_display: bool,
    pub fans_and_thermal: bool,
    pub battery_and_ac_adapter: bool,
    pub lighting_and_ec: bool,
    pub initialization_failures: bool,
}

impl Default for DiagnosticsExpansionState {
    fn default() -> Self {
        Self::new(false)
    }
}

impl DiagnosticsExpansionState {
    pub const fn new(has_init_failures: bool) -> Self {
        Self {
            system_information: true,
            cpu_and_power_limits: false,
            factory_mode_limits: false,
            gpu_and_display: false,
            fans_and_thermal: false,
            battery_and_ac_adapter: false,
            lighting_and_ec: false,
            initialization_failures: has_init_failures,
        }
    }

    pub fn is_expanded(&self, section: DiagnosticsSection) -> bool {
        match section {
            DiagnosticsSection::SystemInformation => self.system_information,
            DiagnosticsSection::CpuAndPowerLimits => self.cpu_and_power_limits,
            DiagnosticsSection::FactoryModeLimits => self.factory_mode_limits,
            DiagnosticsSection::GpuAndDisplay => self.gpu_and_display,
            DiagnosticsSection::FansAndThermal => self.fans_and_thermal,
            DiagnosticsSection::BatteryAndAcAdapter => self.battery_and_ac_adapter,
            DiagnosticsSection::LightingAndEc => self.lighting_and_ec,
            DiagnosticsSection::InitializationFailures => self.initialization_failures,
        }
    }

    pub fn set_expanded(&mut self, section: DiagnosticsSection, expanded: bool) {
        match section {
            DiagnosticsSection::SystemInformation => self.system_information = expanded,
            DiagnosticsSection::CpuAndPowerLimits => self.cpu_and_power_limits = expanded,
            DiagnosticsSection::FactoryModeLimits => self.factory_mode_limits = expanded,
            DiagnosticsSection::GpuAndDisplay => self.gpu_and_display = expanded,
            DiagnosticsSection::FansAndThermal => self.fans_and_thermal = expanded,
            DiagnosticsSection::BatteryAndAcAdapter => self.battery_and_ac_adapter = expanded,
            DiagnosticsSection::LightingAndEc => self.lighting_and_ec = expanded,
            DiagnosticsSection::InitializationFailures => self.initialization_failures = expanded,
        }
    }

    /// Preserves all user-toggled expansion flags across refreshes while
    /// auto-expanding `InitializationFailures` only when new failures appear.
    pub fn on_refresh(&mut self, prev_had_failures: bool, has_failures: bool) {
        if !prev_had_failures && has_failures {
            self.initialization_failures = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_expansion_and_auto_expands_failures() {
        let mut s = DiagnosticsExpansionState::new(false);
        assert!(s.is_expanded(DiagnosticsSection::SystemInformation));
        assert!(!s.is_expanded(DiagnosticsSection::CpuAndPowerLimits));
        assert!(!s.is_expanded(DiagnosticsSection::InitializationFailures));

        s.set_expanded(DiagnosticsSection::FansAndThermal, true);
        s.on_refresh(false, true);
        assert!(s.is_expanded(DiagnosticsSection::FansAndThermal));
        assert!(s.is_expanded(DiagnosticsSection::InitializationFailures));

        // User collapses failures; subsequent refresh with existing failures respects it.
        s.set_expanded(DiagnosticsSection::InitializationFailures, false);
        s.on_refresh(true, true);
        assert!(!s.is_expanded(DiagnosticsSection::InitializationFailures));
    }
}
