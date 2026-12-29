//! Formal subsystem lifecycle states for lazy initialization and deterministic cleanup.

use serde::{Deserialize, Serialize};

/// Every subsystem (dashboard renderer, games artwork, lighting editor, audio analysis,
/// screen capture, ETW FPS monitor, controller polling, diagnostics) tracks its lifecycle
/// explicitly so stopped/suspended features retain zero threads, timers, hooks, or GPU handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SubsystemLifecycleState {
    #[default]
    Uninitialized,
    Starting,
    Active,
    Suspended,
    Stopped,
}

impl SubsystemLifecycleState {
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Uninitialized, Self::Starting)
                | (Self::Starting, Self::Active | Self::Stopped)
                | (Self::Active, Self::Suspended | Self::Stopped)
                | (
                    Self::Suspended,
                    Self::Starting | Self::Active | Self::Stopped
                )
                | (Self::Stopped, Self::Starting)
        )
    }

    pub const fn is_holding_resources(self) -> bool {
        matches!(self, Self::Starting | Self::Active | Self::Suspended)
    }
}

/// Canonical startup tier governing when a subsystem may allocate resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StartupTier {
    /// Configuration, tray host, essential system event handlers.
    Immediate,
    /// Required hardware policies when first needed.
    AsRequired,
    /// UI renderers, artwork, audio, screen capture, ETW, controller, diagnostics.
    OnDemand,
}

/// Contract implemented by managed subsystems under the central coordinator/host.
pub trait ManagedSubsystem: Send {
    fn id(&self) -> &'static str;
    fn startup_tier(&self) -> StartupTier;
    fn state(&self) -> SubsystemLifecycleState;
    fn start(&mut self) -> Result<(), String>;
    fn suspend(&mut self) -> Result<(), String>;
    fn stop(&mut self) -> Result<(), String>;
}
