//! Production Win32 PowrProf [`PowerSchemeStore`] matching `PowrProfSchemeStore` in
//! `WindowsProcessorPolicy.cs`. Reads and writes processor AC/DC indexes, refreshes the
//! active scheme, and detects Intel EPO using the same service, personality, and
//! non-zero AC frequency safeguards.

use std::fmt;
use std::sync::OnceLock;

use preysense_driver::epo::{
    DEFAULT_DRIVER_DATA_PATH, DEFAULT_DRIVER_STORE_ROOT, EpoStateStore, IntelDttServiceController,
    IntelEpoOverrideService, IntelEpoOverrideState, WindowsIntelDttServiceController,
};
use preysense_platform::win32::{OwnedLibrary, to_wide_null};
use preysense_platform::windows::Win32::Foundation::{HLOCAL, LocalFree};
use preysense_platform::windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValue, PowerReadACValueIndex, PowerReadDCValueIndex,
    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use preysense_platform::windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};
use preysense_platform::windows_core::{GUID, PCWSTR};

use super::{
    BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, MAX_FREQUENCY_CLASS2_GUID, MAX_FREQUENCY_GUID,
    NO_SUBGROUP_GUID, POWER_SCHEME_PERSONALITY_GUID, PROCESSOR_SUBGROUP_GUID, PowerSchemeStore,
};

type OverlayQueryFn = unsafe extern "system" fn(*mut GUID) -> u32;

struct OverlayApi {
    _library: OwnedLibrary,
    query: OverlayQueryFn,
}

/// Production [`PowerSchemeStore`] backed by `powrprof.dll`, with optional mock injection.
pub struct PowrProfSchemeStore {
    scheme_store: Option<Box<dyn PowerSchemeStore>>,
    is_service_running: Box<dyn Fn(&str) -> bool>,
    is_epo_configured: Box<dyn Fn() -> Option<bool>>,
}

impl fmt::Debug for PowrProfSchemeStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PowrProfSchemeStore")
            .field("mocked", &self.scheme_store.is_some())
            .finish()
    }
}

impl Default for PowrProfSchemeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PowrProfSchemeStore {
    /// Live PowrProf store. Construction performs no hardware I/O.
    pub fn new() -> Self {
        Self {
            scheme_store: None,
            is_service_running: Box::new(query_service_running),
            is_epo_configured: Box::new(default_epo_configured),
        }
    }

    /// Live PowrProf store with a caller-supplied Intel EPO policy probe.
    ///
    /// `None` means the policy file could not be classified; only `Some(false)` disables EPO.
    pub fn with_epo_configured(is_epo_configured: impl Fn() -> Option<bool> + 'static) -> Self {
        Self {
            scheme_store: None,
            is_service_running: Box::new(query_service_running),
            is_epo_configured: Box::new(is_epo_configured),
        }
    }

    /// Test and host seam matching the C# internal `PowrProfSchemeStore` constructor.
    pub fn with_scheme_store(
        scheme_store: Box<dyn PowerSchemeStore>,
        is_service_running: impl Fn(&str) -> bool + 'static,
        is_epo_configured: impl Fn() -> Option<bool> + 'static,
    ) -> Self {
        Self {
            scheme_store: Some(scheme_store),
            is_service_running: Box::new(is_service_running),
            is_epo_configured: Box::new(is_epo_configured),
        }
    }

    fn live_active_scheme() -> Option<u128> {
        let mut pointer: *mut GUID = std::ptr::null_mut();
        // SAFETY: `pointer` is a valid out-parameter; PowrProf allocates the GUID on success.
        let error = unsafe { PowerGetActiveScheme(None, &mut pointer) };
        if pointer.is_null() {
            return None;
        }
        // SAFETY: `pointer` is a live PowrProf allocation holding one GUID.
        let scheme = unsafe { *pointer }.to_u128();
        // SAFETY: Balances the PowrProf allocation returned by `PowerGetActiveScheme`.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(pointer.cast())));
        }
        error.is_ok().then_some(scheme)
    }

    fn live_overlay_scheme() -> Option<u128> {
        let query = overlay_query_fn()?;
        let mut guid = GUID::zeroed();
        // SAFETY: `query` is a resolved PowrProf overlay export and `guid` is writable.
        let error = unsafe { query(&mut guid) };
        (error == 0).then_some(guid.to_u128())
    }

    fn live_read_ac_dc(scheme: u128, setting: u128) -> Option<(u32, u32)> {
        let scheme = GUID::from_u128(scheme);
        let subgroup = GUID::from_u128(PROCESSOR_SUBGROUP_GUID);
        let setting = GUID::from_u128(setting);
        let mut ac = 0u32;
        let mut dc = 0u32;
        // SAFETY: GUID locals and out-parameters remain valid for the duration of both reads.
        let ac_ok = unsafe {
            PowerReadACValueIndex(
                None,
                Some(&scheme),
                Some(&subgroup),
                Some(&setting),
                &mut ac,
            )
        }
        .is_ok();
        // SAFETY: Same GUID locals; DC index is an independent PowrProf read.
        let dc_ok = unsafe {
            PowerReadDCValueIndex(
                None,
                Some(&scheme),
                Some(&subgroup),
                Some(&setting),
                &mut dc,
            )
        } == 0;
        (ac_ok && dc_ok).then_some((ac, dc))
    }

    fn live_write_ac_dc(scheme: u128, setting: u128, ac: u32, dc: u32) -> bool {
        let scheme = GUID::from_u128(scheme);
        let subgroup = GUID::from_u128(PROCESSOR_SUBGROUP_GUID);
        let setting = GUID::from_u128(setting);
        // SAFETY: GUID locals remain valid; writes target the caller-supplied scheme indexes.
        let ac_error =
            unsafe { PowerWriteACValueIndex(None, &scheme, Some(&subgroup), Some(&setting), ac) };
        // SAFETY: Same GUID locals; DC is written even if the AC write failed, matching C#.
        let dc_error =
            unsafe { PowerWriteDCValueIndex(None, &scheme, Some(&subgroup), Some(&setting), dc) };
        ac_error.is_ok() && dc_error == 0
    }

    fn live_apply_active_scheme(scheme: u128) -> bool {
        let scheme = GUID::from_u128(scheme);
        // SAFETY: Reloads the currently selected plan; does not switch to a different scheme GUID
        // unless the caller already observed that GUID as active.
        unsafe { PowerSetActiveScheme(None, Some(&scheme)) }.is_ok()
    }

    fn live_scheme_personality(scheme: u128) -> Option<u128> {
        if scheme == BALANCED_SCHEME_GUID {
            return Some(BALANCED_SCHEME_GUID);
        }
        let scheme_guid = GUID::from_u128(scheme);
        let subgroup = GUID::from_u128(NO_SUBGROUP_GUID);
        let setting = GUID::from_u128(POWER_SCHEME_PERSONALITY_GUID);
        let mut buffer = [0u8; 16];
        let mut size = buffer.len() as u32;
        let mut value_type = 0u32;
        // SAFETY: `buffer` is 16 writable bytes; PowrProf writes the personality GUID on success.
        let error = unsafe {
            PowerReadACValue(
                None,
                Some(&scheme_guid),
                Some(&subgroup),
                Some(&setting),
                Some(&mut value_type),
                Some(buffer.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if error.is_err() || size != 16 {
            return None;
        }
        Some(guid_from_windows_bytes(buffer).to_u128())
    }

    fn has_non_zero_ac_setting(&self, scheme: u128, setting: u128) -> bool {
        self.read_ac_dc(scheme, setting)
            .is_some_and(|(ac, _)| ac > 0)
    }
}

impl PowerSchemeStore for PowrProfSchemeStore {
    fn active_scheme(&self) -> Option<u128> {
        if let Some(store) = self.scheme_store.as_ref() {
            return store.active_scheme();
        }
        Self::live_active_scheme()
    }

    fn effective_overlay_scheme(&self) -> Option<u128> {
        if let Some(store) = self.scheme_store.as_ref() {
            return store.effective_overlay_scheme();
        }
        Self::live_overlay_scheme()
    }

    fn read_ac_dc(&self, scheme: u128, setting: u128) -> Option<(u32, u32)> {
        if let Some(store) = self.scheme_store.as_ref() {
            return store.read_ac_dc(scheme, setting);
        }
        Self::live_read_ac_dc(scheme, setting)
    }

    fn write_ac_dc(&mut self, scheme: u128, setting: u128, ac: u32, dc: u32) -> bool {
        if let Some(store) = self.scheme_store.as_mut() {
            return store.write_ac_dc(scheme, setting, ac, dc);
        }
        Self::live_write_ac_dc(scheme, setting, ac, dc)
    }

    fn apply_active_scheme(&mut self, scheme: u128) -> bool {
        if let Some(store) = self.scheme_store.as_mut() {
            return store.apply_active_scheme(scheme);
        }
        Self::live_apply_active_scheme(scheme)
    }

    fn is_intel_epo_active(&self) -> bool {
        // ipfsvc hosts the PowrProf writer and dptftcs drives Intel DTT EPO.
        // EPO applies only to Balanced-personality schemes with a non-zero AC frequency cap.
        if !(self.is_service_running)("ipfsvc")
            || !(self.is_service_running)("dptftcs")
            || (self.is_epo_configured)() == Some(false)
        {
            return false;
        }

        let Some(active_scheme) = self.active_scheme() else {
            return false;
        };
        let is_balanced = active_scheme == BALANCED_SCHEME_GUID
            || self.scheme_personality(active_scheme) == Some(BALANCED_SCHEME_GUID);
        if !is_balanced {
            return false;
        }

        self.has_non_zero_ac_setting(active_scheme, MAX_FREQUENCY_GUID)
            || self.has_non_zero_ac_setting(active_scheme, MAX_FREQUENCY_CLASS1_GUID)
            || self.has_non_zero_ac_setting(active_scheme, MAX_FREQUENCY_CLASS2_GUID)
    }

    fn scheme_personality(&self, scheme: u128) -> Option<u128> {
        if let Some(store) = self.scheme_store.as_ref() {
            return store.scheme_personality(scheme);
        }
        Self::live_scheme_personality(scheme)
    }
}

fn guid_from_windows_bytes(bytes: [u8; 16]) -> GUID {
    GUID {
        data1: u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
        data2: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
        data3: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
        data4: bytes[8..16].try_into().unwrap(),
    }
}

fn overlay_query_fn() -> Option<OverlayQueryFn> {
    static API: OnceLock<Option<OverlayApi>> = OnceLock::new();
    API.get_or_init(|| {
        let library = OwnedLibrary::load_system("powrprof.dll").ok()?;
        let symbol = library
            .get_proc_address("PowerGetEffectiveOverlayScheme")
            .or_else(|| library.get_proc_address("PowerGetActualOverlayScheme"))?;
        // SAFETY: The resolved export matches `DWORD (*)(GUID *)` and the library stays loaded.
        let query = unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, OverlayQueryFn>(symbol)
        };
        Some(OverlayApi {
            _library: library,
            query,
        })
    })
    .as_ref()
    .map(|api| api.query)
}

type RawProc = unsafe extern "system" fn() -> isize;
type UserPowerModeGetFn = unsafe extern "system" fn(*mut GUID) -> u32;
type UserPowerModeSetFn = unsafe extern "system" fn(*const GUID) -> u32;
type OverlaySetFn = unsafe extern "system" fn(GUID) -> u32;

struct PowerModeApi {
    _library: OwnedLibrary,
    get_ac: Option<UserPowerModeGetFn>,
    get_dc: Option<UserPowerModeGetFn>,
    set_ac: Option<UserPowerModeSetFn>,
    set_dc: Option<UserPowerModeSetFn>,
    set_overlay: Option<OverlaySetFn>,
}

fn power_mode_api() -> Option<&'static PowerModeApi> {
    static API: OnceLock<Option<PowerModeApi>> = OnceLock::new();
    API.get_or_init(|| {
        let library = OwnedLibrary::load_system("powrprof.dll").ok()?;
        // SAFETY: Each export matches the transmuted signature and the library stays loaded.
        unsafe {
            Some(PowerModeApi {
                get_ac: library
                    .get_proc_address("PowerGetUserConfiguredACPowerMode")
                    .map(|f| std::mem::transmute::<RawProc, UserPowerModeGetFn>(f)),
                get_dc: library
                    .get_proc_address("PowerGetUserConfiguredDCPowerMode")
                    .map(|f| std::mem::transmute::<RawProc, UserPowerModeGetFn>(f)),
                set_ac: library
                    .get_proc_address("PowerSetUserConfiguredACPowerMode")
                    .map(|f| std::mem::transmute::<RawProc, UserPowerModeSetFn>(f)),
                set_dc: library
                    .get_proc_address("PowerSetUserConfiguredDCPowerMode")
                    .map(|f| std::mem::transmute::<RawProc, UserPowerModeSetFn>(f)),
                set_overlay: library
                    .get_proc_address("PowerSetActiveOverlayScheme")
                    .map(|f| std::mem::transmute::<RawProc, OverlaySetFn>(f)),
                _library: library,
            })
        }
    })
    .as_ref()
}

/// Windows 11 power mode (Settings > System > Power > Power mode) exports, matching
/// `WindowsPowerModeService.cs`. `None` means the export is missing on this Windows build.
impl PowrProfSchemeStore {
    /// User-configured power mode for AC (`ac`) or DC, or the Win32 error code.
    pub fn user_configured_power_mode(ac: bool) -> Option<Result<u128, u32>> {
        let api = power_mode_api()?;
        let get = if ac { api.get_ac } else { api.get_dc }?;
        let mut guid = GUID::zeroed();
        // SAFETY: `get` is a resolved PowrProf export and `guid` is writable.
        let error = unsafe { get(&mut guid) };
        Some(if error == 0 { Ok(guid.to_u128()) } else { Err(error) })
    }

    /// Writes the user-configured power mode for AC (`ac`) or DC; returns the Win32 error code.
    pub fn set_user_configured_power_mode(ac: bool, mode: u128) -> Option<u32> {
        let api = power_mode_api()?;
        let set = if ac { api.set_ac } else { api.set_dc }?;
        let guid = GUID::from_u128(mode);
        // SAFETY: `set` is a resolved PowrProf export and `guid` outlives the call.
        Some(unsafe { set(&guid) })
    }

    /// Activates a power mode overlay on builds without per-source power modes.
    pub fn set_active_overlay_scheme(mode: u128) -> Option<u32> {
        let set = power_mode_api()?.set_overlay?;
        // SAFETY: `set` is a resolved PowrProf export taking the GUID by value.
        Some(unsafe { set(GUID::from_u128(mode)) })
    }
}

fn query_service_running(service_name: &str) -> bool {
    // SAFETY: Null machine/database selects the local SCM with read-only connect access.
    let Ok(scm) = (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return false;
    };
    let Some(scm) = ScHandleGuard::new(scm) else {
        return false;
    };

    let wide_name = to_wide_null(service_name);
    // SAFETY: `scm` is valid and `wide_name` is NUL-terminated for the call duration.
    let svc = unsafe { OpenServiceW(scm.raw(), PCWSTR(wide_name.as_ptr()), SERVICE_QUERY_STATUS) };
    let Ok(svc) = svc else {
        return false;
    };
    let Some(svc) = ScHandleGuard::new(svc) else {
        return false;
    };

    let mut status = SERVICE_STATUS::default();
    // SAFETY: `svc` is a valid service handle and `status` is writable stack storage.
    if unsafe { QueryServiceStatus(svc.raw(), &mut status) }.is_err() {
        return false;
    }
    status.dwCurrentState == SERVICE_RUNNING
}

struct ScHandleGuard(SC_HANDLE);

impl ScHandleGuard {
    fn new(handle: SC_HANDLE) -> Option<Self> {
        (!handle.is_invalid()).then_some(Self(handle))
    }

    fn raw(&self) -> SC_HANDLE {
        self.0
    }
}

impl Drop for ScHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid handle returned by OpenSCManagerW/OpenServiceW.
            let _ = unsafe { CloseServiceHandle(self.0) };
        }
    }
}

#[derive(Debug)]
struct NullEpoStateStore;

impl EpoStateStore for NullEpoStateStore {
    fn load(&self) -> Option<IntelEpoOverrideState> {
        None
    }

    fn save(&self, _state: Option<IntelEpoOverrideState>) {}
}

fn default_epo_configured() -> Option<bool> {
    let service = IntelEpoOverrideService::new(
        DEFAULT_DRIVER_DATA_PATH.into(),
        DEFAULT_DRIVER_STORE_ROOT.into(),
        Box::new(NullEpoStateStore),
        Box::new(WindowsIntelDttServiceController),
    );
    WindowsIntelDttServiceController
        .is_epo_policy_loaded()
        .or_else(|| service.read_configured_epo_policy(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::windows_policy::{
        BOOST_MODE_GUID, CpuTopologyInfo, HIGH_PERFORMANCE_SCHEME_GUID, OVERLAY_EFFICIENCY_GUID,
        OVERLAY_PERFORMANCE_GUID, ProcessorPolicyRequest, WindowsProcessorPolicy,
    };
    use std::collections::BTreeMap;

    struct FakeSchemeStore {
        active: u128,
        overlay: Option<u128>,
        personality: Option<u128>,
        values: BTreeMap<(u128, u128), (u32, u32)>,
        fail_class1_dc: bool,
    }

    impl FakeSchemeStore {
        fn new(active: u128) -> Self {
            Self {
                active,
                overlay: None,
                personality: None,
                values: BTreeMap::new(),
                fail_class1_dc: false,
            }
        }

        fn seed(&mut self, scheme: u128, setting: u128, ac: u32, dc: u32) {
            self.values.insert((scheme, setting), (ac, dc));
        }

        fn seed_standard(&mut self, scheme: u128, ac: u32, dc: u32) {
            self.seed(scheme, MAX_FREQUENCY_GUID, ac, dc);
            self.seed(scheme, MAX_FREQUENCY_CLASS1_GUID, ac, dc);
            self.seed(scheme, BOOST_MODE_GUID, ac, dc);
        }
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
            if self.fail_class1_dc && setting == MAX_FREQUENCY_CLASS1_GUID {
                let existing_dc = self
                    .values
                    .get(&(scheme, setting))
                    .map(|pair| pair.1)
                    .unwrap_or(0);
                self.values.insert((scheme, setting), (ac, existing_dc));
                return false;
            }
            self.values.insert((scheme, setting), (ac, dc));
            true
        }
        fn apply_active_scheme(&mut self, scheme: u128) -> bool {
            self.active == scheme
        }
        fn is_intel_epo_active(&self) -> bool {
            false
        }
        fn scheme_personality(&self, scheme: u128) -> Option<u128> {
            Some(self.personality.unwrap_or(scheme))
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

    fn wrap(
        backing: FakeSchemeStore,
        services_running: bool,
        epo_configured: Option<bool>,
    ) -> PowrProfSchemeStore {
        PowrProfSchemeStore::with_scheme_store(
            Box::new(backing),
            move |_| services_running,
            move || epo_configured,
        )
    }

    fn wrap_named_services(
        backing: FakeSchemeStore,
        running: &'static [&'static str],
        epo_configured: Option<bool>,
    ) -> PowrProfSchemeStore {
        PowrProfSchemeStore::with_scheme_store(
            Box::new(backing),
            move |name| running.contains(&name),
            move || epo_configured,
        )
    }

    #[test]
    fn intel_epo_requires_both_services_balanced_personality_and_non_zero_ac() {
        let mut balanced = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        balanced.seed_standard(BALANCED_SCHEME_GUID, 50, 75);

        let only_ipfsvc = wrap_named_services(balanced_clone(&balanced), &["ipfsvc"], None);
        assert!(!only_ipfsvc.is_intel_epo_active());

        let only_dptftcs = wrap_named_services(balanced_clone(&balanced), &["dptftcs"], None);
        assert!(!only_dptftcs.is_intel_epo_active());

        let mut high_perf = FakeSchemeStore::new(HIGH_PERFORMANCE_SCHEME_GUID);
        high_perf.personality = Some(HIGH_PERFORMANCE_SCHEME_GUID);
        high_perf.seed_standard(HIGH_PERFORMANCE_SCHEME_GUID, 50, 75);
        assert!(!wrap(high_perf, true, None).is_intel_epo_active());

        let custom_high = 0x11111111_2222_3333_4444_555555555555;
        let mut custom_high_perf = FakeSchemeStore::new(custom_high);
        custom_high_perf.personality = Some(HIGH_PERFORMANCE_SCHEME_GUID);
        custom_high_perf.seed_standard(custom_high, 50, 75);
        assert!(!wrap(custom_high_perf, true, None).is_intel_epo_active());

        let mut zero_balanced = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        zero_balanced.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID, 0, 0);
        zero_balanced.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 0, 0);
        assert!(!wrap(zero_balanced, true, None).is_intel_epo_active());

        let mut freq_only = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        freq_only.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 3800, 0);
        assert!(wrap(freq_only, true, None).is_intel_epo_active());

        let mut apo_backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        apo_backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 3800, 0);
        assert!(!wrap(apo_backing, true, Some(false)).is_intel_epo_active());

        let custom_balanced = 0xaaaaaaaa_bbbb_cccc_dddd_eeeeeeeeeeee;
        let mut custom = FakeSchemeStore::new(custom_balanced);
        custom.personality = Some(BALANCED_SCHEME_GUID);
        custom.seed(custom_balanced, MAX_FREQUENCY_CLASS1_GUID, 4200, 0);
        assert!(wrap(custom, true, None).is_intel_epo_active());
    }

    fn balanced_clone(store: &FakeSchemeStore) -> FakeSchemeStore {
        FakeSchemeStore {
            active: store.active,
            overlay: store.overlay,
            personality: store.personality,
            values: store.values.clone(),
            fail_class1_dc: store.fail_class1_dc,
        }
    }

    #[test]
    fn mocked_store_applies_and_restores_distinct_ac_dc_including_overlay() {
        for overlay in [OVERLAY_EFFICIENCY_GUID, OVERLAY_PERFORMANCE_GUID] {
            let mut backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
            backing.overlay = Some(overlay);
            backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 4600, 2900);
            backing.seed(BALANCED_SCHEME_GUID, BOOST_MODE_GUID, 1, 2);
            backing.seed(overlay, MAX_FREQUENCY_CLASS1_GUID, 4900, 3100);

            let mut store = wrap(backing, false, None);
            let mut snapshot = None;
            let apply = WindowsProcessorPolicy::apply(
                &ProcessorPolicyRequest {
                    apply_enabled: true,
                    p_core_max_frequency_mhz: Some(3700),
                    boost_mode: Some(4),
                    ..Default::default()
                },
                &hybrid(),
                &mut store,
                &mut snapshot,
            );
            assert!(apply.success, "{:?}", apply.warnings);
            assert!(apply.readback_verified);
            assert_eq!(
                store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID),
                Some((3700, 3700))
            );
            assert_eq!(
                store.read_ac_dc(BALANCED_SCHEME_GUID, BOOST_MODE_GUID),
                Some((4, 4))
            );
            assert_eq!(
                store.read_ac_dc(overlay, MAX_FREQUENCY_CLASS1_GUID),
                Some((3700, 3700))
            );
            assert_eq!(store.read_ac_dc(overlay, BOOST_MODE_GUID), None);

            let restore = WindowsProcessorPolicy::restore_all(&mut store, &mut snapshot);
            assert!(restore.success, "{:?}", restore.warnings);
            assert!(snapshot.is_none());
            assert_eq!(
                store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID),
                Some((4600, 2900))
            );
            assert_eq!(
                store.read_ac_dc(BALANCED_SCHEME_GUID, BOOST_MODE_GUID),
                Some((1, 2))
            );
            assert_eq!(
                store.read_ac_dc(overlay, MAX_FREQUENCY_CLASS1_GUID),
                Some((4900, 3100))
            );
        }
    }

    #[test]
    fn restore_preserves_external_ac_dc_edits() {
        let mut backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 4800, 3200);
        backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID, 3600, 2400);
        let mut store = wrap(backing, false, None);
        let mut snapshot = None;
        let apply = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(3600),
                e_core_max_frequency_mhz: Some(2800),
                ..Default::default()
            },
            &hybrid(),
            &mut store,
            &mut snapshot,
        );
        assert!(apply.success);

        assert!(store.write_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 5100, 2500));
        assert!(store.write_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID, 4000, 2800));

        let restore = WindowsProcessorPolicy::restore_all(&mut store, &mut snapshot);
        assert!(restore.success);
        assert!(snapshot.is_none());
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID),
            Some((5100, 2500))
        );
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID),
            Some((4000, 2400))
        );
    }

    #[test]
    fn partial_write_failure_is_reported_through_powrprof_wrapper() {
        let mut backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 4800, 3200);
        backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID, 3600, 2400);
        backing.fail_class1_dc = true;
        let mut store = wrap(backing, false, None);
        let mut snapshot = None;
        let result = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(3600),
                e_core_max_frequency_mhz: Some(2800),
                ..Default::default()
            },
            &hybrid(),
            &mut store,
            &mut snapshot,
        );
        assert!(!result.success);
        assert!(!result.readback_verified);
        assert!(
            result
                .warnings
                .iter()
                .any(|w| preysense_defs::contains_ignore_ascii_case(w, "partial or failed write"))
        );
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID),
            Some((2800, 2800))
        );
    }

    #[test]
    fn frequency_restore_leaves_boost_owned() {
        let mut backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        backing.seed_standard(BALANCED_SCHEME_GUID, 5, 4);
        let mut store = wrap(backing, false, None);
        let mut snapshot = None;
        let apply = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(4800),
                e_core_max_frequency_mhz: Some(4200),
                boost_mode: Some(2),
            },
            &hybrid(),
            &mut store,
            &mut snapshot,
        );
        assert!(apply.success);

        let restored = WindowsProcessorPolicy::restore_frequency(&mut store, &mut snapshot);
        assert!(restored.success);
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID),
            Some((5, 4))
        );
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, MAX_FREQUENCY_GUID),
            Some((5, 4))
        );
        assert_eq!(
            store.read_ac_dc(BALANCED_SCHEME_GUID, BOOST_MODE_GUID),
            Some((2, 2))
        );
        assert!(WindowsProcessorPolicy::restore_all(&mut store, &mut snapshot).success);
        assert!(snapshot.is_none());
    }

    #[test]
    fn epo_conflict_flags_frequency_requests_only() {
        let mut backing = FakeSchemeStore::new(BALANCED_SCHEME_GUID);
        backing.seed_standard(BALANCED_SCHEME_GUID, 100, 100);
        backing.seed(BALANCED_SCHEME_GUID, MAX_FREQUENCY_CLASS1_GUID, 3800, 0);
        let mut store = wrap(backing, true, None);
        assert!(store.is_intel_epo_active());

        let mut snapshot = None;
        let freq = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                p_core_max_frequency_mhz: Some(4200),
                ..Default::default()
            },
            &hybrid(),
            &mut store,
            &mut snapshot,
        );
        assert!(freq.success);
        assert!(freq.intel_epo_conflict_detected);

        let boost = WindowsProcessorPolicy::apply(
            &ProcessorPolicyRequest {
                apply_enabled: true,
                boost_mode: Some(4),
                ..Default::default()
            },
            &hybrid(),
            &mut store,
            &mut snapshot,
        );
        assert!(boost.success);
        assert!(!boost.intel_epo_conflict_detected);
    }

    #[test]
    fn guid_bytes_round_trip_balanced_scheme() {
        let guid = GUID::from_u128(BALANCED_SCHEME_GUID);
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&guid.data1.to_le_bytes());
        bytes[4..6].copy_from_slice(&guid.data2.to_le_bytes());
        bytes[6..8].copy_from_slice(&guid.data3.to_le_bytes());
        bytes[8..16].copy_from_slice(&guid.data4);
        assert_eq!(
            guid_from_windows_bytes(bytes).to_u128(),
            BALANCED_SCHEME_GUID
        );
    }
}
