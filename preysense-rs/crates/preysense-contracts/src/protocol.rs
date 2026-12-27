use serde::{Deserialize, Serialize};

use crate::capability::RuntimeCapabilityDescriptor;
use crate::domain::{FanControlMode, GpuModeTile, GpuMuxMode, PowerMode, PowerSourceKind};
use crate::telemetry::{TelemetryDemand, TelemetrySnapshot};

/// Monotonic command identifier used for request/response correlation and deduplication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);

/// Monotonic state generation counter used to reject/supersede stale commands.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct StateGeneration(pub u64);

/// Distinct outcome classification for every hardware command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandOutcome {
    /// Hardware accepted the command and verified readback matched.
    Applied,
    /// Target state was already applied; write was intentionally skipped.
    NoOp,
    /// Permanently unsupported or unqualified on this hardware/firmware.
    Unsupported,
    /// Supported hardware is temporarily inaccessible (e.g., D3 sleep, battery, busy).
    TemporarilyUnavailable,
    /// Command was rejected (stale generation, invalid bounds, policy/precondition failed).
    Rejected,
    /// Hardware write or verification failed.
    Failed,
    /// Multi-step write partially succeeded; rollback may be required or reported.
    PartialFailure,
}

/// Typed result envelope returned by the authoritative coordinator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult<T = ()> {
    pub request_id: RequestId,
    pub outcome: CommandOutcome,
    pub state_generation: StateGeneration,
    /// Verified readback value when hardware readback succeeded.
    pub verified_readback: Option<T>,
    pub detail: Option<String>,
}

impl<T> CommandResult<T> {
    pub fn applied(
        request_id: RequestId,
        generation: StateGeneration,
        readback: Option<T>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::Applied,
            state_generation: generation,
            verified_readback: readback,
            detail: None,
        }
    }

    pub fn no_op(request_id: RequestId, generation: StateGeneration, readback: Option<T>) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::NoOp,
            state_generation: generation,
            verified_readback: readback,
            detail: None,
        }
    }

    pub fn unsupported(
        request_id: RequestId,
        generation: StateGeneration,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::Unsupported,
            state_generation: generation,
            verified_readback: None,
            detail: Some(detail.into()),
        }
    }

    pub fn temp_unavailable(
        request_id: RequestId,
        generation: StateGeneration,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::TemporarilyUnavailable,
            state_generation: generation,
            verified_readback: None,
            detail: Some(detail.into()),
        }
    }

    pub fn rejected(
        request_id: RequestId,
        generation: StateGeneration,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::Rejected,
            state_generation: generation,
            verified_readback: None,
            detail: Some(detail.into()),
        }
    }

    pub fn failed(
        request_id: RequestId,
        generation: StateGeneration,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::Failed,
            state_generation: generation,
            verified_readback: None,
            detail: Some(detail.into()),
        }
    }

    pub fn partial_failure(
        request_id: RequestId,
        generation: StateGeneration,
        readback: Option<T>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            outcome: CommandOutcome::PartialFailure,
            state_generation: generation,
            verified_readback: readback,
            detail: Some(detail.into()),
        }
    }
}

/// Runtime setting state separating requested, pending, and confirmed hardware values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingState<T> {
    pub requested: Option<T>,
    pub pending: Option<T>,
    pub confirmed: Option<T>,
    pub generation: StateGeneration,
}

impl<T> Default for SettingState<T> {
    fn default() -> Self {
        Self {
            requested: None,
            pending: None,
            confirmed: None,
            generation: StateGeneration(0),
        }
    }
}

impl<T: Copy> SettingState<T> {
    pub fn mark_requested(&mut self, value: T, generation: StateGeneration) {
        self.requested = Some(value);
        self.pending = Some(value);
        self.generation = generation;
    }

    pub fn confirm(&mut self, value: T, generation: StateGeneration) {
        self.pending = None;
        self.confirmed = Some(value);
        self.generation = generation;
    }

    pub fn clear_pending_with_actual(&mut self, actual: Option<T>, generation: StateGeneration) {
        self.pending = None;
        if let Some(a) = actual {
            self.confirmed = Some(a);
        }
        self.generation = generation;
    }
}

/// High-level fan intent sent to the coordinator (never raw EC bytes from UI).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanCommand {
    SetMode(FanControlMode),
    SetBoostPercent { cpu: u8, gpu: u8 },
    SetCoolBoost(bool),
    RestoreFactory,
}

/// High-level intent commands accepted by the authoritative coordinator.
/// No raw EC, MSR, IOCTL, or physical memory writes are exposed here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareCommand {
    SetPowerMode(PowerMode),
    CyclePowerMode,
    Fan(FanCommand),
    SetGpuModeTile(GpuModeTile),
    SetGpuMux(GpuMuxMode),
    SetGpuPowerCapWatts(Option<u32>),
    SetCpuPowerLimits {
        pl1_watts: Option<u32>,
        pl2_watts: Option<u32>,
        tau_seconds: Option<u32>,
    },
    SetCpuThermalLimit {
        enabled: bool,
        target_celsius: Option<u8>,
    },
    SetAdapterPowerLimitWatts(Option<u32>),
    SetBatteryCalibration(bool),
    SetLcdOverdrive(bool),
    SetDisplayRefreshHz {
        display_id: String,
        refresh_hz: u32,
    },
    UpdateTelemetryDemand(TelemetryDemand),
    ShutdownAndRestore,
}

/// Envelope pairing every command with its correlation ID and optional optimistic generation check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub request_id: RequestId,
    /// When set, the coordinator rejects this command if current generation differs.
    pub expected_generation: Option<StateGeneration>,
    /// Optional superseding key: newer commands with the same key replace older queued ones.
    pub supersede_key: Option<String>,
    pub command: HardwareCommand,
}

/// Events emitted by the coordinator toward UI/tray/overlay subscribers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HardwareEvent {
    CommandFinished(CommandResult<serde_json::Value>),
    PowerModeChanged {
        mode: PowerMode,
        generation: StateGeneration,
    },
    PowerSourceChanged {
        source: PowerSourceKind,
    },
    CapabilityUpdated {
        name: String,
        descriptor: RuntimeCapabilityDescriptor,
    },
    TelemetryUpdated(Box<TelemetrySnapshot>),
    ShutdownComplete,
}
