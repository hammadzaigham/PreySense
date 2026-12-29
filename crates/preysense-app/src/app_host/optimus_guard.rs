//! Advanced Optimus display-return protection for game exit and manual mode changes
//! (#95/#154/#159). The guard outlives runtime reopens; the runtime only borrows it.
use super::*;
use preysense_core::games::session::GameSessionPhase;
use preysense_core::telemetry::{
    DisplayReturnContext, DisplayReturnGuard, DisplayReturnRouting, DisplayReturnTransition,
};

/// Shares the host guard with a runtime, including one reopened after identity loads.
pub(super) fn install_display_return_guard(
    runtime: &mut HardwareRuntime,
    guard: &Arc<DisplayReturnGuard>,
) {
    let subsystems = runtime.coordinator_mut().backend_mut().subsystems_mut();
    if !Arc::ptr_eq(&subsystems.display_return_guard, guard) {
        subsystems.display_return_guard = Arc::clone(guard);
    }
}

impl AppRuntimeCore {
    fn nvidia_display_disabled(&self) -> bool {
        self.state.active_gpu_tile == Some(GpuModeTile::IgpuOnly)
            || self
                .gpu_readout
                .is_some_and(|readout| readout.nvidia_disabled == Some(true))
    }

    /// Cached routing only; never touches hardware.
    pub(super) fn display_return_routing(&self) -> DisplayReturnRouting {
        let tile = self.state.active_gpu_tile;
        DisplayReturnRouting {
            bios_discrete_active: self.is_bios_discrete_active(),
            igpu_only_active: self.nvidia_display_disabled(),
            dds_unsupported: self
                .last_gpu_capabilities
                .as_ref()
                .is_some_and(|caps| caps.is_dds_supported == Some(false)),
            dds_automatic: tile == Some(GpuModeTile::Auto),
            nvidia_gpu_only: tile == Some(GpuModeTile::Dgpu),
        }
    }

    /// Republish after GPU readout/capability refreshes and game-session phase changes;
    /// any engaged condition ends a pending grace window on the next check.
    pub(super) fn sync_display_return_context(&self) {
        self.display_return_guard.set_context(DisplayReturnContext {
            bios_discrete_active: self.is_bios_discrete_active(),
            nvidia_display_disabled: self.nvidia_display_disabled(),
            game_session_engaged: matches!(
                self.game_session.phase(),
                GameSessionPhase::Activating | GameSessionPhase::Active
            ),
        });
    }

    /// Call before restoring the global snapshot for an active game session. Hold the
    /// returned transition across the restore and finish it with
    /// `complete_display_return`.
    pub(super) fn begin_game_exit_display_return(&mut self) -> Option<DisplayReturnTransition> {
        if self.shut_down || !self.game_session.is_active() {
            return None;
        }
        let routing = self.display_return_routing();
        let guard = Arc::clone(&self.display_return_guard);
        let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend else {
            return None;
        };
        install_display_return_guard(runtime, &guard);
        let backend = runtime.coordinator_mut().backend_mut();
        let protect = backend.game_exit_needs_display_return_protection(routing);
        if !protect {
            return None;
        }
        let transition = guard.begin();
        backend.release_nvidia_resources_for_display_return();
        self.log
            .logger()
            .info("Deferring NVIDIA access until the internal panel returns to the iGPU.");
        Some(transition)
    }

    /// Starts the grace window with the post-restore session state.
    pub(super) fn complete_display_return(&self, transition: Option<DisplayReturnTransition>) {
        let Some(transition) = transition else { return };
        self.sync_display_return_context();
        transition.complete();
    }

    /// Gate for background DDS refreshes, GPU capability probes, and NVIDIA power-cap
    /// requests. Passive power state plus a Windows panel read; no NVIDIA call.
    pub(super) fn should_defer_background_nvidia_access(&mut self) -> bool {
        if !self.display_return_guard.is_engaged() {
            return false;
        }
        let guard = Arc::clone(&self.display_return_guard);
        match &mut self.backend {
            HardwareBackendSlot::Production { runtime, .. } => {
                install_display_return_guard(runtime, &guard);
                runtime
                    .coordinator_mut()
                    .backend_mut()
                    .should_defer_background_nvidia_access()
            }
            HardwareBackendSlot::Simulator(_) => false,
        }
    }

    /// Safety-ceiling deadline for deferred NVIDIA work. An earlier panel return arrives
    /// as `WM_DISPLAYCHANGE`, so no recheck timer runs inside the window.
    pub(super) fn display_return_deadline(&self, now: Instant) -> Option<Instant> {
        self.display_return_guard
            .remaining_grace()
            .map(|remaining| now + remaining)
    }
}
