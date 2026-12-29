use serde::{Deserialize, Serialize};

/// Unified runtime capability availability state across PreySense.
/// Keeps static hardware support and firmware write qualification separate from
/// current runtime accessibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum RuntimeCapabilityState {
    /// Hardware/interface is absent or permanently unsupported/unqualified.
    #[default]
    Unavailable = 0,
    /// Hardware/interface is supported, but cannot be accessed right now
    /// (e.g., dGPU asleep in D3, driver not ready, AC/inlet unmet, or detecting).
    TemporarilyInaccessible = 1,
    /// Hardware/interface is supported and currently accessible/actionable.
    Available = 2,
}

/// Separates (a) static hardware/interface support, (b) current runtime availability,
/// and (c) static firmware write qualification/evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCapabilityDescriptor {
    pub state: RuntimeCapabilityState,
    pub is_supported_hardware: bool,
    pub is_write_qualified: bool,
    pub reason: Option<String>,
    pub is_detecting: bool,
}

impl Default for RuntimeCapabilityDescriptor {
    fn default() -> Self {
        Self::unavailable(false, false, Some("Capability discovery pending.".into()))
    }
}

impl RuntimeCapabilityDescriptor {
    pub fn available(is_write_qualified: bool, reason: Option<String>) -> Self {
        Self {
            state: RuntimeCapabilityState::Available,
            is_supported_hardware: true,
            is_write_qualified,
            reason,
            is_detecting: false,
        }
    }

    pub fn temporarily_inaccessible(
        is_supported_hardware: bool,
        is_write_qualified: bool,
        reason: Option<String>,
        is_detecting: bool,
    ) -> Self {
        Self {
            state: RuntimeCapabilityState::TemporarilyInaccessible,
            is_supported_hardware,
            is_write_qualified,
            reason,
            is_detecting,
        }
    }

    pub fn unavailable(
        is_supported_hardware: bool,
        is_write_qualified: bool,
        reason: Option<String>,
    ) -> Self {
        Self {
            state: RuntimeCapabilityState::Unavailable,
            is_supported_hardware,
            is_write_qualified,
            reason,
            is_detecting: false,
        }
    }

    pub fn is_available(&self) -> bool {
        self.state == RuntimeCapabilityState::Available
    }

    pub fn is_temporarily_inaccessible(&self) -> bool {
        self.state == RuntimeCapabilityState::TemporarilyInaccessible
    }

    pub fn is_unavailable(&self) -> bool {
        self.state == RuntimeCapabilityState::Unavailable
    }

    pub fn is_permanently_unsupported(&self) -> bool {
        !self.is_supported_hardware
            && self.state == RuntimeCapabilityState::Unavailable
            && !self.is_detecting
    }

    /// True when hardware is known/supported but runtime access failed transiently.
    pub fn can_retry_probe(&self) -> bool {
        self.is_supported_hardware && self.state == RuntimeCapabilityState::TemporarilyInaccessible
    }

    /// True only when hardware is supported, currently available, and write-qualified.
    pub fn can_write(&self) -> bool {
        self.state == RuntimeCapabilityState::Available
            && self.is_supported_hardware
            && self.is_write_qualified
    }
}
