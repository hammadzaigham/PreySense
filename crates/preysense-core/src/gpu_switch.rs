//! GPU mode switch sequences run on a background worker, ported from
//! `MainViewModel.Gpu.cs` (`ApplyGpuMuxModeLockedAsync`, `ReconcileRestoredNvidiaAsync`,
//! `ApplyIgpuOnlyAsync`, `SetBiosGpuModeAsync`). Every step blocks only the calling worker.

use std::time::Duration;

use preysense_contracts::{GpuModeTile, GpuMuxMode, PowerSourceKind};
use preysense_gpu::dds::{
    DdsActiveMux, DdsDisplayMode, DdsStatus, DdsSwitchResult, GpuModeEvalInput,
};

use crate::display::{DisplayManager, DisplayOsAdapter, DisplayTarget, DisplayWritePurpose};

pub const NVIDIA_STATE_POLL_ATTEMPTS: usize = 12;
pub const NVIDIA_STATE_POLL_DELAY: Duration = Duration::from_millis(250);
pub const DDS_READY_POLL_ATTEMPTS: usize = 40;
pub const DDS_READY_POLL_DELAY: Duration = Duration::from_millis(250);
pub const DDS_RECONCILE_ATTEMPTS: usize = 20;
pub const DDS_RECONCILE_DELAY: Duration = Duration::from_millis(500);
pub const DDS_CONFIRM_ATTEMPTS: usize = 20;
pub const DDS_CONFIRM_DELAY: Duration = Duration::from_millis(250);

/// Hardware surface used by the switch sequences.
pub trait GpuSwitchHw {
    fn nvidia_display_disabled(&mut self) -> Option<bool>;
    fn set_nvidia_display_enabled(&mut self, enabled: bool) -> Result<(), String>;
    fn bios_discrete_display(&mut self) -> bool;
    fn nvidia_adapter_present(&mut self) -> bool;
    /// Every active desktop adapter is a non-NVIDIA PCI GPU and a primary display is
    /// confirmed. Checked before disabling NVIDIA and again once it is disabled.
    fn can_disable_nvidia_display_adapter(&mut self) -> bool;
    fn dds_installed(&self) -> bool;
    /// `allow_wake` is only set for user-initiated switches and the one startup read.
    fn dds_status(&mut self, allow_wake: bool) -> Option<DdsStatus>;
    /// Background DDS probes need the dGPU already in D0 and the built-in panel confirmed
    /// on the iGPU. While NVIDIA owns the panel (for example right after a game exits), a
    /// status read can take seconds and stall the driver's return to the iGPU.
    fn passive_dds_probe_allowed(&mut self) -> bool;
    fn switch_dds(
        &mut self,
        mode: DdsDisplayMode,
        attempts: usize,
        delay: Duration,
    ) -> DdsSwitchResult;
    /// BIOS MUX presence from actual readback: `Some(false)` only when WMI is absent or the
    /// firmware answered without a MUX state; `None` until a readback settles it.
    fn firmware_mux_supported(&self) -> Option<bool>;
    /// `Ok(None)` is a firmware answer without a recognized MUX state; `Err` is a failed call.
    /// Implementations record the outcome in [`Self::firmware_mux_supported`].
    fn read_firmware_mux(&mut self) -> Result<Option<GpuMuxMode>, String>;
    fn write_firmware_mux(&mut self, mux: GpuMuxMode) -> Result<(), String>;
    /// Drops NVML/NVAPI handles before the adapter topology changes.
    fn release_gpu_resources(&mut self);
    fn internal_refresh_rate(&mut self) -> u32;
    /// Applies the post-switch built-in panel rate (auto policy or `previous_hz`),
    /// retrying the read while the new display route settles.
    fn apply_post_switch_refresh(&mut self, previous_hz: u32) -> Option<u32>;
    /// Sleeps for `delay`; returns `false` when the app is shutting down.
    fn wait(&mut self, delay: Duration) -> bool;
}

/// Passive or startup snapshot of GPU display routing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuDisplayReadout {
    pub bios_discrete: bool,
    pub firmware_mux: Option<GpuMuxMode>,
    pub firmware_mux_supported: Option<bool>,
    pub nvidia_disabled: Option<bool>,
    pub nvidia_adapter_present: bool,
    /// Passive desktop routing check for presentation. Revalidated immediately before a write.
    pub desktop_allows_disable: bool,
    pub dds_installed: bool,
    pub dds_status: Option<DdsStatus>,
}

impl GpuDisplayReadout {
    /// Firmware Discrete overrides even a cached DDS selection from a previous route.
    pub fn bios_discrete_active(&self) -> bool {
        self.bios_discrete || self.firmware_mux == Some(GpuMuxMode::Discrete)
    }

    /// Hybrid routing can use DDS only after the BIOS check.
    pub fn active_tile(&self, dds_status: Option<DdsStatus>) -> Option<GpuModeTile> {
        if self.bios_discrete_active() {
            return Some(GpuModeTile::DgpuOnly);
        }
        if self.nvidia_disabled == Some(true) {
            return Some(GpuModeTile::IgpuOnly);
        }
        if let Some(status) = dds_status.filter(DdsStatus::has_known_selection) {
            return Some(dds_status_tile(&status));
        }
        match self.firmware_mux {
            Some(GpuMuxMode::Discrete) => Some(GpuModeTile::DgpuOnly),
            Some(GpuMuxMode::Automatic) => Some(GpuModeTile::Auto),
            Some(GpuMuxMode::Optimus) => Some(GpuModeTile::Optimus),
            None => None,
        }
    }

    pub fn capabilities(
        &self,
        status: Option<DdsStatus>,
        switching: bool,
    ) -> preysense_gpu::dds::GpuModeCapabilities {
        use preysense_gpu::dds::{GpuModeCapabilityEvaluator, GpuModeState};
        let mut caps = GpuModeCapabilityEvaluator::evaluate(self.eval_input(status, switching));
        if caps.igpu_only.is_enabled()
            && self.nvidia_disabled != Some(true)
            && (!self.desktop_allows_disable
                || self.firmware_mux == Some(GpuMuxMode::Discrete)
                || status.is_some_and(|s| s.active_mux == DdsActiveMux::Dgpu))
        {
            caps.igpu_only =
                GpuModeState::unavailable("The current display route requires NVIDIA.");
        }
        caps
    }

    pub fn eval_input(
        &self,
        dds_status: Option<DdsStatus>,
        is_switch_in_progress: bool,
    ) -> GpuModeEvalInput {
        let discrete = self.bios_discrete_active();
        let dds_status = dds_status.filter(|_| !discrete);
        GpuModeEvalInput {
            is_pending: false,
            is_switch_in_progress,
            is_bios_discrete_active: discrete,
            is_bios_mux_supported: self.firmware_mux_supported,
            is_dds_available: Some(self.dds_installed),
            dds_status,
            was_dds_supported: dds_status.map(|s| s.is_supported),
            nvidia_display_disabled: self.nvidia_disabled,
            has_dds_blockers: false,
            nvidia_adapter_present: self.nvidia_adapter_present,
            dds_initialization_may_recover: false,
        }
    }
}

pub const fn dds_status_tile(status: &DdsStatus) -> GpuModeTile {
    if status.is_automatic {
        GpuModeTile::Auto
    } else if status.selects(DdsDisplayMode::NvidiaGpuOnly) {
        GpuModeTile::Dgpu
    } else {
        GpuModeTile::Optimus
    }
}

pub const fn dds_mode_for_tile(tile: GpuModeTile) -> Option<DdsDisplayMode> {
    match tile {
        GpuModeTile::Auto => Some(DdsDisplayMode::Automatic),
        GpuModeTile::Optimus => Some(DdsDisplayMode::Optimus),
        GpuModeTile::Dgpu => Some(DdsDisplayMode::NvidiaGpuOnly),
        GpuModeTile::IgpuOnly | GpuModeTile::DgpuOnly => None,
    }
}

/// `Session.GpuModePreference` value (0 Optimus, 1 Auto, 2 dGPU) for DDS tiles.
pub const fn gpu_mode_preference(tile: GpuModeTile) -> Option<u8> {
    match dds_mode_for_tile(tile) {
        Some(mode) => Some(mode as u8),
        None => None,
    }
}

/// Reads routing state. Without `allow_wake`, DDS is only queried when
/// [`GpuSwitchHw::passive_dds_probe_allowed`] holds; otherwise the caller keeps its last status.
pub fn read_display_state<H: GpuSwitchHw>(
    hw: &mut H,
    allow_wake: bool,
    cached_mux: Option<GpuMuxMode>,
) -> GpuDisplayReadout {
    let mut readout = read_routing_state(hw, true);
    if readout.firmware_mux.is_none() && cached_mux == Some(GpuMuxMode::Discrete) {
        readout.firmware_mux = cached_mux;
    }
    if readout.dds_installed
        && !readout.bios_discrete_active()
        && readout.nvidia_disabled == Some(false)
        && (allow_wake || hw.passive_dds_probe_allowed())
    {
        readout.dds_status = hw.dds_status(allow_wake);
    }
    readout
}

/// Windows and firmware routing state without opening an NvCpl session; `dds_status` is `None`.
pub fn read_routing_state<H: GpuSwitchHw>(
    hw: &mut H,
    read_firmware_mux: bool,
) -> GpuDisplayReadout {
    let firmware_mux = if read_firmware_mux && hw.firmware_mux_supported() != Some(false) {
        hw.read_firmware_mux().ok().flatten()
    } else {
        None
    };
    let firmware_mux_supported = hw.firmware_mux_supported();
    let nvidia_disabled = hw.nvidia_display_disabled();
    let bios_discrete = firmware_mux == Some(GpuMuxMode::Discrete) || hw.bios_discrete_display();
    GpuDisplayReadout {
        bios_discrete,
        firmware_mux,
        firmware_mux_supported,
        nvidia_disabled,
        // A readable device state already identifies exactly one NVIDIA display adapter.
        nvidia_adapter_present: nvidia_disabled.is_some() || hw.nvidia_adapter_present(),
        desktop_allows_disable: !bios_discrete
            && nvidia_disabled == Some(false)
            && hw.can_disable_nvidia_display_adapter(),
        dds_installed: !bios_discrete && hw.dds_installed(),
        dds_status: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuSwitchOutcome {
    Applied,
    AlreadyActive,
    /// A normal tile click discovered a BIOS transition. No firmware write has occurred.
    ConfirmationRequired,
    /// BIOS MUX staged; a restart applies it.
    RebootRequired,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuSwitchReport {
    pub tile: GpuModeTile,
    pub outcome: GpuSwitchOutcome,
    pub dds_status: Option<DdsStatus>,
    /// Topology changed (adapter toggled or DDS committed); GPU handles must be reacquired.
    pub topology_changed: bool,
    pub applied_refresh_hz: Option<u32>,
}

impl GpuSwitchReport {
    fn new(tile: GpuModeTile, outcome: GpuSwitchOutcome) -> Self {
        Self {
            tile,
            outcome,
            dds_status: None,
            topology_changed: false,
            applied_refresh_hz: None,
        }
    }

    fn failed(tile: GpuModeTile, message: impl Into<String>) -> Self {
        Self::new(tile, GpuSwitchOutcome::Failed(message.into()))
    }
}

enum Poll<T> {
    Ready(T),
    TimedOut(T),
    Cancelled,
}

fn poll_until<H: GpuSwitchHw, T>(
    hw: &mut H,
    attempts: usize,
    delay: Duration,
    mut read: impl FnMut(&mut H) -> T,
    done: impl Fn(&T) -> bool,
) -> Poll<T> {
    let mut value = read(hw);
    for _ in 1..attempts.max(1) {
        if done(&value) {
            return Poll::Ready(value);
        }
        if !hw.wait(delay) {
            return Poll::Cancelled;
        }
        value = read(hw);
    }
    if done(&value) {
        Poll::Ready(value)
    } else {
        Poll::TimedOut(value)
    }
}

fn wait_nvidia_disabled<H: GpuSwitchHw>(hw: &mut H, disabled: bool) -> Poll<()> {
    match poll_until(
        hw,
        NVIDIA_STATE_POLL_ATTEMPTS,
        NVIDIA_STATE_POLL_DELAY,
        |hw| hw.nvidia_display_disabled(),
        |state| *state == Some(disabled),
    ) {
        Poll::Ready(_) => Poll::Ready(()),
        Poll::TimedOut(_) => Poll::TimedOut(()),
        Poll::Cancelled => Poll::Cancelled,
    }
}

fn unready_dds_message(status: Option<DdsStatus>, restoring: bool) -> String {
    match status {
        Some(s) if s.is_supported && s.kmd_response != 0 => {
            if restoring {
                format!(
                    "NVIDIA Advanced Optimus did not become ready (driver status {}).",
                    s.kmd_response
                )
            } else {
                format!(
                    "NVIDIA Advanced Optimus is temporarily unavailable (driver status {}).",
                    s.kmd_response
                )
            }
        }
        _ if restoring => {
            "NVIDIA Advanced Optimus did not become ready after re-enabling the GPU.".into()
        }
        _ => "NVIDIA Advanced Optimus is not available.".into(),
    }
}

/// Switches to an Auto/Optimus/dGPU DDS tile, re-enabling the NVIDIA adapter first when
/// leaving iGPU Only. `firmware_mux` is the last known BIOS MUX readback.
pub fn switch_dds_tile<H: GpuSwitchHw>(
    hw: &mut H,
    tile: GpuModeTile,
    firmware_mux: Option<GpuMuxMode>,
) -> GpuSwitchReport {
    let Some(target) = dds_mode_for_tile(tile) else {
        return GpuSwitchReport::failed(tile, "Not an NVIDIA display mode.");
    };
    // Revalidate on the worker before opening DDS or changing an adapter. A click
    // can race the first dashboard snapshot or a firmware change.
    let firmware_mux = if hw.firmware_mux_supported() == Some(false) {
        None
    } else {
        match hw.read_firmware_mux() {
            Ok(Some(live)) => Some(live),
            _ if firmware_mux == Some(GpuMuxMode::Discrete) => firmware_mux,
            _ => {
                return GpuSwitchReport::failed(tile, "Could not verify the BIOS GPU MUX.");
            }
        }
    };
    if firmware_mux == Some(GpuMuxMode::Discrete) || hw.bios_discrete_display() {
        if tile == GpuModeTile::Auto {
            return GpuSwitchReport::new(tile, GpuSwitchOutcome::ConfirmationRequired);
        }
        return GpuSwitchReport::failed(
            tile,
            "Select Auto and restart to leave firmware dGPU Only mode.",
        );
    }

    let mut dds_installed_cached: Option<bool> = None;
    let restoring = hw.nvidia_display_disabled() == Some(true);
    let mut report = GpuSwitchReport::new(tile, GpuSwitchOutcome::Applied);
    if restoring {
        hw.release_gpu_resources();
        report.topology_changed = true;
        if hw.set_nvidia_display_enabled(true).is_err() {
            report.outcome = GpuSwitchOutcome::Failed(
                "Windows did not confirm re-enabling the NVIDIA GPU.".into(),
            );
            return report;
        }
        match wait_nvidia_disabled(hw, false) {
            Poll::Ready(()) => {}
            Poll::TimedOut(()) => {
                report.outcome = GpuSwitchOutcome::Failed(
                    "Windows did not confirm re-enabling the NVIDIA GPU.".into(),
                );
                return report;
            }
            Poll::Cancelled => {
                report.outcome = GpuSwitchOutcome::Cancelled;
                return report;
            }
        }
        let installed = hw.dds_installed();
        dds_installed_cached = Some(installed);
        if !installed {
            report.outcome = if tile == GpuModeTile::Auto {
                GpuSwitchOutcome::Applied
            } else {
                GpuSwitchOutcome::Failed(
                    "NVIDIA GPU was re-enabled, but NVIDIA Advanced Optimus (DDS) is unavailable."
                        .into(),
                )
            };
            return report;
        }
    }

    let dds_installed = dds_installed_cached.unwrap_or_else(|| hw.dds_installed());
    let known = |s: &Option<DdsStatus>| s.is_some_and(|s| s.has_known_selection());
    let mut current = if dds_installed {
        hw.dds_status(true)
    } else {
        None
    };
    if restoring && !known(&current) {
        // Driver readiness first, then the slower reconciliation window.
        for (attempts, delay) in [
            (DDS_READY_POLL_ATTEMPTS, DDS_READY_POLL_DELAY),
            (DDS_RECONCILE_ATTEMPTS, DDS_RECONCILE_DELAY),
        ] {
            if !hw.wait(delay) {
                report.outcome = GpuSwitchOutcome::Cancelled;
                return report;
            }
            match poll_until(hw, attempts, delay, |hw| hw.dds_status(true), known) {
                Poll::Ready(s) | Poll::TimedOut(s) => current = s,
                Poll::Cancelled => {
                    report.outcome = GpuSwitchOutcome::Cancelled;
                    return report;
                }
            }
            if known(&current) {
                break;
            }
        }
    }
    report.dds_status = current;

    let Some(status) = current.filter(DdsStatus::has_known_selection) else {
        let unsupported =
            !dds_installed || current.is_some_and(|s| !s.is_supported && s.kmd_response == 0);
        if !restoring
            && unsupported
            && firmware_mux == Some(GpuMuxMode::Automatic)
            && tile == GpuModeTile::Auto
        {
            report.outcome = GpuSwitchOutcome::AlreadyActive;
            return report;
        }
        report.outcome = GpuSwitchOutcome::Failed(if dds_installed {
            unready_dds_message(current, restoring)
        } else {
            "NVIDIA Advanced Optimus (DDS) service is unavailable.".into()
        });
        return report;
    };

    if status.selects(target) {
        // Auto may route through either GPU; never re-commit an unchanged preference.
        report.outcome = if restoring {
            GpuSwitchOutcome::Applied
        } else {
            GpuSwitchOutcome::AlreadyActive
        };
        return report;
    }

    let previous_hz = hw.internal_refresh_rate();
    hw.release_gpu_resources();
    report.topology_changed = true;
    let result = hw.switch_dds(target, DDS_CONFIRM_ATTEMPTS, DDS_CONFIRM_DELAY);
    report.dds_status = result.status.or(report.dds_status);
    if !result.success {
        report.outcome =
            GpuSwitchOutcome::Failed(format!("Could not switch GPU mode: {}", result.message));
        return report;
    }
    if !result.status.is_some_and(|s| s.matches(target)) {
        report.outcome = GpuSwitchOutcome::Failed(if result.blocked {
            "GPU switch blocked by an app. Close it and try again.".into()
        } else {
            "GPU mode change was not confirmed.".into()
        });
        return report;
    }
    report.applied_refresh_hz = hw.apply_post_switch_refresh(previous_hz);
    report
}

const IGPU_ONLY_DISABLE_UNCONFIRMED: &str = "Windows did not confirm disabling the NVIDIA GPU.";
const IGPU_ONLY_DESKTOP_UNCONFIRMED: &str =
    "Windows did not confirm the display on the integrated GPU after disabling NVIDIA.";

/// Disables the NVIDIA display adapter. The live DDS selection must already be Auto or
/// Optimus with the display on the iGPU; DDS is never re-routed and no other mode is
/// tried. An unconfirmed disable, or a desktop that does not settle on the iGPU, is
/// rolled back by re-enabling the adapter.
pub fn enter_igpu_only<H: GpuSwitchHw>(hw: &mut H) -> GpuSwitchReport {
    let tile = GpuModeTile::IgpuOnly;
    let status = match validate_igpu_only(hw) {
        Ok(status) => status,
        Err(report) => return report,
    };
    hw.release_gpu_resources();
    let mut report = GpuSwitchReport::new(tile, GpuSwitchOutcome::Applied);
    report.dds_status = Some(status);
    report.topology_changed = true;
    let disabled = if hw.set_nvidia_display_enabled(false).is_ok() {
        wait_nvidia_disabled(hw, true)
    } else {
        Poll::TimedOut(())
    };
    match disabled {
        Poll::Ready(()) => {}
        Poll::TimedOut(()) => {
            report.outcome = rollback_nvidia_disable(hw, IGPU_ONLY_DISABLE_UNCONFIRMED);
            return report;
        }
        Poll::Cancelled => {
            let _ = rollback_nvidia_disable(hw, IGPU_ONLY_DISABLE_UNCONFIRMED);
            report.outcome = GpuSwitchOutcome::Cancelled;
            return report;
        }
    }
    match poll_until(
        hw,
        NVIDIA_STATE_POLL_ATTEMPTS,
        NVIDIA_STATE_POLL_DELAY,
        |hw| hw.can_disable_nvidia_display_adapter(),
        |&on_igpu| on_igpu,
    ) {
        Poll::Ready(_) => {}
        Poll::TimedOut(_) => {
            report.outcome = rollback_nvidia_disable(hw, IGPU_ONLY_DESKTOP_UNCONFIRMED);
        }
        Poll::Cancelled => {
            let _ = rollback_nvidia_disable(hw, IGPU_ONLY_DESKTOP_UNCONFIRMED);
            report.outcome = GpuSwitchOutcome::Cancelled;
        }
    }
    report
}

/// Restores the pre-switch NVIDIA adapter state after a failed iGPU Only entry. An adapter
/// that still reads enabled is left untouched.
fn rollback_nvidia_disable<H: GpuSwitchHw>(hw: &mut H, reason: &str) -> GpuSwitchOutcome {
    if hw.nvidia_display_disabled() == Some(false) {
        return GpuSwitchOutcome::Failed(reason.into());
    }
    let restored = if hw.set_nvidia_display_enabled(true).is_ok() {
        wait_nvidia_disabled(hw, false)
    } else {
        Poll::TimedOut(())
    };
    match restored {
        Poll::Ready(()) => {
            GpuSwitchOutcome::Failed(format!("{reason} The NVIDIA GPU was re-enabled."))
        }
        Poll::TimedOut(()) => GpuSwitchOutcome::Failed(format!(
            "{reason} Windows did not confirm re-enabling the NVIDIA GPU."
        )),
        Poll::Cancelled => GpuSwitchOutcome::Cancelled,
    }
}

/// Validation shared by the confirm-dialog preparation and the switch itself
/// (`GetIgpuSwitchBlockReason`). Returns the live DDS status that permitted the switch.
/// Firmware dGPU Only, booted or staged for the next boot, DDS dGPU, and Auto while the
/// display is routed through NVIDIA are refused.
pub fn validate_igpu_only<H: GpuSwitchHw>(hw: &mut H) -> Result<DdsStatus, GpuSwitchReport> {
    let tile = GpuModeTile::IgpuOnly;
    if hw.bios_discrete_display() {
        return Err(GpuSwitchReport::failed(
            tile,
            "Switch out of firmware dGPU Only before selecting iGPU Only.",
        ));
    }
    match hw.nvidia_display_disabled() {
        Some(true) => return Err(GpuSwitchReport::new(tile, GpuSwitchOutcome::AlreadyActive)),
        Some(false) => {}
        None => {
            return Err(GpuSwitchReport::failed(
                tile,
                if hw.nvidia_adapter_present() {
                    "Windows detected NVIDIA but could not confirm its device state."
                } else {
                    "Windows did not confirm a single NVIDIA display adapter."
                },
            ));
        }
    }
    // A staged Discrete MUX would boot with the panel on a disabled NVIDIA adapter. Only a
    // confirmed non-MUX device skips this; an unreadable or unknown MUX fails closed.
    if hw.firmware_mux_supported() != Some(false) {
        match hw.read_firmware_mux() {
            Ok(Some(GpuMuxMode::Discrete)) => {
                return Err(GpuSwitchReport::failed(
                    tile,
                    "Firmware dGPU Only is selected for the next restart. Restore Auto before selecting iGPU Only.",
                ));
            }
            Ok(Some(_)) => {}
            Ok(None) if hw.firmware_mux_supported() == Some(false) => {}
            Ok(None) | Err(_) => {
                return Err(GpuSwitchReport::failed(
                    tile,
                    "The BIOS GPU MUX state could not be verified.",
                ));
            }
        }
    }
    let refuse = |message: String, status: Option<DdsStatus>| {
        let mut report = GpuSwitchReport::failed(tile, message);
        report.dds_status = status;
        Err(report)
    };
    let status = match hw.dds_status(true) {
        Some(s) if s.is_supported && s.kmd_response != 0 => {
            return refuse(
                format!(
                    "NVIDIA Advanced Optimus is temporarily unavailable (driver status {}).",
                    s.kmd_response
                ),
                Some(s),
            );
        }
        Some(s) if !s.is_supported => {
            return refuse(
                "The NVIDIA driver does not report Advanced Optimus support.".into(),
                Some(s),
            );
        }
        Some(s) if s.selects(DdsDisplayMode::NvidiaGpuOnly) => {
            return refuse(
                "Switch to Auto or Optimus before selecting iGPU Only.".into(),
                Some(s),
            );
        }
        Some(s) if s.has_known_selection() && s.active_mux == DdsActiveMux::Dgpu => {
            return refuse(
                "The display is currently routed through the NVIDIA GPU. Close apps using it and try again."
                    .into(),
                Some(s),
            );
        }
        Some(s) if s.has_known_selection() => s,
        other => {
            return refuse(
                "NVIDIA Advanced Optimus display routing could not be verified.".into(),
                other,
            );
        }
    };
    if !hw.can_disable_nvidia_display_adapter() {
        return refuse(
            "Windows has not confirmed that the display can run without NVIDIA. Disconnect displays driven by NVIDIA and try again."
                .into(),
            Some(status),
        );
    }
    Ok(status)
}

/// Stages a reboot-scoped BIOS MUX change (dGPU Only, or Auto out of dGPU Only).
pub fn stage_bios_mux<H: GpuSwitchHw>(
    hw: &mut H,
    tile: GpuModeTile,
    _firmware_mux: Option<GpuMuxMode>,
) -> GpuSwitchReport {
    let mux = match tile {
        GpuModeTile::DgpuOnly => GpuMuxMode::Discrete,
        GpuModeTile::Auto => GpuMuxMode::Automatic,
        _ => return GpuSwitchReport::failed(tile, "Not a BIOS GPU MUX mode."),
    };
    if hw.firmware_mux_supported() == Some(false) {
        return GpuSwitchReport::failed(
            tile,
            "BIOS discrete GPU MUX is not supported on this hardware.",
        );
    }
    if mux == GpuMuxMode::Discrete && hw.nvidia_display_disabled() == Some(true) {
        return GpuSwitchReport::failed(
            tile,
            "Re-enable the NVIDIA GPU (switch to Auto) before staging BIOS dGPU Only mode.",
        );
    }
    let live = match hw.read_firmware_mux() {
        Ok(Some(live)) => Some(live),
        Ok(None) => {
            return GpuSwitchReport::failed(
                tile,
                if hw.firmware_mux_supported() == Some(false) {
                    "BIOS discrete GPU MUX is not supported on this hardware."
                } else {
                    "Unable to read current BIOS GPU MUX state; refusing to assume Optimus/Auto."
                },
            );
        }
        Err(e) => return GpuSwitchReport::failed(tile, e),
    };
    if live == Some(mux) {
        // Already staged: skip the redundant write. A restart is still needed unless the
        // booted routing already matches it.
        let booted = (mux == GpuMuxMode::Discrete) == hw.bios_discrete_display();
        let outcome = if booted {
            GpuSwitchOutcome::AlreadyActive
        } else {
            GpuSwitchOutcome::RebootRequired
        };
        return GpuSwitchReport::new(tile, outcome);
    }
    match hw.write_firmware_mux(mux) {
        Ok(()) if hw.read_firmware_mux() == Ok(Some(mux)) =>
            GpuSwitchReport::new(tile, GpuSwitchOutcome::RebootRequired),
        Ok(()) => GpuSwitchReport::failed(tile, "BIOS GPU MUX readback did not confirm the requested mode."),
        Err(e) => GpuSwitchReport::failed(tile, format!("Could not set the GPU mode: {e}")),
    }
}

/// Post-switch built-in panel rate: auto policy (AC max, battery lowest >= 60 Hz)
/// or the rate captured before the switch.
pub fn post_switch_refresh_target(
    rates: &[u32],
    current_hz: u32,
    previous_hz: u32,
    auto_source: Option<PowerSourceKind>,
) -> Option<u32> {
    if current_hz == 0 || rates.is_empty() {
        return None;
    }
    let desired = match auto_source {
        Some(PowerSourceKind::Ac) => rates.iter().copied().max()?,
        Some(PowerSourceKind::Battery) => rates
            .iter()
            .copied()
            .filter(|&hz| hz >= 60)
            .min()
            .or_else(|| rates.iter().copied().min())?,
        Some(PowerSourceKind::Unknown) | None => previous_hz,
    };
    (desired != current_hz && rates.contains(&desired)).then_some(desired)
}

fn single_internal_target(targets: &[DisplayTarget]) -> Option<&DisplayTarget> {
    let mut internal = targets.iter().filter(|t| t.is_internal);
    match (internal.next(), internal.next()) {
        (Some(t), None) => Some(t),
        _ => None,
    }
}

/// Current refresh rate of the verified built-in panel (0 when not exclusively bound).
pub fn read_internal_refresh_rate<A: DisplayOsAdapter>(mgr: &mut DisplayManager<A>) -> u32 {
    single_internal_target(&mgr.read_display_targets()).map_or(0, |t| t.current_rate)
}

pub const POST_SWITCH_READ_ATTEMPTS: usize = 5;
pub const POST_SWITCH_READ_DELAY: Duration = Duration::from_millis(250);

/// Display targets once the built-in panel reports a current rate within its mode list
/// (`ReadRefreshRateOptionsWithRetry`). Right after a switch the panel can still expose the
/// previous route's shorter list. `wait` returns `false` to stop early.
pub fn read_settled_display_targets<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    mut wait: impl FnMut(Duration) -> bool,
) -> Vec<DisplayTarget> {
    let settled = |targets: &[DisplayTarget]| {
        single_internal_target(targets)
            .is_some_and(|t| t.current_rate > 1 && t.compatible_rates.contains(&t.current_rate))
    };
    let mut targets = mgr.read_display_targets();
    for _ in 1..POST_SWITCH_READ_ATTEMPTS {
        if settled(&targets) || !wait(POST_SWITCH_READ_DELAY) {
            break;
        }
        mgr.invalidate_primary_display_gpu_name_cache();
        targets = mgr.read_display_targets();
    }
    targets
}

/// Writes the post-switch rate to the verified built-in panel only, with binding revalidation
/// and readback. Returns the confirmed rate when a write happened.
pub fn apply_internal_refresh_after_switch<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    previous_hz: u32,
    auto_source: Option<PowerSourceKind>,
    wait: impl FnMut(Duration) -> bool,
) -> Option<u32> {
    mgr.invalidate_primary_display_gpu_name_cache();
    let targets = read_settled_display_targets(mgr, wait);
    let target = single_internal_target(&targets)?;
    let binding = target.binding.clone()?;
    let hz = post_switch_refresh_target(
        &target.compatible_rates,
        target.current_rate,
        previous_hz,
        auto_source,
    )?;
    if !mgr.set_refresh_rate_for_purpose(
        &binding,
        hz,
        target.current_rate,
        DisplayWritePurpose::DdsRestoration,
    ) {
        return None;
    }
    let readback = mgr.read_bound_display_rate(&binding);
    (readback == hz).then_some(readback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_gpu::dds::DdsActiveMux;
    use std::collections::VecDeque;

    fn status(is_automatic: bool, mux: DdsActiveMux) -> DdsStatus {
        DdsStatus {
            is_supported: true,
            is_automatic,
            active_mux: mux,
            kmd_response: 0,
            sr_type: 0,
        }
    }

    #[derive(Default)]
    struct FakeHw {
        disabled: Option<bool>,
        /// Readbacks returned after an enable/disable request before the new state lands.
        disable_lag: usize,
        pending_disabled: Option<(bool, usize)>,
        bios_discrete: bool,
        adapter_present: bool,
        can_disable: bool,
        /// The desktop never settles on the iGPU once NVIDIA is disabled.
        desktop_lost_after_disable: bool,
        /// A disable request leaves the device in an unrecognized state.
        disable_ambiguous: bool,
        mux_read_fails: bool,
        mux_reads: usize,
        dds_installed: bool,
        dds: VecDeque<Option<DdsStatus>>,
        dds_last: Option<DdsStatus>,
        switch_result: Option<DdsSwitchResult>,
        firmware_mux: Option<GpuMuxMode>,
        mux_supported: Option<bool>,
        /// Background probes are refused (dGPU asleep or the panel on NVIDIA).
        passive_probe_blocked: bool,
        cancel_after_waits: Option<usize>,
        waits: usize,
        events: Vec<String>,
    }

    impl GpuSwitchHw for FakeHw {
        fn nvidia_display_disabled(&mut self) -> Option<bool> {
            if let Some((target, left)) = self.pending_disabled {
                if left == 0 {
                    self.disabled = Some(target);
                    self.pending_disabled = None;
                } else {
                    self.pending_disabled = Some((target, left - 1));
                }
            }
            self.disabled
        }
        fn set_nvidia_display_enabled(&mut self, enabled: bool) -> Result<(), String> {
            self.events.push(format!("set_enabled({enabled})"));
            if !enabled && self.disable_ambiguous {
                self.disabled = None;
                return Ok(());
            }
            self.pending_disabled = Some((!enabled, self.disable_lag));
            Ok(())
        }
        fn bios_discrete_display(&mut self) -> bool {
            self.bios_discrete
        }
        fn nvidia_adapter_present(&mut self) -> bool {
            self.events.push("adapter_present".into());
            self.adapter_present
        }
        fn can_disable_nvidia_display_adapter(&mut self) -> bool {
            if self.disabled == Some(true) {
                !self.desktop_lost_after_disable
            } else {
                self.can_disable
            }
        }
        fn dds_installed(&self) -> bool {
            self.dds_installed
        }
        fn dds_status(&mut self, allow_wake: bool) -> Option<DdsStatus> {
            self.events.push(format!("dds_status({allow_wake})"));
            if let Some(next) = self.dds.pop_front() {
                self.dds_last = next;
            }
            self.dds_last
        }
        fn passive_dds_probe_allowed(&mut self) -> bool {
            !self.passive_probe_blocked
        }
        fn switch_dds(
            &mut self,
            mode: DdsDisplayMode,
            attempts: usize,
            delay: Duration,
        ) -> DdsSwitchResult {
            self.events
                .push(format!("switch({mode:?},{attempts},{})", delay.as_millis()));
            self.switch_result.clone().unwrap_or(DdsSwitchResult {
                success: true,
                message: String::new(),
                status: Some(status(
                    mode == DdsDisplayMode::Automatic,
                    if mode == DdsDisplayMode::NvidiaGpuOnly {
                        DdsActiveMux::Dgpu
                    } else {
                        DdsActiveMux::Optimus
                    },
                )),
                blocked: false,
            })
        }
        fn firmware_mux_supported(&self) -> Option<bool> {
            self.mux_supported
        }
        fn read_firmware_mux(&mut self) -> Result<Option<GpuMuxMode>, String> {
            self.mux_reads += 1;
            if self.mux_read_fails {
                return Err("WMI unavailable".into());
            }
            if self.firmware_mux.is_some() {
                self.mux_supported = Some(true);
            } else if self.mux_supported.is_none() {
                self.mux_supported = Some(false);
            }
            Ok(self.firmware_mux)
        }
        fn write_firmware_mux(&mut self, mux: GpuMuxMode) -> Result<(), String> {
            self.events.push(format!("write_mux({mux:?})"));
            self.firmware_mux = Some(mux);
            Ok(())
        }
        fn release_gpu_resources(&mut self) {
            self.events.push("release".into());
        }
        fn internal_refresh_rate(&mut self) -> u32 {
            165
        }
        fn apply_post_switch_refresh(&mut self, previous_hz: u32) -> Option<u32> {
            self.events.push(format!("refresh({previous_hz})"));
            Some(previous_hz)
        }
        fn wait(&mut self, _delay: Duration) -> bool {
            self.waits += 1;
            self.cancel_after_waits.is_none_or(|n| self.waits <= n)
        }
    }

    fn hybrid() -> FakeHw {
        FakeHw {
            disabled: Some(false),
            adapter_present: true,
            can_disable: true,
            dds_installed: true,
            mux_supported: Some(true),
            firmware_mux: Some(GpuMuxMode::Automatic),
            dds_last: Some(status(false, DdsActiveMux::Optimus)),
            ..FakeHw::default()
        }
    }

    #[test]
    fn dds_switch_confirms_twenty_times_250ms_and_restores_refresh() {
        let mut hw = hybrid();
        let report = switch_dds_tile(&mut hw, GpuModeTile::Dgpu, Some(GpuMuxMode::Automatic));
        assert_eq!(report.outcome, GpuSwitchOutcome::Applied);
        assert!(report.topology_changed);
        assert_eq!(report.applied_refresh_hz, Some(165));
        assert!(
            hw.events
                .contains(&"switch(NvidiaGpuOnly,20,250)".to_string())
        );
        assert!(hw.events.contains(&"refresh(165)".to_string()));
    }

    #[test]
    fn selecting_the_live_dds_mode_is_a_no_op_without_commit() {
        let mut hw = hybrid();
        let report = switch_dds_tile(&mut hw, GpuModeTile::Optimus, None);
        assert_eq!(report.outcome, GpuSwitchOutcome::AlreadyActive);
        assert!(!report.topology_changed);
        assert!(!hw.events.iter().any(|e| e.starts_with("switch")));
    }

    #[test]
    fn unconfirmed_or_blocked_switch_reports_csharp_messages() {
        let mut hw = hybrid();
        hw.switch_result = Some(DdsSwitchResult {
            success: true,
            message: String::new(),
            status: Some(status(false, DdsActiveMux::Optimus)),
            blocked: true,
        });
        let report = switch_dds_tile(&mut hw, GpuModeTile::Dgpu, None);
        assert_eq!(
            report.outcome,
            GpuSwitchOutcome::Failed(
                "GPU switch blocked by an app. Close it and try again.".into()
            )
        );
    }

    #[test]
    fn leaving_igpu_only_waits_for_enable_readback_and_dds_readiness() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        hw.disable_lag = 3;
        hw.dds = VecDeque::from([None, None, Some(status(true, DdsActiveMux::Optimus))]);
        hw.dds_last = None;
        let report = switch_dds_tile(&mut hw, GpuModeTile::Auto, None);
        assert_eq!(report.outcome, GpuSwitchOutcome::Applied);
        assert!(report.topology_changed);
        assert_eq!(hw.events.first().map(String::as_str), Some("release"));
        assert_eq!(hw.events[1], "set_enabled(true)");
        assert!(hw.events.iter().all(|e| !e.starts_with("switch")));
        assert!(hw.events.contains(&"dds_status(true)".to_string()));
    }

    #[test]
    fn leaving_igpu_only_fails_when_windows_never_confirms_enable() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        hw.disable_lag = 100;
        let report = switch_dds_tile(&mut hw, GpuModeTile::Optimus, None);
        assert_eq!(
            report.outcome,
            GpuSwitchOutcome::Failed("Windows did not confirm re-enabling the NVIDIA GPU.".into())
        );
        assert_eq!(hw.waits, NVIDIA_STATE_POLL_ATTEMPTS - 1);
    }

    #[test]
    fn dds_that_never_becomes_ready_after_restore_times_out_through_both_windows() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        hw.dds_last = None;
        let report = switch_dds_tile(&mut hw, GpuModeTile::Auto, None);
        assert_eq!(
            report.outcome,
            GpuSwitchOutcome::Failed(
                "NVIDIA Advanced Optimus did not become ready after re-enabling the GPU.".into()
            )
        );
        assert_eq!(hw.waits, DDS_READY_POLL_ATTEMPTS + DDS_RECONCILE_ATTEMPTS);
    }

    #[test]
    fn cancellation_stops_polling_immediately() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        hw.disable_lag = 100;
        hw.cancel_after_waits = Some(2);
        let report = switch_dds_tile(&mut hw, GpuModeTile::Auto, None);
        assert_eq!(report.outcome, GpuSwitchOutcome::Cancelled);
        assert_eq!(hw.waits, 3);
    }

    #[test]
    fn igpu_only_disables_nvidia_without_routing_through_optimus() {
        for live in [
            status(true, DdsActiveMux::Optimus),
            status(false, DdsActiveMux::Optimus),
            status(true, DdsActiveMux::Unknown),
        ] {
            let mut hw = hybrid();
            hw.dds_last = Some(live);
            hw.disable_lag = 2;
            let report = enter_igpu_only(&mut hw);
            assert_eq!(report.outcome, GpuSwitchOutcome::Applied);
            assert_eq!(report.dds_status, Some(live));
            assert!(report.topology_changed);
            assert_eq!(hw.mux_reads, 1);
            assert_eq!(
                hw.events,
                ["dds_status(true)", "release", "set_enabled(false)"]
            );
            assert_eq!(hw.disabled, Some(true));
        }
    }

    #[test]
    fn igpu_only_is_refused_from_any_firmware_dgpu_only_state_before_waking_nvidia() {
        let mut booted = hybrid();
        booted.bios_discrete = true;
        let mut staged = hybrid();
        staged.firmware_mux = Some(GpuMuxMode::Discrete);
        let mut unreadable = hybrid();
        unreadable.mux_read_fails = true;
        let mut unknown = hybrid();
        unknown.firmware_mux = None;
        for (mut hw, expected) in [
            (booted, "Switch out of firmware dGPU Only"),
            (
                staged,
                "Firmware dGPU Only is selected for the next restart",
            ),
            (unreadable, "BIOS GPU MUX state could not be verified"),
            (unknown, "BIOS GPU MUX state could not be verified"),
        ] {
            let report = enter_igpu_only(&mut hw);
            assert!(
                matches!(&report.outcome, GpuSwitchOutcome::Failed(m) if m.contains(expected)),
                "{:?}",
                report.outcome
            );
            assert!(!report.topology_changed);
            assert!(hw.events.is_empty(), "{:?}", hw.events);
        }
        // Without a firmware MUX there is nothing to stage.
        let mut no_mux = hybrid();
        no_mux.mux_supported = Some(false);
        no_mux.mux_read_fails = true;
        assert_eq!(
            enter_igpu_only(&mut no_mux).outcome,
            GpuSwitchOutcome::Applied
        );
        assert_eq!(no_mux.mux_reads, 0);
    }

    #[test]
    fn mux_capability_follows_readback_and_fails_closed_while_unknown() {
        // Firmware answers without a MUX state: confirmed non-MUX, iGPU Only proceeds.
        let mut answered = hybrid();
        answered.mux_supported = None;
        answered.firmware_mux = None;
        assert_eq!(
            enter_igpu_only(&mut answered).outcome,
            GpuSwitchOutcome::Applied
        );
        assert_eq!(answered.mux_supported, Some(false));
        assert!(matches!(
            stage_bios_mux(&mut answered, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::Failed(m) if m.contains("not supported")
        ));

        // A failed readback leaves support unknown and refuses both firmware-sensitive paths.
        let mut failed = hybrid();
        failed.mux_supported = None;
        failed.mux_read_fails = true;
        assert!(matches!(
            enter_igpu_only(&mut failed).outcome,
            GpuSwitchOutcome::Failed(m) if m.contains("could not be verified")
        ));
        assert!(matches!(
            stage_bios_mux(&mut failed, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::Failed(_)
        ));
        assert_eq!(failed.mux_supported, None);
        assert!(!failed.events.iter().any(|e| e.starts_with("write_mux")));
        let readout = read_routing_state(&mut failed, true);
        assert_eq!(readout.firmware_mux_supported, None);
        assert!(readout.capabilities(None, false).dgpu_only.is_enabled());

        // A confirmed non-MUX readout reports dGPU Only unsupported.
        let readout = read_routing_state(&mut answered, true);
        assert_eq!(readout.firmware_mux_supported, Some(false));
        assert!(!readout.capabilities(None, false).dgpu_only.is_enabled());
    }

    #[test]
    fn igpu_only_is_refused_while_auto_routes_the_display_through_nvidia() {
        let mut hw = hybrid();
        hw.dds_last = Some(status(true, DdsActiveMux::Dgpu));
        let report = enter_igpu_only(&mut hw);
        assert!(matches!(
            &report.outcome,
            GpuSwitchOutcome::Failed(m) if m.starts_with("The display is currently routed through the NVIDIA GPU")
        ));
        assert_eq!(report.dds_status, Some(status(true, DdsActiveMux::Dgpu)));
        assert_eq!(hw.events, ["dds_status(true)"]);
    }

    #[test]
    fn igpu_only_refuses_unverified_dds_routing_and_unknown_device_state() {
        let mut hw = hybrid();
        hw.dds_last = None;
        assert!(matches!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed(m) if m.contains("could not be verified")
        ));
        let mut hw = hybrid();
        hw.dds_last = Some(DdsStatus {
            kmd_response: 7,
            ..status(false, DdsActiveMux::Optimus)
        });
        assert!(matches!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed(m) if m.contains("driver status 7")
        ));
        let mut hw = hybrid();
        hw.disabled = None;
        assert!(matches!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed(m) if m.contains("could not confirm its device state")
        ));
        assert_eq!(hw.events, ["adapter_present"]);
        let mut hw = hybrid();
        hw.disabled = Some(true);
        assert_eq!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::AlreadyActive
        );
        assert!(hw.events.is_empty());
    }

    #[test]
    fn igpu_only_rolls_back_when_the_desktop_does_not_settle_on_the_igpu() {
        let mut hw = hybrid();
        hw.desktop_lost_after_disable = true;
        let report = enter_igpu_only(&mut hw);
        assert_eq!(
            report.outcome,
            GpuSwitchOutcome::Failed(format!(
                "{IGPU_ONLY_DESKTOP_UNCONFIRMED} The NVIDIA GPU was re-enabled."
            ))
        );
        assert!(report.topology_changed);
        assert_eq!(
            hw.events,
            [
                "dds_status(true)",
                "release",
                "set_enabled(false)",
                "set_enabled(true)"
            ]
        );
        assert_eq!(hw.disabled, Some(false));
    }

    #[test]
    fn igpu_only_rolls_back_an_unrecognized_device_state_after_disable() {
        let mut hw = hybrid();
        hw.disable_ambiguous = true;
        let report = enter_igpu_only(&mut hw);
        assert_eq!(
            report.outcome,
            GpuSwitchOutcome::Failed(format!(
                "{IGPU_ONLY_DISABLE_UNCONFIRMED} The NVIDIA GPU was re-enabled."
            ))
        );
        assert_eq!(hw.disabled, Some(false));
        assert_eq!(
            hw.events
                .iter()
                .filter(|e| e.starts_with("set_enabled"))
                .collect::<Vec<_>>(),
            ["set_enabled(false)", "set_enabled(true)"]
        );
    }

    #[test]
    fn igpu_only_is_refused_in_dgpu_mode_and_when_display_needs_nvidia() {
        let mut hw = hybrid();
        hw.dds_last = Some(status(false, DdsActiveMux::Dgpu));
        assert_eq!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed(
                "Switch to Auto or Optimus before selecting iGPU Only.".into()
            )
        );
        let mut hw = hybrid();
        hw.can_disable = false;
        assert!(matches!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed(m) if m.starts_with("Windows has not confirmed")
        ));
        assert!(!hw.events.iter().any(|e| e.starts_with("set_enabled")));
    }

    #[test]
    fn igpu_only_fails_when_disable_readback_never_lands() {
        let mut hw = hybrid();
        hw.disable_lag = 100;
        assert_eq!(
            enter_igpu_only(&mut hw).outcome,
            GpuSwitchOutcome::Failed("Windows did not confirm disabling the NVIDIA GPU.".into())
        );
        assert_eq!(hw.waits, NVIDIA_STATE_POLL_ATTEMPTS - 1);
    }

    #[test]
    fn bios_staging_reads_live_mux_and_skips_redundant_writes() {
        let mut hw = hybrid();
        assert_eq!(
            stage_bios_mux(&mut hw, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::RebootRequired
        );
        assert!(hw.events.contains(&"write_mux(Discrete)".to_string()));
        hw.events.clear();
        // Already staged but not booted: no second write, the restart is still required.
        assert_eq!(
            stage_bios_mux(&mut hw, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::RebootRequired
        );
        assert!(hw.events.is_empty());
        hw.bios_discrete = true;
        assert_eq!(
            stage_bios_mux(&mut hw, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::AlreadyActive
        );
        assert!(hw.events.is_empty());
        let mut igpu = hybrid();
        igpu.disabled = Some(true);
        assert!(matches!(
            stage_bios_mux(&mut igpu, GpuModeTile::DgpuOnly, None).outcome,
            GpuSwitchOutcome::Failed(_)
        ));
    }

    #[test]
    fn passive_readout_skips_dds_when_nvidia_is_disabled_and_maps_tiles() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        let readout = read_display_state(&mut hw, false, None);
        assert_eq!(readout.dds_status, None);
        assert!(hw.events.is_empty());
        assert_eq!(readout.active_tile(None), Some(GpuModeTile::IgpuOnly));
        let mut hw = hybrid();
        let readout = read_display_state(&mut hw, false, None);
        assert_eq!(hw.events, vec!["dds_status(false)".to_string()]);
        assert_eq!(readout.firmware_mux, Some(GpuMuxMode::Automatic));
        assert_eq!(
            readout.active_tile(Some(status(false, DdsActiveMux::Dgpu))),
            Some(GpuModeTile::Dgpu)
        );
    }

    #[test]
    fn routing_readout_never_opens_dds_and_skips_redundant_adapter_enumeration() {
        let mut hw = hybrid();
        let readout = read_routing_state(&mut hw, false);
        assert_eq!(readout.dds_status, None);
        assert!(readout.nvidia_adapter_present);
        assert!(hw.events.is_empty());
        hw.disabled = None;
        assert!(read_routing_state(&mut hw, false).nvidia_adapter_present);
        assert_eq!(hw.events, ["adapter_present"]);
    }

    #[test]
    fn leaving_igpu_only_reconciles_a_different_dds_selection_once_ready() {
        let mut hw = hybrid();
        hw.disabled = Some(true);
        hw.dds = VecDeque::from([None, Some(status(false, DdsActiveMux::Optimus))]);
        hw.dds_last = None;
        let report = switch_dds_tile(&mut hw, GpuModeTile::Auto, None);
        assert_eq!(report.outcome, GpuSwitchOutcome::Applied);
        assert_eq!(report.dds_status, Some(status(true, DdsActiveMux::Optimus)));
        let commits: Vec<_> = hw
            .events
            .iter()
            .filter(|e| e.starts_with("switch"))
            .collect();
        assert_eq!(commits, ["switch(Automatic,20,250)"]);
        assert_eq!(hw.events[..2], ["release", "set_enabled(true)"]);
    }

    #[test]
    fn dds_probe_requires_confirmed_enabled_adapter_even_at_startup() {
        for allow_wake in [false, true] {
            for present in [false, true] {
                let mut hw = hybrid();
                hw.disabled = None;
                hw.adapter_present = present;
                let readout = read_display_state(&mut hw, allow_wake, None);
                assert_eq!(readout.nvidia_adapter_present, present);
                assert_eq!(readout.dds_status, None);
                assert!(!hw.events.iter().any(|e| e.starts_with("dds_status")));
            }
        }
    }

    #[test]
    fn passive_readout_never_probes_dds_while_the_panel_may_be_on_nvidia() {
        let mut hw = hybrid();
        hw.passive_probe_blocked = true;
        let readout = read_display_state(&mut hw, false, None);
        assert_eq!(readout.dds_status, None);
        assert!(!hw.events.iter().any(|e| e.starts_with("dds_status")));
        // The one startup read may still wake the dGPU.
        let readout = read_display_state(&mut hw, true, None);
        assert!(readout.dds_status.is_some());
        assert_eq!(hw.events, vec!["dds_status(true)".to_string()]);
    }

    #[test]
    fn bios_discrete_mux_skips_dds_and_disables_hybrid_tiles() {
        let mut hw = hybrid();
        hw.firmware_mux = Some(GpuMuxMode::Discrete);
        let readout = read_display_state(&mut hw, true, None);
        assert!(readout.bios_discrete_active());
        assert_eq!(readout.dds_status, None);
        assert!(!hw.events.iter().any(|e| e.starts_with("dds_status")));
        let live = Some(status(false, DdsActiveMux::Optimus));
        assert_eq!(readout.active_tile(live), Some(GpuModeTile::DgpuOnly));
        let eval = readout.eval_input(live, false);
        assert!(eval.is_bios_discrete_active);
        assert_eq!(eval.dds_status, None);
        let caps = readout.capabilities(live, false);
        assert!(caps.auto.is_enabled());
        assert!(caps.dgpu_only.is_enabled());
        assert!(!caps.optimus.is_enabled());
        assert!(!caps.igpu_only.is_enabled());
        assert!(!caps.advanced_optimus.is_enabled());

        // Cached Discrete MUX is preserved when a live firmware read returns None.
        let mut hw = hybrid();
        hw.firmware_mux = None;
        let readout = read_display_state(&mut hw, true, Some(GpuMuxMode::Discrete));
        assert!(readout.bios_discrete_active());
        assert_eq!(readout.dds_status, None);
        assert!(!hw.events.iter().any(|e| e.starts_with("dds_status")));

        let hybrid_readout = GpuDisplayReadout {
            firmware_mux: Some(GpuMuxMode::Automatic),
            firmware_mux_supported: Some(true),
            nvidia_disabled: Some(false),
            nvidia_adapter_present: true,
            desktop_allows_disable: true,
            dds_installed: true,
            ..GpuDisplayReadout::default()
        };
        assert!(hybrid_readout.capabilities(live, false).igpu_only.is_enabled());
        assert!(
            !hybrid_readout
                .capabilities(Some(status(true, DdsActiveMux::Dgpu)), false)
                .igpu_only
                .is_enabled()
        );
        assert!(
            !GpuDisplayReadout {
                desktop_allows_disable: false,
                ..hybrid_readout
            }
            .capabilities(live, false)
            .igpu_only
            .is_enabled()
        );
    }

    #[test]
    fn discrete_mux_blocks_dds_switches_and_requires_confirmation_for_auto() {
        let mut hw = hybrid();
        hw.firmware_mux = Some(GpuMuxMode::Discrete);
        assert_eq!(
            switch_dds_tile(&mut hw, GpuModeTile::Dgpu, Some(GpuMuxMode::Discrete)).outcome,
            GpuSwitchOutcome::Failed(
                "Select Auto and restart to leave firmware dGPU Only mode.".into()
            )
        );
        assert!(!hw.events.iter().any(|e| e.starts_with("write_mux")));
        assert!(!hw.events.iter().any(|e| e.starts_with("switch")));

        let mut hw = hybrid();
        hw.firmware_mux = Some(GpuMuxMode::Discrete);
        hw.dds_last = None;
        let report = switch_dds_tile(&mut hw, GpuModeTile::Auto, Some(GpuMuxMode::Optimus));
        assert_eq!(report.outcome, GpuSwitchOutcome::ConfirmationRequired);
        assert!(!hw.events.iter().any(|e| e.starts_with("write_mux")));

        let mut hw = hybrid();
        hw.firmware_mux = Some(GpuMuxMode::Discrete);
        hw.dds_last = None;
        assert_eq!(
            switch_dds_tile(&mut hw, GpuModeTile::Optimus, None).outcome,
            GpuSwitchOutcome::Failed(
                "Select Auto and restart to leave firmware dGPU Only mode.".into()
            )
        );
        assert!(!hw.events.iter().any(|e| e.starts_with("write_mux")));
        let mut hw = hybrid();
        hw.dds_installed = false;
        hw.firmware_mux = Some(GpuMuxMode::Discrete);
        assert_eq!(
            switch_dds_tile(&mut hw, GpuModeTile::Auto, None).outcome,
            GpuSwitchOutcome::ConfirmationRequired
        );
        assert!(!hw.events.iter().any(|e| e.starts_with("write_mux")));
    }

    #[test]
    fn auto_on_firmware_automatic_without_dds_is_already_active() {
        let mut hw = hybrid();
        hw.dds_installed = false;
        assert_eq!(
            switch_dds_tile(&mut hw, GpuModeTile::Auto, None).outcome,
            GpuSwitchOutcome::AlreadyActive
        );
        assert_eq!(
            switch_dds_tile(&mut hw, GpuModeTile::Optimus, None).outcome,
            GpuSwitchOutcome::Failed(
                "NVIDIA Advanced Optimus (DDS) service is unavailable.".into()
            )
        );
    }

    #[test]
    fn post_switch_refresh_follows_auto_policy_or_previous_rate() {
        let rates = [60, 120, 165];
        assert_eq!(
            post_switch_refresh_target(&rates, 60, 60, Some(PowerSourceKind::Ac)),
            Some(165)
        );
        assert_eq!(
            post_switch_refresh_target(&rates, 165, 165, Some(PowerSourceKind::Battery)),
            Some(60)
        );
        assert_eq!(post_switch_refresh_target(&rates, 60, 120, None), Some(120));
        assert_eq!(post_switch_refresh_target(&rates, 120, 120, None), None);
        assert_eq!(post_switch_refresh_target(&rates, 60, 144, None), None);
        assert_eq!(post_switch_refresh_target(&[], 60, 120, None), None);
    }

    #[test]
    fn preference_values_match_csharp_session_encoding() {
        assert_eq!(gpu_mode_preference(GpuModeTile::Optimus), Some(0));
        assert_eq!(gpu_mode_preference(GpuModeTile::Auto), Some(1));
        assert_eq!(gpu_mode_preference(GpuModeTile::Dgpu), Some(2));
        assert_eq!(gpu_mode_preference(GpuModeTile::IgpuOnly), None);
    }
}
