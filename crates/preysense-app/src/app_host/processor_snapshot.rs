//! Persists Windows processor-policy ownership as `Session.ProcessorPolicySnapshot`, so
//! a restart or crash still restores the values PreySense replaced.
use super::*;
use preysense_config::schema::{
    ProcessorPolicyOwnedValueState, ProcessorPolicySnapshotEntryState, ProcessorPolicySnapshotState,
};
use preysense_core::cpu::windows_policy::{
    CpuTopologyInfo, OwnedPolicyValue, PowerSchemeStore, PowrProfSchemeStore,
    ProcessorPolicyApplyResult, ProcessorPolicyRequest, ProcessorPolicySnapshot,
    WindowsProcessorPolicy, detect_cpu_topology,
};
use std::sync::OnceLock;

/// `None` means there was nothing to apply or restore; `Err` means ownership was not saved.
type PolicyOutcome = Result<Option<ProcessorPolicyApplyResult>, String>;

pub(super) fn cpu_topology() -> &'static CpuTopologyInfo {
    static TOPOLOGY: OnceLock<CpuTopologyInfo> = OnceLock::new();
    TOPOLOGY.get_or_init(detect_cpu_topology)
}

fn format_guid(value: u128) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (value >> 96) as u32,
        (value >> 80) as u16,
        (value >> 64) as u16,
        (value >> 48) as u16,
        value & 0xffff_ffff_ffff
    )
}

/// Accepts the hyphenated `D` form System.Text.Json reads and writes, in either case.
fn parse_guid(text: &str) -> Option<u128> {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    let mut value = 0u128;
    for (i, &byte) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if byte != b'-' {
                return None;
            }
            continue;
        }
        value = (value << 4) | u128::from(char::from(byte).to_digit(16)?);
    }
    Some(value)
}

fn owned_to_state(value: Option<OwnedPolicyValue>) -> Option<ProcessorPolicyOwnedValueState> {
    value.map(|v| ProcessorPolicyOwnedValueState {
        original: v.original,
        applied: v.applied,
        prior_applied: v.prior_applied,
    })
}

fn owned_from_state(state: Option<&ProcessorPolicyOwnedValueState>) -> Option<OwnedPolicyValue> {
    state.map(|s| OwnedPolicyValue {
        original: s.original,
        applied: s.applied,
        prior_applied: s.prior_applied,
    })
}

/// Port of C# `ProcessorPolicySnapshot.ToState`, ordered by scheme then setting.
fn snapshot_to_state(
    snapshot: Option<&ProcessorPolicySnapshot>,
) -> Option<ProcessorPolicySnapshotState> {
    let snapshot = snapshot?;
    let entries: Vec<_> = snapshot
        .entries
        .iter()
        .filter(|(_, (ac, dc))| ac.is_some() || dc.is_some())
        .map(
            |(&(scheme, setting), &(ac, dc))| ProcessorPolicySnapshotEntryState {
                scheme: format_guid(scheme),
                setting: format_guid(setting),
                ac: owned_to_state(ac),
                dc: owned_to_state(dc),
            },
        )
        .collect();
    (!entries.is_empty() || snapshot.refresh_pending).then_some(ProcessorPolicySnapshotState {
        entries,
        refresh_pending: snapshot.refresh_pending,
    })
}

/// Port of C# `ProcessorPolicySnapshot.FromState`; skips empty GUIDs and unowned entries.
pub(super) fn snapshot_from_state(
    state: Option<&ProcessorPolicySnapshotState>,
) -> Option<ProcessorPolicySnapshot> {
    let state = state?;
    let mut snapshot = ProcessorPolicySnapshot {
        refresh_pending: state.refresh_pending,
        ..Default::default()
    };
    for entry in &state.entries {
        let (Some(scheme), Some(setting)) = (parse_guid(&entry.scheme), parse_guid(&entry.setting))
        else {
            continue;
        };
        let ac = owned_from_state(entry.ac.as_ref());
        let dc = owned_from_state(entry.dc.as_ref());
        if scheme == 0 || setting == 0 || (ac.is_none() && dc.is_none()) {
            continue;
        }
        snapshot.entries.insert((scheme, setting), (ac, dc));
    }
    (!snapshot.entries.is_empty() || snapshot.refresh_pending).then_some(snapshot)
}

/// Adopts the persisted snapshot when none is held in memory and returns the persisted state.
fn adopt_persisted(
    config: &ConfigurationStore,
    snapshot: &mut Option<ProcessorPolicySnapshot>,
) -> Option<ProcessorPolicySnapshotState> {
    let persisted = config.read(|cfg| cfg.session.processor_policy_snapshot.clone());
    if snapshot.is_none() {
        *snapshot = snapshot_from_state(persisted.as_ref());
    }
    persisted
}

/// Ownership must survive a crash right after a Windows write, so it is saved durably.
fn persist(
    config: &ConfigurationStore,
    snapshot: Option<&ProcessorPolicySnapshot>,
    persisted: Option<ProcessorPolicySnapshotState>,
) -> Result<(), String> {
    let next = snapshot_to_state(snapshot);
    if next == persisted {
        return Ok(());
    }
    config
        .update(|cfg| cfg.session.processor_policy_snapshot = next)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Applies `request`, or restores every owned value when it is disabled.
fn apply_processor_policy(
    config: &ConfigurationStore,
    snapshot: &mut Option<ProcessorPolicySnapshot>,
    request: &ProcessorPolicyRequest,
    topology: &CpuTopologyInfo,
    store: &mut dyn PowerSchemeStore,
    should_persist: impl FnOnce() -> bool,
) -> PolicyOutcome {
    let persisted = adopt_persisted(config, snapshot);
    if !request.apply_enabled && snapshot.is_none() && persisted.is_none() {
        return Ok(None);
    }
    let result = WindowsProcessorPolicy::apply(request, topology, store, snapshot);
    if should_persist() {
        persist(config, snapshot.as_ref(), persisted)?;
    }
    Ok(Some(result))
}

/// Restores only owned frequency caps, leaving owned boost values in place.
fn restore_processor_frequency(
    config: &ConfigurationStore,
    snapshot: &mut Option<ProcessorPolicySnapshot>,
    store: &mut dyn PowerSchemeStore,
) -> PolicyOutcome {
    let persisted = adopt_persisted(config, snapshot);
    if snapshot.is_none() {
        return Ok(None);
    }
    let result = WindowsProcessorPolicy::restore_frequency(store, snapshot);
    persist(config, snapshot.as_ref(), persisted)?;
    Ok(Some(result))
}

pub(super) struct PolicyReport {
    mode: PowerMode,
    source: PowerSourceKind,
    policy_gen: u64,
    snapshot: Option<ProcessorPolicySnapshot>,
    outcome: PolicyOutcome,
    windows_ok: bool,
    limits_issue: Option<String>,
    skipped_reason: Option<&'static str>,
}

impl AppRuntimeCore {
    /// Coalesce drafts until the end of this message batch. A game activation
    /// in the same batch supersedes the mode settings before any OS writes.
    pub(super) fn dispatch_mode_policy(&mut self) {
        if self.mode_policy_rx.is_some() {
            // Keep the latest draft queued until the in-flight transaction commits
            // its updated `Session.ProcessorPolicySnapshot`.
            return;
        }
        let Some((mode, saved, limits_only)) = self.mode_policy.take() else {
            return;
        };
        if self.suspended
            || self.shut_down
            || self.state.active_mode != mode
            || self.game_session.is_active()
        {
            return;
        }
        let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend else {
            return;
        };
        let config = Arc::clone(&self.store);
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let mut snapshot = self.session_policy.clone();
        let policy_gen = self.session_policy_gen;
        self.policy_write_gen.store(policy_gen, Ordering::Release);
        let policy_lock = Arc::clone(&self.policy_write_lock);
        let policy_write_gen = Arc::clone(&self.policy_write_gen);
        self.mode_policy_rx = Some(runtime.transaction(move |rt| {
            let source = rt.coordinator().backend().power_source();
            if mode.requires_ac() && source != PowerSourceKind::Ac {
                return PolicyReport {
                    mode,
                    source,
                    policy_gen,
                    snapshot,
                    outcome: Ok(None),
                    windows_ok: true,
                    limits_issue: None,
                    skipped_reason: Some("mode requires AC power"),
                };
            }
            if rt.coordinator_mut().backend_mut().read_power_mode().ok() != Some(mode) {
                return PolicyReport {
                    mode,
                    source,
                    policy_gen,
                    snapshot,
                    outcome: Ok(None),
                    windows_ok: true,
                    limits_issue: None,
                    skipped_reason: Some("live power mode changed before apply"),
                };
            }
            let limits_issue = if let Some(command) = mode_tuning::limit_command(saved) {
                let res = rt.handle_command(CommandEnvelope {
                    request_id: id,
                    expected_generation: Some(rt.coordinator().state().generation),
                    supersede_key: Some("cpu_power_limits".into()),
                    command,
                });
                if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                    None
                } else {
                    Some(
                        match res
                            .detail
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            Some(detail) => {
                                format!("{:?}: {}", res.outcome, sanitize_local_text(detail))
                            }
                            None => format!("{:?}", res.outcome),
                        },
                    )
                }
            } else {
                let res = rt.restore_cpu_power_limits(id);
                if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                    None
                } else {
                    Some(
                        match res
                            .detail
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            Some(detail) => {
                                format!("{:?}: {}", res.outcome, sanitize_local_text(detail))
                            }
                            None => format!("{:?}", res.outcome),
                        },
                    )
                }
            };
            if limits_only {
                return PolicyReport {
                    mode,
                    source,
                    policy_gen,
                    snapshot,
                    outcome: Ok(None),
                    windows_ok: true,
                    limits_issue,
                    skipped_reason: None,
                };
            }
            let windows_ok = windows_power::apply(mode, saved.windows, source);
            let request = game_session_tuning::policy(saved);
            let _policy_guard = policy_lock.lock().unwrap_or_else(|e| e.into_inner());
            if policy_write_gen.load(Ordering::Acquire) != policy_gen {
                return PolicyReport {
                    mode,
                    source,
                    policy_gen,
                    snapshot,
                    outcome: Ok(None),
                    windows_ok,
                    limits_issue,
                    skipped_reason: Some("processor policy changed before apply"),
                };
            }
            let outcome = apply_processor_policy(
                &config,
                &mut snapshot,
                &request,
                cpu_topology(),
                &mut PowrProfSchemeStore::new(),
                || policy_write_gen.load(Ordering::Acquire) == policy_gen,
            );
            drop(_policy_guard);
            PolicyReport {
                mode,
                source,
                policy_gen,
                snapshot,
                outcome,
                windows_ok,
                limits_issue,
                skipped_reason: None,
            }
        }));
    }

    pub(super) fn finish_mode_policy(&mut self) {
        let Some(report) = take_ready(&mut self.mode_policy_rx) else {
            return;
        };
        if self.session_policy_gen == report.policy_gen {
            self.session_policy = report.snapshot;
        } else if self.log.logger().is_debug_enabled() {
            self.log.logger().debug(
                "Ignored stale mode policy snapshot because processor policy changed in flight.",
            );
        }
        if let Some(reason) = report.skipped_reason {
            if self.log.logger().is_debug_enabled() {
                self.log.logger().debug(&format!(
                    "Skipped {:?} ({:?}) policy apply: {reason}.",
                    report.mode, report.source
                ));
            }
            return;
        }
        if let Some(issue) = report.limits_issue {
            self.log.logger().warn(&format!(
                "CPU power limits for {:?} ({:?}) could not be confirmed ({issue}).",
                report.mode, report.source
            ));
        }
        if !report.windows_ok {
            self.log.logger().warn(&format!(
                "Windows power mode for {:?} ({:?}) could not be confirmed.",
                report.mode, report.source
            ));
        }
        if let Ok(Some(result)) = self.report_processor_policy(report.outcome)
            && (!result.success || !result.readback_verified)
        {
            let summary = sanitize_local_text(result.summary.trim());
            if summary.is_empty() {
                self.log.logger().warn(&format!(
                    "Processor policy for {:?} ({:?}) could not be confirmed (success={}, readback_verified={}).",
                    report.mode, report.source, result.success, result.readback_verified
                ));
            } else {
                self.log.logger().warn(&format!(
                    "Processor policy for {:?} ({:?}) could not be confirmed: {summary}",
                    report.mode, report.source
                ));
            }
        }
        if self.windows.is_visible(WindowSurfaceId::ModeSettings) {
            self.request_frequency_limits();
        }
    }

    /// True while PreySense owns processor values in memory or in `preysense.json`.
    pub(super) fn owns_processor_policy(&self) -> bool {
        self.session_policy.is_some()
            || self
                .store
                .read(|cfg| cfg.session.processor_policy_snapshot.is_some())
    }

    /// Applies `request`, or restores the captured Windows values when it is disabled.
    pub(super) fn write_processor_policy(&mut self, request: &ProcessorPolicyRequest) -> bool {
        if self.simulate_mode {
            return true;
        }
        self.session_policy_gen = self.session_policy_gen.wrapping_add(1);
        self.policy_write_gen
            .store(self.session_policy_gen, Ordering::Release);
        let _policy_guard = self
            .policy_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut store = PowrProfSchemeStore::new();
        let outcome = apply_processor_policy(
            &self.store,
            &mut self.session_policy,
            request,
            cpu_topology(),
            &mut store,
            || true,
        );
        drop(_policy_guard);
        match self.report_processor_policy(outcome) {
            Ok(result) => result.is_none_or(|r| r.success && r.readback_verified),
            Err(_) => false,
        }
    }

    /// Releases owned frequency caps once the Intel EPO override has been restored.
    pub(super) fn restore_owned_processor_frequency(&mut self) -> Result<(), String> {
        if self.simulate_mode {
            return Ok(());
        }
        self.session_policy_gen = self.session_policy_gen.wrapping_add(1);
        self.policy_write_gen
            .store(self.session_policy_gen, Ordering::Release);
        let _policy_guard = self
            .policy_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut store = PowrProfSchemeStore::new();
        let outcome =
            restore_processor_frequency(&self.store, &mut self.session_policy, &mut store);
        drop(_policy_guard);
        match self.report_processor_policy(outcome)? {
            Some(result) if !result.success => Err(result.summary),
            _ => Ok(()),
        }
    }

    fn report_processor_policy(&self, outcome: PolicyOutcome) -> PolicyOutcome {
        match &outcome {
            Ok(Some(result)) if !result.warnings.is_empty() => {
                let message = format!("[ProcessorPolicy] {}", result.warnings.join(" "));
                if result.success {
                    self.log.logger().info(&message);
                } else {
                    self.log.logger().warn(&message);
                }
            }
            Err(err) => self.log.logger().error(&format!(
                "Processor policy ownership could not be saved: {err}"
            )),
            _ => {}
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_core::cpu::windows_policy::{
        BALANCED_SCHEME_GUID, BOOST_MODE_GUID, MAX_FREQUENCY_CLASS1_GUID, MAX_FREQUENCY_GUID,
    };
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Default)]
    struct FakeSchemeStore {
        values: BTreeMap<(u128, u128), (u32, u32)>,
        writes: usize,
        fail_refresh: bool,
    }

    impl FakeSchemeStore {
        fn seeded(class1: (u32, u32), class0: (u32, u32)) -> Self {
            let mut store = Self::default();
            store
                .values
                .insert((BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID), class1);
            store
                .values
                .insert((BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID), class0);
            store
                .values
                .insert((BALANCED_SCHEME_GUID, BOOST_MODE_GUID), (2, 2));
            store
        }

        fn get(&self, setting: u128) -> (u32, u32) {
            self.values[&(BALANCED_SCHEME_GUID, setting)]
        }
    }

    impl PowerSchemeStore for FakeSchemeStore {
        fn active_scheme(&self) -> Option<u128> {
            Some(BALANCED_SCHEME_GUID)
        }
        fn effective_overlay_scheme(&self) -> Option<u128> {
            None
        }
        fn read_ac_dc(&self, scheme: u128, setting: u128) -> Option<(u32, u32)> {
            self.values.get(&(scheme, setting)).copied()
        }
        fn write_ac_dc(&mut self, scheme: u128, setting: u128, ac: u32, dc: u32) -> bool {
            self.writes += 1;
            self.values.insert((scheme, setting), (ac, dc));
            true
        }
        fn apply_active_scheme(&mut self, _scheme: u128) -> bool {
            !self.fail_refresh
        }
        fn is_intel_epo_active(&self) -> bool {
            false
        }
    }

    fn hybrid() -> CpuTopologyInfo {
        CpuTopologyInfo {
            total_logical_processors: 24,
            physical_cores: 16,
            efficiency_classes: vec![0, 1],
            core_count_by_class: BTreeMap::from([(0, 8), (1, 8)]),
        }
    }

    fn frequency(p_core: u32, e_core: u32) -> ProcessorPolicyRequest {
        ProcessorPolicyRequest {
            apply_enabled: true,
            p_core_max_frequency_mhz: Some(p_core),
            e_core_max_frequency_mhz: Some(e_core),
            boost_mode: None,
        }
    }

    fn temp_config_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_procpol_{tag}_{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("preysense.json")
    }

    fn open(path: &Path) -> ConfigurationStore {
        ConfigurationStore::open(path).expect("open store").0
    }

    fn persisted(config: &ConfigurationStore) -> Option<ProcessorPolicySnapshotState> {
        config.read(|cfg| cfg.session.processor_policy_snapshot.clone())
    }

    fn cleanup(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn guid_text_matches_dotnet_d_format() {
        assert_eq!(
            format_guid(MAX_FREQUENCY_CLASS1_GUID),
            "75b0ae3f-bce0-45a7-8c89-c9611c25e101"
        );
        assert_eq!(
            format_guid(BALANCED_SCHEME_GUID),
            "381b4222-f694-41f0-9685-ff5bb260df2e"
        );
        assert_eq!(
            parse_guid("BE337238-0D82-4146-A960-4F3749D470C7"),
            Some(BOOST_MODE_GUID)
        );
        for invalid in [
            "{be337238-0d82-4146-a960-4f3749d470c7}",
            "be3372380d824146a9604f3749d470c7",
            "be337238-0d82-4146-a960-4f3749d470cg",
            "be337238-0d82+4146-a960-4f3749d470c7",
            "",
        ] {
            assert_eq!(parse_guid(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn state_round_trips_in_csharp_shape_and_drops_invalid_entries() {
        let mut snapshot = ProcessorPolicySnapshot::default();
        snapshot.entries.insert(
            (BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID),
            (
                Some(OwnedPolicyValue {
                    original: 3200,
                    applied: 3600,
                    prior_applied: Some(3400),
                }),
                None,
            ),
        );
        snapshot.entries.insert(
            (BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID),
            (
                None,
                Some(OwnedPolicyValue {
                    original: 0,
                    applied: 4900,
                    prior_applied: None,
                }),
            ),
        );
        let state = snapshot_to_state(Some(&snapshot)).expect("owned state");
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            serde_json::json!({
                "Entries": [
                    {
                        "Scheme": "381b4222-f694-41f0-9685-ff5bb260df2e",
                        "Setting": "75b0ae3f-bce0-45a7-8c89-c9611c25e100",
                        "Ac": { "Original": 3200, "Applied": 3600, "PriorApplied": 3400 }
                    },
                    {
                        "Scheme": "381b4222-f694-41f0-9685-ff5bb260df2e",
                        "Setting": "75b0ae3f-bce0-45a7-8c89-c9611c25e101",
                        "Dc": { "Original": 0, "Applied": 4900 }
                    }
                ]
            })
        );
        assert_eq!(snapshot_from_state(Some(&state)), Some(snapshot));

        let mut noisy = state.clone();
        noisy.entries.push(ProcessorPolicySnapshotEntryState {
            scheme: "00000000-0000-0000-0000-000000000000".into(),
            setting: format_guid(BOOST_MODE_GUID),
            ac: owned_to_state(Some(OwnedPolicyValue {
                original: 1,
                applied: 2,
                prior_applied: None,
            })),
            dc: None,
        });
        noisy.entries.push(ProcessorPolicySnapshotEntryState {
            scheme: format_guid(BALANCED_SCHEME_GUID),
            setting: format_guid(BOOST_MODE_GUID),
            ac: None,
            dc: None,
        });
        noisy.entries.push(ProcessorPolicySnapshotEntryState {
            scheme: "not-a-guid".into(),
            setting: format_guid(BOOST_MODE_GUID),
            ac: state.entries[0].ac.clone(),
            dc: None,
        });
        let cleaned = snapshot_from_state(Some(&noisy)).expect("valid entries kept");
        assert_eq!(snapshot_to_state(Some(&cleaned)), Some(state));

        let empty = ProcessorPolicySnapshotState::default();
        assert_eq!(snapshot_from_state(Some(&empty)), None);
        assert_eq!(
            snapshot_to_state(Some(&ProcessorPolicySnapshot::default())),
            None
        );
        let refresh_only = ProcessorPolicySnapshotState {
            entries: Vec::new(),
            refresh_pending: true,
        };
        let pending = snapshot_from_state(Some(&refresh_only)).expect("pending refresh");
        assert!(pending.refresh_pending && pending.entries.is_empty());
        assert_eq!(snapshot_to_state(Some(&pending)), Some(refresh_only));
    }

    #[test]
    fn disabled_policy_without_ownership_is_a_no_op() {
        let path = temp_config_path("noop");
        let config = open(&path);
        let mut store = FakeSchemeStore::seeded((4500, 3500), (3200, 2600));
        let mut snapshot = None;
        let outcome = apply_processor_policy(
            &config,
            &mut snapshot,
            &ProcessorPolicyRequest::default(),
            &hybrid(),
            &mut store,
            || true,
        );
        assert_eq!(outcome, Ok(None));
        assert_eq!(store.writes, 0);
        assert!(snapshot.is_none());
        assert!(persisted(&config).is_none());
        cleanup(&path);
    }

    fn interrupted_session_restart(mode_has_policy: bool) {
        let path = temp_config_path(if mode_has_policy {
            "restart_mode"
        } else {
            "restart"
        });
        let mut store = FakeSchemeStore::seeded((4500, 3500), (3200, 2600));
        {
            let config = open(&path);
            let mut snapshot = None;
            if mode_has_policy {
                let mode = apply_processor_policy(
                    &config,
                    &mut snapshot,
                    &frequency(4400, 3100),
                    &hybrid(),
                    &mut store,
                    || true,
                );
                assert!(mode.unwrap().unwrap().success);
            }
            let game = apply_processor_policy(
                &config,
                &mut snapshot,
                &frequency(4900, 3600),
                &hybrid(),
                &mut store,
                || true,
            );
            assert!(game.unwrap().unwrap().success);
            assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (4900, 4900));
            assert_eq!(store.get(MAX_FREQUENCY_GUID), (3600, 3600));
            assert!(persisted(&config).is_some());
            // The process ends here without restoring the game policy.
        }

        let config = open(&path);
        let state = persisted(&config).expect("ownership survives restart");
        let class1 = state
            .entries
            .iter()
            .find(|e| e.setting == format_guid(MAX_FREQUENCY_CLASS1_GUID))
            .expect("P-core entry");
        assert_eq!(class1.scheme, format_guid(BALANCED_SCHEME_GUID));
        assert_eq!(
            class1.ac.as_ref().map(|v| (v.original, v.applied)),
            Some((4500, 4900))
        );
        assert_eq!(
            class1.dc.as_ref().map(|v| (v.original, v.applied)),
            Some((3500, 4900))
        );

        let mut snapshot = None;
        let request = if mode_has_policy {
            frequency(4400, 3100)
        } else {
            ProcessorPolicyRequest::default()
        };
        let startup =
            apply_processor_policy(&config, &mut snapshot, &request, &hybrid(), &mut store, || true);
        assert!(startup.unwrap().unwrap().success);
        if mode_has_policy {
            assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (4400, 4400));
            assert_eq!(store.get(MAX_FREQUENCY_GUID), (3100, 3100));
            assert!(persisted(&config).is_some());
            // The baseline captured before the interrupted game is still restorable.
            let disabled = apply_processor_policy(
                &config,
                &mut snapshot,
                &ProcessorPolicyRequest::default(),
                &hybrid(),
                &mut store,
                || true,
            );
            assert!(disabled.unwrap().unwrap().success);
        }
        assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (4500, 3500));
        assert_eq!(store.get(MAX_FREQUENCY_GUID), (3200, 2600));
        assert!(snapshot.is_none());
        assert!(persisted(&config).is_none());
        drop(config);
        assert!(persisted(&open(&path)).is_none());
        cleanup(&path);
    }

    #[test]
    fn interrupted_session_across_restart_restores_persisted_baseline() {
        interrupted_session_restart(false);
    }

    #[test]
    fn interrupted_session_across_restart_reapplies_mode_and_keeps_baseline() {
        interrupted_session_restart(true);
    }

    #[test]
    fn persisted_refresh_is_retried_and_in_memory_ownership_still_restores() {
        let path = temp_config_path("refresh");
        let config = open(&path);
        let refresh_only = ProcessorPolicySnapshotState {
            entries: Vec::new(),
            refresh_pending: true,
        };
        config
            .update(|cfg| cfg.session.processor_policy_snapshot = Some(refresh_only.clone()))
            .expect("seed refresh");
        let mut store = FakeSchemeStore::seeded((0, 0), (0, 0));
        store.fail_refresh = true;
        let mut snapshot = None;
        let failed = apply_processor_policy(
            &config,
            &mut snapshot,
            &ProcessorPolicyRequest::default(),
            &hybrid(),
            &mut store,
            || true,
        );
        assert!(!failed.unwrap().unwrap().success);
        assert_eq!(persisted(&config), Some(refresh_only));

        store.fail_refresh = false;
        let retried = apply_processor_policy(
            &config,
            &mut snapshot,
            &ProcessorPolicyRequest::default(),
            &hybrid(),
            &mut store,
            || true,
        );
        assert!(retried.unwrap().unwrap().success);
        assert!(snapshot.is_none());
        assert!(persisted(&config).is_none());
        assert_eq!(store.writes, 0);

        let applied = apply_processor_policy(
            &config,
            &mut snapshot,
            &frequency(4200, 0),
            &hybrid(),
            &mut store,
            || true,
        );
        assert!(applied.unwrap().unwrap().success);
        assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (4200, 4200));
        config
            .update(|cfg| cfg.session.processor_policy_snapshot = None)
            .expect("drop persisted state");
        let restored = apply_processor_policy(
            &config,
            &mut snapshot,
            &ProcessorPolicyRequest::default(),
            &hybrid(),
            &mut store,
            || true,
        );
        assert!(restored.unwrap().unwrap().success);
        assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (0, 0));
        assert!(persisted(&config).is_none());
        cleanup(&path);
    }

    #[test]
    fn frequency_restore_keeps_boost_ownership_persisted() {
        let path = temp_config_path("frequency");
        let config = open(&path);
        let mut store = FakeSchemeStore::seeded((5, 4), (5, 4));
        let mut snapshot = None;
        assert_eq!(
            restore_processor_frequency(&config, &mut snapshot, &mut store),
            Ok(None)
        );
        assert_eq!(store.writes, 0);

        let request = ProcessorPolicyRequest {
            boost_mode: Some(4),
            ..frequency(4800, 4200)
        };
        let applied = apply_processor_policy(
            &config,
            &mut snapshot,
            &request,
            &hybrid(),
            &mut store,
            || true,
        );
        assert!(applied.unwrap().unwrap().success);

        // A restart between the apply and the Intel EPO restore keeps ownership on disk.
        drop(config);
        let config = open(&path);
        let mut snapshot = None;
        let restored = restore_processor_frequency(&config, &mut snapshot, &mut store);
        assert!(restored.unwrap().unwrap().success);
        assert_eq!(store.get(MAX_FREQUENCY_CLASS1_GUID), (5, 4));
        assert_eq!(store.get(MAX_FREQUENCY_GUID), (5, 4));
        assert_eq!(store.get(BOOST_MODE_GUID), (4, 4));
        let state = persisted(&config).expect("boost still owned");
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].setting, format_guid(BOOST_MODE_GUID));
        cleanup(&path);
    }
}
