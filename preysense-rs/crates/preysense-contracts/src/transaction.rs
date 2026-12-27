//! Centralized hardware transaction contracts (plan -> validate -> capture ->
//! apply in qualified order -> verify readback -> commit or recover safely).

use serde::{Deserialize, Serialize};

use crate::protocol::{RequestId, StateGeneration};

/// Reversibility/recovery classification respecting firmware reality
/// (never pretending irreversible operations are atomic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StepRecoveryKind {
    /// Can be restored deterministically from captured prior value.
    RestoreCapturedValue,
    /// Must invoke a firmware-specific factory restoration sequence.
    RestoreFactoryState,
    /// Irreversible or reboot-scoped (e.g., MUX switch); cannot auto-rollback.
    NonReversible,
}

/// Single ordered step within a hardware transaction plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareTransactionStep {
    pub step_id: String,
    pub subsystem: String,
    pub description: String,
    pub recovery: StepRecoveryKind,
    pub skip_if_already_applied: bool,
}

/// Validated execution plan produced before any hardware write occurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareTransactionPlan {
    pub request_id: RequestId,
    pub generation: StateGeneration,
    pub steps: Vec<HardwareTransactionStep>,
}

/// Per-step execution audit entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransactionStepOutcome {
    SkippedNoOp,
    AppliedAndVerified { detail: Option<String> },
    Failed { error: String, rolled_back: bool },
}

/// Completed transaction audit record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareTransactionReport {
    pub request_id: RequestId,
    pub generation: StateGeneration,
    pub step_outcomes: Vec<(String, TransactionStepOutcome)>,
    pub recovery_attempted: bool,
    pub recovery_succeeded: bool,
}
