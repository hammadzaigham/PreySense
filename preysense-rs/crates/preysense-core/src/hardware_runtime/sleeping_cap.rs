//! A successful sleeping SET is a dispatch receipt. Keep the previous owner
//! until Bank 5 can be verified after a natural D0 transition.
use super::*;
use preysense_gpu::power_gate::{POWER_DEVICE_D1, POWER_DEVICE_D3};

#[derive(Debug, Clone)]
pub(super) struct StagedCap {
    state: GpuPowerCapState,
    clear: bool,
}

impl ProductionHardwareBackend {
    pub fn gpu_cap_verification_pending(&self) -> bool {
        self.baselines.pending_gpu_cap.is_some()
    }

    pub fn invalidate_gpu_cap_qualification(&mut self) {
        if let Some(cap) = &self.subsystems.gpu_power_cap {
            cap.invalidate_qualification();
        }
        self.baselines.cached_gpu_cap_state = None;
        self.baselines.cached_gpu_cap_range_watts = None;
        self.baselines.cached_gpu_cap_error = None;
        // Retain the receipt for an identity-checked D0 read. It cannot authorize
        // another sleeping write on its own.
    }

    pub(super) fn stage_sleeping_cap(
        &mut self,
        id: RequestId,
        generation: StateGeneration,
        target: Option<i32>,
        power: Option<i32>,
    ) -> CommandResult<serde_json::Value> {
        let defer = || {
            CommandResult::temp_unavailable(
                id,
                generation,
                "Waiting for a natural NVIDIA D0 transition.",
            )
        };
        if !self.config.allow_sleep_safe_gpu_cap_in_d3
            || !matches!(power, Some(POWER_DEVICE_D1..=POWER_DEVICE_D3))
        {
            return defer();
        }
        let pending = self.baselines.pending_gpu_cap.as_ref();
        if pending.is_some_and(|p| match target {
            Some(w) => !p.clear && p.state.cap_milliwatts == w.checked_mul(1000),
            None => p.clear,
        }) {
            return CommandResult::no_op(id, generation, None);
        }
        let Some(cap) = self.subsystems.gpu_power_cap.as_ref() else {
            return defer();
        };
        let Some(ctx) = cap.qualified_context() else {
            return defer();
        };
        if ctx.original_bank5_override_mw != 0
            || self
                .subsystems
                .power_gate
                .provider()
                .read_nvidia_display_disabled()
                != Some(false)
        {
            return defer();
        }
        let owned = self.baselines.owned_gpu_cap.as_ref();
        let Some(last) = self.baselines.cached_gpu_cap_state.as_ref() else {
            return defer();
        };
        if last.adapter_id != ctx.identity
            || owned.is_some_and(|o| o.adapter_id != ctx.identity)
            || pending.is_some_and(|p| p.state.adapter_id != ctx.identity)
            || (last.cap_milliwatts.is_some()
                && !owned.is_some_and(|o| o.cap_milliwatts == last.cap_milliwatts)
                && !pending.is_some_and(|p| p.state.cap_milliwatts == last.cap_milliwatts))
        {
            return defer();
        }
        let staged = if let Some(watts) = target {
            if pending.is_none()
                && owned.is_some_and(|o| o.cap_milliwatts == watts.checked_mul(1000))
            {
                return CommandResult::no_op(id, generation, None);
            }
            if f64::from(watts) < ctx.minimum_watts || f64::from(watts) > ctx.maximum_watts {
                return CommandResult::rejected(
                    id,
                    generation,
                    "GPU limit outside the qualified range.",
                );
            }
            let (Some(state), _, _) = cap.try_apply_sleep_safe(watts) else {
                return defer();
            };
            StagedCap {
                state,
                clear: false,
            }
        } else {
            let Some(state) = pending.map(|p| &p.state).or(owned) else {
                return CommandResult::no_op(id, generation, None);
            };
            if !cap.try_release_sleep_safe(state).0 {
                return defer();
            }
            StagedCap {
                state: state.clone(),
                clear: true,
            }
        };
        self.baselines.pending_gpu_cap = Some(staged);
        CommandResult::applied(id, generation, None)
    }

    /// A mismatch may be another application's cap. Only retain the last confirmed
    /// owner if the same adapter still reports that exact value.
    pub(super) fn verify_staged_cap(&mut self) -> Result<(), String> {
        let Some(staged) = self.baselines.pending_gpu_cap.as_ref() else {
            return Ok(());
        };
        let cap = self
            .subsystems
            .gpu_power_cap
            .as_ref()
            .ok_or("GPU power controller unavailable.")?;
        let mut observed = cap.read()?;
        if staged.state.adapter_id != observed.adapter_id {
            self.invalidate_gpu_cap_qualification();
            self.baselines.pending_gpu_cap = None;
            self.baselines.owned_gpu_cap = None;
            return Err("NVIDIA adapter changed before cap verification.".into());
        }
        let confirmed = !staged.clear && observed.cap_milliwatts == staged.state.cap_milliwatts;
        let previous = self.baselines.owned_gpu_cap.as_ref().is_some_and(|o| {
            o.adapter_id == observed.adapter_id && o.cap_milliwatts == observed.cap_milliwatts
        });
        observed.managed_cap = confirmed || previous;
        self.baselines.owned_gpu_cap = observed.managed_cap.then(|| observed.clone());
        self.baselines.cached_gpu_cap_range_watts =
            Some((observed.minimum_watts, observed.maximum_watts));
        self.baselines.cached_gpu_cap_state = Some(observed);
        self.baselines.pending_gpu_cap = None;
        Ok(())
    }
}
