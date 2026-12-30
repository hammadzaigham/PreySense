//! Port of `CpuEfficiencyTopology.cs`, `WindowsCpuBoostPolicy.cs`,
//! `WindowsProcessorPolicy.cs`, and `PowerLimitController.cs` (PL1/PL2 5–250 W,
//! Tau `449` = Infinite, `PERFBOOSTMODE` `0..=6`).

use std::collections::BTreeMap;

use preysense_defs::{USER_POWER_LIMIT_MAX_WATTS, USER_POWER_LIMIT_MIN_WATTS};

/// Sentinel Tau encoding representing Infinite power-limit time window.
pub const TAU_INFINITE_SECONDS: u32 = 449;
/// Maximum Windows `PERFBOOSTMODE` index (`0..=6`).
pub const PERF_BOOST_MODE_MAX: u8 = 6;

/// Windows Processor power setting GUIDs matching `WindowsProcessorPolicy.cs`.
pub const PROCESSOR_SUBGROUP_GUID: u128 = 0x54533251_82be_4824_96c1_47b60b740d00;
pub const MAX_FREQUENCY_GUID: u128 = 0x75b0ae3f_bce0_45a7_8c89_c9611c25e100;
pub const MAX_FREQUENCY_CLASS1_GUID: u128 = 0x75b0ae3f_bce0_45a7_8c89_c9611c25e101;
pub const MAX_FREQUENCY_CLASS2_GUID: u128 = 0x75b0ae3f_bce0_45a7_8c89_c9611c25e102;
pub const BOOST_MODE_GUID: u128 = 0xbe337238_0d82_4146_a960_4f3749d470c7;
pub const BALANCED_SCHEME_GUID: u128 = 0x381b4222_f694_41f0_9685_ff5bb260df2e;
pub const HIGH_PERFORMANCE_SCHEME_GUID: u128 = 0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c;
pub const NO_SUBGROUP_GUID: u128 = 0xfea3413e_7e05_4911_9a71_700331f1c294;
pub const POWER_SCHEME_PERSONALITY_GUID: u128 = 0x245d8541_3943_4422_b025_13a784f679b7;
pub const OVERLAY_EFFICIENCY_GUID: u128 = 0x961cc777_2547_4f9d_8174_7d86181b8a7a;
pub const OVERLAY_PERFORMANCE_GUID: u128 = 0xded574b5_45a0_4f42_8737_46345c09c238;

#[path = "windows_policy_powrprof.rs"]
mod powrprof;
pub use powrprof::PowrProfSchemeStore;

/// Validates user PL1/PL2 (5–250 W) and optional Tau (`<= 449`, where `449` = Infinite).
pub fn validate_cpu_power_limits(
    pl1_watts: Option<u32>,
    pl2_watts: Option<u32>,
    tau_seconds: Option<u32>,
) -> Result<(), String> {
    if let Some(w) = pl1_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=USER_POWER_LIMIT_MAX_WATTS).contains(&w)
    {
        return Err(format!(
            "PL1 {w} W outside user bounds {USER_POWER_LIMIT_MIN_WATTS}–{USER_POWER_LIMIT_MAX_WATTS} W."
        ));
    }
    if let Some(w) = pl2_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=USER_POWER_LIMIT_MAX_WATTS).contains(&w)
    {
        return Err(format!(
            "PL2 {w} W outside user bounds {USER_POWER_LIMIT_MIN_WATTS}–{USER_POWER_LIMIT_MAX_WATTS} W."
        ));
    }
    if let Some(tau) = tau_seconds
        && tau > TAU_INFINITE_SECONDS
    {
        return Err(format!(
            "Tau {tau} s exceeds maximum {TAU_INFINITE_SECONDS} s (Infinite sentinel)."
        ));
    }
    Ok(())
}

/// CPU efficiency-class topology snapshot matching `CpuTopologyInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuTopologyInfo {
    pub total_logical_processors: usize,
    pub physical_cores: usize,
    pub efficiency_classes: Vec<u8>,
    pub core_count_by_class: BTreeMap<u8, usize>,
}

impl CpuTopologyInfo {
    pub fn is_hybrid(&self) -> bool {
        self.efficiency_classes.len() >= 2
    }

    pub fn has_class1(&self) -> bool {
        self.efficiency_classes.contains(&1)
    }

    pub fn has_class2(&self) -> bool {
        self.efficiency_classes.contains(&2)
    }
}

/// Detects logical/physical core counts and efficiency classes via `GetLogicalProcessorInformationEx`.
pub fn detect_cpu_topology() -> CpuTopologyInfo {
    read_topology(None)
}

/// Read each class's own base frequency. Windows reports MaxMhz per logical
/// CPU. On qualified Intel parts the architectural P-core ratio takes priority.
pub fn cpu_frequency_limits(driver: Option<&dyn preysense_driver::driver_abi::CpuDriverBackend>) -> preysense_driver::msr::CpuTurboFrequencyLimits {
    use preysense_driver::msr::{CpuTurboFrequencyLimits, IntelTccTempMasks};
    use preysense_platform::windows::Win32::System::Power::{
        CallNtPowerInformation, ProcessorInformation, PROCESSOR_POWER_INFORMATION,
    };
    let mut classes = std::collections::HashMap::new();
    let topology = read_topology(Some(&mut classes));
    let hybrid = topology.is_hybrid();
    let mut limits = driver.zip(IntelTccTempMasks::try_get_intel_family_model())
        .map(|(drv,(family,model))| CpuTurboFrequencyLimits::read_for_family_model(drv,family,model,hybrid))
        .unwrap_or_default();
    let count = topology.total_logical_processors.max(classes.len());
    let mut info = vec![PROCESSOR_POWER_INFORMATION::default(); count];
    let Ok(bytes) = u32::try_from(std::mem::size_of_val(info.as_slice())) else { return limits; };
    // SAFETY: no input, and the live array holds exactly bytes writable bytes.
    let status = unsafe {
        CallNtPowerInformation(ProcessorInformation,None,0,Some(info.as_mut_ptr().cast()),bytes)
    };
    if status.is_ok() {
        let mhz = info.into_iter().filter(|p| (1..=10000).contains(&p.MaxMhz))
            .map(|p| (p.Number as usize,p.MaxMhz)).collect();
        let (p,e) = CpuTurboFrequencyLimits::map_base_frequencies_by_class(&classes,&mhz,hybrid);
        limits.performance_base_mhz = limits.performance_base_mhz.or(p);
        limits.efficiency_base_mhz = limits.efficiency_base_mhz.or(e);
    }
    limits
}

fn read_topology(mut logical_classes: Option<&mut std::collections::HashMap<usize,u8>>) -> CpuTopologyInfo {
    use preysense_platform::windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use preysense_platform::windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore,
    };

    const RECORD_HEADER_SIZE: usize = 8;
    const PROCESSOR_REL_HEADER_SIZE: usize = 24;
    const EFFICIENCY_CLASS_OFFSET: usize = RECORD_HEADER_SIZE + 1;

    let fallback = || {
        let count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let mut map = BTreeMap::new();
        map.insert(0u8, count);
        CpuTopologyInfo {
            total_logical_processors: count,
            physical_cores: count,
            efficiency_classes: vec![0],
            core_count_by_class: map,
        }
    };

    let mut needed = 0u32;
    // SAFETY: Querying required buffer size with null buffer pointer.
    let initial =
        unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut needed) };
    // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
    let last_err = unsafe { preysense_platform::windows::Win32::Foundation::GetLastError() };
    if initial.is_ok() || needed == 0 || last_err != ERROR_INSUFFICIENT_BUFFER {
        return fallback();
    }

    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let mut returned = needed;
    // SAFETY: `buffer` is 8-byte aligned and holds at least `needed` bytes.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buffer.as_mut_ptr().cast()),
            &mut returned,
        )
    };
    if ok.is_err() {
        return fallback();
    }

    let byte_len = (returned as usize).min(buffer.len() * 8);
    // SAFETY: Reading initialized bytes written by `GetLogicalProcessorInformationEx`.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), byte_len) };

    let mut counts = BTreeMap::<u8, usize>::new();
    let mut cores = 0usize;
    let mut offset = 0usize;
    while offset < bytes.len() {
        let remaining = bytes.len() - offset;
        if remaining < RECORD_HEADER_SIZE {
            return fallback();
        }
        let relationship = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let record_size =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        if record_size < RECORD_HEADER_SIZE || record_size > remaining {
            return fallback();
        }
        if relationship == RelationProcessorCore.0 {
            if record_size < RECORD_HEADER_SIZE + PROCESSOR_REL_HEADER_SIZE {
                return fallback();
            }
            let eff_class = bytes[offset + EFFICIENCY_CLASS_OFFSET];
            if let Some(classes) = logical_classes.as_deref_mut() {
                // PROCESSOR_RELATIONSHIP has a 24-byte fixed header followed
                // by GroupCount GROUP_AFFINITY records. One bit per thread.
                let masks = &bytes[offset + RECORD_HEADER_SIZE + PROCESSOR_REL_HEADER_SIZE..offset+record_size];
                let word = std::mem::size_of::<usize>();
                let groups = u16::from_le_bytes([bytes[offset+30], bytes[offset+31]]) as usize;
                for group in masks.chunks_exact(word+8).take(groups) {
                    let index = u16::from_le_bytes([group[word],group[word+1]]) as usize;
                    let mut mask = usize::from_le_bytes(group[..word].try_into().unwrap());
                    while mask != 0 {
                        classes.insert(index * usize::BITS as usize + mask.trailing_zeros() as usize,eff_class);
                        mask &= mask - 1;
                    }
                }
            }
            *counts.entry(eff_class).or_insert(0) += 1;
            cores += 1;
        }
        offset += record_size;
    }

    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(cores);
    if cores == 0 || logical < cores {
        return fallback();
    }
    let efficiency_classes: Vec<u8> = counts.keys().copied().collect();
    CpuTopologyInfo {
        total_logical_processors: logical,
        physical_cores: cores,
        efficiency_classes,
        core_count_by_class: counts,
    }
}

/// Snapshot of Windows `PERFBOOSTMODE` AC & DC indices for exact temporary rollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuBoostPolicySnapshot {
    pub scheme: u128,
    pub ac_mode: u32,
    pub dc_mode: u32,
}

/// Undoes only AC/DC values still equal to `game_boost`, preserving user changes made mid-game.
pub const fn merge_temporary_boost_restore(
    before: CpuBoostPolicySnapshot,
    current: CpuBoostPolicySnapshot,
    game_boost: u32,
) -> CpuBoostPolicySnapshot {
    CpuBoostPolicySnapshot {
        scheme: before.scheme,
        ac_mode: if current.ac_mode == game_boost {
            before.ac_mode
        } else {
            current.ac_mode
        },
        dc_mode: if current.dc_mode == game_boost {
            before.dc_mode
        } else {
            current.dc_mode
        },
    }
}

/// Mockable Windows power-scheme store backing `WindowsProcessorPolicy`.
pub trait PowerSchemeStore {
    fn active_scheme(&self) -> Option<u128>;
    fn effective_overlay_scheme(&self) -> Option<u128>;
    fn read_ac_dc(&self, scheme: u128, setting: u128) -> Option<(u32, u32)>;
    fn write_ac_dc(&mut self, scheme: u128, setting: u128, ac: u32, dc: u32) -> bool;
    fn apply_active_scheme(&mut self, scheme: u128) -> bool;
    fn is_intel_epo_active(&self) -> bool;
    fn scheme_personality(&self, scheme: u128) -> Option<u128> {
        Some(scheme)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessorPolicyRequest {
    pub apply_enabled: bool,
    pub p_core_max_frequency_mhz: Option<u32>,
    pub e_core_max_frequency_mhz: Option<u32>,
    pub boost_mode: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnedPolicyValue {
    pub original: u32,
    pub applied: u32,
    pub prior_applied: Option<u32>,
}

impl OwnedPolicyValue {
    fn matches(self, current: u32) -> Option<Self> {
        if current == self.applied || Some(current) == self.prior_applied {
            Some(Self {
                original: self.original,
                applied: current,
                prior_applied: None,
            })
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessorPolicySnapshot {
    pub entries: BTreeMap<(u128, u128), (Option<OwnedPolicyValue>, Option<OwnedPolicyValue>)>,
    pub refresh_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessorPolicyApplyResult {
    pub success: bool,
    pub readback_verified: bool,
    pub intel_epo_conflict_detected: bool,
    pub observed_policy_override: bool,
    pub warnings: Vec<String>,
    pub summary: String,
}

/// Deterministic processor-policy transaction engine ported from `WindowsProcessorPolicy.cs`.
#[derive(Debug, Default)]
pub struct WindowsProcessorPolicy;

impl WindowsProcessorPolicy {
    pub fn apply(
        request: &ProcessorPolicyRequest,
        topology: &CpuTopologyInfo,
        store: &mut dyn PowerSchemeStore,
        snapshot: &mut Option<ProcessorPolicySnapshot>,
    ) -> ProcessorPolicyApplyResult {
        if !request.apply_enabled {
            return Self::restore_all(store, snapshot);
        }

        let mut settings = BTreeMap::<u128, u32>::new();
        let (p_guid, e_guid) = if topology.has_class2() {
            // 3-class hybrid (LP-E=0, E=1, P=2): P-core targets Class 2, E-core targets Class 1.
            (MAX_FREQUENCY_CLASS2_GUID, MAX_FREQUENCY_CLASS1_GUID)
        } else if topology.is_hybrid() {
            (MAX_FREQUENCY_CLASS1_GUID, MAX_FREQUENCY_GUID)
        } else {
            (MAX_FREQUENCY_GUID, MAX_FREQUENCY_GUID)
        };
        if let Some(mhz) = request.p_core_max_frequency_mhz {
            if mhz > 10_000 {
                return rejected("P-core max frequency exceeds 10000 MHz.");
            }
            settings.insert(p_guid, mhz);
        }
        if let Some(boost) = request.boost_mode {
            if boost > PERF_BOOST_MODE_MAX {
                return rejected("PERFBOOSTMODE must be within 0..=6.");
            }
            settings.insert(BOOST_MODE_GUID, boost as u32);
        }
        if topology.is_hybrid()
            && let Some(mhz) = request.e_core_max_frequency_mhz
        {
            if mhz > 10_000 {
                return rejected("E-core max frequency exceeds 10000 MHz.");
            }
            settings.insert(e_guid, mhz);
        }

        let mut state = snapshot.take().unwrap_or_default();
        let mut warnings = Vec::new();
        let mut success = true;
        let mut readback_verified = true;
        let mut observed_override = false;
        let mut post_refresh_targets = BTreeMap::<(u128, u128), (u32, u32)>::new();

        let intel_epo_conflict = (request.p_core_max_frequency_mhz.is_some()
            || request.e_core_max_frequency_mhz.is_some())
            && store.is_intel_epo_active();

        // Restore any previously owned settings no longer requested.
        restore_matching(
            store,
            &mut state,
            |s| !settings.contains_key(&s),
            &mut success,
            &mut readback_verified,
            &mut observed_override,
            &mut warnings,
            &mut post_refresh_targets,
        );

        if !settings.is_empty() {
            if let Some(scheme) = store.active_scheme() {
                let overlay = store
                    .effective_overlay_scheme()
                    .filter(|&ov| ov != scheme && is_editable_overlay(ov));
                for (&setting, &target) in &settings {
                    apply_one(
                        store,
                        &mut state,
                        scheme,
                        setting,
                        target,
                        false,
                        &mut success,
                        &mut readback_verified,
                        &mut observed_override,
                        &mut warnings,
                        &mut post_refresh_targets,
                    );
                    if let Some(ov) = overlay {
                        apply_one(
                            store,
                            &mut state,
                            ov,
                            setting,
                            target,
                            true,
                            &mut success,
                            &mut readback_verified,
                            &mut observed_override,
                            &mut warnings,
                            &mut post_refresh_targets,
                        );
                    }
                }
            } else {
                success = false;
                readback_verified = false;
                warnings.push("Could not read the active Windows power scheme.".into());
            }
        }

        finish(
            store,
            state,
            snapshot,
            intel_epo_conflict,
            success,
            readback_verified,
            observed_override,
            warnings,
            post_refresh_targets,
        )
    }

    pub fn restore_all(
        store: &mut dyn PowerSchemeStore,
        snapshot: &mut Option<ProcessorPolicySnapshot>,
    ) -> ProcessorPolicyApplyResult {
        let mut state = snapshot.take().unwrap_or_default();
        let mut warnings = Vec::new();
        let mut success = true;
        let mut readback_verified = true;
        let mut observed_override = false;
        let mut post_refresh_targets = BTreeMap::new();

        restore_matching(
            store,
            &mut state,
            |_| true,
            &mut success,
            &mut readback_verified,
            &mut observed_override,
            &mut warnings,
            &mut post_refresh_targets,
        );

        finish(
            store,
            state,
            snapshot,
            false,
            success,
            readback_verified,
            observed_override,
            warnings,
            post_refresh_targets,
        )
    }

    pub fn restore_frequency(
        store: &mut dyn PowerSchemeStore,
        snapshot: &mut Option<ProcessorPolicySnapshot>,
    ) -> ProcessorPolicyApplyResult {
        let mut state = snapshot.take().unwrap_or_default();
        let mut warnings = Vec::new();
        let mut success = true;
        let mut readback_verified = true;
        let mut observed_override = false;
        let mut post_refresh_targets = BTreeMap::new();

        restore_matching(
            store,
            &mut state,
            |s| {
                s == MAX_FREQUENCY_GUID
                    || s == MAX_FREQUENCY_CLASS1_GUID
                    || s == MAX_FREQUENCY_CLASS2_GUID
            },
            &mut success,
            &mut readback_verified,
            &mut observed_override,
            &mut warnings,
            &mut post_refresh_targets,
        );

        finish(
            store,
            state,
            snapshot,
            false,
            success,
            readback_verified,
            observed_override,
            warnings,
            post_refresh_targets,
        )
    }
}

fn is_editable_overlay(scheme: u128) -> bool {
    scheme == OVERLAY_EFFICIENCY_GUID || scheme == OVERLAY_PERFORMANCE_GUID
}

fn rejected(msg: &str) -> ProcessorPolicyApplyResult {
    ProcessorPolicyApplyResult {
        success: false,
        readback_verified: false,
        intel_epo_conflict_detected: false,
        observed_policy_override: false,
        warnings: vec![msg.to_string()],
        summary: msg.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_one(
    store: &mut dyn PowerSchemeStore,
    state: &mut ProcessorPolicySnapshot,
    scheme: u128,
    setting: u128,
    requested: u32,
    optional: bool,
    success: &mut bool,
    readback_verified: &mut bool,
    observed_override: &mut bool,
    warnings: &mut Vec<String>,
    post_refresh_targets: &mut BTreeMap<(u128, u128), (u32, u32)>,
) {
    let key = (scheme, setting);
    let Some((ac, dc)) = store.read_ac_dc(scheme, setting) else {
        if !optional || state.entries.contains_key(&key) {
            *success = false;
            *readback_verified = false;
            warnings.push(format!("Could not read setting 0x{setting:032X}."));
        }
        return;
    };

    let (prev_ac, prev_dc) = state.entries.get(&key).copied().unwrap_or_default();
    let owned_ac = prev_ac.and_then(|v| v.matches(ac));
    let owned_dc = prev_dc.and_then(|v| v.matches(dc));
    if ac == requested && dc == requested {
        save_entry(state, key, owned_ac, owned_dc);
        return;
    }

    let wrote = store.write_ac_dc(scheme, setting, requested, requested);
    let actual = store.read_ac_dc(scheme, setting);
    if !wrote {
        *success = false;
        warnings.push(format!("Partial or failed write for 0x{setting:032X}."));
    }
    if actual != Some((requested, requested)) {
        if wrote && actual.is_some() {
            *observed_override = true;
        }
        *success = false;
        *readback_verified = false;
        warnings.push(format!("Readback mismatch for 0x{setting:032X}."));
    }
    state.refresh_pending |= actual != Some((ac, dc));
    if !optional {
        post_refresh_targets.insert(key, (requested, requested));
    }
    let next_ac = capture_applied(owned_ac, ac, requested, actual.map(|v| v.0), wrote);
    let next_dc = capture_applied(owned_dc, dc, requested, actual.map(|v| v.1), wrote);
    save_entry(state, key, next_ac, next_dc);
}

#[allow(clippy::too_many_arguments)]
fn restore_matching<P>(
    store: &mut dyn PowerSchemeStore,
    state: &mut ProcessorPolicySnapshot,
    predicate: P,
    success: &mut bool,
    readback_verified: &mut bool,
    observed_override: &mut bool,
    warnings: &mut Vec<String>,
    post_refresh_targets: &mut BTreeMap<(u128, u128), (u32, u32)>,
) where
    P: Fn(u128) -> bool,
{
    let keys: Vec<(u128, u128)> = state.entries.keys().copied().collect();
    for key in keys {
        if !predicate(key.1) {
            continue;
        }
        let (prev_ac, prev_dc) = state.entries.get(&key).copied().unwrap_or_default();
        let Some((ac, dc)) = store.read_ac_dc(key.0, key.1) else {
            *success = false;
            *readback_verified = false;
            warnings.push(format!(
                "Could not read setting 0x{:032X} before restore.",
                key.1
            ));
            continue;
        };
        let mut owned_ac = prev_ac.and_then(|v| v.matches(ac));
        let mut owned_dc = prev_dc.and_then(|v| v.matches(dc));
        if owned_ac.is_some() || owned_dc.is_some() {
            let target_ac = owned_ac.map_or(ac, |v| v.original);
            let target_dc = owned_dc.map_or(dc, |v| v.original);
            let wrote = store.write_ac_dc(key.0, key.1, target_ac, target_dc);
            let actual = store.read_ac_dc(key.0, key.1);
            if !wrote {
                *success = false;
            }
            if actual != Some((target_ac, target_dc)) {
                if wrote && actual.is_some() {
                    *observed_override = true;
                }
                *success = false;
                *readback_verified = false;
            }
            state.refresh_pending |= actual != Some((ac, dc));
            if !is_editable_overlay(key.0) {
                post_refresh_targets.insert(key, (target_ac, target_dc));
            }
            if let Some((rb_ac, rb_dc)) = actual {
                owned_ac = owned_ac.and_then(|v| v.matches(rb_ac));
                owned_dc = owned_dc.and_then(|v| v.matches(rb_dc));
            }
        }
        save_entry(state, key, owned_ac, owned_dc);
    }
}

fn capture_applied(
    owned: Option<OwnedPolicyValue>,
    before: u32,
    requested: u32,
    actual: Option<u32>,
    wrote: bool,
) -> Option<OwnedPolicyValue> {
    if let Some(val) = actual
        && val != requested
    {
        return owned.and_then(|o| o.matches(val));
    }
    if before == requested {
        return owned;
    }
    let uncertain = !wrote && actual.is_none();
    let original = owned.map_or(before, |o| o.original);
    if requested == original {
        return if uncertain { owned } else { None };
    }
    Some(OwnedPolicyValue {
        original,
        applied: requested,
        prior_applied: if uncertain {
            owned.map(|o| o.applied)
        } else {
            None
        },
    })
}

fn save_entry(
    state: &mut ProcessorPolicySnapshot,
    key: (u128, u128),
    ac: Option<OwnedPolicyValue>,
    dc: Option<OwnedPolicyValue>,
) {
    if ac.is_none() && dc.is_none() {
        state.entries.remove(&key);
    } else {
        state.entries.insert(key, (ac, dc));
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(
    store: &mut dyn PowerSchemeStore,
    mut state: ProcessorPolicySnapshot,
    out_snapshot: &mut Option<ProcessorPolicySnapshot>,
    intel_epo_conflict: bool,
    mut success: bool,
    mut readback_verified: bool,
    mut observed_override: bool,
    mut warnings: Vec<String>,
    post_refresh_targets: BTreeMap<(u128, u128), (u32, u32)>,
) -> ProcessorPolicyApplyResult {
    if state.refresh_pending {
        if let Some(scheme) = store.active_scheme()
            && store.apply_active_scheme(scheme)
        {
            state.refresh_pending = false;
            for (key, expected) in post_refresh_targets {
                match store.read_ac_dc(key.0, key.1) {
                    Some(actual) if actual == expected => {}
                    Some(actual) => {
                        observed_override = true;
                        success = false;
                        readback_verified = false;
                        warnings.push(format!(
                            "Setting 0x{:032X} changed after refresh (expected {expected:?}, got {actual:?}).",
                            key.1
                        ));
                        if let Some((ac_e, dc_e)) = state.entries.get(&key).copied() {
                            save_entry(
                                &mut state,
                                key,
                                ac_e.and_then(|v| v.matches(actual.0)),
                                dc_e.and_then(|v| v.matches(actual.1)),
                            );
                        }
                    }
                    None => {
                        success = false;
                        readback_verified = false;
                    }
                }
            }
        } else {
            success = false;
            warnings.push("Could not refresh active Windows power scheme.".into());
        }
    }

    if observed_override {
        warnings
            .push("Intel EPO or Windows overwrote one or more AC processor policy values.".into());
    } else if intel_epo_conflict {
        warnings.push(
            "Intel EPO is active and may override Windows processor frequency limits.".into(),
        );
    }

    *out_snapshot = if state.entries.is_empty() && !state.refresh_pending {
        None
    } else {
        Some(state)
    };

    let summary = if success {
        "Windows processor policy is up to date.".into()
    } else {
        "Windows processor policy could not be fully applied or restored.".into()
    };
    ProcessorPolicyApplyResult {
        success,
        readback_verified,
        intel_epo_conflict_detected: intel_epo_conflict,
        observed_policy_override: observed_override,
        warnings,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSchemeStore {
        active: u128,
        overlay: Option<u128>,
        values: BTreeMap<(u128, u128), (u32, u32)>,
        epo_active: bool,
        epo_overwrite_ac: Option<u32>,
    }

    impl PowerSchemeStore for FakeSchemeStore {
        fn active_scheme(&self) -> Option<u128> {
            Some(self.active)
        }
        fn effective_overlay_scheme(&self) -> Option<u128> {
            self.overlay
        }
        fn read_ac_dc(&self, scheme: u128, setting: u128) -> Option<(u32, u32)> {
            self.values.get(&(scheme, setting)).copied()
        }
        fn write_ac_dc(&mut self, scheme: u128, setting: u128, ac: u32, dc: u32) -> bool {
            self.values.insert((scheme, setting), (ac, dc));
            true
        }
        fn apply_active_scheme(&mut self, _scheme: u128) -> bool {
            if let Some(forced) = self.epo_overwrite_ac {
                self.values
                    .insert((self.active, MAX_FREQUENCY_CLASS1_GUID), (forced, 0));
            }
            true
        }
        fn is_intel_epo_active(&self) -> bool {
            self.epo_active
        }
    }

    #[test]
    fn power_limit_bounds_and_tau_infinite() {
        assert!(validate_cpu_power_limits(Some(5), Some(250), Some(TAU_INFINITE_SECONDS)).is_ok());
        assert!(validate_cpu_power_limits(Some(4), None, None).is_err());
        assert!(validate_cpu_power_limits(None, Some(251), None).is_err());
        assert!(validate_cpu_power_limits(None, None, Some(450)).is_err());
    }

    #[test]
    fn merge_temporary_boost_preserves_user_edits() {
        let before = CpuBoostPolicySnapshot {
            scheme: BALANCED_SCHEME_GUID,
            ac_mode: 2,
            dc_mode: 1,
        };
        let current = CpuBoostPolicySnapshot {
            scheme: BALANCED_SCHEME_GUID,
            ac_mode: 0, // still equal to game boost -> restore to 2
            dc_mode: 4, // user edited mid-game -> keep 4
        };
        let merged = merge_temporary_boost_restore(before, current, 0);
        assert_eq!(merged.ac_mode, 2);
        assert_eq!(merged.dc_mode, 4);
    }

    #[test]
    fn hybrid_processor_policy_applies_restores_and_detects_epo_override() {
        let hybrid = CpuTopologyInfo {
            total_logical_processors: 24,
            physical_cores: 16,
            efficiency_classes: vec![0, 1],
            core_count_by_class: BTreeMap::from([(0, 8), (1, 8)]),
        };
        let mut store = FakeSchemeStore {
            active: BALANCED_SCHEME_GUID,
            overlay: None,
            values: BTreeMap::from([
                ((BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID), (0, 0)),
                ((BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID), (0, 0)),
                ((BALANCED_SCHEME_GUID, BOOST_MODE_GUID), (2, 2)),
            ]),
            epo_active: true,
            epo_overwrite_ac: None,
        };
        let mut snapshot = None;
        let res = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(4200),
                e_core_max_frequency_mhz: Some(3200),
                boost_mode: Some(4),
            },
            &hybrid,
            &mut store,
            &mut snapshot,
        );
        assert!(res.success);
        assert!(res.intel_epo_conflict_detected);
        assert_eq!(
            store.values[&(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID)],
            (4200, 4200)
        );
        assert_eq!(
            store.values[&(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID)],
            (3200, 3200)
        );

        let restored = WindowsProcessorPolicy::restore_all(&mut store, &mut snapshot);
        assert!(restored.success);
        assert!(snapshot.is_none());
        assert_eq!(
            store.values[&(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID)],
            (0, 0)
        );
        assert_eq!(
            store.values[&(BALANCED_SCHEME_GUID, BOOST_MODE_GUID)],
            (2, 2)
        );

        // Verify post-refresh EPO override detection.
        store.epo_overwrite_ac = Some(3900);
        let overridden = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(4200),
                ..Default::default()
            },
            &hybrid,
            &mut store,
            &mut snapshot,
        );
        assert!(!overridden.success);
        assert!(overridden.observed_policy_override);
    }

    #[test]
    fn detect_cpu_topology_returns_valid_counts() {
        let topo = detect_cpu_topology();
        assert!(topo.physical_cores >= 1);
        assert!(topo.total_logical_processors >= topo.physical_cores);
        assert!(!topo.efficiency_classes.is_empty());
    }
}
