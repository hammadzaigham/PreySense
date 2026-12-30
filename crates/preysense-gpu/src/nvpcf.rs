//! NVIDIA PCF V2 Bank 0/3/5/6/7/8 packet codecs, nominal ceiling inference,
//! sleep-safe D3 writes/clears, `GpuPowerCap` (1 W precision), and baseline types.
//!
//! Ported from `PreySense.GpuPower/Runtime/RuntimeControl.cs` (`RuntimePcfPacket`),
//! and `PreySense.Core/Gpu/GpuPowerCap.cs`.

use std::sync::{Arc, Mutex};

use preysense_contracts::clock::Clock;
use preysense_platform::try_lock_unpoisoned;

use crate::raw_rm::{
    NativeGpuPowerLimits, PowerLimitField, RuntimeCoordinator, RuntimeObservation, RuntimePath,
    RuntimeRecovery, RuntimeState, RuntimeTransport, SleepSafePcfContext, TelemetryConfidence,
};

/// PCF V2 packet size in bytes.
pub const V2_BYTES: usize = 5696;
/// PCF V2 header size in bytes.
pub const V2_HEADER_BYTES: usize = 64;
/// PCF V2 record size in bytes.
pub const V2_RECORD_BYTES: usize = 176;
/// PCF V2 struct version (`0x00021640`).
pub const V2_VERSION: u32 = 0x0002_1640;
/// Bank 0 composite summary selector.
pub const V2_BANK0_TYPE: u8 = 0;
/// Bank 3 signed offset summary selector.
pub const V2_BANK3_TYPE: u8 = 3;
/// Bank 5 runtime override selector (Type 4).
pub const V2_BANK5_TYPE: u8 = 4;
/// Bank 6 runtime override selector (Type 5).
pub const V2_BANK6_TYPE: u8 = 5;
/// Bank 7 runtime override selector (Type 6).
pub const V2_BANK7_TYPE: u8 = 6;
/// Unoverridden Bank 0 baseline selector (Type 8).
pub const V2_UNOVERRIDDEN_BANK0_TYPE: u8 = 8;
/// Relative offset inside record (`0x80`, absolute `0xC0`) holding the runtime override in mW.
pub const V2_RUNTIME_OVERRIDE_REL_OFFSET: usize = 0x80;
/// Sentinel value clearing a Bank 5 runtime override.
pub const CLEAR_OVERRIDE_SENTINEL: u32 = u32::MAX;

/// Summary decoded from PCF V2 Bank 0 (or unoverridden selector 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcfBank0Summary {
    pub total_mw: u32,
    pub default_mw: u32,
    pub min_mw: u32,
    pub target_mw: u32,
    pub runtime_override_mw: u32,
}

/// Signed power-offset summary decoded from PCF V2 Bank 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcfBank3Summary {
    pub signed_tgpa_mw: i32,
    pub signed_tppa_mw: i32,
    pub signed_maga_mw: i32,
    pub signed_miga_mw: i32,
}

/// Readout across PCF V2 Banks 0, 3, 5, 6, 7, and unoverridden Bank 0 (selector 8).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PcfTelemetryReadout {
    pub available: bool,
    pub bank0_status: Option<i32>,
    pub bank5_status: Option<i32>,
    pub bank3_status: Option<i32>,
    pub bank0: Option<PcfBank0Summary>,
    pub bank3: Option<PcfBank3Summary>,
    pub bank5_override_mw: Option<u32>,
    pub details: String,
    pub bank6_override_mw: Option<u32>,
    pub bank7_override_mw: Option<u32>,
    pub unoverridden_bank0: Option<PcfBank0Summary>,
    pub initialization_status: Option<i32>,
}

/// Pure PCF V2 packet builder, parser, validator, and nominal ceiling reconciler.
#[derive(Debug, Default)]
pub struct RuntimePcfPacket;

impl RuntimePcfPacket {
    pub fn build_v2_get_request(selector: u8) -> Vec<u8> {
        let mut bytes = vec![0u8; V2_BYTES];
        bytes[0..4].copy_from_slice(&1u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&V2_VERSION.to_le_bytes());
        bytes[V2_HEADER_BYTES] = 1;
        bytes[V2_HEADER_BYTES + 0x22] = selector; // rec[0x22]; byte 106 stays 0.
        bytes
    }

    pub fn read_bank5_runtime_override_mw(packet: &[u8]) -> Option<u32> {
        Self::read_bank_runtime_override_mw(packet, V2_BANK5_TYPE)
    }

    pub fn read_bank6_runtime_override_mw(packet: &[u8]) -> Option<u32> {
        Self::read_bank_runtime_override_mw(packet, V2_BANK6_TYPE)
    }

    pub fn read_bank7_runtime_override_mw(packet: &[u8]) -> Option<u32> {
        Self::read_bank_runtime_override_mw(packet, V2_BANK7_TYPE)
    }

    fn read_bank_runtime_override_mw(packet: &[u8], expected_selector: u8) -> Option<u32> {
        if packet.len() < V2_BYTES
            || u32::from_le_bytes(packet[0..4].try_into().ok()?) != 1
            || u32::from_le_bytes(packet[4..8].try_into().ok()?) != V2_VERSION
            || packet[V2_HEADER_BYTES] != 1
            || packet[V2_HEADER_BYTES + 0x22] != expected_selector
        {
            return None;
        }
        let off = V2_HEADER_BYTES + V2_RUNTIME_OVERRIDE_REL_OFFSET;
        Some(u32::from_le_bytes(packet[off..off + 4].try_into().ok()?))
    }

    pub fn read_bank0_summary(packet: &[u8]) -> Option<PcfBank0Summary> {
        Self::read_bank0_summary_core(packet, false)
    }

    pub fn read_unoverridden_bank0_summary(packet: &[u8]) -> Option<PcfBank0Summary> {
        Self::read_bank0_summary_core(packet, true)
    }

    fn read_bank0_summary_core(packet: &[u8], allow_unoverridden: bool) -> Option<PcfBank0Summary> {
        if packet.len() < V2_BYTES
            || u32::from_le_bytes(packet[0..4].try_into().ok()?) != 1
            || u32::from_le_bytes(packet[4..8].try_into().ok()?) != V2_VERSION
            || packet[V2_HEADER_BYTES] != 1
        {
            return None;
        }
        let selector = packet[V2_HEADER_BYTES + 0x22];
        let valid_sel = if allow_unoverridden {
            selector == V2_UNOVERRIDDEN_BANK0_TYPE || selector == V2_BANK0_TYPE
        } else {
            selector == V2_BANK0_TYPE
        };
        if !valid_sel {
            return None;
        }
        let rec = &packet[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        Some(PcfBank0Summary {
            total_mw: u32::from_le_bytes(rec[0x08..0x0C].try_into().ok()?),
            default_mw: u32::from_le_bytes(rec[0x0C..0x10].try_into().ok()?),
            min_mw: u32::from_le_bytes(rec[0x10..0x14].try_into().ok()?),
            target_mw: u32::from_le_bytes(rec[0x14..0x18].try_into().ok()?),
            runtime_override_mw: u32::from_le_bytes(
                rec[V2_RUNTIME_OVERRIDE_REL_OFFSET..V2_RUNTIME_OVERRIDE_REL_OFFSET + 4]
                    .try_into()
                    .ok()?,
            ),
        })
    }

    pub fn read_bank3_summary(packet: &[u8]) -> Option<PcfBank3Summary> {
        if packet.len() < V2_BYTES
            || u32::from_le_bytes(packet[0..4].try_into().ok()?) != 1
            || u32::from_le_bytes(packet[4..8].try_into().ok()?) != V2_VERSION
            || packet[V2_HEADER_BYTES] != 1
            || packet[V2_HEADER_BYTES + 0x22] != V2_BANK3_TYPE
        {
            return None;
        }
        let rec = &packet[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        Some(PcfBank3Summary {
            signed_tgpa_mw: i32::from_le_bytes(rec[0x30..0x34].try_into().ok()?),
            signed_tppa_mw: i32::from_le_bytes(rec[0x34..0x38].try_into().ok()?),
            signed_maga_mw: i32::from_le_bytes(rec[0x38..0x3C].try_into().ok()?),
            signed_miga_mw: i32::from_le_bytes(rec[0x3C..0x40].try_into().ok()?),
        })
    }

    pub fn read_controller_summary(
        pcf_get: &[u8],
        expected_type: u8,
    ) -> Result<PcfBank0Summary, String> {
        if pcf_get.len() < V2_BYTES
            || u32::from_le_bytes(pcf_get[0..4].try_into().unwrap()) != 1
            || u32::from_le_bytes(pcf_get[4..8].try_into().unwrap()) != V2_VERSION
            || pcf_get[V2_HEADER_BYTES] != 1
            || pcf_get[V2_HEADER_BYTES + 0x22] != expected_type
        {
            return Err(format!(
                "PCF GET reply did not match selected V2 type {expected_type}."
            ));
        }
        let rec = &pcf_get[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        Ok(PcfBank0Summary {
            total_mw: u32::from_le_bytes(rec[0x08..0x0C].try_into().unwrap()),
            default_mw: u32::from_le_bytes(rec[0x0C..0x10].try_into().unwrap()),
            min_mw: u32::from_le_bytes(rec[0x10..0x14].try_into().unwrap()),
            target_mw: u32::from_le_bytes(rec[0x14..0x18].try_into().unwrap()),
            runtime_override_mw: u32::from_le_bytes(
                rec[V2_RUNTIME_OVERRIDE_REL_OFFSET..V2_RUNTIME_OVERRIDE_REL_OFFSET + 4]
                    .try_into()
                    .unwrap(),
            ),
        })
    }

    /// Reconciles Bank 0 composite limits against NVML constraints/default and Bank 3 signed
    /// offsets using the verified `nvpcf.sys` bounds. Bank 0 Target already includes MAGA.
    pub fn infer_nominal_mode_ceiling(
        nvml_default_mw: Option<u32>,
        nvml_min_mw: Option<u32>,
        nvml_max_mw: Option<u32>,
        bank0: Option<PcfBank0Summary>,
        bank3: Option<PcfBank3Summary>,
        bank0_status: i32,
        bank3_status: i32,
    ) -> PowerLimitField<f64> {
        let source =
            "PCF V2 Bank 0 Target (rec+0x14) reconciled with NVML Default + Bank 3 (TGPA/MAGA)";
        if bank0_status != 0 || bank3_status != 0 {
            return PowerLimitField::unavailable(
                source,
                format!(
                    "PCF V2 GET unavailable (Bank0 status={bank0_status}, Bank3 status={bank3_status})."
                ),
            );
        }
        let (Some(b0), Some(b3)) = (bank0, bank3) else {
            return PowerLimitField::unavailable(
                source,
                "PCF Bank 0 or Bank 3 telemetry is unavailable.",
            );
        };
        let Some(default_mw) = nvml_default_mw.filter(|&v| v > 0) else {
            return PowerLimitField {
                value: None,
                source: source.to_string(),
                confidence: TelemetryConfidence::Unverified,
                details: "NVML default power limit is unavailable to cross-check PCF offsets."
                    .to_string(),
            };
        };
        if b3.signed_maga_mw < 0 {
            return PowerLimitField {
                value: None,
                source: source.to_string(),
                confidence: TelemetryConfidence::Unverified,
                details: format!(
                    "Negative PCF Bank 3 MAGA offset ({} mW) cannot form a verified ceiling.",
                    b3.signed_maga_mw
                ),
            };
        }

        let round500 = |mw: i64| -> i64 { if mw <= 0 { 0 } else { ((mw + 250) / 500) * 500 } };
        let lower = nvml_min_mw.unwrap_or(0) as i64;
        let upper = nvml_max_mw.unwrap_or(10_000_000) as i64;
        let tgpa = (b3.signed_tgpa_mw as i64).clamp(0, 10_000_000);
        let maga = (b3.signed_maga_mw as i64).clamp(5_000, 25_000);
        let miga = (b3.signed_miga_mw as i64).clamp(-10_000_000, 0);
        let tppa = (b3.signed_tppa_mw as i64).clamp(5_000, 10_000_000);

        let expected_default = round500(default_mw as i64 + tgpa).clamp(lower, upper);
        let expected_min = round500((expected_default + miga).max(0)).clamp(lower, upper);
        let expected_total = expected_default.max(round500(expected_default + tppa));
        let expected_target =
            round500(expected_default + maga).clamp(expected_min, expected_total.min(upper));

        let bounds_valid =
            b0.target_mw > 0 && (b0.target_mw as i64) >= lower && (b0.target_mw as i64) <= upper;
        if b0.default_mw as i64 != expected_default
            || b0.target_mw as i64 != expected_target
            || !bounds_valid
        {
            return PowerLimitField {
                value: None,
                source: source.to_string(),
                confidence: TelemetryConfidence::Unverified,
                details: format!(
                    "PCF Bank 0/3 telemetry failed NVML cross-check (Default {} vs {expected_default}, Target {} vs {expected_target}).",
                    b0.default_mw, b0.target_mw
                ),
            };
        }

        let full_match = b0.min_mw as i64 == expected_min && b0.total_mw as i64 == expected_total;
        PowerLimitField {
            value: Some(b0.target_mw as f64 / 1000.0),
            source: source.to_string(),
            confidence: if full_match {
                TelemetryConfidence::Verified
            } else {
                TelemetryConfidence::Observed
            },
            details: format!(
                "Inferred from Bank 0 Target ({} mW) = clamp(NVML Default {default_mw} + TGPA {} + MAGA {}, [{lower}, {upper}]).",
                b0.target_mw, b3.signed_tgpa_mw, b3.signed_maga_mw
            ),
        }
    }

    pub fn validate_bank5_baseline(
        bank5_get: &[u8],
        expected_existing_override_mw: Option<u32>,
    ) -> Result<(), String> {
        if bank5_get.len() < V2_BYTES
            || u32::from_le_bytes(bank5_get[0..4].try_into().unwrap()) != 1
            || u32::from_le_bytes(bank5_get[4..8].try_into().unwrap()) != V2_VERSION
        {
            return Err(
                "Bank 5 GET baseline did not have Mask=1 and V2 version 0x21640.".to_string(),
            );
        }
        let rec = &bank5_get[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        if rec[0x00] != 1 || rec[0x22] != V2_BANK5_TYPE || rec[0x24] != 0 {
            return Err("Bank 5 GET baseline did not have Kind=1, Type=4, Reset=0.".to_string());
        }
        let current = u32::from_le_bytes(
            rec[V2_RUNTIME_OVERRIDE_REL_OFFSET..V2_RUNTIME_OVERRIDE_REL_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if let Some(expected) = expected_existing_override_mw
            && current != expected
        {
            return Err(format!(
                "Bank 5 Runtime override baseline was {current} mW; expected {expected} mW."
            ));
        }
        Ok(())
    }

    pub fn prepare_bank5_runtime_override(
        bank5_get: &[u8],
        target_mw: u32,
        expected_existing_override_mw: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        if target_mw == 0 || target_mw == CLEAR_OVERRIDE_SENTINEL {
            return Err("Runtime GPU target must be finite milliwatts.".to_string());
        }
        Self::validate_bank5_baseline(bank5_get, expected_existing_override_mw)?;
        Ok(Self::build_minimal_bank5_write(target_mw))
    }

    pub fn prepare_bank5_runtime_clear(
        bank5_get: &[u8],
        expected_existing_override_mw: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        Self::validate_bank5_baseline(bank5_get, expected_existing_override_mw)?;
        Ok(Self::build_minimal_bank5_write(CLEAR_OVERRIDE_SENTINEL))
    }

    pub fn prepare_sleep_safe_bank5_runtime_override(target_mw: u32) -> Result<Vec<u8>, String> {
        if target_mw == 0 || target_mw == CLEAR_OVERRIDE_SENTINEL {
            return Err("Runtime GPU target must be finite milliwatts.".to_string());
        }
        Ok(Self::build_minimal_bank5_write(target_mw))
    }

    pub fn prepare_sleep_safe_bank5_runtime_clear() -> Vec<u8> {
        Self::build_minimal_bank5_write(CLEAR_OVERRIDE_SENTINEL)
    }

    /// Verifies post-SET Bank 5 GET changed ONLY `rec+0x80` (`abs+0xC0`) to `expected_override_mw`.
    pub fn verify_bank5_mutation(
        bank5_before: &[u8],
        bank5_after: &[u8],
        expected_override_mw: u32,
    ) -> Result<(), String> {
        if bank5_before.len() < V2_BYTES || bank5_after.len() < V2_BYTES {
            return Err("Short Bank 5 GET buffer.".to_string());
        }
        let observed = Self::read_bank5_runtime_override_mw(bank5_after);
        if observed != Some(expected_override_mw) {
            return Err(format!(
                "Post-SET Bank 5 Runtime override read {observed:?} mW instead of expected {expected_override_mw} mW."
            ));
        }
        let override_abs = V2_HEADER_BYTES + V2_RUNTIME_OVERRIDE_REL_OFFSET;
        if bank5_before[..override_abs] != bank5_after[..override_abs]
            || bank5_before[override_abs + 4..V2_BYTES] != bank5_after[override_abs + 4..V2_BYTES]
        {
            return Err(
                "Post-SET Bank 5 GET showed unexpected changes outside rec+0x80 (abs+0xC0)."
                    .to_string(),
            );
        }
        Ok(())
    }

    fn build_minimal_bank5_write(value: u32) -> Vec<u8> {
        let mut packet = vec![0u8; V2_BYTES];
        packet[0..4].copy_from_slice(&1u32.to_le_bytes());
        packet[4..8].copy_from_slice(&V2_VERSION.to_le_bytes());
        packet[V2_HEADER_BYTES] = 1;
        packet[V2_HEADER_BYTES + 0x22] = V2_BANK5_TYPE;
        let off = V2_HEADER_BYTES + V2_RUNTIME_OVERRIDE_REL_OFFSET;
        packet[off..off + 4].copy_from_slice(&value.to_le_bytes());
        packet
    }
}

/// Snapshot of runtime GPU power-cap state (1 W precision, milliwatt-backed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuPowerCapState {
    pub adapter_id: String,
    pub maximum_watts: i32,
    pub enforced_milliwatts: Option<i32>,
    pub cap_milliwatts: Option<i32>,
    pub managed_cap: bool,
    pub minimum_watts: i32,
    pub unoverridden_baseline_milliwatts: Option<i32>,
    pub higher_priority_override_milliwatts: Option<i32>,
    pub higher_priority_override_bank: Option<u8>,
}

/// 12-hour lifetime for D0-qualified sleep-safe PCF contexts.
pub const QUALIFIED_CONTEXT_LIFETIME_NS: u64 = 12 * 3600 * 1_000_000_000;

/// Describes `nvpcf` failure reasons when private PCF acquisition fails.
pub fn describe_pcf_unavailable(rc: i32, status: &str) -> String {
    match status {
        "Missing" => format!(
            "NVIDIA Platform Controllers and Framework driver (nvpcf) is missing. Install the full NVIDIA laptop driver and restart Windows (PCF rc={rc})."
        ),
        "Stopped" => format!(
            "NVIDIA Platform Controllers and Framework driver (nvpcf) is stopped. Check that it is enabled in Device Manager (PCF rc={rc})."
        ),
        other => format!("NVIDIA GPU power control is unavailable (nvpcf: {other}, PCF rc={rc})."),
    }
}

/// High-level GPU runtime power-cap controller matching `GpuPowerCap.cs`.
pub struct GpuPowerCap {
    transport: Arc<dyn RuntimeTransport>,
    coordinator: RuntimeCoordinator,
    clock: Arc<dyn Clock>,
    pcf_driver_status: Box<dyn Fn() -> String + Send + Sync>,
    qualified_context: Mutex<Option<SleepSafePcfContext>>,
    // Covers discovery, validation, dispatch and verified readback. Per-call
    operation: Mutex<()>,
}

impl std::fmt::Debug for GpuPowerCap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuPowerCap")
            .field("has_qualified_context", &self.qualified_context().is_some())
            .finish()
    }
}

impl GpuPowerCap {
    pub fn new(
        transport: Arc<dyn RuntimeTransport>,
        recovery: Arc<dyn RuntimeRecovery>,
        clock: Arc<dyn Clock>,
        pcf_driver_status: Box<dyn Fn() -> String + Send + Sync>,
    ) -> Self {
        Self {
            coordinator: RuntimeCoordinator::new(
                transport.clone(),
                recovery,
                RuntimePath::PcfUpstream,
            ),
            transport,
            clock,
            pcf_driver_status,
            qualified_context: Mutex::new(None),
            operation: Mutex::new(()),
        }
    }

    /// Clamps requested GPU power cap to `[max(1, min), max(lo, max)]` with **1 W precision**
    /// (never snaps to 5 W steps).
    pub fn clamp_requested_watts(watts: i32, minimum_watts: i32, maximum_watts: i32) -> i32 {
        let lo = minimum_watts.max(1);
        let hi = maximum_watts.max(lo);
        watts.clamp(lo, hi)
    }

    pub fn qualified_context(&self) -> Option<SleepSafePcfContext> {
        let now = self.clock.monotonic_nanos();
        let mut guard = self
            .qualified_context
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ctx = guard.as_ref()?;
        if now.saturating_sub(ctx.qualified_at_ns) > QUALIFIED_CONTEXT_LIFETIME_NS {
            *guard = None;
            return None;
        }
        Some(ctx.clone())
    }

    pub fn invalidate_qualification(&self) {
        *self
            .qualified_context
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn read_for_discovery(&self) -> Result<Option<GpuPowerCapState>, String> {
        self.read_for_discovery_with_wake(false)
    }

    fn observe(&self, allow_wake: bool) -> Result<RuntimeObservation, String> {
        let obs = self
            .transport
            .read_with_wake(None, allow_wake)
            .inspect_err(|_| self.invalidate_qualification())?;
        self.update_qualification(&obs, false);
        Ok(obs)
    }

    /// Reads GPU power-cap state and qualifies the sleep-safe PCF context.
    /// Pass `allow_wake = true` only for a one-time session qualification check when
    /// the NVIDIA adapter is present and not disabled (matching C# `ReadForDiscovery(allowWake: true)`).
    pub fn read_for_discovery_with_wake(
        &self,
        allow_wake: bool,
    ) -> Result<Option<GpuPowerCapState>, String> {
        let _guard =
            try_lock_unpoisoned(&self.operation).ok_or("GPU power operation already in flight.")?;
        let obs = self.observe(allow_wake)?;
        if !obs.qualification.can_write
            && let Some(rc) = obs.qualification.pcf_initialization_status
        {
            return Err(describe_pcf_unavailable(rc, &(self.pcf_driver_status)()));
        }
        self.to_state(&obs, false).map(Some)
    }

    pub fn read(&self) -> Result<GpuPowerCapState, String> {
        self.read_for_discovery()?
            .ok_or_else(|| "GPU power cap unavailable.".to_string())
    }

    pub fn read_native_limits(
        &self,
        identity: Option<&str>,
    ) -> Result<NativeGpuPowerLimits, String> {
        let _guard =
            try_lock_unpoisoned(&self.operation).ok_or("GPU power operation already in flight.")?;
        self.transport.get_native_gpu_power_limits(identity)
    }

    pub fn apply(
        &self,
        watts: i32,
        owned: Option<&GpuPowerCapState>,
        preserve_external_cap: bool,
    ) -> Result<GpuPowerCapState, String> {
        self.apply_with_change(watts, owned, preserve_external_cap)
            .map(|(state, _)| state)
    }

    /// Returns the live state and whether a verified SET was necessary.
    pub fn apply_with_change(
        &self,
        watts: i32,
        owned: Option<&GpuPowerCapState>,
        preserve_external_cap: bool,
    ) -> Result<(GpuPowerCapState, bool), String> {
        let _guard =
            try_lock_unpoisoned(&self.operation).ok_or("GPU power operation already in flight.")?;
        let obs = self.observe(false)?;
        let state = self.to_state(&obs, false)?;
        let is_owned = owned.is_some_and(|o| {
            o.adapter_id == state.adapter_id && o.cap_milliwatts == state.cap_milliwatts
        });
        if preserve_external_cap && state.cap_milliwatts.is_some_and(|c| c > 0) && !is_owned {
            return Ok((state, false));
        }
        if watts < state.minimum_watts || watts > state.maximum_watts {
            return Err(format!(
                "GPU power cap must be between {} and {} W.",
                state.minimum_watts, state.maximum_watts
            ));
        }
        if is_owned && state.cap_milliwatts == Some(watts * 1_000) {
            return Ok((
                GpuPowerCapState {
                    managed_cap: true,
                    ..state
                },
                false,
            ));
        }
        let res = self
            .coordinator
            .write(&state.adapter_id, Some(f64::from(watts)), Some(obs));
        if !res.success() {
            self.invalidate_qualification();
            return Err(res.details);
        }
        let post = res
            .observation
            .ok_or_else(|| "GPU power-cap apply did not return verified readback.".to_string())?;
        self.update_qualification(&post, false);
        self.to_state(&post, true).map(|state| (state, true))
    }

    pub fn release(
        &self,
        owned: Option<&GpuPowerCapState>,
        explicit_reset: bool,
    ) -> Result<Option<GpuPowerCapState>, String> {
        if owned.is_none() && !explicit_reset {
            return Ok(None);
        }
        let _guard =
            try_lock_unpoisoned(&self.operation).ok_or("GPU power operation already in flight.")?;
        let obs = self.observe(false)?;
        let state = self.to_state(&obs, false)?;
        if state.cap_milliwatts.is_none()
            || owned.is_some_and(|o| {
                o.adapter_id != state.adapter_id || o.cap_milliwatts != state.cap_milliwatts
            })
        {
            return Ok(Some(state));
        }
        let res = self.coordinator.write(&state.adapter_id, None, Some(obs));
        if !res.success() {
            self.invalidate_qualification();
            return Err(res.details);
        }
        let post = res
            .observation
            .ok_or_else(|| "GPU power-cap clear did not return verified readback.".to_string())?;
        self.update_qualification(&post, true);
        self.to_state(&post, false).map(Some)
    }

    /// Attempts a sleep-safe D3 Bank 5 write without invoking any read or waking the dGPU.
    /// Returns `(Option<GpuPowerCapState>, adapter_awake, context_stale)`.
    pub fn try_apply_sleep_safe(&self, watts: i32) -> (Option<GpuPowerCapState>, bool, bool) {
        let Some(_guard) = try_lock_unpoisoned(&self.operation) else {
            return (None, false, false);
        };
        let Some(ctx) = self.qualified_context() else {
            return (None, false, true);
        };
        if (watts as f64) < ctx.minimum_watts || (watts as f64) > ctx.maximum_watts {
            return (None, false, true);
        }
        let res = self.coordinator.apply_sleep_safe(&ctx, watts as f64);
        if res.state == RuntimeState::Verified && res.applied_in_d3 && !res.adapter_awake {
            let lo = (ctx.minimum_watts.ceil() as i32).max(5);
            let hi = (ctx.maximum_watts.floor() as i32).min(999);
            return (
                Some(GpuPowerCapState {
                    adapter_id: ctx.identity,
                    maximum_watts: hi,
                    enforced_milliwatts: None,
                    cap_milliwatts: Some(watts * 1_000),
                    managed_cap: true,
                    minimum_watts: lo,
                    unoverridden_baseline_milliwatts: None,
                    higher_priority_override_milliwatts: None,
                    higher_priority_override_bank: None,
                }),
                false,
                false,
            );
        }
        if !res.adapter_awake && res.state == RuntimeState::ExternalStateChanged {
            self.invalidate_qualification();
        }
        (None, res.adapter_awake, !res.adapter_awake)
    }

    /// Attempts a sleep-safe D3 Bank 5 clear only when the original baseline override was 0 mW.
    /// Returns `(cleared, adapter_awake, context_stale)`.
    pub fn try_release_sleep_safe(&self, owned: &GpuPowerCapState) -> (bool, bool, bool) {
        let Some(_guard) = try_lock_unpoisoned(&self.operation) else {
            return (false, false, false);
        };
        let Some(ctx) = self.qualified_context() else {
            return (false, false, true);
        };
        if ctx.identity != owned.adapter_id || ctx.original_bank5_override_mw != 0 {
            return (false, false, true);
        }
        let res = self.coordinator.clear_sleep_safe(&ctx);
        if res.state == RuntimeState::Verified && res.applied_in_d3 && !res.adapter_awake {
            return (true, false, false);
        }
        if !res.adapter_awake && res.state == RuntimeState::ExternalStateChanged {
            self.invalidate_qualification();
        }
        (false, res.adapter_awake, !res.adapter_awake)
    }

    fn update_qualification(&self, obs: &RuntimeObservation, cleared_to_original: bool) {
        let qualified_at_ns = self.clock.monotonic_nanos();
        let mut guard = self
            .qualified_context
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (Some(bdf), Some(min), Some(max), Some(pcf_mw)) = (
            obs.bdf.as_deref().filter(|s| !s.trim().is_empty()),
            obs.minimum_watts.filter(|&v| v > 0.0),
            obs.maximum_watts,
            obs.pcf_runtime_mw,
        ) else {
            *guard = None;
            return;
        };
        if !obs.qualification.can_write
            || obs.identity.trim().is_empty()
            || !max.is_finite()
            || max < min
            || (pcf_mw > i32::MAX as u32 && pcf_mw != CLEAR_OVERRIDE_SENTINEL)
        {
            *guard = None;
            return;
        }
        let binding = obs.driver_binding.as_deref().unwrap_or("");
        let orig_override =
            if cleared_to_original || pcf_mw == 0 || pcf_mw == CLEAR_OVERRIDE_SENTINEL {
                0
            } else if let Some(existing) = guard.as_ref()
                && existing.identity == obs.identity
                && existing.bdf.eq_ignore_ascii_case(bdf)
                && existing.driver_binding.eq_ignore_ascii_case(binding)
                && existing.driver == obs.driver
                && existing.vbios == obs.vbios
            {
                existing.original_bank5_override_mw
            } else {
                pcf_mw
            };

        *guard = Some(SleepSafePcfContext {
            identity: obs.identity.clone(),
            bdf: bdf.to_string(),
            driver_binding: binding.to_string(),
            driver: obs.driver.clone(),
            vbios: obs.vbios.clone(),
            minimum_watts: min,
            maximum_watts: max,
            original_bank5_override_mw: orig_override,
            qualified_at_ns,
        });
    }

    fn to_state(
        &self,
        obs: &RuntimeObservation,
        managed_cap: bool,
    ) -> Result<GpuPowerCapState, String> {
        if !obs.qualification.can_write {
            return Err(obs.qualification.details.clone());
        }
        if obs.identity.trim().is_empty() || obs.pcf_runtime_mw.is_none() {
            return Err("Could not read PCF Runtime Bank 5 for the bound GPU.".to_string());
        }
        let (Some(min), Some(max)) = (obs.minimum_watts.filter(|&v| v > 0.0), obs.maximum_watts)
        else {
            return Err(
                "PCF Runtime Bank 5 is readable, but NVML did not return the active minimum and maximum power limits."
                    .to_string(),
            );
        };
        if !max.is_finite() || max < min {
            return Err("Invalid GPU power-limit range.".to_string());
        }
        let lower = (min.ceil() as i32).max(5);
        let upper = (max.floor() as i32).min(999);
        if upper < lower {
            return Err("The GPU did not report a supported power-cap range.".to_string());
        }
        let enforced = obs.enforced_watts.map(|w| (w * 1000.0).round() as i32);
        let cap = obs
            .pcf_runtime_mw
            .filter(|&v| v != 0 && v != CLEAR_OVERRIDE_SENTINEL)
            .map(i32::try_from)
            .transpose()
            .map_err(|_| "Invalid PCF Runtime Bank 5 override.".to_string())?;
        let baseline = obs
            .unoverridden_baseline_mw
            .filter(|&v| v > 0 && v < i32::MAX as u32)
            .map(|v| v as i32);
        let (higher_mw, higher_bank) = if let Some(b7) = obs
            .bank7_override_mw
            .filter(|&v| v > 0 && v < i32::MAX as u32)
        {
            (Some(b7 as i32), Some(7))
        } else if let Some(b6) = obs
            .bank6_override_mw
            .filter(|&v| v > 0 && v < i32::MAX as u32)
        {
            (Some(b6 as i32), Some(6))
        } else {
            (None, None)
        };
        Ok(GpuPowerCapState {
            adapter_id: obs.identity.clone(),
            maximum_watts: upper,
            enforced_milliwatts: enforced,
            cap_milliwatts: cap,
            managed_cap,
            minimum_watts: lower,
            unoverridden_baseline_milliwatts: baseline,
            higher_priority_override_milliwatts: higher_mw,
            higher_priority_override_bank: higher_bank,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw_rm::{FakeRuntimeRecovery, FakeRuntimeTransport, RuntimeQualification};
    use preysense_contracts::clock::FakeClock;

    fn sample_obs(pcf_mw: u32) -> RuntimeObservation {
        RuntimeObservation {
            identity: "gpu0".into(),
            gpu_name: "RTX Laptop".into(),
            driver: "621.47".into(),
            vbios: "95.00".into(),
            maximum_watts: Some(180.0),
            raw_f7: None,
            f8: None,
            fe: None,
            enforced_watts: Some(115.0),
            draw_watts: None,
            temperature: None,
            qualification: RuntimeQualification {
                can_write: true,
                details: "qualified".into(),
                wire_contract_known: true,
                pcf_initialization_status: None,
            },
            details: "fixture".into(),
            pcf_runtime_mw: Some(pcf_mw),
            minimum_watts: Some(5.0),
            unoverridden_baseline_mw: Some(115_000),
            bank6_override_mw: None,
            bank7_override_mw: None,
            bdf: Some("00000000:01:00.0".into()),
            driver_binding: Some("nvlddmkm".into()),
        }
    }

    #[test]
    fn pcf_bank0_3_5_6_7_8_summaries_and_mutation_check() {
        let mut b0 = RuntimePcfPacket::build_v2_get_request(V2_BANK0_TYPE);
        let rec = &mut b0[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        rec[0x08..0x0C].copy_from_slice(&140_000u32.to_le_bytes());
        rec[0x0C..0x10].copy_from_slice(&115_000u32.to_le_bytes());
        rec[0x10..0x14].copy_from_slice(&5_000u32.to_le_bytes());
        rec[0x14..0x18].copy_from_slice(&125_000u32.to_le_bytes());
        rec[V2_RUNTIME_OVERRIDE_REL_OFFSET..V2_RUNTIME_OVERRIDE_REL_OFFSET + 4]
            .copy_from_slice(&0u32.to_le_bytes());
        let s0 = RuntimePcfPacket::read_bank0_summary(&b0).unwrap();
        assert_eq!(s0.total_mw, 140_000);
        assert_eq!(s0.target_mw, 125_000);

        // Selector 8 rejected by strict Bank 0 reader, accepted by unoverridden reader.
        let mut b8 = b0.clone();
        b8[V2_HEADER_BYTES + 0x22] = V2_UNOVERRIDDEN_BANK0_TYPE;
        assert!(RuntimePcfPacket::read_bank0_summary(&b8).is_none());
        assert_eq!(
            RuntimePcfPacket::read_unoverridden_bank0_summary(&b8)
                .unwrap()
                .default_mw,
            115_000
        );

        // Bank 3 signed offsets & nominal ceiling reconciliation.
        let mut b3 = RuntimePcfPacket::build_v2_get_request(V2_BANK3_TYPE);
        let r3 = &mut b3[V2_HEADER_BYTES..V2_HEADER_BYTES + V2_RECORD_BYTES];
        r3[0x30..0x34].copy_from_slice(&0i32.to_le_bytes()); // TGPA
        r3[0x34..0x38].copy_from_slice(&25_000i32.to_le_bytes()); // TPPA
        r3[0x38..0x3C].copy_from_slice(&10_000i32.to_le_bytes()); // MAGA
        r3[0x3C..0x40].copy_from_slice(&(-110_000i32).to_le_bytes()); // MIGA
        let s3 = RuntimePcfPacket::read_bank3_summary(&b3).unwrap();
        let ceil = RuntimePcfPacket::infer_nominal_mode_ceiling(
            Some(115_000),
            Some(5_000),
            Some(140_000),
            Some(s0),
            Some(s3),
            0,
            0,
        );
        assert_eq!(ceil.confidence, TelemetryConfidence::Verified);
        assert_eq!(ceil.value, Some(125.0));

        // Bank 6 & Bank 7 override selectors.
        let mut b6 = RuntimePcfPacket::build_v2_get_request(V2_BANK6_TYPE);
        let off = V2_HEADER_BYTES + V2_RUNTIME_OVERRIDE_REL_OFFSET;
        b6[off..off + 4].copy_from_slice(&95_000u32.to_le_bytes());
        assert_eq!(
            RuntimePcfPacket::read_bank6_runtime_override_mw(&b6),
            Some(95_000)
        );
        assert_eq!(RuntimePcfPacket::read_bank7_runtime_override_mw(&b6), None);

        let mut b7 = RuntimePcfPacket::build_v2_get_request(V2_BANK7_TYPE);
        b7[off..off + 4].copy_from_slice(&85_000u32.to_le_bytes());
        assert_eq!(
            RuntimePcfPacket::read_bank7_runtime_override_mw(&b7),
            Some(85_000)
        );

        // Bank 5 prepare + mutation check catches unexpected byte drift.
        let mut b5_before = RuntimePcfPacket::build_v2_get_request(V2_BANK5_TYPE);
        let req =
            RuntimePcfPacket::prepare_bank5_runtime_override(&b5_before, 97_000, Some(0)).unwrap();
        assert_eq!(
            RuntimePcfPacket::read_bank5_runtime_override_mw(&req),
            Some(97_000)
        );
        let mut b5_after = b5_before.clone();
        b5_after[off..off + 4].copy_from_slice(&97_000u32.to_le_bytes());
        RuntimePcfPacket::verify_bank5_mutation(&b5_before, &b5_after, 97_000).unwrap();
        assert!(
            RuntimePcfPacket::prepare_bank5_runtime_override(&b5_after, 80_000, Some(0)).is_err()
        );
        assert!(RuntimePcfPacket::prepare_bank5_runtime_clear(&b5_after, Some(90_000)).is_err());
        b5_after[V2_HEADER_BYTES + 0x10] = 0xAA;
        assert!(RuntimePcfPacket::verify_bank5_mutation(&b5_before, &b5_after, 97_000).is_err());
        b5_before[V2_HEADER_BYTES + 0x24] = 1;
        assert!(RuntimePcfPacket::validate_bank5_baseline(&b5_before, Some(0)).is_err());
    }

    #[test]
    fn gpu_power_cap_1w_precision_and_sleep_safe_lifecycle() {
        // 1 W precision — never snaps to 5 W.
        assert_eq!(GpuPowerCap::clamp_requested_watts(93, 5, 180), 93);
        assert_eq!(GpuPowerCap::clamp_requested_watts(97, 5, 180), 97);
        assert_eq!(GpuPowerCap::clamp_requested_watts(2, 5, 180), 5);
        assert_eq!(GpuPowerCap::clamp_requested_watts(200, 5, 180), 180);

        let clock = Arc::new(FakeClock::new(0, 0));
        let transport = Arc::new(FakeRuntimeTransport::new(sample_obs(0)));
        let cap = GpuPowerCap::new(
            transport.clone(),
            Arc::new(FakeRuntimeRecovery),
            clock.clone(),
            Box::new(|| "Running".into()),
        );

        let state = cap.read().unwrap();
        assert_eq!(state.maximum_watts, 180);
        assert!(cap.qualified_context().is_some());

        // Enter D3: sleep-safe set & clear must never invoke read().
        transport.set_throw_on_read(true);
        let (applied, awake, stale) = cap.try_apply_sleep_safe(103);
        assert!(!awake && !stale);
        let applied = applied.unwrap();
        assert_eq!(applied.cap_milliwatts, Some(103_000));
        assert_eq!(transport.sleep_safe_set_calls(), 1);

        let (cleared, awake, stale) = cap.try_release_sleep_safe(&applied);
        assert!(cleared && !awake && !stale);
        assert_eq!(transport.sleep_safe_clear_calls(), 1);

        // Context expires after 12 hours.
        clock.advance_ms(12 * 3600 * 1000 + 60_000);
        assert!(cap.qualified_context().is_none());
        let (expired, _, stale) = cap.try_apply_sleep_safe(100);
        assert!(expired.is_none() && stale);
    }

    #[test]
    fn stalled_power_transaction_rejects_discovery_and_writes() {
        let transport = Arc::new(FakeRuntimeTransport::new(sample_obs(0)));
        let cap = GpuPowerCap::new(
            transport.clone(),
            Arc::new(FakeRuntimeRecovery),
            Arc::new(FakeClock::new(0, 0)),
            Box::new(|| "Running".into()),
        );
        let _busy = cap.operation.lock().unwrap();
        assert!(cap.apply(80, None, false).is_err());
        assert!(cap.release(None, true).is_err());
        assert!(cap.read().is_err());
        assert!(cap.read_native_limits(None).is_err());
        assert_eq!(transport.read_calls(), 0);
    }

    #[test]
    fn unreadable_or_invalid_bank5_never_authorizes_a_sleeping_write() {
        let transport = Arc::new(FakeRuntimeTransport::new(sample_obs(0)));
        let cap = GpuPowerCap::new(
            transport.clone(),
            Arc::new(FakeRuntimeRecovery),
            Arc::new(FakeClock::default()),
            Box::new(|| "Running".into()),
        );
        cap.read().unwrap();
        transport.set_throw_on_read(true);
        assert!(cap.read().is_err());
        assert!(cap.try_apply_sleep_safe(80).0.is_none());
        assert_eq!(transport.sleep_safe_set_calls(), 0);

        let malformed = Arc::new(FakeRuntimeTransport::new(sample_obs(u32::MAX - 1)));
        let cap = GpuPowerCap::new(
            malformed.clone(),
            Arc::new(FakeRuntimeRecovery),
            Arc::new(FakeClock::default()),
            Box::new(|| "Running".into()),
        );
        assert!(cap.apply(80, None, true).is_err());
        assert!(cap.qualified_context().is_none());
        assert_eq!(malformed.read_calls(), 1);
    }

    #[test]
    fn non_zero_original_baseline_blocks_sleep_safe_clear() {
        let clock = Arc::new(FakeClock::new(0, 0));
        let transport = Arc::new(FakeRuntimeTransport::new(sample_obs(95_000)));
        let cap = GpuPowerCap::new(
            transport.clone(),
            Arc::new(FakeRuntimeRecovery),
            clock,
            Box::new(|| "Running".into()),
        );
        let state = cap.read().unwrap();
        assert_eq!(
            cap.qualified_context().unwrap().original_bank5_override_mw,
            95_000
        );
        let (cleared, _, stale) = cap.try_release_sleep_safe(&state);
        assert!(!cleared && stale);
        assert_eq!(transport.sleep_safe_clear_calls(), 0);
    }
}
