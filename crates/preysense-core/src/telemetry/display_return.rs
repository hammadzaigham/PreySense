//! Defers background NVIDIA access while Advanced Optimus returns the internal panel
//! to the iGPU after a game session or a manual performance-mode change
//! (issues #95, #154 and #159), matching `MainViewModel.Display.cs`
//! `ShouldDeferBackgroundNvidiaAccessDuringGameExit` and
//! `MainViewModel.PowerModes.cs` `NeedsManualDisplayReturnProtectionAsync`.
//!
//! The guard holds no hardware handles. Callers supply the passive `CM_POWER_DATA`
//! state and a passive Windows internal-panel read; the guard never queries NVIDIA.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use preysense_contracts::Clock;
use preysense_gpu::dds::{DdsDisplayMode, DdsStatus};
use preysense_gpu::power_gate::{POWER_DEVICE_D0, POWER_DEVICE_D1, POWER_DEVICE_D3};

/// Upper bound on the deferral after a protected transition completes.
pub const DISPLAY_RETURN_SAFETY_CEILING: Duration = Duration::from_secs(15);

const CTX_BIOS_DISCRETE: u8 = 1 << 0;
const CTX_NVIDIA_DISABLED: u8 = 1 << 1;
const CTX_GAME_ENGAGED: u8 = 1 << 2;

/// App-owned conditions that end a pending display-return deferral.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayReturnContext {
    /// Firmware dGPU Only routes every display through NVIDIA; nothing returns.
    pub bios_discrete_active: bool,
    /// The NVIDIA display adapter is disabled (iGPU Only).
    pub nvidia_display_disabled: bool,
    /// A game session is activating or active and owns the dGPU again.
    pub game_session_engaged: bool,
}

impl DisplayReturnContext {
    const fn bits(self) -> u8 {
        (if self.bios_discrete_active {
            CTX_BIOS_DISCRETE
        } else {
            0
        }) | (if self.nvidia_display_disabled {
            CTX_NVIDIA_DISABLED
        } else {
            0
        }) | (if self.game_session_engaged {
            CTX_GAME_ENGAGED
        } else {
            0
        })
    }

    const fn from_bits(bits: u8) -> Self {
        Self {
            bios_discrete_active: bits & CTX_BIOS_DISCRETE != 0,
            nvidia_display_disabled: bits & CTX_NVIDIA_DISABLED != 0,
            game_session_engaged: bits & CTX_GAME_ENGAGED != 0,
        }
    }

    const fn ends_deferral(self) -> bool {
        self.bios_discrete_active || self.nvidia_display_disabled || self.game_session_engaged
    }
}

/// Shared post-transition NVIDIA access deferral.
///
/// A protected transition (game restore or manual mode switch) holds the deferral
/// unconditionally. On completion a grace window starts, released early once the
/// verified internal panel leaves NVIDIA or the adapter passively reports D1–D3, and
/// unconditionally after [`DISPLAY_RETURN_SAFETY_CEILING`].
#[derive(Debug)]
pub struct DisplayReturnGuard {
    clock: Arc<dyn Clock>,
    ceiling_ns: u64,
    in_progress: AtomicU32,
    /// Monotonic start of the post-transition grace window; `0` when none is pending.
    grace_started_ns: AtomicU64,
    context: AtomicU8,
}

impl DisplayReturnGuard {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_ceiling(clock, DISPLAY_RETURN_SAFETY_CEILING)
    }

    pub fn with_ceiling(clock: Arc<dyn Clock>, ceiling: Duration) -> Self {
        Self {
            clock,
            ceiling_ns: u64::try_from(ceiling.as_nanos()).unwrap_or(u64::MAX),
            in_progress: AtomicU32::new(0),
            grace_started_ns: AtomicU64::new(0),
            context: AtomicU8::new(0),
        }
    }

    /// Starts a protected transition. Dropping or completing the token starts the
    /// grace window, so an early return or unwind never leaves NVIDIA access blocked.
    pub fn begin(self: &Arc<Self>) -> DisplayReturnTransition {
        self.in_progress.fetch_add(1, Ordering::AcqRel);
        DisplayReturnTransition {
            guard: Some(Arc::clone(self)),
        }
    }

    fn complete_transition(&self) {
        let now = self.clock.monotonic_nanos().max(1);
        self.grace_started_ns.store(now, Ordering::Release);
        let _ = self
            .in_progress
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }

    /// Publishes the app-owned exit conditions read by every deferral check.
    pub fn set_context(&self, context: DisplayReturnContext) {
        self.context.store(context.bits(), Ordering::Release);
        if context.ends_deferral() && !self.transition_in_progress() {
            self.grace_started_ns.store(0, Ordering::Release);
        }
    }

    pub fn context(&self) -> DisplayReturnContext {
        DisplayReturnContext::from_bits(self.context.load(Ordering::Acquire))
    }

    pub fn transition_in_progress(&self) -> bool {
        self.in_progress.load(Ordering::Acquire) != 0
    }

    /// Cheap check with no hardware or Windows reads: a transition or grace window is pending.
    pub fn is_engaged(&self) -> bool {
        self.transition_in_progress() || self.grace_started_ns.load(Ordering::Acquire) != 0
    }

    /// Time until the safety ceiling releases the pending grace window, for scheduling
    /// the next eligible refresh. `None` while a transition runs or when nothing is pending.
    pub fn remaining_grace(&self) -> Option<Duration> {
        if self.transition_in_progress() {
            return None;
        }
        let start = self.grace_started_ns.load(Ordering::Acquire);
        if start == 0 {
            return None;
        }
        let elapsed = self.clock.monotonic_nanos().saturating_sub(start);
        Some(Duration::from_nanos(
            self.ceiling_ns.saturating_sub(elapsed),
        ))
    }

    /// Ends the pending grace window. A running transition keeps its own deferral.
    pub fn release(&self) {
        self.grace_started_ns.store(0, Ordering::Release);
    }

    /// Returns `true` while background NVIDIA access must wait for the display return.
    ///
    /// `power_state` is the passive `CM_POWER_DATA` state already read by the caller.
    /// `read_panel_gpu` is a passive Windows read of the verified internal panel's
    /// adapter name; it runs only while the grace window is pending and the adapter is
    /// not asleep.
    pub fn should_defer(
        &self,
        power_state: Option<i32>,
        read_panel_gpu: impl FnOnce() -> Option<String>,
    ) -> bool {
        if self.transition_in_progress() {
            return true;
        }
        let start = self.grace_started_ns.load(Ordering::Acquire);
        if start == 0 {
            return false;
        }
        let elapsed = self.clock.monotonic_nanos().saturating_sub(start);
        if self.context().ends_deferral() || elapsed >= self.ceiling_ns {
            return self.finish_return_check(start);
        }
        if is_passively_asleep(power_state) {
            return self.finish_return_check(start);
        }
        if read_panel_gpu().is_some_and(|gpu| is_non_nvidia_adapter(&gpu)) {
            return self.finish_return_check(start);
        }
        true
    }

    /// Clears only the grace window that was evaluated; a newer transition keeps deferring.
    fn finish_return_check(&self, start: u64) -> bool {
        let _ =
            self.grace_started_ns
                .compare_exchange(start, 0, Ordering::AcqRel, Ordering::Acquire);
        self.is_engaged()
    }
}

/// Completes a protected transition on drop.
#[derive(Debug)]
#[must_use = "dropping the token immediately ends the protected transition"]
pub struct DisplayReturnTransition {
    guard: Option<Arc<DisplayReturnGuard>>,
}

impl DisplayReturnTransition {
    pub fn complete(mut self) {
        if let Some(guard) = self.guard.take() {
            guard.complete_transition();
        }
    }
}

impl Drop for DisplayReturnTransition {
    fn drop(&mut self) {
        if let Some(guard) = self.guard.take() {
            guard.complete_transition();
        }
    }
}

/// Cached GPU routing used to decide whether a transition needs display-return protection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayReturnRouting {
    pub bios_discrete_active: bool,
    /// iGPU Only (NVIDIA display adapter disabled).
    pub igpu_only_active: bool,
    /// DDS confirmed unsupported (`GpuModeCapabilities::is_dds_supported == Some(false)`).
    pub dds_unsupported: bool,
    /// Last confirmed DDS selection is Automatic (`ActiveGpuMuxMode == 1`).
    pub dds_automatic: bool,
    /// Last confirmed DDS selection is forced NVIDIA GPU Only (`ActiveGpuMuxMode == 2`).
    pub nvidia_gpu_only: bool,
}

/// `MayNeedAutomaticDisplayReturn`: passive check using cached routing and the
/// Windows internal-panel adapter. Never touches NVIDIA.
pub fn may_need_automatic_display_return(
    routing: DisplayReturnRouting,
    require_nvidia_panel: bool,
    read_panel_gpu: impl FnOnce() -> Option<String>,
) -> bool {
    if routing.bios_discrete_active || routing.igpu_only_active || routing.dds_unsupported {
        return false;
    }
    if !require_nvidia_panel && routing.dds_automatic {
        return true;
    }
    read_panel_gpu().is_some_and(|gpu| is_nvidia_adapter(&gpu))
}

/// `NeedsManualDisplayReturnProtectionAsync` (#154/#159).
///
/// Protects a manual performance-mode change when the internal panel is on NVIDIA.
/// Only a confirmed live forced-dGPU selection on an already-awake adapter skips the
/// guard; a missing or changed DDS status keeps it.
///
/// `read_live_dds_if_awake` runs only when the cached selection is forced dGPU and the
/// adapter passively reports D0. It must enter the GPU display-policy gate, recheck the
/// passive D0 state under it, and return `None` without opening NvCpl otherwise.
pub fn manual_mode_needs_display_return_protection(
    routing: DisplayReturnRouting,
    read_panel_gpu: impl FnOnce() -> Option<String>,
    read_power_state: impl FnOnce() -> Option<i32>,
    read_live_dds_if_awake: impl FnOnce() -> Option<DdsStatus>,
) -> bool {
    if !may_need_automatic_display_return(routing, true, read_panel_gpu) {
        return false;
    }
    // NVIDIA Control Panel can switch from forced dGPU to Auto with no panel route change.
    if !routing.nvidia_gpu_only || read_power_state() != Some(POWER_DEVICE_D0) {
        return true;
    }
    !read_live_dds_if_awake().is_some_and(|status| status.matches(DdsDisplayMode::NvidiaGpuOnly))
}

const fn is_passively_asleep(power_state: Option<i32>) -> bool {
    matches!(power_state, Some(s) if s >= POWER_DEVICE_D1 && s <= POWER_DEVICE_D3)
}

fn is_nvidia_adapter(gpu: &str) -> bool {
    preysense_defs::contains_ignore_ascii_case(gpu, "NVIDIA")
}

fn is_non_nvidia_adapter(gpu: &str) -> bool {
    !gpu.trim().is_empty() && !is_nvidia_adapter(gpu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::FakeClock;
    use preysense_gpu::dds::DdsActiveMux;
    use preysense_gpu::power_gate::POWER_DEVICE_D2;
    use std::cell::Cell;

    const NVIDIA: &str = "NVIDIA GeForce RTX 5090 Laptop GPU";
    const INTEL: &str = "Intel(R) Graphics";

    fn guard() -> (Arc<FakeClock>, Arc<DisplayReturnGuard>) {
        let clock = Arc::new(FakeClock::new(1_000_000_000, 0));
        let guard = Arc::new(DisplayReturnGuard::new(clock.clone()));
        (clock, guard)
    }

    fn panel(name: &'static str) -> impl FnOnce() -> Option<String> {
        move || Some(name.to_string())
    }

    #[test]
    fn idle_guard_never_defers_or_reads_the_panel() {
        let (_, guard) = guard();
        assert!(!guard.is_engaged());
        assert!(!guard.should_defer(Some(POWER_DEVICE_D0), || {
            panic!("panel read while idle")
        }));
    }

    #[test]
    fn transition_defers_without_reading_the_panel() {
        let (_, guard) = guard();
        let token = guard.begin();
        assert!(guard.should_defer(Some(POWER_DEVICE_D3), || panic!("panel read")));
        guard.set_context(DisplayReturnContext {
            bios_discrete_active: true,
            ..Default::default()
        });
        assert!(guard.should_defer(None, || None));
        token.complete();
        assert!(!guard.transition_in_progress());
    }

    #[test]
    fn grace_holds_while_panel_stays_on_awake_nvidia() {
        let (clock, guard) = guard();
        guard.begin().complete();
        clock.advance_ms(5_000);
        assert!(guard.should_defer(Some(POWER_DEVICE_D0), panel(NVIDIA)));
        assert!(guard.should_defer(Some(POWER_DEVICE_D0), || None));
        assert!(guard.should_defer(None, || Some("   ".into())));
        assert_eq!(guard.remaining_grace(), Some(Duration::from_secs(10)));
    }

    #[test]
    fn verified_internal_panel_return_releases_early() {
        let (clock, guard) = guard();
        guard.begin().complete();
        clock.advance_ms(1_200);
        assert!(!guard.should_defer(Some(POWER_DEVICE_D0), panel(INTEL)));
        assert!(!guard.is_engaged());
        assert!(!guard.should_defer(Some(POWER_DEVICE_D0), panel(NVIDIA)));
    }

    #[test]
    fn passive_sleep_releases_without_reading_the_panel() {
        for state in [POWER_DEVICE_D1, POWER_DEVICE_D2, POWER_DEVICE_D3] {
            let (_, guard) = guard();
            guard.begin().complete();
            assert!(!guard.should_defer(Some(state), || panic!("panel read")));
        }
    }

    #[test]
    fn unknown_power_state_still_checks_the_panel() {
        let (_, guard) = guard();
        guard.begin().complete();
        let read = Cell::new(false);
        assert!(guard.should_defer(None, || {
            read.set(true);
            Some(NVIDIA.into())
        }));
        assert!(read.get());
    }

    #[test]
    fn safety_ceiling_releases_without_reading_the_panel() {
        let (clock, guard) = guard();
        guard.begin().complete();
        clock.advance_ms(15_000);
        assert_eq!(guard.remaining_grace(), Some(Duration::ZERO));
        assert!(!guard.should_defer(Some(POWER_DEVICE_D0), || panic!("panel read")));
        assert_eq!(guard.remaining_grace(), None);
    }

    #[test]
    fn app_context_ends_the_grace_window() {
        for context in [
            DisplayReturnContext {
                bios_discrete_active: true,
                ..Default::default()
            },
            DisplayReturnContext {
                nvidia_display_disabled: true,
                ..Default::default()
            },
            DisplayReturnContext {
                game_session_engaged: true,
                ..Default::default()
            },
        ] {
            let (_, guard) = guard();
            guard.begin().complete();
            guard.set_context(context);
            assert_eq!(guard.context(), context);
            assert!(!guard.is_engaged());
            assert_eq!(guard.remaining_grace(), None);
            assert!(!guard.should_defer(Some(POWER_DEVICE_D0), || panic!("panel read")));
        }
    }

    #[test]
    fn dropped_token_starts_grace_and_overlapping_transitions_keep_deferring() {
        let (clock, guard) = guard();
        let first = guard.begin();
        let second = guard.begin();
        drop(first);
        assert!(guard.should_defer(Some(POWER_DEVICE_D0), panel(INTEL)));
        clock.advance_ms(100);
        second.complete();
        assert!(!guard.transition_in_progress());
        assert!(!guard.should_defer(Some(POWER_DEVICE_D0), panel(INTEL)));
    }

    #[test]
    fn newer_transition_survives_a_stale_finish() {
        let (clock, guard) = guard();
        guard.begin().complete();
        clock.advance_ms(15_000);
        let token = guard.begin();
        assert!(guard.should_defer(Some(POWER_DEVICE_D0), || None));
        token.complete();
        assert!(guard.should_defer(Some(POWER_DEVICE_D0), panel(NVIDIA)));
    }

    #[test]
    fn release_clears_grace_but_not_a_running_transition() {
        let (_, guard) = guard();
        guard.begin().complete();
        guard.release();
        assert!(!guard.is_engaged());
        let token = guard.begin();
        guard.release();
        assert!(guard.should_defer(None, || None));
        drop(token);
    }

    fn dds(automatic: bool, mux: DdsActiveMux) -> DdsStatus {
        DdsStatus {
            is_supported: true,
            is_automatic: automatic,
            active_mux: mux,
            kmd_response: 0,
            sr_type: 0,
        }
    }

    fn nvidia_only() -> DisplayReturnRouting {
        DisplayReturnRouting {
            nvidia_gpu_only: true,
            ..Default::default()
        }
    }

    #[test]
    fn automatic_return_requires_an_eligible_route() {
        let auto = DisplayReturnRouting {
            dds_automatic: true,
            ..Default::default()
        };
        assert!(may_need_automatic_display_return(auto, false, || panic!(
            "panel read"
        )));
        assert!(may_need_automatic_display_return(auto, true, panel(NVIDIA)));
        assert!(!may_need_automatic_display_return(auto, true, panel(INTEL)));
        assert!(!may_need_automatic_display_return(auto, true, || None));
        for blocked in [
            DisplayReturnRouting {
                bios_discrete_active: true,
                dds_automatic: true,
                ..Default::default()
            },
            DisplayReturnRouting {
                igpu_only_active: true,
                dds_automatic: true,
                ..Default::default()
            },
            DisplayReturnRouting {
                dds_unsupported: true,
                dds_automatic: true,
                ..Default::default()
            },
        ] {
            assert!(!may_need_automatic_display_return(
                blocked,
                false,
                || panic!("panel read")
            ));
        }
    }

    #[test]
    fn manual_mode_skips_guard_when_panel_is_not_on_nvidia() {
        assert!(!manual_mode_needs_display_return_protection(
            DisplayReturnRouting {
                dds_automatic: true,
                ..Default::default()
            },
            panel(INTEL),
            || panic!("power read"),
            || panic!("dds read"),
        ));
    }

    #[test]
    fn manual_mode_guards_automatic_nvidia_panel_without_any_nvidia_probe() {
        assert!(manual_mode_needs_display_return_protection(
            DisplayReturnRouting {
                dds_automatic: true,
                ..Default::default()
            },
            panel(NVIDIA),
            || panic!("power read"),
            || panic!("dds read"),
        ));
    }

    #[test]
    fn manual_mode_guards_sleeping_forced_dgpu_without_live_dds() {
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D3),
            || panic!("dds read on sleeping adapter"),
        ));
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || None,
            || panic!("dds read on unknown adapter"),
        ));
    }

    #[test]
    fn manual_mode_skips_guard_only_for_confirmed_live_forced_dgpu() {
        assert!(!manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D0),
            || Some(dds(false, DdsActiveMux::Dgpu)),
        ));
        // External change to Auto that leaves the panel route intact (#159).
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D0),
            || Some(dds(true, DdsActiveMux::Dgpu)),
        ));
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D0),
            || None,
        ));
        let mut pending = dds(false, DdsActiveMux::Dgpu);
        pending.kmd_response = 1;
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D0),
            || Some(pending),
        ));
    }

    #[test]
    fn manual_mode_guards_when_adapter_sleeps_before_the_live_read() {
        // The gated reader rechecks D0 and declines to open NvCpl.
        assert!(manual_mode_needs_display_return_protection(
            nvidia_only(),
            panel(NVIDIA),
            || Some(POWER_DEVICE_D0),
            || None,
        ));
    }
}
