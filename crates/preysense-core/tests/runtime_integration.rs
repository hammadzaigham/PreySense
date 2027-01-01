//! End-to-end integration tests driving `HardwareCoordinator` + `ProductionHardwareBackend`
//! (via `HardwareRuntime`) over deterministic fake transports with zero real hardware access.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use preysense_contracts::lighting::{LightingRgb, LightingSinkKind};
use preysense_contracts::traits::LightingTransportSink;
use preysense_contracts::{
    BatteryCalibrationState, CommandEnvelope, CommandOutcome, FakeClock, FanCommand, GpuModeTile,
    GpuSensorSupply, HardwareBackend, HardwareCommand, PowerMode, PowerSourceKind, RequestId,
    RuntimeCapabilityState, StateGeneration, StepRecoveryKind, SubsystemLifecycleState,
    TelemetryDemand,
};
use preysense_core::battery::{
    BATTERY_SYSTEM_BATTERY, BatteryChargeLimitMode, BatteryConfigStore, BatteryDeviceHandle,
    BatteryHealthControlReading, BatteryHealthControlState, BatteryPowerReader, BatteryService,
    BatterySleepGuard, BatteryTelemetrySource, BatteryWmiTransport, RawBatteryStatus,
    SetBatteryHealthControlArgs, SystemPowerInfo,
};
use preysense_core::cpu::adapter_power_limit::ACTP_PHYSICAL_ADDRESS;
use preysense_core::display::{
    DisplayDeviceInfo, DisplayManager, DisplayMode, DisplayOsAdapter, DisplayWritePurpose,
    EXTERNAL_DISPLAY_PORT, PanelRoute,
};
use preysense_core::fans::controllers::{DirectEcBoostWmiAdapter, DirectEcFanBoostController};
use preysense_core::fans::coordinator::{
    CompassFanAdapter, FanHardwareAdapter, Neo16SMacanFanAdapter,
};
use preysense_core::fans::types::{
    FactoryFanTable, FanCurveProfile, FanFamilyId, FanReferenceIdentity,
};
use preysense_core::hardware_runtime::{
    BoxBatteryConfigStore, BoxBatterySleepGuard, BoxBatteryTelemetrySource, BoxBatteryWmiTransport,
    BoxDisplayOsAdapter, HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory,
    RuntimeSubsystems, SendWmiSession, SharedNvCplBackend, SharedNvapiThermalApi, SharedNvmlApi,
    ThreadedMtaWmiSession, open_production_runtime_lazy,
};
use preysense_driver::driver_abi::{
    CpuDriverBackend, DEFAULT_SERVICE_NAME, DriverBackend, DriverDeviceOps, DriverError,
    DriverServiceOwnership, FakeDriverDeviceOps, IOCTL_MSR_WRITE, IOCTL_PHYS_WRITE,
};
use preysense_driver::eram::{
    ERAM_PHN16S_71_BASE, ERM4_PHN16S_71_BASE, EUBC_OFFSET_FROM_ERAM,
    EcPowerInletTelemetrySelection, EramPowerReadingStatus,
};
use preysense_driver::msr::{
    CpuPowerLimitController, CpuProchotReadback, IntelTccTempMasks, MSR_PKG_ENERGY_STATUS,
    MSR_PKG_POWER_LIMIT, MSR_PLATFORM_INFO, MSR_RAPL_POWER_UNIT, MSR_TEMPERATURE_TARGET,
    PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT, TEMPERATURE_TARGET_LOCK_BIT,
};
use preysense_driver::scm::{DriverExtractor, PreySenseDriverService};
use preysense_gpu::dds::{DdsActiveMux, DdsDisplayMode, DdsStatus, NvCplBackend, NvCplSession};
use preysense_gpu::nvapi_thermal::{FakeNvapiThermalApi, NvapiThermalReader};
use preysense_gpu::nvml::{FakeNvmlApi, NvmlManager};
use preysense_gpu::nvpcf::GpuPowerCap;
use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D0, POWER_DEVICE_D3};
use preysense_gpu::raw_rm::{
    FakeRuntimeRecovery, NativeGpuPowerLimits, RuntimeObservation, RuntimeQualification,
    RuntimeState, RuntimeTransport, SleepSafePcfContext, SleepSafeWriteResult,
};
use preysense_lighting::audio::AudioSpectrum;
use preysense_lighting::effects::animated::SpectrumEffect;
use preysense_platform::wmi::{WmiError, WmiObject, WmiSession, WmiValue};

// ---------------------------------------------------------------------------
// Deterministic fake transports
// ---------------------------------------------------------------------------

struct FakeWmi {
    supported_mask: u8,
    current_mode: PowerMode,
    mux_firmware_byte: u8,
    overdrive_raw: u64,
    cool_boost_kind_reply: u64,
    cool_boost_state_reply: u64,
    cool_boost_set_status: u64,
    cool_boost_writes: Arc<AtomicUsize>,
    sysinfo_replies: HashMap<u64, u64>,
    sysinfo_calls: Arc<Mutex<Vec<u64>>>,
    misc_get_status_override: Option<u64>,
    mode_writes: Arc<AtomicUsize>,
    fan_behavior_writes: Arc<Mutex<Vec<u64>>>,
    mux_writes: Arc<Mutex<Vec<u64>>>,
    overdrive_writes: Arc<AtomicUsize>,
    total_calls: Arc<AtomicUsize>,
    fail_fan_behavior: Arc<AtomicBool>,
}

impl FakeWmi {
    fn new(mode: PowerMode) -> Self {
        Self {
            supported_mask: 0x73, // Eco (6), Turbo (5), Performance (4), Balanced (1), Quiet (0)
            current_mode: mode,
            mux_firmware_byte: 1, // Optimus
            overdrive_raw: 0,
            cool_boost_kind_reply: 1u64 << 16, // byte 2 == 1, status byte 0 == 0
            cool_boost_state_reply: 0,         // byte 1 == 0, status byte 0 == 0
            cool_boost_set_status: 0,
            cool_boost_writes: Arc::new(AtomicUsize::new(0)),
            sysinfo_replies: HashMap::new(),
            sysinfo_calls: Arc::new(Mutex::new(Vec::new())),
            misc_get_status_override: None,
            mode_writes: Arc::new(AtomicUsize::new(0)),
            fan_behavior_writes: Arc::new(Mutex::new(Vec::new())),
            mux_writes: Arc::new(Mutex::new(Vec::new())),
            overdrive_writes: Arc::new(AtomicUsize::new(0)),
            total_calls: Arc::new(AtomicUsize::new(0)),
            fail_fan_behavior: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl WmiSession for FakeWmi {
    fn namespace(&self) -> &str {
        r"root\wmi"
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        self.total_calls.fetch_add(1, Ordering::SeqCst);
        Err(WmiError::NotFound(object_path.to_string()))
    }

    fn exec_query(&mut self, _wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        self.total_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    fn exec_method(
        &mut self,
        _object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        self.total_calls.fetch_add(1, Ordering::SeqCst);
        let arg = inputs
            .first()
            .and_then(|(_, v)| v.as_u64())
            .unwrap_or_default();
        let mut out = WmiObject::default();
        match method_name {
            "GetGamingMiscSetting" => {
                let value = if let Some(override_val) = self.misc_get_status_override {
                    override_val
                } else {
                    match arg {
                        0x000A => (self.supported_mask as u64) << 8,
                        0x000B => (self.current_mode.to_wmi_byte() as u64) << 8,
                        0x0002 => (self.mux_firmware_byte as u64) << 8,
                        _ => 0,
                    }
                };
                out.properties
                    .insert("gmOutput".into(), WmiValue::U64(value));
            }
            "SetGamingMiscSetting" => {
                let selector = arg & 0xFF;
                let data = ((arg >> 8) & 0xFF) as u8;
                match selector {
                    0x0B => {
                        self.mode_writes.fetch_add(1, Ordering::SeqCst);
                        if let Some(m) = PowerMode::from_wmi_byte(data) {
                            self.current_mode = m;
                        }
                    }
                    0x02 => {
                        self.mux_writes.lock().unwrap().push(arg);
                        self.mux_firmware_byte = data;
                    }
                    _ => {}
                }
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            }
            "SetGamingFanBehavior" => {
                if self.fail_fan_behavior.load(Ordering::SeqCst) {
                    return Err(WmiError::Operation {
                        operation: "ExecMethod",
                        message: "simulated WMI fan behavior failure".into(),
                    });
                }
                self.fan_behavior_writes.lock().unwrap().push(arg);
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            }
            "GetGamingProfile" => {
                out.properties
                    .insert("gmOutput".into(), WmiValue::U64(self.overdrive_raw));
            }
            "SetGamingProfile" => {
                self.overdrive_writes.fetch_add(1, Ordering::SeqCst);
                self.overdrive_raw = arg & (1u64 << 48);
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            }
            "GetFunction" => {
                let value = match arg {
                    0x0007 => self.cool_boost_kind_reply,
                    0x0207 => self.cool_boost_state_reply,
                    _ => 0,
                };
                out.properties
                    .insert("uiOutput".into(), WmiValue::U64(value));
            }
            "SetFunction" => {
                self.cool_boost_writes.fetch_add(1, Ordering::SeqCst);
                if self.cool_boost_set_status == 0 {
                    let enabled = u64::from(arg == 0x10007);
                    self.cool_boost_state_reply = enabled << 8;
                }
                out.properties
                    .insert("uiOutput".into(), WmiValue::U64(self.cool_boost_set_status));
            }
            "GetGamingSysInfo" => {
                self.sysinfo_calls.lock().unwrap().push(arg);
                // Return non-zero firmware status (0x01) when unconfigured so tests do not
                // fabricate valid 0 RPM fan readings on missing sensors.
                let value = self.sysinfo_replies.get(&arg).copied().unwrap_or(0x01);
                out.properties.insert("gmOutput".into(), WmiValue::U64(value));
            }
            _ => {
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            }
        }
        Ok(out)
    }
}

#[derive(Debug)]
struct CountingRuntimeTransport {
    external_cap_before_write: Mutex<Option<u32>>,
    read_calls: AtomicUsize,
    last_allow_wake: Mutex<Option<bool>>,
    set_calls: AtomicUsize,
    clear_calls: AtomicUsize,
    sleep_set_calls: AtomicUsize,
    sleep_clear_calls: AtomicUsize,
    obs: Mutex<RuntimeObservation>,
}

impl CountingRuntimeTransport {
    fn new(pcf_mw: u32) -> Self {
        Self {
            external_cap_before_write: Mutex::new(None),
            read_calls: AtomicUsize::new(0),
            last_allow_wake: Mutex::new(None),
            set_calls: AtomicUsize::new(0),
            clear_calls: AtomicUsize::new(0),
            sleep_set_calls: AtomicUsize::new(0),
            sleep_clear_calls: AtomicUsize::new(0),
            obs: Mutex::new(RuntimeObservation {
                identity: "gpu0".into(),
                gpu_name: "RTX Test".into(),
                driver: "621.47".into(),
                vbios: "95.00".into(),
                maximum_watts: Some(150.0),
                raw_f7: None,
                f8: None,
                fe: None,
                enforced_watts: Some(115.0),
                draw_watts: None,
                temperature: None,
                qualification: RuntimeQualification {
                    can_write: true,
                    details: "ok".into(),
                    wire_contract_known: true,
                    pcf_initialization_status: None,
                },
                details: "test".into(),
                pcf_runtime_mw: Some(pcf_mw),
                minimum_watts: Some(15.0),
                unoverridden_baseline_mw: Some(115_000),
                bank6_override_mw: None,
                bank7_override_mw: None,
                bdf: Some("00000000:01:00.0".into()),
                driver_binding: Some("nvlddmkm".into()),
            }),
        }
    }

    fn total_calls(&self) -> usize {
        self.read_calls.load(Ordering::SeqCst)
            + self.set_calls.load(Ordering::SeqCst)
            + self.clear_calls.load(Ordering::SeqCst)
            + self.sleep_set_calls.load(Ordering::SeqCst)
            + self.sleep_clear_calls.load(Ordering::SeqCst)
    }
}

impl RuntimeTransport for CountingRuntimeTransport {
    fn read(&self, _identity: Option<&str>) -> Result<RuntimeObservation, String> {
        self.read_with_wake(_identity, false)
    }

    fn read_with_wake(
        &self,
        _identity: Option<&str>,
        allow_wake: bool,
    ) -> Result<RuntimeObservation, String> {
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_allow_wake.lock().unwrap() = Some(allow_wake);
        Ok(self.obs.lock().unwrap().clone())
    }

    fn get_native_gpu_power_limits(
        &self,
        _identity: Option<&str>,
    ) -> Result<NativeGpuPowerLimits, String> {
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        Err("unused".into())
    }

    fn write_pcf_runtime(
        &self,
        _identity: &str,
        expected_mw: u32,
        target_mw: Option<u32>,
    ) -> Result<(), String> {
        let mut obs = self.obs.lock().unwrap();
        if let Some(external) = self.external_cap_before_write.lock().unwrap().take() {
            obs.pcf_runtime_mw = Some(external);
        }
        if obs.pcf_runtime_mw != Some(expected_mw) {
            return Err("Bank 5 override changed.".into());
        }
        if target_mw.is_some() {
            self.set_calls.fetch_add(1, Ordering::SeqCst);
        } else {
            self.clear_calls.fetch_add(1, Ordering::SeqCst);
        }
        obs.pcf_runtime_mw = Some(target_mw.unwrap_or(0));
        Ok(())
    }

    fn set_raw_f7(&self, _identity: &str, _target_mw: u32) -> Result<(), String> {
        self.set_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn set_pcf_runtime_sleep_safe(&self, _: &SleepSafePcfContext, mw: u32) -> SleepSafeWriteResult {
        self.sleep_set_calls.fetch_add(1, Ordering::SeqCst);
        self.obs.lock().unwrap().pcf_runtime_mw = Some(mw);
        SleepSafeWriteResult {
            state: RuntimeState::Verified,
            details: String::new(),
            requested_mw: Some(mw),
            applied_in_d3: true,
            adapter_awake: false,
        }
    }

    fn clear_pcf_runtime_sleep_safe(&self, _: &SleepSafePcfContext) -> SleepSafeWriteResult {
        self.sleep_clear_calls.fetch_add(1, Ordering::SeqCst);
        self.obs.lock().unwrap().pcf_runtime_mw = Some(0);
        SleepSafeWriteResult {
            state: RuntimeState::Verified,
            details: String::new(),
            requested_mw: None,
            applied_in_d3: true,
            adapter_awake: false,
        }
    }
}

#[derive(Debug)]
struct FakeDriverOps {
    inner: FakeDriverDeviceOps,
    reject_msr_write_matching: Option<(u32, u64)>,
    corrupt_msr_readback: Option<(u32, u64)>,
    fail_phys_write_addr: Option<u64>,
    phys_write_addrs: Vec<u64>,
}

impl FakeDriverOps {
    fn new(inner: FakeDriverDeviceOps) -> Self {
        Self {
            inner,
            reject_msr_write_matching: None,
            corrupt_msr_readback: None,
            fail_phys_write_addr: None,
            phys_write_addrs: Vec::new(),
        }
    }
}

impl DriverDeviceOps for FakeDriverOps {
    fn is_open(&self) -> bool {
        self.inner.is_open()
    }
    fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
        self.inner.open_device(device_path)
    }
    fn close_device(&mut self) {
        self.inner.close_device();
    }
    fn device_io_control(
        &mut self,
        ioctl_code: u32,
        in_buffer: &[u8],
        out_buffer: &mut [u8],
    ) -> Result<u32, DriverError> {
        if ioctl_code == IOCTL_MSR_WRITE && in_buffer.len() == 12 {
            let msr = u32::from_le_bytes(in_buffer[..4].try_into().unwrap());
            let val = u64::from_le_bytes(in_buffer[4..12].try_into().unwrap());
            if self.reject_msr_write_matching == Some((msr, val)) {
                return Err(DriverError::Io("injected MSR write failure".into()));
            }
            if let Some((target_msr, bogus_val)) = self.corrupt_msr_readback
                && target_msr == msr
            {
                // Corrupt ONLY the first write to trigger readback mismatch + rollback.
                self.corrupt_msr_readback = None;
                self.inner.msr_registers.insert(msr, bogus_val);
                return Ok(0);
            }
        }
        if ioctl_code == IOCTL_PHYS_WRITE && in_buffer.len() == 9 {
            let addr = u64::from_le_bytes(in_buffer[..8].try_into().unwrap());
            self.phys_write_addrs.push(addr);
            if self.fail_phys_write_addr == Some(addr) {
                return Err(DriverError::Io("injected EC phys write failure".into()));
            }
        }
        self.inner
            .device_io_control(ioctl_code, in_buffer, out_buffer)
    }
    fn service_exists(&self, service_name: &str) -> bool {
        self.inner.service_exists(service_name)
    }
    fn is_service_running(&self, service_name: &str) -> (bool, Option<String>) {
        self.inner.is_service_running(service_name)
    }
    fn try_create_service(
        &mut self,
        service_name: &str,
        display_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        self.inner
            .try_create_service(service_name, display_name, binary_path)
    }
    fn try_change_service_binary_path(
        &mut self,
        service_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        self.inner
            .try_change_service_binary_path(service_name, binary_path)
    }
    fn try_start_service(&mut self, service_name: &str) -> Result<(), String> {
        self.inner.try_start_service(service_name)
    }
    fn try_stop_service(&mut self, service_name: &str) -> Result<(), String> {
        self.inner.try_stop_service(service_name)
    }
    fn try_delete_service(&mut self, service_name: &str) -> Result<(), String> {
        self.inner.try_delete_service(service_name)
    }
    fn query_service_binary_path(&self, service_name: &str) -> Option<String> {
        self.inner.query_service_binary_path(service_name)
    }
}

#[derive(Debug)]
struct MockDriverExtractor(PathBuf);

impl DriverExtractor for MockDriverExtractor {
    fn driver_file_path(&self) -> &std::path::Path {
        &self.0
    }
    fn ensure_driver_extracted(&self) -> Result<PathBuf, String> {
        Ok(self.0.clone())
    }
}

struct FakeBoostWmiAdapter {
    last: Option<(u8, u8)>,
    identity: FanReferenceIdentity,
}

impl DirectEcBoostWmiAdapter for FakeBoostWmiAdapter {
    fn ensure_custom_fan_behavior(&mut self) -> bool {
        true
    }
    fn last_custom_speeds(&self) -> Option<(u8, u8)> {
        self.last
    }
    fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
        self.last = Some((cpu, gpu));
    }
    fn invalidate_fan_targets(&mut self) {
        self.last = None;
    }
    fn system_identity(&self) -> FanReferenceIdentity {
        self.identity.clone()
    }
}

#[derive(Default)]
struct SharedBatteryState {
    function_list_mask: u8,
    health_state: BatteryHealthControlState,
    stop_readback: Option<BatteryHealthControlState>,
    commands: Vec<SetBatteryHealthControlArgs>,
    charge_limit_enabled: Option<bool>,
    charge_limit_writes: Vec<bool>,
    calibration_in_progress: Option<bool>,
    last_calibrated_unix_ms: Option<i64>,
    sleep_guard_active: bool,
    ac_connected: bool,
}

struct SharedBatteryWmi(Arc<Mutex<SharedBatteryState>>);
impl BatteryWmiTransport for SharedBatteryWmi {
    fn read_health_control_status(&mut self) -> BatteryHealthControlReading {
        let st = self.0.lock().unwrap();
        BatteryHealthControlReading {
            state: st.health_state,
            raw_status_byte: Some(st.health_state as u8),
            return_code: Some(0),
            is_wmi_class_present: true,
            detail: "ok".into(),
            function_list_mask: Some(st.function_list_mask),
        }
    }
    fn set_battery_health_control(&mut self, args: SetBatteryHealthControlArgs) -> bool {
        let mut st = self.0.lock().unwrap();
        st.commands.push(args);
        if args.function_mask == 2 {
            st.health_state = if args.function_status == 1 {
                BatteryHealthControlState::Calibration
            } else {
                st.stop_readback
                    .unwrap_or(BatteryHealthControlState::Optimized)
            };
        }
        true
    }
}

struct SharedBatteryConfig(Arc<Mutex<SharedBatteryState>>);
impl BatteryConfigStore for SharedBatteryConfig {
    fn read_charge_limit_enabled(&self) -> Option<bool> {
        self.0.lock().unwrap().charge_limit_enabled
    }
    fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let mut st = self.0.lock().unwrap();
        st.charge_limit_enabled = Some(enabled);
        st.charge_limit_writes.push(enabled);
        Ok(())
    }
    fn read_calibration_in_progress(&self) -> Option<bool> {
        self.0.lock().unwrap().calibration_in_progress
    }
    fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String> {
        self.0.lock().unwrap().calibration_in_progress = Some(active);
        Ok(())
    }
    fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String> {
        self.0.lock().unwrap().last_calibrated_unix_ms = Some(unix_ms);
        Ok(())
    }
}

struct SharedBatterySleepGuard(Arc<Mutex<SharedBatteryState>>);
impl BatterySleepGuard for SharedBatterySleepGuard {
    fn is_active(&self) -> bool {
        self.0.lock().unwrap().sleep_guard_active
    }
    fn acquire(&mut self) -> bool {
        self.0.lock().unwrap().sleep_guard_active = true;
        true
    }
    fn release(&mut self) {
        self.0.lock().unwrap().sleep_guard_active = false;
    }
}

struct SharedBatteryTelemetry(Arc<Mutex<SharedBatteryState>>);
struct FakeBatteryHandle;
impl BatteryDeviceHandle for FakeBatteryHandle {
    fn try_query_tag(&mut self) -> Option<u32> {
        Some(1)
    }
    fn try_query_information(&mut self, _tag: u32) -> Option<u32> {
        Some(BATTERY_SYSTEM_BATTERY)
    }
    fn try_query_status(&mut self, _tag: u32) -> Option<RawBatteryStatus> {
        Some(RawBatteryStatus {
            power_state: 1,
            rate_milliwatts: 15_000,
            remaining_mwh: Some(60_000),
            voltage_mv: Some(15_400),
        })
    }
}
impl BatteryTelemetrySource for SharedBatteryTelemetry {
    fn system_power_info(&mut self) -> SystemPowerInfo {
        let st = self.0.lock().unwrap();
        SystemPowerInfo {
            is_valid: true,
            is_ac_connected: st.ac_connected,
            battery_percent: Some(78.0),
            runtime_seconds: None,
        }
    }
    fn enumerate_device_paths(&mut self) -> Vec<String> {
        vec!["batt0".into()]
    }
    fn open_device(&mut self, _device_path: &str) -> Option<Box<dyn BatteryDeviceHandle>> {
        Some(Box::new(FakeBatteryHandle))
    }
}

#[derive(Default)]
struct FakeDisplayOs {
    active_routes: Vec<PanelRoute>,
    modes: HashMap<String, (DisplayMode, Vec<DisplayMode>)>,
    writes: Arc<Mutex<Vec<(String, u32)>>>,
    /// Remaining enumerations that report NVIDIA detached from the desktop.
    igpu_desktop_checks: Arc<AtomicUsize>,
}

impl DisplayOsAdapter for FakeDisplayOs {
    fn read_panel_routes(&self, _include_inactive: bool) -> Vec<PanelRoute> {
        self.active_routes.clone()
    }
    fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
        let igpu_desktop = self
            .igpu_desktop_checks
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        vec![
            DisplayDeviceInfo {
                device_name: r"\\.\DISPLAY1".into(),
                device_string: "Intel Graphics".into(),
                state_flags: 5,
                device_id: r"PCI\VEN_8086&DEV_7D55".into(),
                device_key: String::new(),
            },
            DisplayDeviceInfo {
                device_name: r"\\.\DISPLAY2".into(),
                device_string: "NVIDIA GeForce".into(),
                state_flags: u32::from(!igpu_desktop),
                device_id: r"PCI\VEN_10DE&DEV_28E0".into(),
                device_key: String::new(),
            },
        ]
    }
    fn enum_monitor_interfaces(&self, _adapter: &str) -> Vec<DisplayDeviceInfo> {
        Vec::new()
    }
    fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
        self.modes.get(device_name).map(|(c, _)| *c)
    }
    fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
        self.modes
            .get(device_name)
            .map(|(_, all)| all.clone())
            .unwrap_or_default()
    }
    fn change_display_frequency(
        &mut self,
        device_name: &str,
        _mode: &DisplayMode,
        hz: u32,
    ) -> Result<(), i32> {
        self.writes.lock().unwrap().push((device_name.into(), hz));
        if let Some((cur, _)) = self.modes.get_mut(device_name) {
            cur.display_frequency = hz;
        }
        Ok(())
    }
    fn read_monitor_edid(&self, _device_path: &str) -> Option<Vec<u8>> {
        None
    }
    fn read_active_internal_monitor_instances(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug, Default)]
struct FakeDdsState {
    open_count: usize,
    close_count: usize,
    active_sessions: usize,
    status: Option<DdsStatus>,
}

#[derive(Debug)]
struct FakeDdsBackend(Arc<Mutex<FakeDdsState>>);
struct FakeDdsSession {
    state: Arc<Mutex<FakeDdsState>>,
    closed: bool,
}
impl NvCplSession for FakeDdsSession {
    fn get_status(&mut self) -> Result<DdsStatus, i32> {
        self.state.lock().unwrap().status.ok_or(1)
    }
    fn has_blocking_apps(&mut self) -> bool {
        false
    }
    fn set_mode(&mut self, mode: DdsDisplayMode) -> Result<(), (i32, u32)> {
        self.state.lock().unwrap().status = Some(DdsStatus {
            is_supported: true,
            is_automatic: matches!(mode, DdsDisplayMode::Automatic),
            active_mux: match mode {
                DdsDisplayMode::NvidiaGpuOnly => DdsActiveMux::Dgpu,
                DdsDisplayMode::Optimus | DdsDisplayMode::Automatic => DdsActiveMux::Optimus,
            },
            kmd_response: 0,
            sr_type: 0,
        });
        Ok(())
    }
    fn commit(&mut self) -> Result<(), i32> {
        Ok(())
    }
    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let mut st = self.state.lock().unwrap();
            st.close_count += 1;
            st.active_sessions = st.active_sessions.saturating_sub(1);
        }
    }
}
impl Drop for FakeDdsSession {
    fn drop(&mut self) {
        self.close();
    }
}
impl NvCplBackend for FakeDdsBackend {
    fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
        let mut st = self.0.lock().unwrap();
        st.open_count += 1;
        st.active_sessions += 1;
        Ok(Box::new(FakeDdsSession {
            state: self.0.clone(),
            closed: false,
        }))
    }
}

struct DummyAudio {
    dropped: Arc<AtomicBool>,
}
impl AudioSpectrum for DummyAudio {
    fn copy_bands(&mut self, destination: &mut [f32]) {
        destination.fill(0.4);
    }
    fn bass(&self) -> f32 {
        0.5
    }
    fn level(&self) -> f32 {
        0.4
    }
    fn volume(&self) -> f32 {
        0.8
    }
}
impl Drop for DummyAudio {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

struct DummySink;
impl LightingTransportSink for DummySink {
    fn device_id(&self) -> &str {
        "fake-kb"
    }
    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::ZoneKeyboard
    }
    fn led_count(&self) -> usize {
        4
    }
    fn max_target_fps(&self) -> u32 {
        30
    }
    fn supports_hardware_effects(&self) -> bool {
        false
    }
    fn apply_frame(&mut self, _frame_cells: &[LightingRgb], _brightness_percent: u8) -> bool {
        true
    }
    fn apply_static(&mut self, _led_colors: &[LightingRgb], _brightness_percent: u8) -> bool {
        true
    }
    fn apply_hardware_effect(
        &mut self,
        _mode_id: i32,
        _color: LightingRgb,
        _speed_percent: u8,
        _brightness_percent: u8,
        _direction: i32,
        _random_colors: bool,
    ) -> bool {
        true
    }
}

fn env(
    id: u64,
    expected_generation: Option<StateGeneration>,
    command: HardwareCommand,
) -> CommandEnvelope {
    CommandEnvelope {
        request_id: RequestId(id),
        expected_generation,
        supersede_key: None,
        command,
    }
}

fn make_phn16s71_config(clock: Arc<FakeClock>) -> HardwareRuntimeConfig {
    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
    cfg.board_product = Some("FTYPE_ARX".into());
    cfg.bios_version = Some("V1.28".into());
    cfg.ec_version = Some("1.08".into());
    cfg.intel_cpu_family_model = Some((6, 0xC6)); // Arrow Lake writable mask
    cfg.has_known_tcc_offset_width = true;
    cfg.epo_config_path = None;
    cfg
}

fn seed_phn16s71_eram(ops: &mut FakeDriverDeviceOps) {
    ops.seed_physical_bytes(ERM4_PHN16S_71_BASE, b"Predator");
    ops.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + DirectEcFanBoostController::CUSTOM_FLAGS_OFFSET,
        0x30,
    );
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x49, 0);
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x4A, 0);
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x4E, 0x00);
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x55, 0x03);
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x58, 52);
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x59, 44);
    ops.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x5C, &2400u16.to_be_bytes());
    ops.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x6A, &2200u16.to_be_bytes());
    ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x6D, 0x08); // 230 W ACTP

    let eubc = ERAM_PHN16S_71_BASE + EUBC_OFFSET_FROM_ERAM;
    ops.physical_bytes.insert(eubc + 0x16, 0);
    ops.physical_bytes.insert(eubc + 0x27, 0);
    ops.seed_physical_bytes(eubc + 0x40, &[0u8; 10]);
    ops.physical_bytes
        .insert(eubc + 0x4A, EcPowerInletTelemetrySelection::SOURCE_BARREL);
    ops.physical_bytes.insert(eubc + 0x4C, 0);
    ops.physical_bytes
        .insert(eubc + 0x4D, EcPowerInletTelemetrySelection::SOURCE_BARREL);
}

fn make_runtime(config: HardwareRuntimeConfig, subsystems: RuntimeSubsystems) -> HardwareRuntime {
    HardwareRuntimeFactory::open_with_subsystems(config, subsystems).0
}

// ---------------------------------------------------------------------------
// Integration tests
// ---------------------------------------------------------------------------

#[test]
fn power_source_changes_invalidate_the_wrapped_gpu_provider_without_probing() {
    use preysense_gpu::power_gate::{GpuPowerStateProvider, WindowsAdapterInfo};

    #[derive(Debug, Default)]
    struct CacheProbe(AtomicUsize);
    impl GpuPowerStateProvider for CacheProbe {
        fn invalidate_cache(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn query_display_power_state(&self, _: &str) -> Option<i32> {
            panic!("cache invalidation must not probe the GPU")
        }
        fn read_nvidia_display_disabled(&self) -> Option<bool> {
            None
        }
        fn has_single_nvidia_display_adapter(&self) -> bool {
            false
        }
        fn is_discrete_gpu_only_display(&self) -> bool {
            false
        }
        fn read_windows_nvidia_adapters(&self) -> Result<Vec<WindowsAdapterInfo>, String> {
            Ok(Vec::new())
        }
        fn set_nvidia_display_enabled(&self, _: bool) -> Result<(), String> {
            panic!("cache invalidation must not change adapter state")
        }
    }

    let clock = Arc::new(FakeClock::default());
    let provider = Arc::new(CacheProbe::default());
    let sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    rt.notify_power_source(PowerSourceKind::Battery);
    assert_eq!(provider.0.load(Ordering::Relaxed), 1);
    rt.notify_power_source(PowerSourceKind::Ac);
    assert_eq!(provider.0.load(Ordering::Relaxed), 2);
}

#[test]
fn tray_idle_startup_and_zero_demand_cause_zero_probes_and_zero_dgpu_wakes() {
    let clock = Arc::new(FakeClock::new(1_000, 1_700_000_000_000));

    // Verify open_production_runtime_lazy never initializes driver or lighting at startup.
    let (mut lazy_rt, _rx) = open_production_runtime_lazy(make_phn16s71_config(clock.clone()));
    assert!(!lazy_rt.coordinator().backend().is_driver_initialized());
    assert_eq!(
        lazy_rt.coordinator().backend().lighting().lifecycle_state(),
        SubsystemLifecycleState::Uninitialized
    );
    assert!(lazy_rt.poll_telemetry_if_demanded().is_none());
    assert!(lazy_rt.tick_lighting(2_000).is_none());
    assert!(lazy_rt.shutdown_and_restore().is_ok());

    // Now wire instrumented fakes and assert literally 0 calls while idle.
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    let nvml_api = Arc::new(Mutex::new(FakeNvmlApi::default()));
    let nvapi_api = Arc::new(Mutex::new(FakeNvapiThermalApi::default()));
    let wmi = FakeWmi::new(PowerMode::Balanced);
    let wmi_calls = wmi.total_calls.clone();
    let driver_factory_calls = Arc::new(AtomicUsize::new(0));
    let drv_calls_clone = driver_factory_calls.clone();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(nvml_api.clone()))));
    sub.nvapi_thermal = Some(Arc::new(NvapiThermalReader::new(SharedNvapiThermalApi(
        nvapi_api.clone(),
    ))));
    sub.wmi_session = Some(Box::new(wmi));
    sub.driver_factory = Some(Box::new(move || {
        drv_calls_clone.fetch_add(1, Ordering::SeqCst);
        Err(DriverError::DeviceNotFound("should not be opened".into()))
    }));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    assert!(rt.poll_telemetry_if_demanded().is_none());
    let empty_snap = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::NONE, 123);
    assert_eq!(empty_snap.sequence, 0);
    assert_eq!(empty_snap.gpu.supply, GpuSensorSupply::Unknown);

    assert_eq!(power_provider.state.lock().unwrap().query_count, 0);
    assert_eq!(nvml_api.lock().unwrap().init_calls, 0);
    assert_eq!(nvapi_api.lock().unwrap().init_calls, 0);
    assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver_factory_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn production_driver_starts_only_on_demand_and_retries_creation_and_start_with_backoff() {
    let clock = Arc::new(FakeClock::default());
    let cfg = make_phn16s71_config(clock.clone());
    assert!(!cfg.allow_driver_service_start);
    let mut sub = RuntimeSubsystems::production_lazy(&cfg);
    // Replace all providers used by this command before the backend is constructed.
    let mut ops = FakeDriverDeviceOps::new_stopped();
    ops.start_service_error = Some("temporarily busy".into());
    let ops = Arc::new(Mutex::new(ops));
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let devices = ops.clone();
    sub.driver_factory = Some(Box::new(move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(DriverError::DeviceNotFound("temporarily missing".into()));
        }
        let service = PreySenseDriverService::with_test_hooks(
            DEFAULT_SERVICE_NAME,
            devices.clone(),
            Arc::new(MockDriverExtractor(PathBuf::from(
                r"C:\Fake\PreySenseDriver.sys",
            ))),
            Arc::new(|_| true),
        )
        .unwrap();
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            devices.clone(),
            Some(Arc::new(service)),
        )
        .map(Arc::new)
    }));
    sub.power_source_reader = Arc::new(|| PowerSourceKind::Ac);
    sub.nvml = None;
    sub.nvapi_thermal = None;
    sub.wmi_session_factory = None;
    sub.acpi_provider = Arc::new(preysense_driver::eram::NoopAcpiTableProvider);
    sub.power_gate = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    )
    .power_gate;
    let mut rt = make_runtime(cfg, sub);
    let backend = rt.coordinator_mut().backend_mut();
    assert!(backend.config().allow_driver_service_start);
    backend.sample_telemetry(TelemetryDemand::NONE, 0);
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
    for _ in 0..2 {
        backend.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 0);
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    clock.advance_ms(5_000);
    backend.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 5_000_000_000);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(ops.lock().unwrap().start_service_call_count, 1);
    assert!(!backend.is_driver_initialized());
    ops.lock().unwrap().start_service_error = None;
    backend.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 5_000_000_000);
    assert!(!backend.is_driver_initialized());
    clock.advance_ms(5_000);
    backend.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 10_000_000_000);
    assert!(backend.is_driver_initialized());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    rt.shutdown_and_restore().unwrap();
    let ops = ops.lock().unwrap();
    assert_eq!(ops.start_service_call_count, 2);
    assert_eq!(ops.stop_service_call_count, 1);
}

#[test]
fn sleeping_dgpu_d3_blocks_telemetry_and_power_cap_with_zero_vendor_calls() {
    let clock = Arc::new(FakeClock::new(1_000, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    let nvml_api = Arc::new(Mutex::new(FakeNvmlApi {
        temp_c: 55,
        power_mw: 20_000,
        ..Default::default()
    }));
    let nvapi_api = Arc::new(Mutex::new(FakeNvapiThermalApi {
        hotspot_raw: Some(0x4000_0000 | (70 * 256)),
        ..Default::default()
    }));
    let nvpcf_transport = Arc::new(CountingRuntimeTransport::new(0));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(nvml_api.clone()))));
    sub.nvapi_thermal = Some(Arc::new(NvapiThermalReader::new(SharedNvapiThermalApi(
        nvapi_api.clone(),
    ))));
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        nvpcf_transport.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // Demand telemetry including GPU/metrics -> ConfirmedAsleep, None readings, 0 NVML/NVAPI calls.
    rt.handle_command(env(
        1,
        None,
        HardwareCommand::UpdateTelemetryDemand(
            TelemetryDemand::MAIN_WINDOW.union(TelemetryDemand::METRICS_WINDOW),
        ),
    ));
    let snap = rt.poll_telemetry_if_demanded().unwrap();
    assert_eq!(snap.gpu.supply, GpuSensorSupply::ConfirmedAsleep);
    assert_eq!(snap.gpu.temp_celsius.value, None);
    assert_eq!(snap.gpu.power_watts.value, None);
    assert_eq!(nvml_api.lock().unwrap().init_calls, 0);
    assert_eq!(nvml_api.lock().unwrap().query_calls, 0);
    assert_eq!(nvapi_api.lock().unwrap().init_calls, 0);
    assert_eq!(nvapi_api.lock().unwrap().sensor_calls, 0);

    // Power cap while D3 -> TemporarilyUnavailable, 0 NVPCF calls.
    assert_eq!(
        rt.coordinator_mut()
            .backend_mut()
            .probe_gpu_power_cap_range_watts(),
        None
    );
    let cap_res = rt.handle_command(env(2, None, HardwareCommand::SetGpuPowerCapWatts(Some(95))));
    assert_eq!(cap_res.outcome, CommandOutcome::TemporarilyUnavailable);
    assert_eq!(nvpcf_transport.total_calls(), 0);
    assert_eq!(nvml_api.lock().unwrap().init_calls, 0);

    // Transition to D0 -> telemetry & 1 W precision GPU power cap succeed!
    power_provider.set_power_state(Some(POWER_DEVICE_D0));
    let awake_snap = rt.poll_telemetry_if_demanded().unwrap();
    assert_eq!(awake_snap.gpu.supply, GpuSensorSupply::Available);
    assert_eq!(awake_snap.gpu.temp_celsius.value, Some(55));
    assert_eq!(awake_snap.gpu.power_watts.value, Some(20.0));
    assert_eq!(nvml_api.lock().unwrap().init_calls, 1);
    assert_eq!(nvapi_api.lock().unwrap().sensor_calls, 1);

    let applied = rt.handle_command(env(3, None, HardwareCommand::SetGpuPowerCapWatts(Some(93))));
    assert_eq!(applied.outcome, CommandOutcome::Applied);
    assert_eq!(nvpcf_transport.set_calls.load(Ordering::SeqCst), 1);

    let noop = rt.handle_command(env(4, None, HardwareCommand::SetGpuPowerCapWatts(Some(93))));
    assert_eq!(noop.outcome, CommandOutcome::NoOp);
    assert_eq!(nvpcf_transport.set_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn power_mode_switch_battery_fallback_noop_and_stale_generation() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let source = Arc::new(Mutex::new(PowerSourceKind::Ac));
    let src_reader = source.clone();
    let wmi = FakeWmi::new(PowerMode::Balanced);
    let mode_writes = wmi.mode_writes.clone();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(move || *src_reader.lock().unwrap()),
    );
    sub.wmi_session = Some(Box::new(wmi));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    let r1 = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetPowerMode(PowerMode::Turbo),
    ));
    assert_eq!(r1.outcome, CommandOutcome::Applied);
    assert_eq!(mode_writes.load(Ordering::SeqCst), 1);
    let gen1 = r1.state_generation;

    // Duplicate target skips write as NoOp.
    let r2 = rt.handle_command(env(
        2,
        Some(gen1),
        HardwareCommand::SetPowerMode(PowerMode::Turbo),
    ));
    assert_eq!(r2.outcome, CommandOutcome::NoOp);
    assert_eq!(mode_writes.load(Ordering::SeqCst), 1);

    // Stale generation is rejected.
    let r3 = rt.handle_command(env(
        3,
        Some(StateGeneration(0)),
        HardwareCommand::SetPowerMode(PowerMode::Quiet),
    ));
    assert_eq!(r3.outcome, CommandOutcome::Rejected);
    assert_eq!(mode_writes.load(Ordering::SeqCst), 1);

    // Battery transition rejects Turbo and resolves Eco fallback.
    *source.lock().unwrap() = PowerSourceKind::Battery;
    let fallback = rt.notify_power_source(PowerSourceKind::Battery);
    assert_eq!(fallback, Some(PowerMode::Eco));

    let r4 = rt.handle_command(env(
        4,
        None,
        HardwareCommand::SetPowerMode(PowerMode::Turbo),
    ));
    assert_eq!(r4.outcome, CommandOutcome::TemporarilyUnavailable);
    assert_eq!(mode_writes.load(Ordering::SeqCst), 1);

    let r5 = rt.handle_command(env(
        5,
        None,
        HardwareCommand::SetPowerMode(fallback.unwrap()),
    ));
    assert_eq!(r5.outcome, CommandOutcome::Applied);
    assert_eq!(mode_writes.load(Ordering::SeqCst), 2);
}

#[test]
fn battery_ec_sample_only_reads_verified_pack_bytes() {
    use preysense_driver::driver_abi::IOCTL_PHYS_READ;

    let clock = Arc::new(FakeClock::new(0, 0));
    let base = ERAM_PHN16S_71_BASE;
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner.seed_physical_bytes(base + 0x7A, &3000u16.to_le_bytes());
    inner.seed_physical_bytes(base + 0x7E, &(-700i16).to_le_bytes());
    inner.seed_physical_bytes(base + 0x82, &12000u16.to_le_bytes());
    for (i, cell) in [4000u16, 3999, 4001, 0].into_iter().enumerate() {
        inner.seed_physical_bytes(base + 0x22 + i as u64 * 2, &cell.to_le_bytes());
    }
    let ops = Arc::new(Mutex::new(inner));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Battery),
    );
    sub.driver = Some(driver);
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
    let backend = rt.coordinator_mut().backend_mut();
    let full = backend.sample_ec_diagnostics_lazy().unwrap();
    ops.lock().unwrap().recorded_ioctls.clear();
    let pack = backend.sample_battery_ec_lazy().unwrap();
    assert_eq!(pack.battery_temperature_c, full.battery_temperature_c);
    assert_eq!(pack.battery_voltage_mv, Some(12000));
    assert_eq!(pack.battery_current_ma, Some(-700));
    assert_eq!(pack.battery_cell_voltages_mv, [4000, 3999, 4001]);
    {
        let mut fake = ops.lock().unwrap();
        // Eight signature bytes and two matching reads of each 16-bit pack value.
        assert_eq!(fake.recorded_ioctls.len(), 8 + 2 * 14);
        for call in &fake.recorded_ioctls {
            assert_eq!(call.code, IOCTL_PHYS_READ);
            let addr = u64::from_le_bytes(call.in_data.as_slice().try_into().unwrap());
            assert!(
                (ERM4_PHN16S_71_BASE..ERM4_PHN16S_71_BASE + 8).contains(&addr)
                    || matches!(addr - base, 0x22..=0x29 | 0x7A..=0x7B | 0x7E..=0x7F | 0x82..=0x83)
            );
        }
        fake.physical_bytes.remove(&(base + 0x82));
    }
    let invalid = backend.sample_battery_ec_lazy().unwrap();
    assert_eq!(invalid.battery_voltage_mv, None);
    assert_eq!(invalid.battery_current_ma, None);
    ops.lock()
        .unwrap()
        .physical_bytes
        .remove(&ERM4_PHN16S_71_BASE);
    assert!(backend.sample_battery_ec_lazy().is_none());
    ops.lock().unwrap().recorded_ioctls.clear();
    clock.advance_ms(2_000);
    assert!(backend.sample_battery_ec_lazy().is_none());
    assert!(ops.lock().unwrap().recorded_ioctls.is_empty());
    seed_phn16s71_eram(&mut ops.lock().unwrap());
    clock.advance_ms(58_000);
    assert!(backend.sample_battery_ec_lazy().is_some());
    backend.notify_suspend();
    ops.lock().unwrap().recorded_ioctls.clear();
    assert!(backend.sample_battery_ec_lazy().is_none());
    assert!(ops.lock().unwrap().recorded_ioctls.is_empty());
}

#[test]
fn partial_cpu_write_does_not_claim_unattempted_mmio_on_shutdown() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    let initial = 0x0000_8208_0000_8168;
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner.msr_registers.insert(MSR_PKG_POWER_LIMIT, initial);
    inner.pci_registers.insert(0, 0x7D14_8086);
    inner.pci_registers.insert(0x48u64 << 32, 0xFED0_0001);
    inner.pci_registers.insert(0x4Cu64 << 32, 0);
    inner.physical_dwords.insert(0xFED0_59A0, 0x8168);
    inner.physical_dwords.insert(0xFED0_59A4, 0x8208);
    let mut fake = FakeDriverOps::new(inner);
    fake.corrupt_msr_readback = Some((MSR_PKG_POWER_LIMIT, initial ^ 1));
    fake.reject_msr_write_matching = Some((MSR_PKG_POWER_LIMIT, initial));
    let ops = Arc::new(Mutex::new(fake));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    let result = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(95),
            pl2_watts: Some(60),
            tau_seconds: None,
        },
    ));
    assert_eq!(result.outcome, CommandOutcome::PartialFailure);
    {
        let mut fake = ops.lock().unwrap();
        fake.reject_msr_write_matching = None;
        // Firmware independently changed PL2 after the aborted MSR write.
        fake.inner.physical_dwords.insert(0xFED0_59A4, 0x81E0);
    }
    rt.shutdown_and_restore().unwrap();
    let fake = ops.lock().unwrap();
    assert_eq!(fake.inner.msr_registers[&MSR_PKG_POWER_LIMIT], initial);
    assert_eq!(fake.inner.physical_dwords[&0xFED0_59A4], 0x81E0);
}

#[test]
fn cpu_power_limits_independent_rollback_missing_driver_and_prochot_lock() {
    let clock = Arc::new(FakeClock::new(0, 0));

    // 1. Missing driver returns TemporarilyUnavailable.
    let sub_no_drv = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    let mut rt_no_drv = make_runtime(make_phn16s71_config(clock.clone()), sub_no_drv);
    let missing = rt_no_drv.handle_command(env(
        1,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(120),
            pl2_watts: Some(60),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(missing.outcome, CommandOutcome::TemporarilyUnavailable);

    // 2. Real DriverBackend over FakeDriverOps: independent PL1=120 > PL2=60 succeeds.
    let mut inner = FakeDriverDeviceOps::new_running();
    // Power unit = 1/8 W (3), Time unit = 1/1024 s (10).
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    // Initial PL1 = 45 W (360), PL2 = 65 W (520), both enabled.
    let orig_610: u64 = 0x0000_8208_0000_8168;
    inner.msr_registers.insert(MSR_PKG_POWER_LIMIT, orig_610);
    inner.pci_registers.insert(0, 0x7D14_8086);
    inner.pci_registers.insert(0x48u64 << 32, 0xFED0_0001);
    inner.pci_registers.insert(0x4Cu64 << 32, 0);
    inner.physical_dwords.insert(0xFED0_59A0, 0x8168);
    inner.physical_dwords.insert(0xFED0_59A4, 0x8208);
    inner
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    // TjMax=105, offset=5 (activation=100), unlocked.
    let orig_1a2: u64 = (105u64 << 16) | (5u64 << 24);
    inner.msr_registers.insert(MSR_TEMPERATURE_TARGET, orig_1a2);

    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    let ok = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(120),
            pl2_watts: Some(60),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(ok.outcome, CommandOutcome::Applied);
    let snap = CpuPowerLimitController::read_msr_power_limits(driver.as_ref());
    assert_eq!(snap.pl1_watts, 120);
    assert_eq!(snap.pl2_watts, 65);
    assert_eq!(ok.verified_readback.unwrap()["pl2_watts"], 60);

    // 3. Readback mismatch triggers rollback to previous MSR 0x610 value.
    let before_rb = driver.read_msr(MSR_PKG_POWER_LIMIT).unwrap();
    ops.lock().unwrap().corrupt_msr_readback = Some((MSR_PKG_POWER_LIMIT, 0x0000_8050_0000_8050));
    let failed = rt.handle_command(env(
        3,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(90),
            pl2_watts: Some(50),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(failed.outcome, CommandOutcome::Failed);
    assert_eq!(driver.read_msr(MSR_PKG_POWER_LIMIT), Some(before_rb));

    // 4. Out-of-bounds PL1 rejected.
    let bad = rt.handle_command(env(
        4,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(280),
            pl2_watts: Some(60),
            tau_seconds: None,
        },
    ));
    assert_eq!(bad.outcome, CommandOutcome::Rejected);

    // 5. PROCHOT thermal limit write succeeds, then BIOS lock bit blocks further writes.
    let prochot_ok = rt.handle_command(env(
        5,
        None,
        HardwareCommand::SetCpuThermalLimit {
            enabled: true,
            target_celsius: Some(90),
        },
    ));
    assert_eq!(prochot_ok.outcome, CommandOutcome::Applied);
    let rb = CpuProchotReadback::read(driver.as_ref(), Some(IntelTccTempMasks::resolve(6, 0xC6)))
        .unwrap();
    assert_eq!(rb.activation_temperature_celsius(), 90);

    ops.lock().unwrap().inner.msr_registers.insert(
        MSR_TEMPERATURE_TARGET,
        orig_1a2 | TEMPERATURE_TARGET_LOCK_BIT,
    );
    let locked = rt.handle_command(env(
        6,
        None,
        HardwareCommand::SetCpuThermalLimit {
            enabled: true,
            target_celsius: Some(85),
        },
    ));
    assert_eq!(locked.outcome, CommandOutcome::Rejected);
}

#[test]
fn fan_zero_rpm_ec_failure_partial_failure_and_restore_factory() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();

    let wmi = FakeWmi::new(PowerMode::Balanced);
    let fan_writes = wmi.fan_behavior_writes.clone();
    let fail_wmi_fan = wmi.fail_fan_behavior.clone();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    sub.wmi_session = Some(Box::new(wmi));
    sub.direct_ec_fan_boost = Some(DirectEcFanBoostController::new(ERAM_PHN16S_71_BASE, false));
    sub.direct_ec_wmi_adapter = Some(Box::new(FakeBoostWmiAdapter {
        last: None,
        identity: make_phn16s71_config(clock.clone()).fan_identity(),
    }));
    sub.fan_adapter = Some(Box::new(
        Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap(),
    ));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 0 RPM / 0% duty must be accepted with no artificial min clamp.
    let zero_ok = rt.handle_command(env(
        1,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 0, gpu: 0 }),
    ));
    assert_eq!(zero_ok.outcome, CommandOutcome::Applied);

    // Set 45/45%, then fail GPU boost byte write (0x4A) while WMI Auto restore also fails -> PartialFailure.
    let boost_ok = rt.handle_command(env(
        2,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 45, gpu: 45 }),
    ));
    assert_eq!(boost_ok.outcome, CommandOutcome::Applied);

    ops.lock().unwrap().fail_phys_write_addr = Some(ERAM_PHN16S_71_BASE + 0x4A);
    fail_wmi_fan.store(true, Ordering::SeqCst);
    let partial = rt.handle_command(env(
        3,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 70, gpu: 70 }),
    ));
    assert_eq!(partial.outcome, CommandOutcome::PartialFailure);

    // Clear faults, apply a native EC fan profile, and verify RestoreFactory restores Auto + clears ownership.
    ops.lock().unwrap().fail_phys_write_addr = None;
    fail_wmi_fan.store(false, Ordering::SeqCst);

    let profile = FanCurveProfile::generic_default();
    let native_res = rt.coordinator_mut().backend_mut().apply_native_fan_profile(
        RequestId(4),
        StateGeneration(2),
        PowerMode::Balanced.to_wmi_byte(),
        &profile,
    );
    assert_eq!(native_res.outcome, CommandOutcome::Applied);
    assert!(
        rt.coordinator()
            .backend()
            .subsystems()
            .fan_coordinator
            .is_native_ec_table_applied()
    );

    let restore = rt.handle_command(env(
        5,
        None,
        HardwareCommand::Fan(FanCommand::RestoreFactory),
    ));
    assert_eq!(restore.outcome, CommandOutcome::Applied);
    assert!(
        !rt.coordinator()
            .backend()
            .subsystems()
            .fan_coordinator
            .is_native_ec_table_applied()
    );
    assert!(fan_writes.lock().unwrap().contains(&0x41_0009));
}

#[test]
fn fan_direct_ec_boost_lazily_qualifies_on_phn16s71_and_gates_on_chip_id() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner.enable_ite_super_io(0x5570, false);
    inner.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x63, 0x00);
    inner.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + DirectEcFanBoostController::FAN_MODE_MIRROR_OFFSET,
        DirectEcFanBoostController::FAN_MODE_MIRROR_CUSTOM,
    );
    inner.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + DirectEcFanBoostController::CACHED_CPU_BOOST_OFFSET,
        0,
    );
    inner.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + DirectEcFanBoostController::CACHED_GPU_BOOST_OFFSET,
        0,
    );
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    // Deliberately leave `direct_ec_fan_boost` as None (production path).
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
    assert!(rt.coordinator().backend().subsystems().direct_ec_fan_boost.is_none());

    let res = rt.handle_command(env(
        1,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 45, gpu: 45 }),
    ));
    assert_eq!(res.outcome, CommandOutcome::Applied);
    assert!(rt.coordinator().backend().subsystems().direct_ec_fan_boost.is_some());
    assert_eq!(
        ops.lock()
            .unwrap()
            .inner
            .physical_bytes
            .get(&(ERAM_PHN16S_71_BASE + DirectEcFanBoostController::CACHED_CPU_BOOST_OFFSET))
            .copied(),
        Some(45)
    );

    // Wrong EC chip ID keeps `direct_ec_fan_boost` disabled and returns Unsupported.
    let mut bad_inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut bad_inner);
    bad_inner.enable_ite_super_io(0x9999, false);
    let bad_ops = Arc::new(Mutex::new(FakeDriverOps::new(bad_inner)));
    let bad_driver =
        Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, bad_ops, None).unwrap());
    bad_driver.initialize(false).unwrap();
    let mut bad_sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    bad_sub.driver = Some(bad_driver);
    bad_sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    let mut bad_rt = make_runtime(make_phn16s71_config(clock), bad_sub);
    let unsupported = bad_rt.handle_command(env(
        2,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 45, gpu: 45 }),
    ));
    assert_eq!(unsupported.outcome, CommandOutcome::Unsupported);
    assert!(bad_rt.coordinator().backend().subsystems().direct_ec_fan_boost.is_none());
}

fn battery_runtime(
    batt_state: &Arc<Mutex<SharedBatteryState>>,
    source: Arc<Mutex<PowerSourceKind>>,
    write_qualified: bool,
) -> HardwareRuntime {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(move || *source.lock().unwrap()),
    );
    sub.battery_service = Some(BatteryService::new(
        BoxBatteryWmiTransport(Box::new(SharedBatteryWmi(batt_state.clone()))),
        BoxBatteryConfigStore(Box::new(SharedBatteryConfig(batt_state.clone()))),
        BoxBatterySleepGuard(Box::new(SharedBatterySleepGuard(batt_state.clone()))),
    ));
    sub.battery_power_reader = Some(BatteryPowerReader::new(BoxBatteryTelemetrySource(
        Box::new(SharedBatteryTelemetry(batt_state.clone())),
    )));

    let mut cfg = make_phn16s71_config(clock);
    cfg.battery_calibration_write_qualified = write_qualified;
    make_runtime(cfg, sub)
}

#[test]
fn battery_calibration_gating_and_charge_limit_preserved() {
    let batt_state = Arc::new(Mutex::new(SharedBatteryState {
        function_list_mask: 0x01, // Missing bit 0x02 initially!
        health_state: BatteryHealthControlState::Optimized,
        charge_limit_enabled: Some(true),
        calibration_in_progress: Some(false),
        ac_connected: true,
        ..Default::default()
    }));
    let source = Arc::new(Mutex::new(PowerSourceKind::Ac));
    let mut rt = battery_runtime(&batt_state, source.clone(), true);

    // 1. Missing uFunctionList & 0x02 -> Unsupported, zero WMI writes.
    assert_eq!(
        rt.battery_calibration_status(),
        Some((0x01, RuntimeCapabilityState::Unavailable))
    );
    let no_bit = rt.handle_command(env(1, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(no_bit.outcome, CommandOutcome::Unsupported);
    assert!(batt_state.lock().unwrap().commands.is_empty());

    // 2. Advertise bit 0x02, switch to battery -> TemporarilyUnavailable, zero writes.
    batt_state.lock().unwrap().function_list_mask = 0x03;
    let mut unqualified = battery_runtime(&batt_state, source.clone(), false);
    assert_eq!(
        unqualified.battery_calibration_status(),
        Some((0x03, RuntimeCapabilityState::Unavailable))
    );
    let cap = unqualified
        .coordinator_mut()
        .backend_mut()
        .battery_calibration_capability();
    assert!(!cap.capability.is_write_qualified);
    assert_eq!(cap.capability.state, RuntimeCapabilityState::Unavailable);
    let blocked =
        unqualified.handle_command(env(1, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(blocked.outcome, CommandOutcome::Unsupported);
    assert!(batt_state.lock().unwrap().commands.is_empty());
    batt_state.lock().unwrap().ac_connected = false;
    *source.lock().unwrap() = PowerSourceKind::Battery;
    let on_batt = rt.handle_command(env(2, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(on_batt.outcome, CommandOutcome::TemporarilyUnavailable);
    assert!(batt_state.lock().unwrap().commands.is_empty());

    // 3. Reconnect AC -> exact (1, 2, 1, [0; 5]) start, then (1, 2, 0, [0; 5]) stop.
    batt_state.lock().unwrap().ac_connected = true;
    *source.lock().unwrap() = PowerSourceKind::Ac;
    assert_eq!(
        rt.battery_calibration_status(),
        Some((0x03, RuntimeCapabilityState::Available))
    );
    let started = rt.handle_command(env(3, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(started.outcome, CommandOutcome::Applied);
    assert_eq!(
        started.verified_readback,
        Some(serde_json::to_value(BatteryCalibrationState::Active).unwrap())
    );

    let stopped = rt.handle_command(env(4, None, HardwareCommand::SetBatteryCalibration(false)));
    assert_eq!(stopped.outcome, CommandOutcome::Applied);
    assert_eq!(
        stopped.verified_readback,
        Some(serde_json::to_value(BatteryCalibrationState::Idle).unwrap())
    );

    let st = batt_state.lock().unwrap();
    assert_eq!(
        st.commands,
        vec![
            SetBatteryHealthControlArgs {
                battery_no: 1,
                function_mask: 2,
                function_status: 1,
                reserved_in: [0; 5],
            },
            SetBatteryHealthControlArgs {
                battery_no: 1,
                function_mask: 2,
                function_status: 0,
                reserved_in: [0; 5],
            },
        ]
    );
    assert_eq!(st.charge_limit_enabled, Some(true));
    assert!(st.charge_limit_writes.is_empty());
    drop(st);
    assert_eq!(
        rt.coordinator().backend().battery_charge_limit_mode(),
        Some(BatteryChargeLimitMode::Optimized)
    );
}

#[test]
fn calibration_cancel_requires_confirmed_idle_readback() {
    use BatteryHealthControlState::{
        Calibration, Full, Optimized, TemporarilyInaccessible, Unknown,
    };

    for (initial, readback, outcome) in [
        (Full, None, CommandOutcome::Applied),
        (Optimized, None, CommandOutcome::Applied),
        (Unknown, None, CommandOutcome::Failed),
        (
            TemporarilyInaccessible,
            None,
            CommandOutcome::TemporarilyUnavailable,
        ),
        (Calibration, Some(Full), CommandOutcome::Applied),
        (Calibration, Some(Unknown), CommandOutcome::Failed),
        (
            Calibration,
            Some(TemporarilyInaccessible),
            CommandOutcome::TemporarilyUnavailable,
        ),
        (Calibration, Some(Calibration), CommandOutcome::Failed),
    ] {
        let state = Arc::new(Mutex::new(SharedBatteryState {
            function_list_mask: 0x03,
            health_state: initial,
            stop_readback: readback,
            ac_connected: true,
            calibration_in_progress: Some(true),
            sleep_guard_active: true,
            ..Default::default()
        }));
        let mut rt = battery_runtime(&state, Arc::new(Mutex::new(PowerSourceKind::Ac)), true);
        let result = rt.handle_command(env(1, None, HardwareCommand::SetBatteryCalibration(false)));
        assert_eq!(result.outcome, outcome, "{initial:?} -> {readback:?}");
        let st = state.lock().unwrap();
        assert_eq!(st.commands.len(), usize::from(initial == Calibration));
        if outcome == CommandOutcome::Applied {
            assert_eq!(
                result.verified_readback,
                Some(serde_json::to_value(BatteryCalibrationState::Idle).unwrap())
            );
        } else {
            assert!(result.verified_readback.is_none());
            assert_eq!(st.calibration_in_progress, Some(true));
            assert!(st.sleep_guard_active);
        }
    }
}

fn dual_display_os() -> FakeDisplayOs {
    let m240 = DisplayMode {
        width: 2560,
        height: 1600,
        bits_per_pel: 32,
        display_orientation: 0,
        display_fixed_output: 0,
        display_flags: 0,
        display_frequency: 240,
    };
    let m60 = DisplayMode {
        display_frequency: 60,
        ..m240
    };
    let mut os = FakeDisplayOs {
        active_routes: vec![
            PanelRoute {
                source: Some(r"\\.\DISPLAY1".into()),
                technology: 11, // embedded eDP
                base_technology: 11,
                device_path: Some(r"\\?\DISPLAY#INT#1#{g}".into()),
                friendly_name: Some("Built-in".into()),
                source_adapter: 1,
                source_id: 0,
                target_adapter: 1,
                target_id: 10,
                target_available: true,
            },
            PanelRoute {
                source: Some(r"\\.\DISPLAY2".into()),
                technology: EXTERNAL_DISPLAY_PORT,
                base_technology: EXTERNAL_DISPLAY_PORT,
                device_path: Some(r"\\?\DISPLAY#EXT#2#{g}".into()),
                friendly_name: Some("External".into()),
                source_adapter: 1,
                source_id: 1,
                target_adapter: 1,
                target_id: 11,
                target_available: true,
            },
        ],
        ..Default::default()
    };
    os.modes
        .insert(r"\\.\DISPLAY1".into(), (m240, vec![m60, m240]));
    os.modes
        .insert(r"\\.\DISPLAY2".into(), (m240, vec![m60, m240]));
    os
}

#[test]
fn battery_boot_reenumerates_panel_when_modes_arrive_after_logon() {
    use preysense_core::display::{DisplayRefreshOutcome, apply_auto_refresh};

    let source = r"\\.\DISPLAY1";
    let mut mgr = DisplayManager::new(dual_display_os());
    let rates = &mut mgr.adapter_mut().modes.get_mut(source).unwrap().1;
    let low = rates.remove(0);
    assert!(matches!(
        apply_auto_refresh(&mut mgr, PowerSourceKind::Battery),
        DisplayRefreshOutcome::NoOp { refresh_hz: 240, .. }
    ));
    assert!(mgr.adapter().writes.lock().unwrap().is_empty());
    mgr.adapter_mut().modes.get_mut(source).unwrap().1.push(low);
    assert!(matches!(
        apply_auto_refresh(&mut mgr, PowerSourceKind::Battery),
        DisplayRefreshOutcome::Applied { refresh_hz: 60, .. }
    ));
    assert_eq!(*mgr.adapter().writes.lock().unwrap(), [(source.to_owned(), 60)]);
}

#[test]
fn display_auto_refresh_restricted_to_internal_panel_and_manual_external_allowed() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let os = dual_display_os();
    let writes = os.writes.clone();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(os))));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // AutoPowerSource & DdsRestoration must reject external display.
    let auto_ext = rt.set_auto_display_refresh_hz(
        RequestId(1),
        r"\\.\DISPLAY2",
        60,
        DisplayWritePurpose::AutoPowerSource,
    );
    assert_eq!(auto_ext.outcome, CommandOutcome::Rejected);
    let dds_ext = rt.set_auto_display_refresh_hz(
        RequestId(2),
        r"\\.\DISPLAY2",
        60,
        DisplayWritePurpose::DdsRestoration,
    );
    assert_eq!(dds_ext.outcome, CommandOutcome::Rejected);
    assert!(writes.lock().unwrap().is_empty());

    // AutoPowerSource on internal panel succeeds, duplicate is NoOp.
    let auto_int = rt.set_auto_display_refresh_hz(
        RequestId(3),
        "internal",
        60,
        DisplayWritePurpose::AutoPowerSource,
    );
    assert_eq!(auto_int.outcome, CommandOutcome::Applied);
    let auto_int_dup = rt.set_auto_display_refresh_hz(
        RequestId(4),
        "internal",
        60,
        DisplayWritePurpose::AutoPowerSource,
    );
    assert_eq!(auto_int_dup.outcome, CommandOutcome::NoOp);

    // Manual refresh rate on external display succeeds.
    let man_ext = rt.handle_command(env(
        5,
        None,
        HardwareCommand::SetDisplayRefreshHz {
            display_id: r"\\.\DISPLAY2".into(),
            refresh_hz: 60,
        },
    ));
    assert_eq!(man_ext.outcome, CommandOutcome::Applied);
    assert_eq!(
        *writes.lock().unwrap(),
        vec![(r"\\.\DISPLAY1".into(), 60), (r"\\.\DISPLAY2".into(), 60)]
    );
}

#[test]
fn sleep_resume_and_shutdown_preserve_external_driver_and_release_lighting() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);
    inner.msr_registers.insert(MSR_PKG_ENERGY_STATUS, 1_000);
    let raw_ops = Arc::new(Mutex::new(inner));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, raw_ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();
    assert_eq!(
        driver.service_ownership(),
        DriverServiceOwnership::ExternalAttached
    );

    let audio_dropped = Arc::new(AtomicBool::new(false));
    let audio_drop_flag = audio_dropped.clone();
    let wmi = FakeWmi::new(PowerMode::Balanced);
    let dds_state = Arc::new(Mutex::new(FakeDdsState {
        status: Some(DdsStatus {
            is_supported: true,
            is_automatic: true,
            active_mux: DdsActiveMux::Optimus,
            kmd_response: 0,
            sr_type: 0,
        }),
        ..Default::default()
    }));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    sub.wmi_session = Some(Box::new(wmi));
    sub.dds = Some(Arc::new(preysense_gpu::dds::NvidiaDdsService::new(
        SharedNvCplBackend(Arc::new(FakeDdsBackend(dds_state.clone()))),
    )));
    sub.lighting
        .add_sink(Box::new(DummySink), Default::default());
    sub.lighting.set_audio_factory(move || {
        audio_drop_flag.store(false, Ordering::SeqCst);
        Ok(Box::new(DummyAudio {
            dropped: audio_drop_flag.clone(),
        }))
    });
    sub.lighting.set_effect(Box::new(SpectrumEffect::default()));
    sub.oem_lighting = Some(Arc::new(
        preysense_lighting::devices::OemLightingController::new(
            preysense_lighting::devices::LightingControllerBackends::default(),
        ),
    ));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // Start lighting and verify lazy resource allocation + suspend release + resume restore.
    rt.coordinator_mut().backend_mut().lighting_mut().start();
    assert!(
        rt.coordinator()
            .backend()
            .lighting()
            .has_active_audio_capture()
    );
    assert!(!audio_dropped.load(Ordering::SeqCst));
    let tick1 = rt.tick_lighting(100).expect("active lighting ticks");
    assert!(tick1.frames_sent <= 1);
    rt.notify_suspend();
    assert_eq!(
        rt.coordinator().backend().lighting().lifecycle_state(),
        SubsystemLifecycleState::Suspended
    );
    assert!(rt.tick_lighting(200).is_none());
    assert!(
        !rt.coordinator()
            .backend()
            .lighting()
            .has_active_audio_capture()
    );
    assert!(audio_dropped.load(Ordering::SeqCst));
    assert!(rt.notify_resume().is_ok());
    assert_eq!(
        rt.coordinator().backend().lighting().lifecycle_state(),
        SubsystemLifecycleState::Active
    );
    assert!(
        rt.coordinator()
            .backend()
            .lighting()
            .has_active_audio_capture()
    );

    // Scoped DDS switch opens & closes session cleanly; BIOS MUX records NonReversible.
    let dds_res = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Dgpu),
    ));
    assert_eq!(dds_res.outcome, CommandOutcome::Applied);
    {
        let st = dds_state.lock().unwrap();
        assert_eq!(st.active_sessions, 0);
        assert_eq!(st.open_count, st.close_count);
    }

    let mux_res = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::DgpuOnly),
    ));
    assert_eq!(mux_res.outcome, CommandOutcome::Applied);
    let tx = rt.coordinator().backend().last_transaction().unwrap();
    assert_eq!(tx.step_outcomes[0].0, "bios_gpu_mux");
    assert_eq!(tx.step_outcomes.len(), 1);
    assert!(!tx.recovery_attempted);
    let _ = StepRecoveryKind::NonReversible;

    // Modify PL1/PL2, then ShutdownAndRestore must roll them back, stop lighting, and NOT stop ExternalAttached driver.
    let _ = rt.handle_command(env(
        3,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(80),
            pl2_watts: Some(90),
            tau_seconds: Some(28),
        },
    ));
    let shutdown = rt.handle_command(env(4, None, HardwareCommand::ShutdownAndRestore));
    assert_eq!(shutdown.outcome, CommandOutcome::Applied);
    assert_eq!(
        rt.coordinator().backend().lighting().lifecycle_state(),
        SubsystemLifecycleState::Stopped
    );
    assert!(audio_dropped.load(Ordering::SeqCst));
    let g = raw_ops.lock().unwrap();
    assert_eq!(
        g.msr_registers.get(&MSR_PKG_POWER_LIMIT).copied(),
        Some(0x0000_8208_0000_8168)
    );
    assert_eq!(g.close_device_call_count, 1);
    assert_eq!(g.stop_service_call_count, 0);
    assert_eq!(g.delete_service_call_count, 0);
    drop(g);
}

#[test]
fn owned_driver_service_is_stopped_on_shutdown_and_panther_lake_eram_guarded() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_stopped();
    seed_phn16s71_eram(&mut inner);
    // Panther Lake out-of-range ERAM PL1/PL2 bytes: 0x3002 (1536.25 W), 0x8002 (4096.25 W).
    inner.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x14, &[0x30, 0x02, 0x80, 0x02]);
    inner.physical_bytes.insert(ACTP_PHYSICAL_ADDRESS, 0x08);
    let ops = Arc::new(Mutex::new(inner));
    let svc = Arc::new(
        PreySenseDriverService::with_test_hooks(
            DEFAULT_SERVICE_NAME,
            ops.clone(),
            Arc::new(MockDriverExtractor(PathBuf::from(
                r"C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys",
            ))),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let driver =
        Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), Some(svc)).unwrap());
    driver.initialize(true).unwrap();
    assert_eq!(
        driver.service_ownership(),
        DriverServiceOwnership::PreySenseOwned
    );

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));

    let mut cfg = make_phn16s71_config(clock);
    cfg.eram_model_hint = Some("Predator PHN16S-I51".into());
    let mut rt = make_runtime(cfg, sub);

    let diag = rt
        .coordinator_mut()
        .backend_mut()
        .sample_ec_diagnostics()
        .unwrap();
    assert_eq!(
        diag.ec_requested_pl1_status,
        EramPowerReadingStatus::OutOfRange
    );
    assert_eq!(
        diag.ec_requested_pl2_status,
        EramPowerReadingStatus::OutOfRange
    );
    assert_eq!(diag.ec_requested_pl1_watts, None);
    assert_eq!(diag.ec_requested_pl2_watts, None);

    // LCD overdrive skips no-op, writes on change, and rejects 0xFF sentinel.
    let od_noop = rt.handle_command(env(1, None, HardwareCommand::SetLcdOverdrive(false)));
    assert_eq!(od_noop.outcome, CommandOutcome::NoOp);
    let od_on = rt.handle_command(env(2, None, HardwareCommand::SetLcdOverdrive(true)));
    assert_eq!(od_on.outcome, CommandOutcome::Applied);

    // Shutdown stops PreySenseOwned service (but never deletes it).
    rt.shutdown_and_restore().unwrap();
    let g = ops.lock().unwrap();
    assert_eq!(g.close_device_call_count, 1);
    assert_eq!(g.stop_service_call_count, 1);
    assert_eq!(g.delete_service_call_count, 0);
}

#[test]
fn wmi_nonzero_status_and_cool_boost_byte_offsets_enforced() {
    let clock = Arc::new(FakeClock::new(0, 0));

    // 1. Non-zero gmOutput status on GetGamingMiscSetting must fail (never decode Quiet).
    let mut bad_wmi = FakeWmi::new(PowerMode::Quiet);
    bad_wmi.misc_get_status_override = Some(0x0001);
    bad_wmi.overdrive_raw = 0x0001; // non-zero status on GetGamingProfile
    let mut sub_bad = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_bad.wmi_session = Some(Box::new(bad_wmi));
    let mut rt_bad = make_runtime(make_phn16s71_config(clock.clone()), sub_bad);
    assert!(
        rt_bad
            .coordinator_mut()
            .backend_mut()
            .read_power_mode()
            .is_err()
    );
    assert_eq!(
        rt_bad
            .handle_command(env(1, None, HardwareCommand::SetLcdOverdrive(true)))
            .outcome,
        CommandOutcome::Unsupported
    );

    // 2. CoolBoost kind lives in byte 2 (>>16), state lives in byte 1 (>>8), low byte must be 0.
    let mut cb_wrong_kind = FakeWmi::new(PowerMode::Balanced);
    cb_wrong_kind.cool_boost_kind_reply = 1u64 << 8; // wrong byte!
    let cb_writes_wrong = cb_wrong_kind.cool_boost_writes.clone();
    let mut sub_cb_wrong = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_cb_wrong.wmi_session = Some(Box::new(cb_wrong_kind));
    let mut cfg = make_phn16s71_config(clock.clone());
    cfg.product_name = "Predator PH16-72".into();
    cfg.cool_boost_supported = true;
    let mut rt_cb_wrong = make_runtime(cfg, sub_cb_wrong);
    assert_eq!(
        rt_cb_wrong
            .handle_command(env(
                2,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Unsupported
    );
    assert_eq!(cb_writes_wrong.load(Ordering::SeqCst), 0);

    // Valid kind (byte 2 == 1), valid state (byte 1 == 0 -> enable -> byte 1 == 1), then NoOp.
    let mut cb_wmi = FakeWmi::new(PowerMode::Balanced);
    let cb_writes = cb_wmi.cool_boost_writes.clone();
    cb_wmi.cool_boost_kind_reply = 1u64 << 16;
    cb_wmi.cool_boost_state_reply = 0;
    let mut sub_cb = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_cb.wmi_session = Some(Box::new(cb_wmi));
    let mut cfg_ok = make_phn16s71_config(clock.clone());
    cfg_ok.product_name = "Predator PH16-72".into();
    cfg_ok.cool_boost_supported = true;
    let mut rt_cb = make_runtime(cfg_ok, sub_cb);
    assert_eq!(
        rt_cb
            .handle_command(env(
                3,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(cb_writes.load(Ordering::SeqCst), 1);
    assert_eq!(
        rt_cb
            .handle_command(env(
                4,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(cb_writes.load(Ordering::SeqCst), 1);

    // Non-zero APGE status byte fails cleanly.
    let mut cb_err = FakeWmi::new(PowerMode::Balanced);
    cb_err.cool_boost_kind_reply = (1u64 << 16) | 0x01;
    let mut sub_cb_err = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_cb_err.wmi_session = Some(Box::new(cb_err));
    let mut cfg_err = make_phn16s71_config(clock);
    cfg_err.product_name = "Predator PH16-72".into();
    cfg_err.cool_boost_supported = true;
    let mut rt_cb_err = make_runtime(cfg_err, sub_cb_err);
    assert_eq!(
        rt_cb_err
            .handle_command(env(
                5,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Failed
    );
}

#[test]
fn sleeping_gpu_uses_one_set_no_get_then_verifies_on_natural_wake() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    let transport = Arc::new(CountingRuntimeTransport::new(0));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        transport.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    let mut config = make_phn16s71_config(clock);
    config.allow_sleep_safe_gpu_cap_in_d3 = true;
    let mut rt = make_runtime(config, sub);
    let cap = |n, w| env(n, None, HardwareCommand::SetGpuPowerCapWatts(w));
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), None);
    assert_eq!(
        rt.handle_command(cap(1, Some(93))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    assert_eq!(transport.total_calls(), 0);
    power.set_power_state(Some(POWER_DEVICE_D0));
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((15, 150)));
    power.set_power_state(Some(POWER_DEVICE_D3));
    let reads = transport.read_calls.load(Ordering::SeqCst);
    let staged = rt.handle_command(cap(2, Some(93)));
    assert_eq!(staged.outcome, CommandOutcome::Applied);
    assert!(staged.verified_readback.is_none());
    assert!(rt.coordinator().backend().gpu_cap_verification_pending());
    assert_eq!(
        rt.handle_command(cap(3, Some(93))).outcome,
        CommandOutcome::NoOp
    );
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((15, 150)));
    assert_eq!(transport.sleep_set_calls.load(Ordering::SeqCst), 1);
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), reads);
    power.set_power_state(Some(POWER_DEVICE_D0));
    assert_eq!(
        rt.handle_command(cap(4, Some(93))).outcome,
        CommandOutcome::NoOp
    );
    assert!(!rt.coordinator().backend().gpu_cap_verification_pending());
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), reads + 1);
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 0);
    power.set_power_state(Some(POWER_DEVICE_D3));
    assert_eq!(
        rt.handle_command(cap(5, None)).outcome,
        CommandOutcome::Applied
    );
    assert_eq!(
        rt.handle_command(cap(6, None)).outcome,
        CommandOutcome::NoOp
    );
    assert_eq!(transport.sleep_clear_calls.load(Ordering::SeqCst), 1);
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), reads + 1);
    power.set_power_state(Some(POWER_DEVICE_D0));
    assert_eq!(
        rt.handle_command(cap(7, None)).outcome,
        CommandOutcome::NoOp
    );
    assert!(!rt.coordinator().backend().gpu_cap_verification_pending());
    assert_eq!(transport.clear_calls.load(Ordering::SeqCst), 0);

    power.set_power_state(Some(POWER_DEVICE_D3));
    assert_eq!(
        rt.handle_command(cap(8, Some(96))).outcome,
        CommandOutcome::Applied
    );
    transport.obs.lock().unwrap().pcf_runtime_mw = Some(82_000);
    power.set_power_state(Some(POWER_DEVICE_D0));
    assert_eq!(
        rt.handle_command(cap(9, Some(96))).outcome,
        CommandOutcome::Rejected
    );
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 0);
    power.set_power_state(Some(POWER_DEVICE_D3));
    let calls = transport.total_calls();
    assert_eq!(
        rt.handle_command(cap(10, Some(94))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    rt.coordinator_mut()
        .backend_mut()
        .note_gpu_topology_changed();
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), None);
    assert_eq!(
        rt.handle_command(cap(11, Some(94))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    rt.shutdown_and_restore().unwrap();
    assert_eq!(transport.total_calls(), calls);
}

fn gpu_cap_fixture(
    source: Arc<Mutex<PowerSourceKind>>,
    block_on_battery: bool,
) -> (
    HardwareRuntime,
    Arc<FakePowerStateProvider>,
    Arc<CountingRuntimeTransport>,
) {
    let clock = Arc::new(FakeClock::default());
    let power = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D0,
    )));
    let transport = Arc::new(CountingRuntimeTransport::new(0));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power.clone(),
        Arc::new(move || *source.lock().unwrap()),
    );
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        transport.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    let mut cfg = make_phn16s71_config(clock);
    cfg.allow_sleep_safe_gpu_cap_in_d3 = true;
    if block_on_battery {
        cfg.block_gpu_power_cap_on_battery = true;
    }
    (make_runtime(cfg, sub), power, transport)
}

#[test]
fn battery_gpu_cap_survives_source_changes_and_defers_during_system_sleep() {
    let source = Arc::new(Mutex::new(PowerSourceKind::Battery));
    let (mut rt, power, transport) = gpu_cap_fixture(source.clone(), false);
    let cap = |id, watts| env(id, None, HardwareCommand::SetGpuPowerCapWatts(watts));
    assert_eq!(
        rt.handle_command(cap(1, Some(90))).outcome,
        CommandOutcome::Applied
    );
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 2);
    *source.lock().unwrap() = PowerSourceKind::Ac;
    rt.notify_power_source(PowerSourceKind::Ac);
    assert_eq!(
        rt.handle_command(cap(2, Some(90))).outcome,
        CommandOutcome::NoOp
    );
    *source.lock().unwrap() = PowerSourceKind::Battery;
    power.set_power_state(Some(POWER_DEVICE_D3));
    rt.notify_power_source(PowerSourceKind::Battery);
    let before_sleep = transport.total_calls();
    assert_eq!(
        rt.handle_command(cap(3, Some(90))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    assert_eq!(
        rt.handle_command(cap(6, Some(85))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    rt.notify_suspend();
    power.set_power_state(Some(POWER_DEVICE_D0));
    assert_eq!(rt.probe_gpu_power_cap_range_watts_with_wake(true), None);
    assert_eq!(
        rt.handle_command(cap(4, Some(85))).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    assert_eq!(transport.total_calls(), before_sleep);
    rt.notify_resume().unwrap();
    assert_eq!(
        rt.handle_command(cap(5, Some(85))).outcome,
        CommandOutcome::Applied
    );
    rt.shutdown_and_restore().unwrap();
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 2);
    assert_eq!(transport.clear_calls.load(Ordering::SeqCst), 1);
    assert_eq!(transport.obs.lock().unwrap().pcf_runtime_mw, Some(0));
}

#[test]
fn optional_battery_block_still_permits_owned_release_only_on_enabled_gpu() {
    let source = Arc::new(Mutex::new(PowerSourceKind::Ac));
    let (mut rt, power, transport) = gpu_cap_fixture(source.clone(), true);
    let cap = |id, watts| env(id, None, HardwareCommand::SetGpuPowerCapWatts(watts));
    assert_eq!(
        rt.handle_command(cap(1, Some(90))).outcome,
        CommandOutcome::Applied
    );
    *source.lock().unwrap() = PowerSourceKind::Battery;
    rt.notify_power_source(PowerSourceKind::Battery);
    let calls = transport.total_calls();
    assert_eq!(
        rt.handle_command(cap(2, Some(75))).outcome,
        CommandOutcome::Rejected
    );
    for (id, disabled) in [(3, None), (4, Some(true))] {
        power.state.lock().unwrap().nvidia_disabled = disabled;
        assert_eq!(
            rt.handle_command(cap(id, None)).outcome,
            CommandOutcome::TemporarilyUnavailable
        );
    }
    assert_eq!(transport.total_calls(), calls);
    power.state.lock().unwrap().nvidia_disabled = Some(false);
    assert_eq!(
        rt.handle_command(cap(5, None)).outcome,
        CommandOutcome::Applied
    );
    assert_eq!(transport.clear_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn external_bank5_change_during_set_or_clear_prevents_write_and_sleeping_retry() {
    for target in [Some(95), None] {
        let (mut rt, power, transport) =
            gpu_cap_fixture(Arc::new(Mutex::new(PowerSourceKind::Battery)), false);
        let cap = |id, watts| env(id, None, HardwareCommand::SetGpuPowerCapWatts(watts));
        assert_eq!(
            rt.handle_command(cap(1, Some(90))).outcome,
            CommandOutcome::Applied
        );
        *transport.external_cap_before_write.lock().unwrap() = Some(73_000);
        assert_eq!(
            rt.handle_command(cap(2, target)).outcome,
            CommandOutcome::Failed
        );
        power.set_power_state(Some(POWER_DEVICE_D3));
        let calls = transport.total_calls();
        assert_eq!(
            rt.handle_command(cap(3, target)).outcome,
            CommandOutcome::TemporarilyUnavailable
        );
        assert_eq!(transport.total_calls(), calls);
        power.set_power_state(Some(POWER_DEVICE_D0));
        assert_eq!(
            rt.handle_command(cap(4, None)).outcome,
            CommandOutcome::Rejected
        );
        rt.shutdown_and_restore().unwrap();
        assert_eq!(transport.obs.lock().unwrap().pcf_runtime_mw, Some(73_000));
        assert_eq!(transport.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(transport.clear_calls.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn same_gpu_cap_rechecks_ownership_after_resume_and_external_changes() {
    let (mut rt, power, transport) =
        gpu_cap_fixture(Arc::new(Mutex::new(PowerSourceKind::Ac)), false);
    let request = |id| env(id, None, HardwareCommand::SetGpuPowerCapWatts(Some(90)));
    assert_eq!(
        rt.handle_command(request(1)).outcome,
        CommandOutcome::Applied
    );
    assert_eq!(rt.handle_command(request(2)).outcome, CommandOutcome::NoOp);
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 1);
    power.set_power_state(Some(POWER_DEVICE_D3));
    assert_eq!(
        rt.handle_command(request(5)).outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    assert_eq!(transport.sleep_set_calls.load(Ordering::SeqCst), 0);
    rt.notify_suspend();
    power.set_power_state(Some(POWER_DEVICE_D0));
    transport.obs.lock().unwrap().pcf_runtime_mw = Some(0);
    rt.notify_resume().unwrap();
    assert_eq!(
        rt.handle_command(request(3)).outcome,
        CommandOutcome::Applied
    );
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 2);
    transport.obs.lock().unwrap().pcf_runtime_mw = Some(75_000);
    assert_eq!(
        rt.handle_command(request(4)).outcome,
        CommandOutcome::Rejected
    );
    rt.shutdown_and_restore().unwrap();
    assert_eq!(transport.set_calls.load(Ordering::SeqCst), 2);
    assert_eq!(transport.clear_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn gpu_power_cap_external_preservation_in_eco_and_d3_shutdown_honesty() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D0,
    )));
    // Existing external 80 W cap (80_000 mW).
    let nvpcf = Arc::new(CountingRuntimeTransport::new(80_000));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        nvpcf.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Eco)));

    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);

    // 0 W rejected cleanly.
    assert_eq!(
        rt.handle_command(env(1, None, HardwareCommand::SetGpuPowerCapWatts(Some(0))))
            .outcome,
        CommandOutcome::Rejected
    );

    // Eco does not restrict caps, but the external 80 W cap is preserved -> Rejected (not Applied!).
    assert_eq!(
        rt.handle_command(env(4, None, HardwareCommand::SetGpuPowerCapWatts(Some(95))))
            .outcome,
        CommandOutcome::Rejected
    );
    assert_eq!(nvpcf.set_calls.load(Ordering::SeqCst), 0);

    // Clear external cap, apply owned 90 W cap, then replace externally with 75 W.
    nvpcf.obs.lock().unwrap().pcf_runtime_mw = Some(0);
    assert_eq!(
        rt.handle_command(env(5, None, HardwareCommand::SetGpuPowerCapWatts(Some(90))))
            .outcome,
        CommandOutcome::Applied
    );
    nvpcf.obs.lock().unwrap().pcf_runtime_mw = Some(75_000);
    assert_eq!(
        rt.handle_command(env(6, None, HardwareCommand::SetGpuPowerCapWatts(None)))
            .outcome,
        CommandOutcome::Rejected
    );
    assert_eq!(nvpcf.clear_calls.load(Ordering::SeqCst), 0);

    // Apply owned 90 W again, put dGPU into D3, then shutdown must NOT call NVPCF and must report PartialFailure.
    nvpcf.obs.lock().unwrap().pcf_runtime_mw = Some(0);
    assert_eq!(
        rt.handle_command(env(7, None, HardwareCommand::SetGpuPowerCapWatts(Some(90))))
            .outcome,
        CommandOutcome::Applied
    );
    let calls_before_sleep = nvpcf.total_calls();
    power_provider.set_power_state(Some(POWER_DEVICE_D3));
    let shutdown = rt.shutdown_and_restore();
    assert!(matches!(
        shutdown,
        Err(preysense_contracts::HardwareBackendError::PartialFailure(_))
    ));
    assert_eq!(nvpcf.total_calls(), calls_before_sleep);
}

#[test]
fn gpu_mode_tile_igpu_safety_auto_recovery_and_dgpu_only_noop() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    let wmi = FakeWmi::new(PowerMode::Balanced);
    let mux_writes = wmi.mux_writes.clone();
    let dds_state = Arc::new(Mutex::new(FakeDdsState::default()));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(wmi));
    sub.dds = Some(Arc::new(preysense_gpu::dds::NvidiaDdsService::new(
        SharedNvCplBackend(Arc::new(FakeDdsBackend(dds_state.clone()))),
    )));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 1. IgpuOnly without DisplayManager fails closed without disabling adapter.
    assert_eq!(
        rt.handle_command(env(
            1,
            None,
            HardwareCommand::SetGpuModeTile(GpuModeTile::IgpuOnly)
        ))
        .outcome,
        CommandOutcome::Rejected
    );
    assert!(
        power_provider
            .state
            .lock()
            .unwrap()
            .set_enabled_calls
            .is_empty()
    );

    // 2. Auto while NVIDIA adapter is disabled re-enables adapter AND reconciles DDS to Automatic.
    power_provider.state.lock().unwrap().nvidia_disabled = Some(true);
    let reenable = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Auto),
    ));
    assert_eq!(reenable.outcome, CommandOutcome::Applied);
    assert_eq!(
        power_provider.state.lock().unwrap().set_enabled_calls,
        vec![true]
    );
    assert_eq!(
        reenable
            .verified_readback
            .as_ref()
            .and_then(|v| v.get("adapter_reenabled"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        reenable
            .verified_readback
            .as_ref()
            .and_then(|v| v.get("dds_reconciled"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    let dds_opens_after_reenable = dds_state.lock().unwrap().open_count;
    assert!(dds_opens_after_reenable > 0);
    assert!(
        dds_state
            .lock()
            .unwrap()
            .status
            .is_some_and(|s| s.matches(DdsDisplayMode::Automatic))
    );
    power_provider.state.lock().unwrap().nvidia_disabled = Some(false);

    // 3. Auto while BIOS discrete-only MUX is active stages BIOS Automatic MUX (NonReversible),
    //    and a second Auto before reboot returns NoOp without a redundant WMI write.
    power_provider.state.lock().unwrap().discrete_only = true;
    let bios_auto = rt.handle_command(env(
        3,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Auto),
    ));
    assert_eq!(bios_auto.outcome, CommandOutcome::Applied);
    assert_eq!(mux_writes.lock().unwrap().len(), 1);
    assert!(
        !rt.coordinator()
            .backend()
            .last_transaction()
            .unwrap()
            .recovery_attempted
    );
    assert_eq!(
        dds_state.lock().unwrap().open_count,
        dds_opens_after_reenable
    );
    let bios_auto_noop = rt.handle_command(env(
        30,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Auto),
    ));
    assert_eq!(bios_auto_noop.outcome, CommandOutcome::NoOp);
    assert_eq!(mux_writes.lock().unwrap().len(), 1);

    // 4. DgpuOnly skips redundant WMI write when read_gpu_mux already reports Discrete.
    let dgpu_res = rt.handle_command(env(
        4,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::DgpuOnly),
    ));
    assert_eq!(dgpu_res.outcome, CommandOutcome::Applied);
    assert_eq!(mux_writes.lock().unwrap().len(), 2);
    let dgpu_noop = rt.handle_command(env(
        5,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::DgpuOnly),
    ));
    assert_eq!(dgpu_noop.outcome, CommandOutcome::NoOp);
    assert_eq!(mux_writes.lock().unwrap().len(), 2);

    // 5. Dual-started adapters (PHN16S-71 live behavior) with BIOS MUX Discrete:
    // Auto must route to BIOS Automatic MUX without calling DDS, and Optimus/Dgpu/IgpuOnly must reject.
    power_provider.state.lock().unwrap().discrete_only = false;
    power_provider.state.lock().unwrap().nvidia_disabled = Some(false);
    assert_eq!(
        rt.handle_command(env(
            6,
            None,
            HardwareCommand::SetGpuModeTile(GpuModeTile::Optimus)
        ))
        .outcome,
        CommandOutcome::Rejected
    );
    assert_eq!(
        rt.handle_command(env(
            7,
            None,
            HardwareCommand::SetGpuModeTile(GpuModeTile::Dgpu)
        ))
        .outcome,
        CommandOutcome::Rejected
    );
    assert_eq!(
        rt.handle_command(env(
            8,
            None,
            HardwareCommand::SetGpuModeTile(GpuModeTile::IgpuOnly)
        ))
        .outcome,
        CommandOutcome::Rejected
    );
    let dual_auto = rt.handle_command(env(
        9,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Auto),
    ));
    assert_eq!(dual_auto.outcome, CommandOutcome::Applied);
    assert_eq!(
        dual_auto
            .verified_readback
            .as_ref()
            .and_then(|v| v.get("requires_reboot"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(mux_writes.lock().unwrap().len(), 3);
    assert_eq!(
        dds_state.lock().unwrap().open_count,
        dds_opens_after_reenable
    );
}

#[test]
fn gpu_mode_tile_igpu_only_uses_core_validation_readback_and_rollback() {
    let optimus = DdsStatus {
        is_supported: true,
        is_automatic: false,
        active_mux: DdsActiveMux::Optimus,
        kmd_response: 0,
        sr_type: 0,
    };
    let build = |status: Option<DdsStatus>, with_dds: bool| {
        let clock = Arc::new(FakeClock::new(0, 0));
        let power = Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        let dds_state = Arc::new(Mutex::new(FakeDdsState {
            status,
            ..Default::default()
        }));
        let igpu_checks = Arc::new(AtomicUsize::new(usize::MAX));
        let mut sub = RuntimeSubsystems::with_providers(
            clock.clone(),
            power.clone(),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
        if with_dds {
            sub.dds = Some(Arc::new(preysense_gpu::dds::NvidiaDdsService::new(
                SharedNvCplBackend(Arc::new(FakeDdsBackend(dds_state.clone()))),
            )));
        }
        sub.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(
            FakeDisplayOs {
                igpu_desktop_checks: igpu_checks.clone(),
                ..Default::default()
            },
        ))));
        let rt = make_runtime(make_phn16s71_config(clock), sub);
        (rt, power, igpu_checks, dds_state)
    };
    let igpu_only = |rt: &mut HardwareRuntime, id: u64| {
        rt.handle_command(env(
            id,
            None,
            HardwareCommand::SetGpuModeTile(GpuModeTile::IgpuOnly),
        ))
    };
    let set_calls =
        |power: &FakePowerStateProvider| power.state.lock().unwrap().set_enabled_calls.clone();

    // Validated Optimus routing on the iGPU: disable is applied and confirmed, DDS untouched.
    let (mut rt, power, _, dds_state) = build(Some(optimus), true);
    assert_eq!(igpu_only(&mut rt, 1).outcome, CommandOutcome::Applied);
    assert_eq!(set_calls(&power), vec![false]);
    assert_eq!(power.state.lock().unwrap().nvidia_disabled, Some(true));
    assert_eq!(dds_state.lock().unwrap().status, Some(optimus));
    assert_eq!(igpu_only(&mut rt, 2).outcome, CommandOutcome::NoOp);
    assert_eq!(set_calls(&power), vec![false]);

    // DDS dGPU, Auto routed through NVIDIA, unverifiable DDS, and missing DDS all fail closed
    // without touching the adapter or re-routing DDS.
    let dgpu = DdsStatus {
        active_mux: DdsActiveMux::Dgpu,
        ..optimus
    };
    let auto_on_dgpu = DdsStatus {
        is_automatic: true,
        active_mux: DdsActiveMux::Dgpu,
        ..optimus
    };
    for (status, with_dds) in [
        (Some(dgpu), true),
        (Some(auto_on_dgpu), true),
        (None, true),
        (Some(optimus), false),
    ] {
        let (mut rt, power, _, dds_state) = build(status, with_dds);
        assert_eq!(igpu_only(&mut rt, 3).outcome, CommandOutcome::Rejected);
        assert!(set_calls(&power).is_empty());
        assert_eq!(dds_state.lock().unwrap().status, status);
    }

    // Unknown adapter state is refused rather than assumed enabled.
    let (mut rt, power, _, _) = build(Some(optimus), true);
    power.state.lock().unwrap().nvidia_disabled = None;
    assert_eq!(igpu_only(&mut rt, 4).outcome, CommandOutcome::Rejected);
    assert!(set_calls(&power).is_empty());

    // NVIDIA still owns the desktop before the switch: refused without writes.
    let (mut rt, power, igpu_checks, _) = build(Some(optimus), true);
    igpu_checks.store(0, Ordering::SeqCst);
    assert_eq!(igpu_only(&mut rt, 5).outcome, CommandOutcome::Rejected);
    assert!(set_calls(&power).is_empty());

    // Desktop does not settle on the iGPU after disabling: the adapter is re-enabled and the
    // command fails without trying another mode.
    let (mut rt, power, igpu_checks, dds_state) = build(Some(optimus), true);
    igpu_checks.store(1, Ordering::SeqCst);
    assert_eq!(igpu_only(&mut rt, 6).outcome, CommandOutcome::Failed);
    assert_eq!(set_calls(&power), vec![false, true]);
    assert_eq!(power.state.lock().unwrap().nvidia_disabled, Some(false));
    assert_eq!(dds_state.lock().unwrap().status, Some(optimus));
}

#[test]
fn cpu_tau_validation_missing_platform_info_and_failed_baseline_hygiene() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    // Seed RAPL unit, MSR 0x610, host bridge + locked MCHBAR MMIO (0x59A4 bit 31 = lock),
    // and intentionally omit MSR_PLATFORM_INFO first.
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);
    inner
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, (105u64 << 16) | (5u64 << 24));
    inner.pci_registers.insert(0, 0x7D14_8086); // Arrow/Meteor layout
    inner.pci_registers.insert(0x48u64 << 32, 0xFED0_0001);
    inner.pci_registers.insert(0x4Cu64 << 32, 0);
    inner.physical_dwords.insert(0xFED0_59A0, 0x0000_8168);
    inner.physical_dwords.insert(0xFED0_59A4, 0x8000_8208); // locked!

    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 1. Tau above TAU_INFINITE_SECONDS (449) is rejected.
    let bad_tau = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(60),
            pl2_watts: Some(80),
            tau_seconds: Some(450),
        },
    ));
    assert_eq!(bad_tau.outcome, CommandOutcome::Rejected);

    // 2. Locked MMIO fails without mutating MSR 0x610 or retaining a baseline for shutdown.
    let locked_mmio = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(60),
            pl2_watts: Some(80),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(locked_mmio.outcome, CommandOutcome::Failed);
    assert!(locked_mmio.detail.as_deref().unwrap().contains("locked"));
    // An unreadable second register must also block the MSR write.
    ops.lock()
        .unwrap()
        .inner
        .physical_dwords
        .remove(&0xFED0_59A4);
    let unreadable = rt.handle_command(env(
        20,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: None,
            pl2_watts: Some(80),
            tau_seconds: None,
        },
    ));
    assert_eq!(unreadable.outcome, CommandOutcome::TemporarilyUnavailable);
    assert!(
        !ops.lock()
            .unwrap()
            .inner
            .recorded_ioctls
            .iter()
            .any(|i| i.code == IOCTL_MSR_WRITE)
    );

    // 3. Missing MSR_PLATFORM_INFO fails closed as TemporarilyUnavailable.
    let missing_info = rt.handle_command(env(
        3,
        None,
        HardwareCommand::SetCpuThermalLimit {
            enabled: true,
            target_celsius: Some(90),
        },
    ));
    assert_eq!(missing_info.outcome, CommandOutcome::TemporarilyUnavailable);

    // Seed MSR_PLATFORM_INFO and inject readback mismatch -> rollback succeeds, baseline not retained.
    ops.lock()
        .unwrap()
        .inner
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    ops.lock().unwrap().corrupt_msr_readback =
        Some((MSR_TEMPERATURE_TARGET, (105u64 << 16) | (2u64 << 24)));
    let prochot_fail = rt.handle_command(env(
        4,
        None,
        HardwareCommand::SetCpuThermalLimit {
            enabled: true,
            target_celsius: Some(90),
        },
    ));
    assert_eq!(prochot_fail.outcome, CommandOutcome::Failed);

    // Shutdown must issue ZERO MSR writes because neither baseline was retained.
    let msr_writes_before = ops
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    rt.shutdown_and_restore().unwrap();
    let msr_writes_after = ops
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    assert_eq!(msr_writes_after, msr_writes_before);

    // Missing MSR_RAPL_POWER_UNIT returns TemporarilyUnavailable (never fabricates 0x000A0E03).
    let mut inner2 = FakeDriverDeviceOps::new_running();
    inner2
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);
    let driver2 = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner2))),
            None,
        )
        .unwrap(),
    );
    driver2.initialize(false).unwrap();
    let clock2 = Arc::new(FakeClock::new(0, 0));
    let mut sub2 = RuntimeSubsystems::with_providers(
        clock2.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub2.driver = Some(driver2);
    let mut rt2 = make_runtime(make_phn16s71_config(clock2), sub2);
    assert_eq!(
        rt2.handle_command(env(
            1,
            None,
            HardwareCommand::SetCpuPowerLimits {
                pl1_watts: Some(60),
                pl2_watts: Some(80),
                tau_seconds: Some(28),
            },
        ))
        .outcome,
        CommandOutcome::TemporarilyUnavailable
    );
}

#[test]
fn shutdown_keeps_driver_for_retry_while_native_fan_table_is_owned() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_running()));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops, None).unwrap());
    driver.initialize(false).unwrap();
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    sub.fan_adapter = Some(Box::new(
        Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap(),
    ));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    let result = rt.apply_native_fan_profile(
        RequestId(1),
        PowerMode::Balanced.to_wmi_byte(),
        &FanCurveProfile::generic_default(),
    );
    assert_eq!(result.outcome, CommandOutcome::Applied);
    let busy = rt
        .transport_health()
        .try_acquire(preysense_contracts::TransportDomain::Ec, 0)
        .unwrap();
    assert!(rt.shutdown_and_restore().is_err());
    assert!(driver.is_initialized());
    busy.complete_ok(1);
    rt.shutdown_and_restore().unwrap();
    assert!(!driver.is_initialized());
}

#[test]
fn fan_partial_failure_dirty_tracking_owned_mode_priority_and_family_mismatch() {
    struct RecordingFanAdapter {
        owned: bool,
        restored_modes: Arc<Mutex<Vec<u8>>>,
    }
    impl FanHardwareAdapter for RecordingFanAdapter {
        fn family(&self) -> FanFamilyId {
            FanFamilyId::Neo16S
        }
        fn has_owned_table(&self) -> bool {
            self.owned
        }
        fn requires_resume_ownership_proof(&self) -> bool {
            false
        }
        fn try_read_live_factory_table(
            &mut self,
            wmi_mode: u8,
            variant_bit: i32,
        ) -> Result<FactoryFanTable, String> {
            Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S)?
                .try_read_live_factory_table(wmi_mode, variant_bit)
        }
        fn try_verify_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            Ok(())
        }
        fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
            self.owned = true;
            Ok(())
        }
        fn try_restore_factory_table(
            &mut self,
            wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            self.restored_modes.lock().unwrap().push(wmi_mode);
            self.owned = false;
            Ok(())
        }
        fn try_encode_firmware_profile(
            &self,
            profile: &FanCurveProfile,
            factory: &FactoryFanTable,
        ) -> Result<Vec<u8>, String> {
            Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S)?
                .try_encode_firmware_profile(profile, factory)
        }
        fn verify_owned_table_after_resume(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
            _expected_owned_table132: &[u8],
        ) -> bool {
            self.owned
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();
    let wmi = FakeWmi::new(PowerMode::Balanced);
    let fan_writes = wmi.fan_behavior_writes.clone();
    let fail_wmi_fan = wmi.fail_fan_behavior.clone();
    let restored_modes = Arc::new(Mutex::new(Vec::new()));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(wmi));
    sub.direct_ec_fan_boost = Some(DirectEcFanBoostController::new(ERAM_PHN16S_71_BASE, false));
    sub.direct_ec_wmi_adapter = Some(Box::new(FakeBoostWmiAdapter {
        last: None,
        identity: make_phn16s71_config(clock.clone()).fan_identity(),
    }));
    sub.fan_adapter = Some(Box::new(RecordingFanAdapter {
        owned: false,
        restored_modes: restored_modes.clone(),
    }));

    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);

    // 1. Partial EC write + failed Auto restore MUST leave fans dirty so shutdown retries Auto.
    ops.lock().unwrap().fail_phys_write_addr = Some(ERAM_PHN16S_71_BASE + 0x4A);
    fail_wmi_fan.store(true, Ordering::SeqCst);
    assert_eq!(
        rt.handle_command(env(
            1,
            None,
            HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 50, gpu: 50 }),
        ))
        .outcome,
        CommandOutcome::PartialFailure
    );
    fail_wmi_fan.store(false, Ordering::SeqCst);
    ops.lock().unwrap().fail_phys_write_addr = None;
    rt.shutdown_and_restore().unwrap();
    assert!(fan_writes.lock().unwrap().contains(&0x41_0009));

    // 2. Apply native table in Balanced (0x01), switch to Performance (0x04), then restore targets owned 0x01.
    let restored2 = Arc::new(Mutex::new(Vec::new()));
    let wmi2 = FakeWmi::new(PowerMode::Balanced);
    let fan_writes2 = wmi2.fan_behavior_writes.clone();
    let mut sub2 = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub2.wmi_session = Some(Box::new(wmi2));
    sub2.fan_adapter = Some(Box::new(RecordingFanAdapter {
        owned: false,
        restored_modes: restored2.clone(),
    }));
    let mut rt2 = make_runtime(make_phn16s71_config(clock.clone()), sub2);
    assert_eq!(
        rt2.coordinator_mut()
            .backend_mut()
            .apply_native_fan_profile(
                RequestId(1),
                StateGeneration(0),
                PowerMode::Balanced.to_wmi_byte(),
                &FanCurveProfile::generic_default(),
            )
            .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(
        rt2.handle_command(env(
            2,
            None,
            HardwareCommand::SetPowerMode(PowerMode::Performance),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(
        rt2.handle_command(env(
            3,
            None,
            HardwareCommand::Fan(FanCommand::RestoreFactory),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(
        *restored2.lock().unwrap(),
        vec![PowerMode::Balanced.to_wmi_byte()]
    );

    // Missing adapter with owned table in set_fan_mode(Auto) still sends WMI Auto and returns PartialFailure.
    assert_eq!(
        rt2.coordinator_mut()
            .backend_mut()
            .apply_native_fan_profile(
                RequestId(4),
                StateGeneration(0),
                PowerMode::Balanced.to_wmi_byte(),
                &FanCurveProfile::generic_default(),
            )
            .outcome,
        CommandOutcome::Applied
    );
    rt2.coordinator_mut()
        .backend_mut()
        .subsystems_mut()
        .fan_adapter = None;
    let writes_before = fan_writes2.lock().unwrap().len();
    assert_eq!(
        rt2.handle_command(env(
            5,
            None,
            HardwareCommand::Fan(FanCommand::SetMode(
                preysense_contracts::FanControlMode::Auto
            )),
        ))
        .outcome,
        CommandOutcome::PartialFailure
    );
    assert_eq!(fan_writes2.lock().unwrap().len(), writes_before + 1);
    assert_eq!(*fan_writes2.lock().unwrap().last().unwrap(), 0x41_0009);

    // 3. Mismatched adapter family is rejected.
    let mut sub3 = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub3.fan_adapter = Some(Box::new(CompassFanAdapter::new()));
    let mut rt3 = make_runtime(make_phn16s71_config(clock), sub3);
    assert_eq!(
        rt3.coordinator_mut()
            .backend_mut()
            .apply_native_fan_profile(
                RequestId(1),
                StateGeneration(0),
                PowerMode::Balanced.to_wmi_byte(),
                &FanCurveProfile::generic_default(),
            )
            .outcome,
        CommandOutcome::Unsupported
    );
}

#[test]
fn display_internal_ambiguity_adapter_unverified_rollback_battery_and_cycle_probe() {
    let clock = Arc::new(FakeClock::new(0, 0));

    // 1. Ambiguous dual internal routes rejected for "internal".
    let m60 = DisplayMode {
        width: 2560,
        height: 1600,
        bits_per_pel: 32,
        display_orientation: 0,
        display_fixed_output: 0,
        display_flags: 0,
        display_frequency: 60,
    };
    let mut os = FakeDisplayOs {
        active_routes: vec![
            PanelRoute {
                source: Some(r"\\.\DISPLAY1".into()),
                technology: 11,
                base_technology: 11,
                device_path: Some(r"\\?\DISPLAY#INT#1#{g}".into()),
                friendly_name: Some("Panel A".into()),
                source_adapter: 1,
                source_id: 0,
                target_adapter: 1,
                target_id: 10,
                target_available: true,
            },
            PanelRoute {
                source: Some(r"\\.\DISPLAY2".into()),
                technology: 11,
                base_technology: 11,
                device_path: Some(r"\\?\DISPLAY#INT#2#{g}".into()),
                friendly_name: Some("Panel B".into()),
                source_adapter: 1,
                source_id: 1,
                target_adapter: 1,
                target_id: 11,
                target_available: true,
            },
        ],
        ..Default::default()
    };
    os.modes.insert(r"\\.\DISPLAY1".into(), (m60, vec![m60]));
    os.modes.insert(r"\\.\DISPLAY2".into(), (m60, vec![m60]));
    let mut sub_disp = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_disp.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(os))));
    let mut rt_disp = make_runtime(make_phn16s71_config(clock.clone()), sub_disp);
    assert_eq!(
        rt_disp
            .set_auto_display_refresh_hz(
                RequestId(1),
                "internal",
                60,
                DisplayWritePurpose::AutoPowerSource,
            )
            .outcome,
        CommandOutcome::Rejected
    );

    // 2. Macan ACTP staging mismatch with unverified baseline staging returns PartialFailure.
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner.enable_ite_super_io(0x5570, false);
    inner.physical_bytes.insert(ACTP_PHYSICAL_ADDRESS, 0x09); // 330 W
    inner.ec_xram.insert(0x05DE, 0x00); // wrong staging
    inner.ec_xram.insert(0x05DF, 0x00);
    let drv = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner))),
            None,
        )
        .unwrap(),
    );
    drv.initialize(false).unwrap();
    let mut sub_actp = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_actp.driver = Some(drv);
    let mut macan_cfg = HardwareRuntimeConfig::new("Predator PHN16-73", clock.clone());
    macan_cfg.board_product = Some("Macan_ARX".into());
    macan_cfg.bios_version = Some("V1.28".into());
    macan_cfg.ec_version = Some("1.08".into());
    macan_cfg.rated_adapter_confirmed = true;
    macan_cfg.epo_config_path = None;
    let mut rt_actp = make_runtime(macan_cfg, sub_actp);
    assert_eq!(
        rt_actp
            .handle_command(env(
                1,
                None,
                HardwareCommand::SetAdapterPowerLimitWatts(Some(230)),
            ))
            .outcome,
        CommandOutcome::PartialFailure
    );

    // 3. Battery calibration rejects when power_source_reader says Battery even if reader is stale AC.
    let batt_state = Arc::new(Mutex::new(SharedBatteryState {
        function_list_mask: 0x03,
        health_state: BatteryHealthControlState::Optimized,
        charge_limit_enabled: Some(true),
        calibration_in_progress: Some(false),
        ac_connected: true, // stale AC
        ..Default::default()
    }));
    let mut sub_batt = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Battery),
    );
    sub_batt.battery_service = Some(BatteryService::new(
        BoxBatteryWmiTransport(Box::new(SharedBatteryWmi(batt_state.clone()))),
        BoxBatteryConfigStore(Box::new(SharedBatteryConfig(batt_state.clone()))),
        BoxBatterySleepGuard(Box::new(SharedBatterySleepGuard(batt_state.clone()))),
    ));
    sub_batt.battery_power_reader = Some(BatteryPowerReader::new(BoxBatteryTelemetrySource(
        Box::new(SharedBatteryTelemetry(batt_state.clone())),
    )));
    let mut batt_cfg = make_phn16s71_config(clock.clone());
    batt_cfg.battery_calibration_write_qualified = true;
    let mut rt_batt = make_runtime(batt_cfg, sub_batt);
    assert_eq!(
        rt_batt
            .handle_command(env(1, None, HardwareCommand::SetBatteryCalibration(true)))
            .outcome,
        CommandOutcome::TemporarilyUnavailable
    );
    assert!(batt_state.lock().unwrap().commands.is_empty());

    // 4. notify_power_source(Battery) reads live Turbo mode on already-open WMI session,
    //    and CyclePowerMode probes 0x000A mask (skipping unsupported Eco).
    let mut wmi_no_eco = FakeWmi::new(PowerMode::Turbo);
    wmi_no_eco.supported_mask = 0x33; // Quiet (0), Balanced (1), Performance (4), Turbo (5); NO Eco (6)
    let mut sub_cycle = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_cycle.wmi_session = Some(Box::new(wmi_no_eco));
    let mut rt_cycle = make_runtime(make_phn16s71_config(clock), sub_cycle);
    assert_eq!(
        rt_cycle.notify_power_source(PowerSourceKind::Battery),
        Some(PowerMode::Quiet)
    );
    let cycled = rt_cycle.handle_command(env(1, None, HardwareCommand::CyclePowerMode));
    assert_eq!(cycled.outcome, CommandOutcome::Applied);
    assert_eq!(
        cycled.verified_readback,
        Some(serde_json::to_value(PowerMode::Performance).unwrap())
    );
}

#[test]
fn extended_commands_advance_coordinator_state_generation() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);
    inner
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    inner
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, (105u64 << 16) | (5u64 << 24));
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops, None).unwrap());
    driver.initialize(false).unwrap();

    let nvpcf = Arc::new(CountingRuntimeTransport::new(0));
    let m240 = DisplayMode {
        width: 2560,
        height: 1600,
        bits_per_pel: 32,
        display_orientation: 0,
        display_fixed_output: 0,
        display_flags: 0,
        display_frequency: 240,
    };
    let m60 = DisplayMode {
        display_frequency: 60,
        ..m240
    };
    let mut os = FakeDisplayOs {
        active_routes: vec![PanelRoute {
            source: Some(r"\\.\DISPLAY1".into()),
            technology: 11,
            base_technology: 11,
            device_path: Some(r"\\?\DISPLAY#INT#1#{g}".into()),
            friendly_name: Some("Built-in".into()),
            source_adapter: 1,
            source_id: 0,
            target_adapter: 1,
            target_id: 10,
            target_available: true,
        }],
        ..Default::default()
    };
    os.modes
        .insert(r"\\.\DISPLAY1".into(), (m240, vec![m60, m240]));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    sub.direct_ec_fan_boost = Some(DirectEcFanBoostController::new(ERAM_PHN16S_71_BASE, false));
    sub.direct_ec_wmi_adapter = Some(Box::new(FakeBoostWmiAdapter {
        last: None,
        identity: make_phn16s71_config(clock.clone()).fan_identity(),
    }));
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        nvpcf,
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    sub.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(os))));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    let mut expected_gen = StateGeneration(0);

    let r_cpu = rt.handle_command(env(
        1,
        Some(expected_gen),
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(85),
            pl2_watts: Some(95),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(r_cpu.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_cpu.state_generation, expected_gen);
    assert_eq!(rt.coordinator().state().generation, expected_gen);

    // Rejected stale expected_generation matches the bumped generation.
    let stale = rt.handle_command(env(
        2,
        Some(StateGeneration(0)),
        HardwareCommand::SetLcdOverdrive(true),
    ));
    assert_eq!(stale.outcome, CommandOutcome::Rejected);
    assert_eq!(rt.coordinator().state().generation, expected_gen);

    let r_th = rt.handle_command(env(
        3,
        Some(expected_gen),
        HardwareCommand::SetCpuThermalLimit {
            enabled: true,
            target_celsius: Some(90),
        },
    ));
    assert_eq!(r_th.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_th.state_generation, expected_gen);
    assert_eq!(rt.coordinator().state().generation, expected_gen);

    let r_gpu = rt.handle_command(env(
        4,
        Some(expected_gen),
        HardwareCommand::SetGpuPowerCapWatts(Some(90)),
    ));
    assert_eq!(r_gpu.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_gpu.state_generation, expected_gen);

    let r_od = rt.handle_command(env(
        5,
        Some(expected_gen),
        HardwareCommand::SetLcdOverdrive(true),
    ));
    assert_eq!(r_od.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_od.state_generation, expected_gen);

    let r_od_noop = rt.handle_command(env(
        6,
        Some(expected_gen),
        HardwareCommand::SetLcdOverdrive(true),
    ));
    assert_eq!(r_od_noop.outcome, CommandOutcome::NoOp);
    assert_eq!(rt.coordinator().state().generation, expected_gen);

    let r_hz = rt.handle_command(env(
        7,
        Some(expected_gen),
        HardwareCommand::SetDisplayRefreshHz {
            display_id: "internal".into(),
            refresh_hz: 60,
        },
    ));
    assert_eq!(r_hz.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_hz.state_generation, expected_gen);

    let r_auto_hz = rt.set_auto_display_refresh_hz(
        RequestId(8),
        "internal",
        240,
        DisplayWritePurpose::AutoPowerSource,
    );
    assert_eq!(r_auto_hz.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_auto_hz.state_generation, expected_gen);

    // Boost + SetMode(Auto) bypass arm also advances coordinator generation.
    let r_boost = rt.handle_command(env(
        9,
        Some(expected_gen),
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 30, gpu: 30 }),
    ));
    assert_eq!(r_boost.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_boost.state_generation, expected_gen);

    let r_auto = rt.handle_command(env(
        10,
        Some(expected_gen),
        HardwareCommand::Fan(FanCommand::SetMode(
            preysense_contracts::FanControlMode::Auto,
        )),
    ));
    assert_eq!(r_auto.outcome, CommandOutcome::Applied);
    expected_gen = StateGeneration(expected_gen.0 + 1);
    assert_eq!(r_auto.state_generation, expected_gen);
    assert_eq!(rt.coordinator().state().generation, expected_gen);
}

#[test]
fn refresh_identity_requalifies_when_idle_and_is_blocked_while_fan_owned() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops, None).unwrap());
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    sub.direct_ec_fan_boost = Some(DirectEcFanBoostController::new(ERAM_PHN16S_71_BASE, false));
    sub.direct_ec_wmi_adapter = Some(Box::new(FakeBoostWmiAdapter {
        last: None,
        identity: FanReferenceIdentity::new("Predator PHN16S-71", None, None, None),
    }));
    sub.fan_adapter = Some(Box::new(
        Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap(),
    ));

    // Start with missing EC/BIOS/board so Neo16S EC 1.08 qualification is initially unresolved.
    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
    cfg.epo_config_path = None;
    let mut rt = make_runtime(cfg, sub);
    assert!(rt.coordinator().backend().fan_profile().is_none());

    // Qualify identity lazily while idle.
    rt.coordinator_mut().backend_mut().refresh_identity(
        Some("FTYPE_ARX".into()),
        Some("V1.28".into()),
        Some("1.08".into()),
    );
    assert_eq!(
        rt.coordinator().backend().fan_profile().map(|p| p.family),
        Some(FanFamilyId::Neo16S)
    );
    assert_eq!(
        rt.coordinator().backend().config().ec_version.as_deref(),
        Some("1.08")
    );

    // Native table ownership blocks identity refresh.
    let applied = rt.coordinator_mut().backend_mut().apply_native_fan_profile(
        RequestId(1),
        StateGeneration(0),
        PowerMode::Balanced.to_wmi_byte(),
        &FanCurveProfile::generic_default(),
    );
    assert_eq!(applied.outcome, CommandOutcome::Applied);
    rt.coordinator_mut().backend_mut().refresh_identity(
        Some("OTHER".into()),
        Some("V9.99".into()),
        Some("9.99".into()),
    );
    assert_eq!(
        rt.coordinator().backend().config().ec_version.as_deref(),
        Some("1.08")
    );
    assert_eq!(
        rt.coordinator().backend().fan_profile().map(|p| p.family),
        Some(FanFamilyId::Neo16S)
    );

    // Restore factory -> refresh_identity is allowed again.
    let restored = rt.handle_command(env(
        2,
        None,
        HardwareCommand::Fan(FanCommand::RestoreFactory),
    ));
    assert_eq!(restored.outcome, CommandOutcome::Applied);
    rt.coordinator_mut().backend_mut().refresh_identity(
        Some("OTHER".into()),
        Some("V9.99".into()),
        Some("9.99".into()),
    );
    assert_eq!(
        rt.coordinator().backend().config().ec_version.as_deref(),
        Some("9.99")
    );
    assert!(rt.coordinator().backend().fan_profile().is_none());

    // Direct EC boost ownership also blocks identity refresh.
    rt.coordinator_mut().backend_mut().refresh_identity(
        Some("FTYPE_ARX".into()),
        Some("V1.28".into()),
        Some("1.08".into()),
    );
    assert_eq!(
        rt.handle_command(env(
            3,
            None,
            HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 25, gpu: 25 }),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    rt.coordinator_mut().backend_mut().refresh_identity(
        Some("OTHER".into()),
        Some("V9.99".into()),
        Some("9.99".into()),
    );
    assert_eq!(
        rt.coordinator().backend().config().ec_version.as_deref(),
        Some("1.08")
    );
    assert_eq!(
        rt.coordinator().backend().fan_profile().map(|p| p.family),
        Some(FanFamilyId::Neo16S)
    );
}

#[test]
fn threaded_mta_wmi_session_is_lazy_send_serialized_and_shuts_down_on_drop() {
    use std::cell::Cell;
    use std::marker::PhantomData;
    use std::thread::ThreadId;

    // 1. Lazy constructors never spawn a worker thread or run COM until first query.
    let lazy_acer = ThreadedMtaWmiSession::acer_wmi();
    assert_eq!(lazy_acer.namespace(), preysense_defs::wmi::NAMESPACE);
    assert!(!lazy_acer.is_worker_running());
    drop(lazy_acer);

    let lazy_named = ThreadedMtaWmiSession::new(r"root\cimv2");
    assert_eq!(lazy_named.namespace(), r"root\cimv2");
    assert!(!lazy_named.is_worker_running());
    drop(lazy_named);

    // 2. Non-Send fake session lives exclusively on one worker thread while proxy is Send.
    #[derive(Default)]
    struct Trace {
        factory_calls: usize,
        worker_threads: Vec<ThreadId>,
        events: Vec<String>,
        dropped_on: Option<ThreadId>,
    }

    struct NonSendFakeWmi {
        trace: Arc<Mutex<Trace>>,
        in_flight: Cell<bool>,
        _not_send: PhantomData<*mut ()>,
    }

    impl NonSendFakeWmi {
        fn record(&self, label: &str) {
            assert!(!self.in_flight.replace(true), "calls must be serialized");
            let mut tr = self.trace.lock().unwrap();
            tr.worker_threads.push(std::thread::current().id());
            tr.events.push(label.to_string());
            self.in_flight.set(false);
        }
    }

    impl WmiSession for NonSendFakeWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }

        fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
            self.record(&format!("get:{object_path}"));
            let mut obj = WmiObject {
                path: Some(object_path.to_string()),
                ..Default::default()
            };
            obj.properties.insert("ok".into(), WmiValue::Bool(true));
            Ok(obj)
        }

        fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            self.record(&format!("query:{wql}"));
            Ok(vec![WmiObject::default()])
        }

        fn exec_method(
            &mut self,
            object_path: &str,
            method_name: &str,
            inputs: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            let input_val = inputs
                .first()
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or_default();
            self.record(&format!("method:{object_path}.{method_name}:{input_val}"));
            let mut obj = WmiObject::default();
            obj.properties
                .insert("gmOutput".into(), WmiValue::U64(input_val << 8));
            Ok(obj)
        }
    }

    impl Drop for NonSendFakeWmi {
        fn drop(&mut self) {
            self.trace.lock().unwrap().dropped_on = Some(std::thread::current().id());
        }
    }

    let trace = Arc::new(Mutex::new(Trace::default()));
    let trace_factory = trace.clone();
    let proxy = ThreadedMtaWmiSession::with_factory(r"root\wmi", move || {
        trace_factory.lock().unwrap().factory_calls += 1;
        Ok(NonSendFakeWmi {
            trace: trace_factory.clone(),
            in_flight: Cell::new(false),
            _not_send: PhantomData,
        })
    });
    assert!(!proxy.is_worker_running());
    assert_eq!(trace.lock().unwrap().factory_calls, 0);

    // Move `Box<dyn SendWmiSession>` across threads to prove Send + SendWmiSession conformance.
    let mut boxed: Box<dyn SendWmiSession> = Box::new(proxy);
    let main_tid = std::thread::current().id();
    let child_tid = std::thread::spawn(move || {
        let tid = std::thread::current().id();
        let obj = boxed.get_object("ObjA").unwrap();
        assert_eq!(obj.get("ok"), Some(&WmiValue::Bool(true)));
        let rows = boxed.exec_query("SELECT * FROM Win32_BIOS").unwrap();
        assert_eq!(rows.len(), 1);
        let out = boxed
            .exec_method(
                r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#,
                "GetGamingMiscSetting",
                &[("gmInput", WmiValue::U64(0x0B))],
            )
            .unwrap();
        assert_eq!(out.get_u64("gmOutput"), Some(0x0B00));
        // A responsive provider is dropped on the worker before shutdown returns.
        drop(boxed);
        tid
    })
    .join()
    .unwrap();

    let tr = trace.lock().unwrap();
    assert_eq!(tr.factory_calls, 1);
    assert_eq!(tr.worker_threads.len(), 3);
    let worker_tid = tr.worker_threads[0];
    assert_ne!(worker_tid, main_tid);
    assert_ne!(worker_tid, child_tid);
    assert!(tr.worker_threads.iter().all(|&id| id == worker_tid));
    assert_eq!(tr.dropped_on, Some(worker_tid));
    assert_eq!(
        tr.events,
        vec![
            "get:ObjA",
            "query:SELECT * FROM Win32_BIOS",
            r#"method:AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0".GetGamingMiscSetting:11"#,
        ]
    );
    drop(tr);

    // 3. Init failure returns the exact error and fails cleanly on retry.
    let mut failing =
        ThreadedMtaWmiSession::with_factory(r"root\wmi", || -> Result<NonSendFakeWmi, WmiError> {
            Err(WmiError::Connect {
                namespace: r"root\wmi".into(),
                message: "injected connect failure".into(),
            })
        });
    let err1 = failing.get_object("ObjA").unwrap_err();
    assert!(err1.to_string().contains("injected connect failure"));
    assert!(!failing.is_worker_running());
    let err2 = failing.get_object("ObjA").unwrap_err();
    assert!(err2.to_string().contains("already failed"));
    assert!(!failing.is_worker_running());
}

#[test]
fn telemetry_hot_path_gates_reads_and_caches_verified_eram_base() {
    use preysense_driver::driver_abi::{IOCTL_MSR_READ, IOCTL_PHYS_READ};
    use preysense_driver::msr::MSR_PACKAGE_THERM_STAT;

    #[derive(Debug)]
    struct CountingDriverOps {
        inner: FakeDriverDeviceOps,
        phys_reads: Vec<u64>,
        msr_reads: Vec<u32>,
    }

    impl DriverDeviceOps for CountingDriverOps {
        fn is_open(&self) -> bool {
            self.inner.is_open()
        }
        fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
            self.inner.open_device(device_path)
        }
        fn close_device(&mut self) {
            self.inner.close_device();
        }
        fn device_io_control(
            &mut self,
            ioctl_code: u32,
            in_buffer: &[u8],
            out_buffer: &mut [u8],
        ) -> Result<u32, DriverError> {
            if ioctl_code == IOCTL_PHYS_READ && in_buffer.len() >= 8 {
                let addr = u64::from_le_bytes(in_buffer[..8].try_into().unwrap());
                self.phys_reads.push(addr);
            } else if ioctl_code == IOCTL_MSR_READ && in_buffer.len() >= 4 {
                let msr = u32::from_le_bytes(in_buffer[..4].try_into().unwrap());
                self.msr_reads.push(msr);
            }
            self.inner
                .device_io_control(ioctl_code, in_buffer, out_buffer)
        }
        fn service_exists(&self, service_name: &str) -> bool {
            self.inner.service_exists(service_name)
        }
        fn is_service_running(&self, service_name: &str) -> (bool, Option<String>) {
            self.inner.is_service_running(service_name)
        }
        fn try_create_service(
            &mut self,
            service_name: &str,
            display_name: &str,
            binary_path: &str,
        ) -> Result<(), String> {
            self.inner
                .try_create_service(service_name, display_name, binary_path)
        }
        fn try_change_service_binary_path(
            &mut self,
            service_name: &str,
            binary_path: &str,
        ) -> Result<(), String> {
            self.inner
                .try_change_service_binary_path(service_name, binary_path)
        }
        fn try_start_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_start_service(service_name)
        }
        fn try_stop_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_stop_service(service_name)
        }
        fn try_delete_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_delete_service(service_name)
        }
        fn query_service_binary_path(&self, service_name: &str) -> Option<String> {
            self.inner.query_service_binary_path(service_name)
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner.msr_registers.insert(MSR_PKG_ENERGY_STATUS, 100);
    // TjMax = 100°C, DTS readout = 40°C (bit 31 valid) -> CPU temp = 60°C.
    inner
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, 100u64 << 16);
    inner
        .msr_registers
        .insert(MSR_PACKAGE_THERM_STAT, (1u64 << 31) | (40u64 << 16));

    let ops = Arc::new(Mutex::new(CountingDriverOps {
        inner,
        phys_reads: Vec::new(),
        msr_reads: Vec::new(),
    }));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 1. METRICS_WINDOW only demands CPU_POWER / CPU_THROTTLE_REASONS -> zero ERAM reads.
    let _ = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::METRICS_WINDOW, 1_000);
    assert!(ops.lock().unwrap().phys_reads.is_empty());
    assert!(
        ops.lock()
            .unwrap()
            .msr_reads
            .contains(&MSR_PACKAGE_THERM_STAT)
    );

    // 2. First MAIN_WINDOW tick verifies ERAM base once and reads RPM + stage (skipping ERAM CPU temp since MSR succeeded).
    ops.lock().unwrap().phys_reads.clear();
    let snap1 = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 2_000);
    assert_eq!(snap1.cpu.temp_celsius.value, Some(60));
    assert_eq!(snap1.fans.cpu_rpm.value, Some(2400));
    assert_eq!(snap1.fans.gpu_rpm.value, Some(2200));
    assert_eq!(snap1.fans.native_stage.value, Some(3));
    let first_phys = ops.lock().unwrap().phys_reads.clone();
    assert!(
        first_phys
            .iter()
            .any(|&a| (ERM4_PHN16S_71_BASE..ERM4_PHN16S_71_BASE + 8).contains(&a)),
        "expected initial ERM4 signature verification"
    );

    // 3. Steady-state MAIN_WINDOW tick reuses cached verified ERAM base: zero ERM4, FLAGS, GPU_TEMP, or CPU_TEMP reads.
    ops.lock().unwrap().phys_reads.clear();
    ops.lock().unwrap().msr_reads.clear();
    let snap2 = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 3_000);
    assert_eq!(snap2.cpu.temp_celsius.value, Some(60));
    assert_eq!(snap2.fans.cpu_rpm.value, Some(2400));
    assert_eq!(snap2.fans.gpu_rpm.value, Some(2200));
    assert_eq!(snap2.fans.native_stage.value, Some(3));
    let steady_phys = ops.lock().unwrap().phys_reads.clone();
    // `try_read_eram_u16_be` performs a torn-read-safe double-read of each RPM byte pair.
    assert_eq!(
        steady_phys,
        vec![
            ERAM_PHN16S_71_BASE + 0x5C,
            ERAM_PHN16S_71_BASE + 0x5D,
            ERAM_PHN16S_71_BASE + 0x5C,
            ERAM_PHN16S_71_BASE + 0x5D,
            ERAM_PHN16S_71_BASE + 0x6A,
            ERAM_PHN16S_71_BASE + 0x6B,
            ERAM_PHN16S_71_BASE + 0x6A,
            ERAM_PHN16S_71_BASE + 0x6B,
            ERAM_PHN16S_71_BASE + 0x55,
        ]
    );
    assert!(steady_phys.len() < first_phys.len());

    // 4. Suspend/resume invalidates cached ERAM base so ERM4 signature is re-verified on next read.
    rt.notify_suspend();
    let _ = rt.notify_resume();
    ops.lock().unwrap().phys_reads.clear();
    let _ = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 4_000);
    assert!(
        ops.lock()
            .unwrap()
            .phys_reads
            .iter()
            .any(|&a| (ERM4_PHN16S_71_BASE..ERM4_PHN16S_71_BASE + 8).contains(&a)),
        "expected ERM4 re-verification after resume"
    );
}

#[test]
fn native_fan_profile_skips_identical_reapply_and_cpu_limits_skip_double_mmio_read() {
    use preysense_driver::driver_abi::IOCTL_PHYS_READ;

    struct CountingFanApplyAdapter {
        owned: bool,
        applies: Arc<AtomicUsize>,
    }
    impl FanHardwareAdapter for CountingFanApplyAdapter {
        fn family(&self) -> FanFamilyId {
            FanFamilyId::Neo16S
        }
        fn has_owned_table(&self) -> bool {
            self.owned
        }
        fn requires_resume_ownership_proof(&self) -> bool {
            false
        }
        fn try_read_live_factory_table(
            &mut self,
            wmi_mode: u8,
            variant_bit: i32,
        ) -> Result<FactoryFanTable, String> {
            Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S)?
                .try_read_live_factory_table(wmi_mode, variant_bit)
        }
        fn try_verify_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            Ok(())
        }
        fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
            self.applies.fetch_add(1, Ordering::SeqCst);
            self.owned = true;
            Ok(())
        }
        fn try_restore_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            self.owned = false;
            Ok(())
        }
        fn try_encode_firmware_profile(
            &self,
            profile: &FanCurveProfile,
            factory: &FactoryFanTable,
        ) -> Result<Vec<u8>, String> {
            Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S)?
                .try_encode_firmware_profile(profile, factory)
        }
        fn verify_owned_table_after_resume(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
            _expected_owned_table132: &[u8],
        ) -> bool {
            self.owned
        }
    }

    #[derive(Debug)]
    struct CountingMmioOps {
        inner: FakeDriverDeviceOps,
        mmio_reads: Vec<u64>,
    }
    impl DriverDeviceOps for CountingMmioOps {
        fn is_open(&self) -> bool {
            self.inner.is_open()
        }
        fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
            self.inner.open_device(device_path)
        }
        fn close_device(&mut self) {
            self.inner.close_device();
        }
        fn device_io_control(
            &mut self,
            ioctl_code: u32,
            in_buffer: &[u8],
            out_buffer: &mut [u8],
        ) -> Result<u32, DriverError> {
            if ioctl_code == IOCTL_PHYS_READ && in_buffer.len() >= 8 {
                let addr = u64::from_le_bytes(in_buffer[..8].try_into().unwrap());
                if matches!(addr, 0xFED0_59A0 | 0xFED0_59A4) {
                    self.mmio_reads.push(addr);
                }
            }
            self.inner
                .device_io_control(ioctl_code, in_buffer, out_buffer)
        }
        fn service_exists(&self, service_name: &str) -> bool {
            self.inner.service_exists(service_name)
        }
        fn is_service_running(&self, service_name: &str) -> (bool, Option<String>) {
            self.inner.is_service_running(service_name)
        }
        fn try_create_service(
            &mut self,
            service_name: &str,
            display_name: &str,
            binary_path: &str,
        ) -> Result<(), String> {
            self.inner
                .try_create_service(service_name, display_name, binary_path)
        }
        fn try_change_service_binary_path(
            &mut self,
            service_name: &str,
            binary_path: &str,
        ) -> Result<(), String> {
            self.inner
                .try_change_service_binary_path(service_name, binary_path)
        }
        fn try_start_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_start_service(service_name)
        }
        fn try_stop_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_stop_service(service_name)
        }
        fn try_delete_service(&mut self, service_name: &str) -> Result<(), String> {
            self.inner.try_delete_service(service_name)
        }
        fn query_service_binary_path(&self, service_name: &str) -> Option<String> {
            self.inner.query_service_binary_path(service_name)
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    inner
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);
    inner.pci_registers.insert(0, 0x7D14_8086);
    inner.pci_registers.insert(0x48u64 << 32, 0xFED0_0001);
    inner.pci_registers.insert(0x4Cu64 << 32, 0);
    inner.physical_dwords.insert(0xFED0_59A0, 0x0000_8168);
    inner.physical_dwords.insert(0xFED0_59A4, 0x0000_8208);

    let ops = Arc::new(Mutex::new(CountingMmioOps {
        inner,
        mmio_reads: Vec::new(),
    }));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();
    let applies = Arc::new(AtomicUsize::new(0));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    sub.fan_adapter = Some(Box::new(CountingFanApplyAdapter {
        owned: false,
        applies: applies.clone(),
    }));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 1. Re-applying identical owned native fan profile returns NoOp without calling try_apply_table twice.
    let profile = FanCurveProfile::generic_default();
    let first = rt.coordinator_mut().backend_mut().apply_native_fan_profile(
        RequestId(1),
        StateGeneration(0),
        PowerMode::Balanced.to_wmi_byte(),
        &profile,
    );
    assert_eq!(first.outcome, CommandOutcome::Applied);
    let second = rt.coordinator_mut().backend_mut().apply_native_fan_profile(
        RequestId(2),
        StateGeneration(0),
        PowerMode::Balanced.to_wmi_byte(),
        &profile,
    );
    assert_eq!(second.outcome, CommandOutcome::NoOp);
    assert_eq!(applies.load(Ordering::SeqCst), 1);

    // After RestoreFactory, re-applying must write again.
    assert_eq!(
        rt.handle_command(env(
            3,
            None,
            HardwareCommand::Fan(FanCommand::RestoreFactory),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    let third = rt.coordinator_mut().backend_mut().apply_native_fan_profile(
        RequestId(4),
        StateGeneration(0),
        PowerMode::Balanced.to_wmi_byte(),
        &profile,
    );
    assert_eq!(third.outcome, CommandOutcome::Applied);
    assert_eq!(applies.load(Ordering::SeqCst), 2);

    // One snapshot serves preflight, ownership capture and the transaction itself.
    ops.lock().unwrap().mmio_reads.clear();
    let res = rt.handle_command(env(
        5,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(60),
            pl2_watts: Some(80),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(res.outcome, CommandOutcome::Applied, "{res:?}");
    let reads = ops.lock().unwrap().mmio_reads.clone();
    // Exactly one read before mutation and one verified readback per changed register.
    assert_eq!(reads, [0xFED0_59A0, 0xFED0_59A4, 0xFED0_59A0, 0xFED0_59A4]);
}

#[test]
fn stalled_transport_lanes_isolate_failures_block_competing_calls_and_report_stale_telemetry() {
    use preysense_contracts::{TelemetryFreshness, TransportDomain, TransportHealthState};

    let clock = Arc::new(FakeClock::new(100_000_000, 100));
    let mut inner = FakeDriverDeviceOps::new_running();
    inner
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, 105u64 << 16);
    inner.msr_registers.insert(
        preysense_driver::msr::MSR_PACKAGE_THERM_STAT,
        (1u64 << 31) | (35u64 << 16),
    ); // 105 - 35 = 70 C
    inner.msr_registers.insert(MSR_RAPL_POWER_UNIT, 0x000A_0E03);
    inner
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, 0x0000_8208_0000_8168);

    let driver = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner))),
            None,
        )
        .unwrap(),
    );
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
    let tracker = rt.transport_health().clone();

    // Capture a valid fresh CPU temperature sample first.
    let _ = rt.handle_command(env(
        0,
        None,
        HardwareCommand::UpdateTelemetryDemand(TelemetryDemand::MAIN_WINDOW),
    ));
    let first = rt.poll_telemetry_if_demanded().expect("fresh telemetry");
    assert_eq!(first.cpu.temp_celsius.value, Some(70));
    assert_eq!(first.cpu.temp_celsius.freshness, TelemetryFreshness::Fresh);
    let first_ts = first.cpu.temp_celsius.timestamp_ns;

    // 1. Stall WMI indefinitely: competing WMI calls return TemporarilyUnavailable
    //    without blocking, while Driver telemetry continues returning Fresh samples.
    let wedged_wmi = tracker.try_acquire(TransportDomain::Wmi, 100).expect("wmi");
    clock.advance_ms(6_000);
    let wmi_snap = tracker.snapshot(TransportDomain::Wmi, 6_100);
    assert_eq!(wmi_snap.state, TransportHealthState::Stalled);
    let mode_res = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetPowerMode(PowerMode::Performance),
    ));
    assert_eq!(mode_res.outcome, CommandOutcome::TemporarilyUnavailable);
    assert!(
        tracker
            .snapshot(TransportDomain::Wmi, 6_100)
            .rejected_while_in_flight
            >= 1
    );
    let driver_still_fresh = rt.poll_telemetry_if_demanded().expect("driver healthy");
    assert_eq!(driver_still_fresh.cpu.temp_celsius.value, Some(70));
    assert_eq!(
        driver_still_fresh.cpu.temp_celsius.freshness,
        TelemetryFreshness::Fresh
    );
    let last_fresh_ts = driver_still_fresh.cpu.temp_celsius.timestamp_ns;
    assert!(last_fresh_ts > first_ts);
    wedged_wmi.complete_err(6_200);

    // 2. Stall Driver indefinitely: prior valid CPU temp degrades to Stale (original timestamp);
    //    unseen fan RPM stays Unavailable (never fabricated 0).
    let wedged_drv = tracker
        .try_acquire(TransportDomain::Driver, 6_200)
        .expect("driver");
    clock.advance_ms(6_000);
    let degraded = rt.poll_telemetry_if_demanded().expect("degraded snapshot");
    assert_eq!(degraded.cpu.temp_celsius.value, Some(70));
    assert_eq!(
        degraded.cpu.temp_celsius.freshness,
        TelemetryFreshness::Stale
    );
    assert_eq!(degraded.cpu.temp_celsius.timestamp_ns, last_fresh_ts);
    assert_eq!(degraded.fans.cpu_rpm.value, None);
    assert_eq!(
        degraded.fans.cpu_rpm.freshness,
        TelemetryFreshness::Unavailable
    );
    let pl_res = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: Some(80),
            pl2_watts: Some(80),
            tau_seconds: Some(28),
        },
    ));
    assert_eq!(pl_res.outcome, CommandOutcome::TemporarilyUnavailable);
    wedged_drv.complete_err(12_200);

    // 3. Stall HID indefinitely: tick_lighting returns None without blocking while WMI recovers.
    rt.coordinator_mut().backend_mut().lighting_mut().start();
    let wedged_hid = tracker
        .try_acquire(TransportDomain::Hid, 12_200)
        .expect("hid");
    assert!(rt.tick_lighting(18_000).is_none());
    let recovered_wmi = rt.handle_command(env(
        3,
        None,
        HardwareCommand::SetPowerMode(PowerMode::Performance),
    ));
    assert_eq!(recovered_wmi.outcome, CommandOutcome::Applied);
    wedged_hid.complete_ok(18_100);
    assert!(rt.tick_lighting(18_200).is_some());
}

#[test]
fn acer_wmi_binds_each_class_once_and_refuses_missing_or_ambiguous_instances() {
    use preysense_platform::wmi::MockWmiSession;

    let row = |name: &str| {
        let mut result = WmiObject::default();
        result
            .properties
            .insert("InstanceName".into(), WmiValue::String(name.into()));
        result
    };
    let mut mock = MockWmiSession::new(r"root\wmi");
    mock.query_results.insert(
        "SELECT InstanceName FROM AcerGamingFunction".into(),
        vec![row(r#"ACPI\VEN"X\1_0"#)],
    );
    mock.query_results.insert(
        "SELECT InstanceName FROM APGeAction".into(),
        vec![row(r"ACPI\OTHER\2_0")],
    );
    for (path, method, key, output) in [
        (
            r#"AcerGamingFunction.InstanceName="ACPI\\VEN\"X\\1_0""#,
            "GetGamingMiscSetting",
            "gmOutput",
            " 512 ",
        ),
        (
            r#"APGeAction.InstanceName="ACPI\\OTHER\\2_0""#,
            "GetFunction",
            "uiOutput",
            "0X140F00",
        ),
    ] {
        let mut result = WmiObject::default();
        result
            .properties
            .insert(key.into(), WmiValue::String(output.into()));
        mock.method_responses
            .insert((path.into(), method.into()), result);
    }
    let clock = Arc::new(FakeClock::default());
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(ThreadedMtaWmiSession::with_factory(
        r"root\wmi",
        move || Ok(mock),
    )));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    for _ in 0..2 {
        assert!(rt.read_boot_animation_and_sound().unwrap());
        assert_eq!(rt.read_usb_power_off_charging_cutoff().unwrap(), 20);
    }

    for rows in [
        vec![],
        vec![row("a"), row("b")],
        vec![row(" ")],
        vec![WmiObject::default()],
    ] {
        let mut mock = MockWmiSession::new(r"root\wmi");
        mock.query_results
            .insert("SELECT InstanceName FROM AcerGamingFunction".into(), rows);
        let mut proxy = ThreadedMtaWmiSession::with_factory(r"root\wmi", move || Ok(mock));
        let err = proxy
            .exec_method("AcerGamingFunction", "SetGamingMiscSetting", &[])
            .unwrap_err();
        assert!(
            matches!(
                err,
                WmiError::Operation {
                    operation: "DiscoverInstance",
                    ..
                } | WmiError::InvalidArgument(_)
            ) || matches!(err, WmiError::NotFound(ref name) if name == "AcerGamingFunction.InstanceName")
        );
    }
}

#[test]
fn boot_toggle_skips_ambiguous_writes_without_firmware_version_evidence() {
    let clock = Arc::new(FakeClock::default());
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    let provider = FakeWmi::new(PowerMode::Balanced);
    let calls = provider.total_calls.clone();
    sub.wmi_session = Some(Box::new(provider));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    assert!(matches!(
        rt.set_boot_animation_and_sound(true),
        Err(preysense_contracts::HardwareBackendError::TemporarilyUnavailable(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2); // Getter and SMBIOS query only.
}

#[test]
fn boot_animation_and_sound_protocol_validates_status_values_and_readback() {
    use preysense_contracts::HardwareBackendError;

    struct BootWmi {
        raw_output: u64,
        forced_readback: Option<u64>,
        smbios_minor: u8,
        writes: Arc<Mutex<Vec<u64>>>,
    }
    impl WmiSession for BootWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }
        fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
            Err(WmiError::NotFound(object_path.to_string()))
        }
        fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            assert_eq!(wql, preysense_lighting::win32_adapters::WMI_SMBIOS_QUERY);
            let mut row = WmiObject::default();
            row.properties.insert(
                "SMBiosData".into(),
                WmiValue::ByteArray(vec![172, 6, 0, 0, 2, self.smbios_minor, 0, 0]),
            );
            Ok(vec![row])
        }
        fn exec_method(
            &mut self,
            _object_path: &str,
            method: &str,
            args: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            let input = args
                .iter()
                .find(|(k, _)| *k == "gmInput")
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or(0);
            let mut out = WmiObject::default();
            match method {
                "GetGamingMiscSetting" => {
                    assert_eq!(input, 0x06);
                    out.properties
                        .insert("gmOutput".into(), WmiValue::U64(self.raw_output));
                }
                "SetGamingMiscSetting" => {
                    self.writes.lock().unwrap().push(input);
                    self.raw_output = self
                        .forced_readback
                        .unwrap_or(0xDEAD_0000 | (input & 0xFF00));
                    out.properties.insert("gmOutput".into(), WmiValue::U64(0));
                }
                other => return Err(WmiError::NotFound(other.to_string())),
            }
            Ok(out)
        }
    }

    let clock = Arc::new(FakeClock::new(100_000_000, 100));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    // Higher bits (0xABCD_0000) must be ignored when low status == 0 and byte 1 is 0 or 1.
    sub.wmi_session = Some(Box::new(BootWmi {
        raw_output: 0xABCD_0100,
        forced_readback: None,
        smbios_minor: 0x5F,
        writes: writes.clone(),
    }));
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
    assert!(matches!(rt.read_boot_animation_and_sound(), Ok(true)));
    // Redundant enable skips SetGamingMiscSetting.
    assert!(matches!(rt.set_boot_animation_and_sound(true), Ok(true)));
    assert!(writes.lock().unwrap().is_empty());
    // Disable sends 0x006 and confirms readback 0.
    assert!(matches!(rt.set_boot_animation_and_sound(false), Ok(false)));
    assert_eq!(*writes.lock().unwrap(), vec![0x006]);
    // Enable sends 0x106 and confirms readback 1.
    assert!(matches!(rt.set_boot_animation_and_sound(true), Ok(true)));
    assert_eq!(*writes.lock().unwrap(), vec![0x006, 0x106]);
    // Resync re-sends the current raw 0x06 byte unconditionally (used on boot logo reset).
    assert!(matches!(rt.resync_boot_animation_and_sound(), Ok(true)));
    assert_eq!(*writes.lock().unwrap(), vec![0x006, 0x106, 0x106]);

    // SMBIOS Type 172 >= 2.96 states 0x02 (ON+Muted) and 0x03 (OFF+SoundON) are valid
    // and preserve independent sound mute when toggled; >= 0x04 is Unsupported.
    let muted_writes = Arc::new(Mutex::new(Vec::new()));
    let mut sub_muted = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_muted.wmi_session = Some(Box::new(BootWmi {
        raw_output: 0x0200,
        forced_readback: None,
        smbios_minor: 0x5F,
        writes: muted_writes.clone(),
    }));
    let mut rt_muted = make_runtime(make_phn16s71_config(clock.clone()), sub_muted);
    assert!(matches!(rt_muted.read_boot_animation_and_sound(), Ok(true)));
    assert!(matches!(
        rt_muted.set_boot_animation_and_sound(false),
        Ok(false)
    ));
    assert!(rt_muted.set_boot_animation_and_sound(true).unwrap());
    assert_eq!(*muted_writes.lock().unwrap(), vec![0x006, 0x206]);
    assert!(rt_muted.resync_boot_animation_and_sound().unwrap());
    assert_eq!(*muted_writes.lock().unwrap(), vec![0x006, 0x206, 0x206]);

    // On a cold start Type 172 disambiguates 0 and 1. Both directions preserve
    // sound, even when the result byte first appears to be a legacy state.
    for (raw, enable, targets) in [
        (0, true, [0x206, 0x006]),
        (1, false, [0x306, 0x106]),
        (3, true, [0x106, 0x306]),
    ] {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let mut sub = RuntimeSubsystems::with_providers(
            clock.clone(),
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(BootWmi {
            raw_output: raw << 8,
            forced_readback: None,
            smbios_minor: 0x60,
            writes: writes.clone(),
        }));
        let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
        assert_eq!(rt.set_boot_animation_and_sound(enable).unwrap(), enable);
        assert_eq!(rt.set_boot_animation_and_sound(!enable).unwrap(), !enable);
        assert_eq!(*writes.lock().unwrap(), targets);
    }

    // Invalid value byte (0x04) -> Unsupported.
    let mut sub_bad = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_bad.wmi_session = Some(Box::new(BootWmi {
        raw_output: 0x0400,
        forced_readback: None,
        smbios_minor: 0x60,
        writes: Arc::new(Mutex::new(Vec::new())),
    }));
    let mut rt_bad = make_runtime(make_phn16s71_config(clock.clone()), sub_bad);
    assert!(matches!(
        rt_bad.read_boot_animation_and_sound(),
        Err(HardwareBackendError::Unsupported(_))
    ));

    // Non-zero status byte -> Failed; mismatch on readback -> Failed.
    let mut sub_err = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_err.wmi_session = Some(Box::new(BootWmi {
        raw_output: 0x0001,
        forced_readback: None,
        smbios_minor: 0x60,
        writes: Arc::new(Mutex::new(Vec::new())),
    }));
    let mut rt_err = make_runtime(make_phn16s71_config(clock.clone()), sub_err);
    assert!(matches!(
        rt_err.read_boot_animation_and_sound(),
        Err(HardwareBackendError::Failed(_))
    ));

    let mut sub_mismatch = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_mismatch.wmi_session = Some(Box::new(BootWmi {
        raw_output: 0x0000,
        // Animation matches, but firmware unexpectedly unmuted the sound.
        forced_readback: Some(0x0100),
        smbios_minor: 0x60,
        writes: Arc::new(Mutex::new(Vec::new())),
    }));
    let mut rt_mismatch = make_runtime(make_phn16s71_config(clock), sub_mismatch);
    assert!(matches!(
        rt_mismatch.set_boot_animation_and_sound(true),
        Err(HardwareBackendError::Failed(_))
    ));

    // Stalled WMI lane returns TemporarilyUnavailable without calling WMI.
    let _wedged = rt_mismatch
        .transport_health()
        .try_acquire(preysense_contracts::TransportDomain::Wmi, 100)
        .unwrap();
    assert!(matches!(
        rt_mismatch.read_boot_animation_and_sound(),
        Err(HardwareBackendError::TemporarilyUnavailable(_))
    ));
}

#[test]
fn apge_usb_power_off_charging_uses_exact_apgeaction_class_and_payloads() {
    use preysense_contracts::HardwareBackendError;

    struct ApgeUsbWmi {
        raw_output: u64,
        queries: Arc<AtomicUsize>,
        paths: Arc<Mutex<Vec<String>>>,
        writes: Arc<Mutex<Vec<u64>>>,
    }
    impl WmiSession for ApgeUsbWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }
        fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
            Err(WmiError::NotFound(object_path.to_string()))
        }
        fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            self.queries.fetch_add(1, Ordering::SeqCst);
            assert_eq!(wql, "SELECT InstanceName FROM APGeAction");
            let mut row = WmiObject::default();
            row.properties.insert(
                "InstanceName".into(),
                WmiValue::String(r"ACPI\USB'B\3_0".into()),
            );
            Ok(vec![row])
        }
        fn exec_method(
            &mut self,
            object_path: &str,
            method: &str,
            args: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            self.paths.lock().unwrap().push(object_path.to_owned());
            let input = args
                .iter()
                .find(|(k, _)| *k == "uiInput")
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or(0);
            let mut out = WmiObject::default();
            match method {
                "GetFunction" => {
                    assert_eq!(input, 0x04);
                    out.properties
                        .insert("uiOutput".into(), WmiValue::U64(self.raw_output));
                }
                "SetFunction" => {
                    self.writes.lock().unwrap().push(input);
                    let state = (input >> 8) & 0xFF;
                    let limit = (input >> 16) & 0xFF;
                    self.raw_output = (limit << 16) | (state << 8);
                    out.properties.insert("uiOutput".into(), WmiValue::U64(0));
                }
                other => return Err(WmiError::NotFound(other.to_string())),
            }
            Ok(out)
        }
    }

    let clock = Arc::new(FakeClock::new(100_000_000, 100));
    let paths = Arc::new(Mutex::new(Vec::new()));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    let queries = Arc::new(AtomicUsize::new(0));
    let provider = ApgeUsbWmi {
        raw_output: 0x0A_1F_00, // OFF
        queries: queries.clone(),
        paths: paths.clone(),
        writes: writes.clone(),
    };
    sub.wmi_session = Some(Box::new(ThreadedMtaWmiSession::with_factory(
        r"root\wmi",
        move || Ok(provider),
    )));
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);

    assert_eq!(rt.read_usb_power_off_charging_cutoff().unwrap(), 0);
    assert_eq!(rt.set_usb_power_off_charging_cutoff(0).unwrap(), 0);
    assert!(writes.lock().unwrap().is_empty());

    assert_eq!(rt.set_usb_power_off_charging_cutoff(10).unwrap(), 10);
    assert_eq!(rt.set_usb_power_off_charging_cutoff(20).unwrap(), 20);
    assert_eq!(rt.set_usb_power_off_charging_cutoff(30).unwrap(), 30);
    assert_eq!(rt.set_usb_power_off_charging_cutoff(0).unwrap(), 0);
    assert_eq!(
        *writes.lock().unwrap(),
        vec![0x0A_0F_04, 0x14_0F_04, 0x1E_0F_04, 0x0A_1F_04]
    );
    assert!(
        paths
            .lock()
            .unwrap()
            .iter()
            .all(|p| p == r#"APGeAction.InstanceName="ACPI\\USB'B\\3_0""#)
    );
    assert_eq!(queries.load(Ordering::SeqCst), 1);
    assert!(matches!(
        rt.set_usb_power_off_charging_cutoff(15),
        Err(HardwareBackendError::Rejected(_))
    ));

    for raw_output in [0x0A_1F_01, 0xFF_0F_00] {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let mut sub = RuntimeSubsystems::with_providers(
            clock.clone(),
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(ApgeUsbWmi {
            raw_output,
            queries: queries.clone(),
            paths: paths.clone(),
            writes: writes.clone(),
        }));
        let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
        assert!(rt.set_usb_power_off_charging_cutoff(20).is_err());
        assert!(writes.lock().unwrap().is_empty());
    }
}

#[test]
fn gpu_power_cap_factory_survives_transient_init_failure() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D0,
    )));
    let nvpcf = Arc::new(CountingRuntimeTransport::new(0));
    let attempts = Arc::new(AtomicUsize::new(0));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider,
        Arc::new(|| PowerSourceKind::Ac),
    );
    let factory_attempts = attempts.clone();
    let factory_nvpcf = nvpcf.clone();
    let factory_clock = clock.clone();
    sub.gpu_power_cap_factory = Some(Box::new(move || {
        let attempt = factory_attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            return Err("transient NVPCF initialization busy".into());
        }
        Ok(GpuPowerCap::new(
            factory_nvpcf.clone(),
            Arc::new(FakeRuntimeRecovery),
            factory_clock.clone(),
            Box::new(|| "Running".into()),
        ))
    }));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // First attempt hits transient factory error -> TemporarilyUnavailable (factory retained!).
    let first = rt.handle_command(env(
        1,
        None,
        HardwareCommand::SetGpuPowerCapWatts(Some(100)),
    ));
    assert_eq!(first.outcome, CommandOutcome::TemporarilyUnavailable);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    // Second attempt retries the same retained factory and succeeds!
    let second = rt.handle_command(env(
        2,
        None,
        HardwareCommand::SetGpuPowerCapWatts(Some(100)),
    ));
    assert_eq!(second.outcome, CommandOutcome::Applied);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn set_gpu_mode_tile_fails_closed_on_unreadable_mux_and_guards_disabled_adapter() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    let mut wmi = FakeWmi::new(PowerMode::Balanced);
    wmi.mux_firmware_byte = 0; // unrecognized/unreadable MUX state -> Ok(None)
    let mux_writes = wmi.mux_writes.clone();
    let dds_state = Arc::new(Mutex::new(FakeDdsState::default()));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(wmi));
    sub.dds = Some(Arc::new(preysense_gpu::dds::NvidiaDdsService::new(
        SharedNvCplBackend(Arc::new(FakeDdsBackend(dds_state.clone()))),
    )));
    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);

    // 1. Unreadable MUX state fails closed (TemporarilyUnavailable) without assuming Optimus/Auto.
    for (id, tile) in [
        (1, GpuModeTile::Auto),
        (2, GpuModeTile::Optimus),
        (3, GpuModeTile::Dgpu),
        (4, GpuModeTile::DgpuOnly),
    ] {
        let res = rt.handle_command(env(id, None, HardwareCommand::SetGpuModeTile(tile)));
        assert_eq!(
            res.outcome,
            CommandOutcome::TemporarilyUnavailable,
            "tile {tile:?} must fail closed on unreadable MUX"
        );
    }
    assert!(mux_writes.lock().unwrap().is_empty());
    assert_eq!(dds_state.lock().unwrap().open_count, 0);

    // 2. DgpuOnly while NVIDIA adapter is disabled is Rejected with zero MUX writes.
    let wmi_valid = FakeWmi::new(PowerMode::Balanced);
    let valid_mux_writes = wmi_valid.mux_writes.clone();
    let power_disabled = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    power_disabled.state.lock().unwrap().nvidia_disabled = Some(true);
    let mut sub2 = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_disabled.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub2.wmi_session = Some(Box::new(wmi_valid));
    let mut rt2 = make_runtime(make_phn16s71_config(clock.clone()), sub2);
    let blocked_dgpu_only = rt2.handle_command(env(
        10,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::DgpuOnly),
    ));
    assert_eq!(blocked_dgpu_only.outcome, CommandOutcome::Rejected);
    assert!(valid_mux_writes.lock().unwrap().is_empty());

    // 3. Disabled-adapter Auto with a failing DDS backend reports PartialFailure (adapter re-enabled, DDS failed).
    #[derive(Debug)]
    struct FailingDdsBackend;
    impl NvCplBackend for FailingDdsBackend {
        fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
            Err("DDS driver not ready yet".into())
        }
    }
    let wmi3 = FakeWmi::new(PowerMode::Balanced);
    let power3 = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D3,
    )));
    power3.state.lock().unwrap().nvidia_disabled = Some(true);
    let mut sub3 = RuntimeSubsystems::with_providers(
        clock.clone(),
        power3.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub3.wmi_session = Some(Box::new(wmi3));
    sub3.dds = Some(Arc::new(preysense_gpu::dds::NvidiaDdsService::new(
        SharedNvCplBackend(Arc::new(FailingDdsBackend)),
    )));
    let mut rt3 = make_runtime(make_phn16s71_config(clock), sub3);
    let partial = rt3.handle_command(env(
        11,
        None,
        HardwareCommand::SetGpuModeTile(GpuModeTile::Auto),
    ));
    assert_eq!(partial.outcome, CommandOutcome::PartialFailure);
    assert_eq!(power3.state.lock().unwrap().set_enabled_calls, vec![true]);
    assert_eq!(
        partial
            .verified_readback
            .as_ref()
            .and_then(|v| v.get("adapter_reenabled"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        partial
            .verified_readback
            .as_ref()
            .and_then(|v| v.get("dds_reconciled"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );
}

#[test]
fn capture_global_tuning_snapshot_reads_live_state_without_waking_dgpu() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D0,
    )));
    let mut inner = FakeDriverDeviceOps::new_running();
    // 1/8 W power unit (bits 0..3 = 3), 1/1024 s time unit (bits 16..19 = 10)
    inner
        .msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    // PL1 = 45 W (360 = 0x168), PL2 = 90 W (720 = 0x2D0), Tau raw = 0x6E (~28s)
    let pl1_raw = 45u64 * 8;
    let pl2_raw = 90u64 * 8;
    let msr_610 = pl1_raw | (0x6Eu64 << 17) | (pl2_raw << 32);
    inner.msr_registers.insert(MSR_PKG_POWER_LIMIT, msr_610);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new("PreySenseTest", ops, None).unwrap());
    driver.initialize(false).unwrap();
    let nvpcf = Arc::new(CountingRuntimeTransport::new(0));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power_provider.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Performance)));
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        nvpcf.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // Apply owned 105 W GPU cap while awake in D0, then put dGPU into D3.
    assert_eq!(
        rt.handle_command(env(
            1,
            None,
            HardwareCommand::SetGpuPowerCapWatts(Some(105))
        ))
        .outcome,
        CommandOutcome::Applied
    );
    let nvpcf_calls_before = nvpcf.total_calls();
    power_provider.set_power_state(Some(POWER_DEVICE_D3));

    let snap = rt.capture_global_tuning_snapshot(PowerMode::Balanced, 2);
    assert_eq!(snap.power_mode, PowerMode::Performance.to_wmi_byte());
    assert_eq!(snap.cpu_pl1_watts, 45);
    assert_eq!(snap.cpu_pl2_watts, 90);
    assert!(snap.cpu_tau_seconds > 0);
    assert_eq!(snap.cpu_boost_mode, 2);
    assert_eq!(snap.gpu_power_limit_watts, Some(105));
    assert_eq!(snap.fan_mode, preysense_contracts::FanControlMode::Auto);
    // Snapshot must NEVER wake a sleeping dGPU or call NVPCF.
    assert_eq!(nvpcf.total_calls(), nvpcf_calls_before);
}

fn software_fan_fixture() -> (FanCurveProfile, preysense_contracts::TelemetrySnapshot) {
    use preysense_contracts::TelemetrySample;
    use preysense_core::fans::types::SoftwareCoolingPoint;
    let point = |temp, rpm| SoftwareCoolingPoint {
        cpu_temp_c: temp,
        gpu_temp_c: temp,
        cooling_percent: 50,
        gpu_cooling_percent: None,
        cpu_target_rpm: Some(rpm),
        gpu_target_rpm: Some(rpm),
    };
    let profile = FanCurveProfile {
        software_cooling_points: vec![point(40, 2000), point(80, 3000)],
        ..FanCurveProfile::generic_default()
    };
    let mut snap = preysense_contracts::TelemetrySnapshot {
        captured_at_ns: 1_000_000_000,
        ..Default::default()
    };
    snap.cpu.temp_celsius = TelemetrySample::fresh(60, 1);
    snap.gpu.temp_celsius = TelemetrySample::fresh(55, 1);
    snap.gpu.supply = GpuSensorSupply::Available;
    (profile, snap)
}

#[test]
fn software_fan_disarm_and_mode_changes_keep_coordinator_fan_mode_current() {
    use preysense_contracts::FanControlMode;
    use preysense_core::fans::curve::SoftwareFanResponseMode;
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    seed_phn16s71_eram(&mut inner);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops, None).unwrap());
    driver.initialize(false).unwrap();
    let wmi = FakeWmi::new(PowerMode::Performance);
    let fan_writes = wmi.fan_behavior_writes.clone();
    let total_calls = wmi.total_calls.clone();
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(wmi));
    sub.direct_ec_fan_boost = Some(DirectEcFanBoostController::new(ERAM_PHN16S_71_BASE, false));
    sub.direct_ec_wmi_adapter = Some(Box::new(FakeBoostWmiAdapter {
        last: None,
        identity: make_phn16s71_config(clock.clone()).fan_identity(),
    }));
    sub.fan_adapter = Some(Box::new(
        Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap(),
    ));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    let set_fan = |rt: &mut HardwareRuntime, id, mode| {
        rt.handle_command(env(
            id,
            None,
            HardwareCommand::Fan(FanCommand::SetMode(mode)),
        ))
        .outcome
    };

    assert_eq!(
        set_fan(&mut rt, 1, FanControlMode::Auto),
        CommandOutcome::Applied
    );
    let (profile, mut snap) = software_fan_fixture();
    rt.configure_software_fan_curve(Some(profile), SoftwareFanResponseMode::Fast);
    rt.coordinator_mut()
        .backend_mut()
        .tick_software_fan_controller(&snap);
    let calls_after_first = total_calls.load(Ordering::SeqCst);
    snap.captured_at_ns += 1_000_000_000;
    rt.coordinator_mut()
        .backend_mut()
        .tick_software_fan_controller(&snap);
    assert_eq!(
        total_calls.load(Ordering::SeqCst),
        calls_after_first,
        "steady software ticks reuse the cached power mode"
    );

    let before_disarm = fan_writes.lock().unwrap().len();
    rt.configure_software_fan_curve(None, SoftwareFanResponseMode::Balanced);
    assert_eq!(fan_writes.lock().unwrap().len(), before_disarm + 1);
    assert_eq!(*fan_writes.lock().unwrap().last().unwrap(), 0x41_0009);
    assert_eq!(
        rt.coordinator().state().fan_mode.confirmed,
        Some(FanControlMode::Auto)
    );

    assert_eq!(
        set_fan(&mut rt, 2, FanControlMode::Max),
        CommandOutcome::Applied
    );
    assert_eq!(
        rt.handle_command(env(
            3,
            None,
            HardwareCommand::SetPowerMode(PowerMode::Turbo)
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(
        set_fan(&mut rt, 4, FanControlMode::Max),
        CommandOutcome::Applied
    );
    rt.notify_resume().unwrap();
    assert_eq!(
        set_fan(&mut rt, 5, FanControlMode::Max),
        CommandOutcome::Applied
    );
}

#[test]
fn native_software_fans_use_live_mode_and_skip_unsupported_adapters() {
    use preysense_core::fans::coordinator::DiscoveryFanAdapter;
    use preysense_core::fans::curve::SoftwareFanResponseMode;
    let build = |adapter: Box<dyn FanHardwareAdapter>| {
        let clock = Arc::new(FakeClock::new(0, 0));
        let mut cfg = HardwareRuntimeConfig::new("Predator PH16-71", clock.clone());
        cfg.board_product = Some("Discovery_RTX".into());
        cfg.ec_version = Some("1.06".into());
        cfg.epo_config_path = None;
        let wmi = FakeWmi::new(PowerMode::Turbo);
        let writes = wmi.fan_behavior_writes.clone();
        let mut sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(wmi));
        sub.fan_adapter = Some(adapter);
        (make_runtime(cfg, sub), writes)
    };
    let (profile, snap) = software_fan_fixture();

    let (mut rt, writes) = build(Box::new(DiscoveryFanAdapter::new()));
    rt.configure_software_fan_curve(Some(profile.clone()), SoftwareFanResponseMode::Fast);
    rt.coordinator_mut()
        .backend_mut()
        .tick_software_fan_controller(&snap);
    assert_eq!(
        rt.coordinator()
            .backend()
            .subsystems()
            .fan_coordinator
            .owned_mode(),
        Some(PowerMode::Turbo.to_wmi_byte())
    );
    assert_eq!(writes.lock().unwrap().as_slice(), &[0x41_0009]);

    let (mut rt, writes) = build(Box::new(CompassFanAdapter::new()));
    rt.configure_software_fan_curve(Some(profile), SoftwareFanResponseMode::Fast);
    rt.coordinator_mut()
        .backend_mut()
        .tick_software_fan_controller(&snap);
    assert!(writes.lock().unwrap().is_empty());
    assert!(
        !rt.coordinator()
            .backend()
            .subsystems()
            .fan_coordinator
            .is_native_ec_table_applied()
    );
}

#[test]
fn phn1671_compass_software_curve_reaches_capability_max_in_balanced_mode() {
    use preysense_contracts::TelemetrySample;
    use preysense_core::fans::curve::SoftwareFanResponseMode;
    use preysense_core::fans::references::{CompassFanReference, FactoryFanReference};
    use preysense_core::fans::types::{FanCurveProfile, FanFamilyId, SoftwareCoolingPoint};

    struct CapturingCompassAdapter {
        applied: Arc<Mutex<Vec<(i32, i32)>>>,
        owned: bool,
    }
    impl FanHardwareAdapter for CapturingCompassAdapter {
        fn family(&self) -> FanFamilyId {
            FanFamilyId::Compass
        }
        fn has_owned_table(&self) -> bool {
            self.owned
        }
        fn requires_resume_ownership_proof(&self) -> bool {
            false
        }
        fn try_read_live_factory_table(
            &mut self,
            wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<preysense_core::fans::types::FactoryFanTable, String> {
            FactoryFanReference::create_compass_table(wmi_mode, None)
                .ok_or_else(|| "missing compass table".into())
        }
        fn try_verify_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            Ok(())
        }
        fn try_apply_table(&mut self, _wmi_mode: u8, _table: &[u8]) -> Result<(), String> {
            self.owned = true;
            Ok(())
        }
        fn try_restore_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            self.owned = false;
            Ok(())
        }
        fn try_encode_firmware_profile(
            &self,
            _profile: &FanCurveProfile,
            _factory: &preysense_core::fans::types::FactoryFanTable,
        ) -> Result<Vec<u8>, String> {
            Err("unused".into())
        }
        fn verify_owned_table_after_resume(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
            _expected: &[u8],
        ) -> bool {
            false
        }
        fn supports_software_rpm_targets(&self) -> bool {
            true
        }
        fn try_apply_software_rpm_targets(
            &mut self,
            _wmi_mode: u8,
            cpu_rpm: i32,
            gpu_rpm: i32,
            _stage: usize,
            _preserve_cooling_demand: bool,
            _factory: &preysense_core::fans::types::FactoryFanTable,
        ) -> Result<Option<Vec<u8>>, String> {
            self.applied.lock().unwrap().push((cpu_rpm, gpu_rpm));
            Ok(None)
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16-71", clock.clone());
    cfg.ec_version = Some("1.05".into());
    cfg.epo_config_path = None;
    let applied = Arc::new(Mutex::new(Vec::new()));
    let mut sub = RuntimeSubsystems::with_providers(
        clock,
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));
    sub.fan_adapter = Some(Box::new(CapturingCompassAdapter {
        applied: applied.clone(),
        owned: false,
    }));
    let mut rt = make_runtime(cfg, sub);

    let (mut profile, mut snap) = software_fan_fixture();
    profile.software_cooling_points = vec![
        SoftwareCoolingPoint {
            cpu_temp_c: 40,
            gpu_temp_c: 40,
            cooling_percent: 100,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(CompassFanReference::MAX_DEFENSIBLE_CPU_RPM),
            gpu_target_rpm: Some(CompassFanReference::MAX_DEFENSIBLE_GPU_RPM),
        },
        SoftwareCoolingPoint {
            cpu_temp_c: 90,
            gpu_temp_c: 90,
            cooling_percent: 100,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(CompassFanReference::MAX_DEFENSIBLE_CPU_RPM),
            gpu_target_rpm: Some(CompassFanReference::MAX_DEFENSIBLE_GPU_RPM),
        },
    ];
    snap.cpu.temp_celsius = TelemetrySample::fresh(75, snap.captured_at_ns);
    snap.gpu.temp_celsius = TelemetrySample::fresh(70, snap.captured_at_ns);

    rt.configure_software_fan_curve(Some(profile), SoftwareFanResponseMode::Fast);
    rt.coordinator_mut()
        .backend_mut()
        .tick_software_fan_controller(&snap);

    assert_eq!(
        applied.lock().unwrap().as_slice(),
        &[(
            CompassFanReference::MAX_DEFENSIBLE_CPU_RPM,
            CompassFanReference::MAX_DEFENSIBLE_GPU_RPM
        )],
        "PHN16-71 ZGRJ Balanced software curve must not clamp to factory 3350/3400 RPM"
    );
}

#[test]
fn cool_boost_stub_model_blocklist_and_lazy_probe() {
    use preysense_core::hardware_runtime::{RuntimeDiagnosticsInput, is_known_cool_boost_stub_model};

    for stub in [
        "Nitro ANV16-41",
        "anv16s-51",
        "Nitro ANV15-51",
        "NL16-71G",
        "Predator PHN16-73",
        "Predator PHN16S-71",
        "Predator PT314-51s",
        "PT314-51S",
    ] {
        assert!(is_known_cool_boost_stub_model(stub), "expected stub: {stub}");
    }
    for allowed in [
        "",
        "   ",
        "Predator PH16-72",
        "Predator PHN16-71",
        "XANV15-51",
        "PHN16-73X",
        "ANV16-",
        "ANV16S-",
    ] {
        assert!(
            !is_known_cool_boost_stub_model(allowed),
            "expected allowed: {allowed}"
        );
    }

    let clock = Arc::new(FakeClock::new(0, 0));

    // Stub model PHN16S-71 is blocked even when cool_boost_supported is set true.
    let stub_wmi = FakeWmi::new(PowerMode::Balanced);
    let stub_writes = stub_wmi.cool_boost_writes.clone();
    let stub_total = stub_wmi.total_calls.clone();
    let mut sub_stub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_stub.wmi_session = Some(Box::new(stub_wmi));
    let mut cfg_stub = make_phn16s71_config(clock.clone());
    cfg_stub.cool_boost_supported = true;
    let mut rt_stub = make_runtime(cfg_stub, sub_stub);
    assert_eq!(
        rt_stub
            .handle_command(env(
                1,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Unsupported
    );
    assert_eq!(stub_writes.load(Ordering::SeqCst), 0);
    assert_eq!(stub_total.load(Ordering::SeqCst), 0);
    let stub_diag = rt_stub.collect_diagnostics_report(&RuntimeDiagnosticsInput {
        is_mock_hardware: false,
        allow_lazy_probe: true,
        ..Default::default()
    });
    assert_eq!(
        stub_diag.fans_thermal.cool_boost_status.as_deref(),
        Some("Unsupported")
    );

    // Non-stub model starting with cool_boost_supported = false lazily probes APGE 0x0007 + 0x0207.
    let ok_wmi = FakeWmi::new(PowerMode::Balanced);
    let ok_writes = ok_wmi.cool_boost_writes.clone();
    let mut sub_ok = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_ok.wmi_session = Some(Box::new(ok_wmi));
    let mut cfg_ok = HardwareRuntimeConfig::new("Predator PH16-72", clock);
    cfg_ok.epo_config_path = None;
    assert!(!cfg_ok.cool_boost_supported);
    let mut rt_ok = make_runtime(cfg_ok, sub_ok);
    assert_eq!(
        rt_ok
            .handle_command(env(
                2,
                None,
                HardwareCommand::Fan(FanCommand::SetCoolBoost(true))
            ))
            .outcome,
        CommandOutcome::Applied
    );
    assert!(rt_ok.coordinator().backend().config().cool_boost_supported);
    assert_eq!(ok_writes.load(Ordering::SeqCst), 1);
}

#[test]
fn etron_direct_ec_boost_and_live_cooling_variant_sync() {
    use preysense_core::diagnostics::FanVariantSource;
    use preysense_core::fans::quanta::{
        EXPECTED_ITE_CHIP_ID, FANM_ADDR, LOADED_SLOT_ADDR, QUANTA_TABLE_BASE,
        VARIANT_SELECTOR_ADDR,
    };
    use preysense_core::fans::references::EtronFanReference;
    use preysense_core::fans::registry::FanHardwareProfileRegistry;
    use preysense_core::production_adapters::{
        ProductionFanAdapterDeps, build_production_fan_adapter,
    };
    use preysense_driver::eram::ERAM_PHN16_71_BASE;

    const ETRON_SLOT10_HEX: &str = "00ff32003200000000000105462d352f06fe06fe0205493338330794079403054c453b36083e083e04054f483e390906090605ff524b413c0a3c0a3c06ff7f4e443f0b040b0407ff7f7f7f420c260c2608ff7f7f7f7f0c260c2609ff7f7f7f7f0c260c260aff7f7f7f7f0c260c260bff7f7f7f7f16b2173e";
    let factory120: Vec<u8> = (0..ETRON_SLOT10_HEX.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&ETRON_SLOT10_HEX[i..i + 2], 16).unwrap())
        .collect();
    assert!(EtronFanReference::matches_factory(0x01, 2, 0, 10, &factory120));

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut cfg = HardwareRuntimeConfig::new("Predator PH16-72", clock.clone());
    cfg.board_product = Some("eTron_RTX".into());
    cfg.bios_version = Some("V1.11".into());
    cfg.ec_version = Some("1.05".into());
    cfg.epo_config_path = None;

    // build_production_fan_adapter routes Etron through LiveEtronFanAdapter for native 12x10 XRAM curves.
    let etron_profile = FanHardwareProfileRegistry::try_resolve(Some(&cfg.fan_identity())).unwrap();
    assert!(
        build_production_fan_adapter(
            &etron_profile,
            cfg.fan_identity(),
            ProductionFanAdapterDeps {
                get_driver: Arc::new(|| None),
                try_get_power_mode: Arc::new(|| None),
                read_both_fans_auto: Arc::new(|| false),
                power_source_reader: Arc::new(|| PowerSourceKind::Ac),
            },
        )
        .is_some()
    );

    let mut inner = FakeDriverDeviceOps::new_running();
    inner.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
    inner.seed_physical_bytes(ERAM_PHN16_71_BASE - 0x100, b"Predator");
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x49, 0);
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x4A, 0);
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x4E, 0x02); // group 2
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x54, 0x00); // balanced -> fanm 0
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x63, 0x00); // Max bit clear
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x64, 0x30); // Custom flags set
    inner.physical_bytes.insert(ERAM_PHN16_71_BASE + 0x5F0, 0x0F); // Custom mirror
    inner.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x02);
    inner.ec_xram.insert(FANM_ADDR, 0x00);
    inner.ec_xram.insert(LOADED_SLOT_ADDR, 10);
    for (i, &b) in factory120.iter().enumerate() {
        inner.ec_xram.insert(QUANTA_TABLE_BASE + i as u16, b);
    }

    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    driver.initialize(false).unwrap();

    let wmi = FakeWmi::new(PowerMode::Balanced);
    let fan_writes = wmi.fan_behavior_writes.clone();
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(wmi));

    let mut rt = make_runtime(cfg, sub);
    assert!(rt.refresh_live_fan_variant());
    assert_eq!(rt.coordinator().backend().config().fan_variant_bit, 2);
    assert_eq!(rt.fan_variant_source(), FanVariantSource::DirectEcXramSelector);

    // Direct EC boost routes through LiveEtronFanAdapter and writes EFN1/EFN2 at 0xFE708549/4A.
    let res = rt.handle_command(env(
        1,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 55, gpu: 65 }),
    ));
    assert_eq!(res.outcome, CommandOutcome::Applied);
    {
        let guard = ops.lock().unwrap();
        assert_eq!(guard.inner.physical_bytes.get(&(ERAM_PHN16_71_BASE + 0x49)), Some(&55));
        assert_eq!(guard.inner.physical_bytes.get(&(ERAM_PHN16_71_BASE + 0x4A)), Some(&65));
        assert!(!guard.inner.physical_bytes.contains_key(&(ERAM_PHN16_71_BASE + 0x5F1)));
        assert!(!guard.inner.physical_bytes.contains_key(&(ERAM_PHN16S_71_BASE + 0x49)));
    }

    // Ownership loss mid-transaction rolls back to OEM Auto.
    ops.lock()
        .unwrap()
        .inner
        .physical_bytes
        .insert(ERAM_PHN16_71_BASE + 0x64, 0x00);
    let failed = rt.handle_command(env(
        2,
        None,
        HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 70, gpu: 80 }),
    ));
    assert_eq!(failed.outcome, CommandOutcome::Failed);
    assert_eq!(fan_writes.lock().unwrap().last().copied(), Some(0x41_0009));
}

#[test]
fn prochot_read_write_masks_minimum_floor_persisted_baseline_and_tcc_width() {
    use preysense_driver::msr::ProchotSnapshot;

    // 1. Shared minimum_target_celsius formula: (tj_max - mask).max(60).
    let tiger = ProchotSnapshot {
        offset_celsius: 5,
        tj_max_celsius: 105,
        locked: false,
        tcc_offset_mask: IntelTccTempMasks::TIGER_LAKE.tcc_offset, // 0x3F = 63
    };
    assert_eq!(tiger.minimum_target_celsius(), 60);
    let haswell_x = ProchotSnapshot {
        offset_celsius: 2,
        tj_max_celsius: 105,
        locked: false,
        tcc_offset_mask: IntelTccTempMasks::HASWELL_X.tcc_offset, // 0x0F = 15
    };
    assert_eq!(haswell_x.minimum_target_celsius(), 90);

    // 2. has_known_tcc_offset_width derivation.
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut cfg_unknown = HardwareRuntimeConfig::new("Predator PH16-72", clock.clone());
    cfg_unknown.intel_cpu_family_model = Some((6, 0xFF)); // unknown DEFAULT
    cfg_unknown.epo_config_path = None;
    assert!(!cfg_unknown.resolved_has_known_tcc_offset_width());

    let mut cfg_rpl = HardwareRuntimeConfig::new("Predator PH16-72", clock.clone());
    cfg_rpl.intel_cpu_family_model = Some((6, 0xB7)); // non-DEFAULT TIGER_LAKE mask
    cfg_rpl.epo_config_path = None;
    assert!(cfg_rpl.resolved_has_known_tcc_offset_width());

    let mut cfg_arl = HardwareRuntimeConfig::new("Predator PH16-72", clock.clone());
    cfg_arl.intel_cpu_family_model = Some((6, 0xC6)); // known writable DEFAULT
    cfg_arl.epo_config_path = None;
    assert!(cfg_arl.resolved_has_known_tcc_offset_width());

    // 3. decode_prochot_status uses read_masks even when write_masks is None (can_write = false).
    let mut inner_unk = FakeDriverDeviceOps::new_running();
    inner_unk
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    inner_unk
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, (105u64 << 16) | (5u64 << 24));
    let drv_unk = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner_unk))),
            None,
        )
        .unwrap(),
    );
    drv_unk.initialize(false).unwrap();
    let mut sub_unk = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_unk.driver = Some(drv_unk);
    let mut rt_unk = make_runtime(cfg_unknown, sub_unk);
    let st_unk = rt_unk.read_cpu_thermal_limit_status().expect("decoded");
    assert_eq!(st_unk.tj_max_celsius, 105);
    assert_eq!(st_unk.effective_celsius, 100);
    assert_eq!(st_unk.minimum_celsius, 60);
    assert!(!st_unk.can_write);

    // 4. Write validation enforces minimum_target_celsius() (HASWELL_X floor = 90 C) and
    //    disable without an in-memory baseline restores persisted baseline instead of 0.
    let mut inner_hx = FakeDriverDeviceOps::new_running();
    inner_hx
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    // Start at offset=10 (activation 95 C) simulating post-restart active limit.
    inner_hx
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, (105u64 << 16) | (10u64 << 24));
    let ops_hx = Arc::new(Mutex::new(FakeDriverOps::new(inner_hx)));
    let drv_hx = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops_hx.clone(), None).unwrap());
    drv_hx.initialize(false).unwrap();
    let mut sub_hx = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_hx.driver = Some(drv_hx.clone());
    let mut cfg_hx = HardwareRuntimeConfig::new("Predator PH16-72", clock);
    cfg_hx.intel_cpu_family_model = Some((6, 0x3F)); // HASWELL_X (mask 0x0F -> min 90 C)
    cfg_hx.epo_config_path = None;
    let mut rt_hx = make_runtime(cfg_hx, sub_hx);

    let st_hx = rt_hx.read_cpu_thermal_limit_status().expect("haswell-x status");
    assert_eq!(st_hx.minimum_celsius, 90);
    assert!(st_hx.can_write);

    // Reject 85 C (below 90 C floor).
    let too_low = rt_hx.set_cpu_thermal_limit_with_baseline(
        RequestId(1),
        StateGeneration(0),
        true,
        Some(85),
        None,
    );
    assert_eq!(too_low.outcome, CommandOutcome::Rejected);

    // Disable with NO in-memory or persisted baseline -> rejected (zero MSR writes, never 0).
    let before_writes = ops_hx
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    let no_base = rt_hx.set_cpu_thermal_limit_with_baseline(
        RequestId(2),
        StateGeneration(0),
        false,
        None,
        None,
    );
    assert_eq!(no_base.outcome, CommandOutcome::Rejected);
    let after_writes = ops_hx
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    assert_eq!(before_writes, after_writes);

    // Mismatched hardware_key, empty hardware_key, or mismatched tj_max_celsius must
    // refuse restoration with zero MSR 0x1A2 writes and must not alter factory_celsius.
    for (label, bad_baseline) in [
        (
            "wrong hardware key",
            preysense_core::hardware_runtime::PersistedProchotBaseline {
                hardware_key: "6:c5".into(),
                tj_max_celsius: 105,
                offset_celsius: 5,
            },
        ),
        (
            "empty hardware key",
            preysense_core::hardware_runtime::PersistedProchotBaseline {
                hardware_key: String::new(),
                tj_max_celsius: 105,
                offset_celsius: 5,
            },
        ),
        (
            "wrong tj_max",
            preysense_core::hardware_runtime::PersistedProchotBaseline {
                hardware_key: "6:3f".into(),
                tj_max_celsius: 100,
                offset_celsius: 5,
            },
        ),
    ] {
        rt_hx.set_persisted_cpu_thermal_limit_baseline(Some(bad_baseline.clone()));
        let status = rt_hx.read_cpu_thermal_limit_status().expect("status");
        // Current live activation is 95 C (offset 10); mismatched baseline must not report 100 C.
        assert_eq!(status.factory_celsius, 95, "{label} status must ignore mismatched baseline");
        let rejected = rt_hx.set_cpu_thermal_limit_with_baseline(
            RequestId(20),
            StateGeneration(0),
            false,
            None,
            Some(&bad_baseline),
        );
        assert_eq!(
            rejected.outcome,
            CommandOutcome::Rejected,
            "{label} must reject restore"
        );
        let after_bad_writes = ops_hx
            .lock()
            .unwrap()
            .inner
            .recorded_ioctls
            .iter()
            .filter(|i| i.code == IOCTL_MSR_WRITE)
            .count();
        assert_eq!(before_writes, after_bad_writes, "{label} must not write MSR 0x1A2");
    }

    // Matching hardware_key + TjMax + valid offset restores 100 C (NOT TjMax 105 C).
    let matching = preysense_core::hardware_runtime::PersistedProchotBaseline {
        hardware_key: "6:3f".into(),
        tj_max_celsius: 105,
        offset_celsius: 5,
    };
    rt_hx.set_persisted_cpu_thermal_limit_baseline(Some(matching.clone()));
    assert_eq!(
        rt_hx
            .read_cpu_thermal_limit_status()
            .expect("status")
            .factory_celsius,
        100
    );
    let restored = rt_hx.set_cpu_thermal_limit_with_baseline(
        RequestId(3),
        StateGeneration(0),
        false,
        None,
        Some(&matching),
    );
    assert_eq!(restored.outcome, CommandOutcome::Applied);
    let rb = CpuProchotReadback::read(drv_hx.as_ref(), Some(IntelTccTempMasks::HASWELL_X)).unwrap();
    assert_eq!(rb.offset_celsius, 5);
    assert_eq!(rb.activation_temperature_celsius(), 100);

    // Unknown CPU family/model (no hardware_key) must also refuse restoration with zero MSR writes.
    let mut cfg_no_key = HardwareRuntimeConfig::new("Predator PH16-72", Arc::new(FakeClock::new(0, 0)));
    cfg_no_key.intel_cpu_family_model = None;
    cfg_no_key.epo_config_path = None;
    let mut sub_no_key = RuntimeSubsystems::with_providers(
        Arc::new(FakeClock::new(0, 0)),
        Arc::new(FakePowerStateProvider::with_power_state(Some(POWER_DEVICE_D3))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_no_key.driver = Some(drv_hx);
    let mut rt_no_key = make_runtime(cfg_no_key, sub_no_key);
    let writes_before_no_key = ops_hx
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    let res_no_key = rt_no_key.set_cpu_thermal_limit_with_baseline(
        RequestId(4),
        StateGeneration(0),
        false,
        None,
        Some(&matching),
    );
    assert!(matches!(
        res_no_key.outcome,
        CommandOutcome::Unsupported | CommandOutcome::Rejected
    ));
    let writes_after_no_key = ops_hx
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    assert_eq!(writes_before_no_key, writes_after_no_key);
}

#[test]
fn prochot_reapply_does_not_capture_stale_msr_and_preserves_verified_baseline() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    // TjMax 105 C, offset 15 (90 C) simulating a pre-boot/external state before PreySense reapplies 97 C.
    let stale_90 = (15u64 << 24) | (105u64 << 16);
    inner.msr_registers.insert(MSR_TEMPERATURE_TARGET, stale_90);
    inner
        .msr_registers
        .insert(MSR_PLATFORM_INFO, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT);
    let ops = Arc::new(Mutex::new(FakeDriverOps::new(inner)));
    let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock.clone());
    cfg.intel_cpu_family_model = Some((6, 0xC6));
    cfg.epo_config_path = None;
    let mut sub = RuntimeSubsystems::with_providers(
        clock,
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver.clone());
    let mut rt = make_runtime(cfg, sub);

    // 1. Reapplying saved 97 C with NO persisted baseline must NOT record 90 C as factory.
    let reapplied =
        rt.reapply_cpu_thermal_limit_with_baseline(RequestId(10), StateGeneration(0), 97, None);
    assert_eq!(reapplied.outcome, CommandOutcome::Applied);
    let status_after_reapply = rt.read_cpu_thermal_limit_status().expect("prochot status");
    assert_eq!(status_after_reapply.effective_celsius, 97);
    assert_eq!(status_after_reapply.factory_celsius, 97);

    // 2. When a verified baseline (97 C, offset 8) is persisted, enabling a custom 88 C target
    //    must NOT capture stale 90 C as the in-memory baseline; disabling restores 97 C.
    ops.lock()
        .unwrap()
        .inner
        .msr_registers
        .insert(MSR_TEMPERATURE_TARGET, stale_90);
    let verified_97 = preysense_core::hardware_runtime::PersistedProchotBaseline {
        hardware_key: "6:c6".to_owned(),
        tj_max_celsius: 105,
        offset_celsius: 8,
    };
    let unchanged = rt.reapply_cpu_thermal_limit_with_baseline(
        RequestId(15),
        StateGeneration(0),
        90,
        Some(&verified_97),
    );
    assert_eq!(unchanged.outcome, CommandOutcome::NoOp);
    assert_eq!(
        rt.read_cpu_thermal_limit_status().unwrap().factory_celsius,
        97
    );
    let set_custom = rt.set_cpu_thermal_limit_with_baseline(
        RequestId(11),
        StateGeneration(0),
        true,
        Some(88),
        None,
    );
    assert_eq!(set_custom.outcome, CommandOutcome::Applied);
    let status_custom = rt.read_cpu_thermal_limit_status().expect("custom status");
    assert_eq!(status_custom.effective_celsius, 88);
    assert_eq!(status_custom.factory_celsius, 97);

    // Updating target 88 -> 85 keeps verified 97 C baseline.
    let set_custom2 = rt.set_cpu_thermal_limit_with_baseline(
        RequestId(12),
        StateGeneration(0),
        true,
        Some(85),
        Some(&verified_97),
    );
    assert_eq!(set_custom2.outcome, CommandOutcome::Applied);
    assert_eq!(
        rt.read_cpu_thermal_limit_status().unwrap().factory_celsius,
        97
    );

    let restored = rt.set_cpu_thermal_limit_with_baseline(
        RequestId(13),
        StateGeneration(0),
        false,
        None,
        Some(&verified_97),
    );
    assert_eq!(restored.outcome, CommandOutcome::Applied);
    assert_eq!(
        rt.read_cpu_thermal_limit_status()
            .unwrap()
            .effective_celsius,
        97
    );

    // 3. Mismatched hardware key still refuses restoration with zero MSR 0x1A2 writes.
    let bad_key = preysense_core::hardware_runtime::PersistedProchotBaseline {
        hardware_key: "6:b7".to_owned(),
        tj_max_celsius: 105,
        offset_celsius: 8,
    };
    let writes_before = ops
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    let refused = rt.set_cpu_thermal_limit_with_baseline(
        RequestId(14),
        StateGeneration(0),
        false,
        None,
        Some(&bad_key),
    );
    assert_eq!(refused.outcome, CommandOutcome::Rejected);
    let writes_after = ops
        .lock()
        .unwrap()
        .inner
        .recorded_ioctls
        .iter()
        .filter(|i| i.code == IOCTL_MSR_WRITE)
        .count();
    assert_eq!(writes_before, writes_after);
}

#[test]
fn startup_gpu_cap_probe_always_wakes_and_bypasses_cached_defaults() {
    use preysense_gpu::power_gate::GpuPowerStateProvider;
    #[derive(Debug)]
    struct SwitchableProvider {
        inner: FakePowerStateProvider,
        disabled: Mutex<Option<bool>>,
    }
    impl GpuPowerStateProvider for SwitchableProvider {
        fn query_display_power_state(&self, token: &str) -> Option<i32> {
            self.inner.query_display_power_state(token)
        }
        fn read_nvidia_display_disabled(&self) -> Option<bool> {
            *self.disabled.lock().unwrap()
        }
        fn is_discrete_gpu_only_display(&self) -> bool {
            false
        }
        fn has_single_nvidia_display_adapter(&self) -> bool {
            true
        }
        fn set_nvidia_display_enabled(&self, _enabled: bool) -> Result<(), String> {
            Ok(())
        }
        fn read_windows_nvidia_adapters(
            &self,
        ) -> Result<Vec<preysense_gpu::power_gate::WindowsAdapterInfo>, String> {
            Ok(Vec::new())
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let power = Arc::new(SwitchableProvider {
        inner: FakePowerStateProvider::with_power_state(Some(POWER_DEVICE_D3)),
        disabled: Mutex::new(Some(false)),
    });
    let transport = Arc::new(CountingRuntimeTransport::new(0));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.gpu_power_cap = Some(GpuPowerCap::new(
        transport.clone(),
        Arc::new(FakeRuntimeRecovery),
        clock.clone(),
        Box::new(|| "Running".into()),
    ));
    let config = make_phn16s71_config(clock);
    let mut rt = make_runtime(config, sub);

    // Passive probe refuses to wake a sleeping D3 adapter.
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), None);
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 0);

    // Startup waking probe ALWAYS wakes a sleeping D3 adapter with allow_wake = true.
    assert_eq!(
        rt.probe_gpu_power_cap_range_watts_with_wake(true),
        Some((15, 150))
    );
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 1);
    assert_eq!(*transport.last_allow_wake.lock().unwrap(), Some(true));

    // Even when previous cached defaults exist, a fresh startup probe bypasses them.
    {
        let mut obs = transport.obs.lock().unwrap();
        obs.minimum_watts = Some(20.0);
        obs.maximum_watts = Some(175.0);
    }
    // Passive probe keeps returning cached (15, 150) without waking.
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((15, 150)));
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 1);

    // Waking startup probe queries again with allow_wake = true and picks up (20, 175).
    assert_eq!(
        rt.probe_gpu_power_cap_range_watts_with_wake(true),
        Some((20, 175))
    );
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 2);
    assert_eq!(*transport.last_allow_wake.lock().unwrap(), Some(true));

    // Disabled iGPU-only adapter is never woken even when allow_wake = true.
    *power.disabled.lock().unwrap() = Some(true);
    assert_eq!(rt.probe_gpu_power_cap_range_watts_with_wake(true), None);
    assert_eq!(transport.read_calls.load(Ordering::SeqCst), 2);
    rt.shutdown_and_restore().unwrap();
}

#[test]
fn wmi_get_gaming_sysinfo_fallback_only_for_missing_channels() {
    use preysense_defs::{registers, wmi as wmi_defs};

    let clock = Arc::new(FakeClock::new(0, 0));

    // 1. Partial EC (CPU temp + CPU RPM present, GPU RPM missing) -> WMI queried ONLY for GPU RPM.
    let mut inner = FakeDriverDeviceOps::new_running();
    inner.seed_physical_bytes(ERM4_PHN16S_71_BASE, b"Predator");
    inner
        .physical_bytes
        .insert(ERAM_PHN16S_71_BASE + registers::eram::CPU_TEMP_OFFSET as u64, 62);
    inner.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + registers::eram::CPU_FAN_RPM_OFFSET as u64,
        (2400u16 >> 8) as u8,
    );
    inner.physical_bytes.insert(
        ERAM_PHN16S_71_BASE + registers::eram::CPU_FAN_RPM_OFFSET as u64 + 1,
        (2400u16 & 0xFF) as u8,
    );
    let driver = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner))),
            None,
        )
        .unwrap(),
    );
    driver.initialize(false).unwrap();

    let mut wmi = FakeWmi::new(PowerMode::Balanced);
    let sysinfo_calls = wmi.sysinfo_calls.clone();
    wmi.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_CPU_TEMP) << 8), 88u64 << 8);
    wmi.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_CPU_FAN_RPM) << 8), 3100u64 << 8);
    wmi.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_GPU_FAN_RPM) << 8), 2750u64 << 8);

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(wmi));

    let mut rt = make_runtime(make_phn16s71_config(clock.clone()), sub);
    let snap = rt
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 1_000);
    assert_eq!(snap.cpu.temp_celsius.value, Some(62));
    assert_eq!(snap.fans.cpu_rpm.value, Some(2400));
    assert_eq!(snap.fans.gpu_rpm.value, Some(2750));
    assert_eq!(
        sysinfo_calls.lock().unwrap().as_slice(),
        &[0x0001 | (u64::from(wmi_defs::SENSOR_GPU_FAN_RPM) << 8)]
    );

    // 2. Full EC missing -> WMI supplies CPU temp, CPU RPM, and GPU RPM.
    let inner_empty = FakeDriverDeviceOps::new_running();
    let driver_empty = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner_empty))),
            None,
        )
        .unwrap(),
    );
    driver_empty.initialize(false).unwrap();
    let mut wmi2 = FakeWmi::new(PowerMode::Balanced);
    wmi2.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_CPU_TEMP) << 8), 71u64 << 8);
    wmi2.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_CPU_FAN_RPM) << 8), 3200u64 << 8);
    wmi2.sysinfo_replies
        .insert(0x0001 | (u64::from(wmi_defs::SENSOR_GPU_FAN_RPM) << 8), 2900u64 << 8);
    let mut sub2 = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub2.driver = Some(driver_empty);
    sub2.wmi_session = Some(Box::new(wmi2));
    let mut rt2 = make_runtime(make_phn16s71_config(clock), sub2);
    let snap2 = rt2
        .coordinator_mut()
        .backend_mut()
        .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 2_000);
    assert_eq!(snap2.cpu.temp_celsius.value, Some(71));
    assert_eq!(snap2.fans.cpu_rpm.value, Some(3200));
    assert_eq!(snap2.fans.gpu_rpm.value, Some(2900));
}

#[test]
fn fan_variant_source_provenance_tracks_default_vs_live_selector() {
    use preysense_core::diagnostics::FanVariantSource;
    use preysense_core::fans::quanta::{EXPECTED_ITE_CHIP_ID, VARIANT_SELECTOR_ADDR};
    use preysense_core::hardware_runtime::RuntimeDiagnosticsInput;

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut inner = FakeDriverDeviceOps::new_running();
    inner.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
    inner.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x00); // Live selector == 0 (same as default).
    let driver = Arc::new(
        DriverBackend::new(
            DEFAULT_SERVICE_NAME,
            Arc::new(Mutex::new(FakeDriverOps::new(inner))),
            None,
        )
        .unwrap(),
    );
    driver.initialize(false).unwrap();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.driver = Some(driver);
    sub.wmi_session = Some(Box::new(FakeWmi::new(PowerMode::Balanced)));

    let mut rt = make_runtime(make_phn16s71_config(clock), sub);
    assert_eq!(rt.fan_variant_source(), FanVariantSource::None);

    // Even when live selector matches default 0 (returns false), provenance must update.
    assert!(!rt.refresh_live_fan_variant());
    assert_eq!(rt.fan_variant_source(), FanVariantSource::DirectEcXramSelector);
    let diag = rt.collect_diagnostics_report(&RuntimeDiagnosticsInput {
        is_mock_hardware: false,
        allow_lazy_probe: false,
        ..Default::default()
    });
    assert_eq!(
        diag.fans_thermal.cooling_variant_source,
        FanVariantSource::DirectEcXramSelector
    );

    // Refreshing identity resets provenance until next live read.
    rt.coordinator_mut()
        .backend_mut()
        .refresh_identity(None, None, Some("1.08".into()));
    assert_eq!(rt.fan_variant_source(), FanVariantSource::None);
}

#[test]
fn cool_boost_readonly_retries_after_transient_wmi_error_and_resume() {
    use preysense_core::hardware_runtime::RuntimeDiagnosticsInput;

    struct CoolBoostState {
        kind_reply: Result<u64, String>,
        state_reply: Result<u64, String>,
        kind_calls: usize,
        state_calls: usize,
    }

    struct ScriptedCoolBoostWmi(Arc<Mutex<CoolBoostState>>);
    impl WmiSession for ScriptedCoolBoostWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }
        fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
            Err(WmiError::NotFound(object_path.to_string()))
        }
        fn exec_query(&mut self, _wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            Ok(Vec::new())
        }
        fn exec_method(
            &mut self,
            _object_path: &str,
            method_name: &str,
            inputs: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            let arg = inputs
                .first()
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or_default();
            let mut out = WmiObject::default();
            if method_name == "GetFunction" {
                let mut st = self.0.lock().unwrap();
                let res = match arg {
                    0x0007 => {
                        st.kind_calls += 1;
                        st.kind_reply.clone()
                    }
                    0x0207 => {
                        st.state_calls += 1;
                        st.state_reply.clone()
                    }
                    _ => Ok(0),
                };
                match res {
                    Ok(v) => {
                        out.properties.insert("uiOutput".into(), WmiValue::U64(v));
                        Ok(out)
                    }
                    Err(message) => Err(WmiError::Operation {
                        operation: "ExecMethod",
                        message,
                    }),
                }
            } else {
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
                Ok(out)
            }
        }
    }

    let state = Arc::new(Mutex::new(CoolBoostState {
        kind_reply: Err("transient APGE kind error".into()),
        state_reply: Ok(1u64 << 8),
        kind_calls: 0,
        state_calls: 0,
    }));
    let clock = Arc::new(FakeClock::new(0, 0));
    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(ScriptedCoolBoostWmi(state.clone())));
    let mut cfg = make_phn16s71_config(clock);
    cfg.product_name = "Predator PH16-72".into();
    cfg.cool_boost_supported = true;
    let mut rt = make_runtime(cfg, sub);
    let diag_input = RuntimeDiagnosticsInput {
        is_mock_hardware: false,
        allow_lazy_probe: true,
        ..Default::default()
    };

    // 1. Transient kind-query WMI error must leave probe uncached (None), never latch Unsupported.
    let d1 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(d1.fans_thermal.cool_boost_status, None);
    assert_eq!(state.lock().unwrap().kind_calls, 1);

    // 2. Kind succeeds, state query hits transient WMI error -> still must not latch Unsupported.
    {
        let mut st = state.lock().unwrap();
        st.kind_reply = Ok(1u64 << 16);
        st.state_reply = Err("transient APGE state error".into());
    }
    let d2 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(d2.fans_thermal.cool_boost_status, None);
    assert_eq!(state.lock().unwrap().kind_calls, 2);
    assert_eq!(state.lock().unwrap().state_calls, 1);

    // 3. Recovery: retries succeed and report Supported (On).
    state.lock().unwrap().state_reply = Ok(1u64 << 8);
    let d3 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(
        d3.fans_thermal.cool_boost_status.as_deref(),
        Some("Supported (On)")
    );
    assert_eq!(state.lock().unwrap().kind_calls, 3);
    assert_eq!(state.lock().unwrap().state_calls, 2);

    // 4. Resume clears cache; valid non-CoolBoost kind byte latches Some(false) without retrying.
    state.lock().unwrap().kind_reply = Ok(2u64 << 16);
    rt.notify_resume().unwrap();
    let d4 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(
        d4.fans_thermal.cool_boost_status.as_deref(),
        Some("Unsupported")
    );
    assert_eq!(state.lock().unwrap().kind_calls, 4);
    let d5 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(
        d5.fans_thermal.cool_boost_status.as_deref(),
        Some("Unsupported")
    );
    assert_eq!(state.lock().unwrap().kind_calls, 4);

    // 5. Subsequent resume clears the latched false so firmware can re-qualify.
    state.lock().unwrap().kind_reply = Ok(1u64 << 16);
    rt.notify_resume().unwrap();
    let d6 = rt.collect_diagnostics_report(&diag_input);
    assert_eq!(
        d6.fans_thermal.cool_boost_status.as_deref(),
        Some("Supported (On)")
    );
    assert_eq!(state.lock().unwrap().kind_calls, 5);
}

#[test]
fn gpu_power_cap_probe_retries_nvpcf_after_nvml_fallback() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let nvml_api = Arc::new(Mutex::new(FakeNvmlApi {
        min_mw: 50_000,
        max_mw: 115_000,
        ..Default::default()
    }));
    let nvpcf = Arc::new(CountingRuntimeTransport::new(0));
    let attempts = Arc::new(AtomicUsize::new(0));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(nvml_api))));
    let factory_attempts = attempts.clone();
    let factory_nvpcf = nvpcf.clone();
    let factory_clock = clock.clone();
    sub.gpu_power_cap_factory = Some(Box::new(move || {
        if factory_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err("transient NVPCF initialization busy".into());
        }
        Ok(GpuPowerCap::new(
            factory_nvpcf.clone(),
            Arc::new(FakeRuntimeRecovery),
            factory_clock.clone(),
            Box::new(|| "Running".into()),
        ))
    }));
    let mut rt = make_runtime(make_phn16s71_config(clock), sub);

    // 1. NVPCF init fails -> NVML supplies fallback range (50, 115), state remains unqualified.
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((50, 115)));
    assert_eq!(
        rt.coordinator_mut()
            .backend_mut()
            .cached_gpu_power_cap_range_watts(),
        Some((50, 115))
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(nvpcf.read_calls.load(Ordering::SeqCst), 0);

    // 2. Fallback range must NOT block retrying NVPCF qualification.
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((15, 150)));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(nvpcf.read_calls.load(Ordering::SeqCst), 1);

    // 3. Once NVPCF qualified (cached_gpu_cap_state is Some), subsequent probes short-circuit.
    assert_eq!(rt.probe_gpu_power_cap_range_watts(), Some((15, 150)));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(nvpcf.read_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn cached_supported_modes_invalidated_on_refresh_identity_and_fallback_resume() {
    struct SupportedModesState {
        mask_reply: Result<u64, String>,
        mask_calls: usize,
        power_mode_calls: usize,
    }

    struct ScriptedSupportedModesWmi(Arc<Mutex<SupportedModesState>>);
    impl WmiSession for ScriptedSupportedModesWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }
        fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
            Err(WmiError::NotFound(object_path.to_string()))
        }
        fn exec_query(&mut self, _wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            Ok(Vec::new())
        }
        fn exec_method(
            &mut self,
            _object_path: &str,
            method_name: &str,
            inputs: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            let arg = inputs
                .first()
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or_default();
            let mut out = WmiObject::default();
            if method_name == "GetGamingMiscSetting" {
                let mut st = self.0.lock().unwrap();
                match arg {
                    0x000A => {
                        st.mask_calls += 1;
                        match &st.mask_reply {
                            Ok(v) => {
                                out.properties.insert("gmOutput".into(), WmiValue::U64(*v));
                                return Ok(out);
                            }
                            Err(message) => {
                                return Err(WmiError::Operation {
                                    operation: "ExecMethod",
                                    message: message.clone(),
                                });
                            }
                        }
                    }
                    0x000B => {
                        st.power_mode_calls += 1;
                        out.properties.insert(
                            "gmOutput".into(),
                            WmiValue::U64((PowerMode::Balanced.to_wmi_byte() as u64) << 8),
                        );
                        return Ok(out);
                    }
                    _ => {}
                }
            }
            out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            Ok(out)
        }
    }

    let expected_no_eco = vec![
        PowerMode::Quiet,
        PowerMode::Balanced,
        PowerMode::Performance,
        PowerMode::Turbo,
    ];
    let clock = Arc::new(FakeClock::new(0, 0));

    // Part A: Authoritative mask survives notify_resume(), but refresh_identity() clears it.
    let st_a = Arc::new(Mutex::new(SupportedModesState {
        mask_reply: Ok(0x33u64 << 8),
        mask_calls: 0,
        power_mode_calls: 0,
    }));
    let mut sub_a = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_a.wmi_session = Some(Box::new(ScriptedSupportedModesWmi(st_a.clone())));
    let mut rt_a = make_runtime(make_phn16s71_config(clock.clone()), sub_a);

    assert_eq!(
        rt_a.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        expected_no_eco
    );
    assert_eq!(st_a.lock().unwrap().mask_calls, 1);

    st_a.lock().unwrap().mask_reply = Ok(0x73u64 << 8);
    rt_a.notify_resume().unwrap();
    assert_eq!(
        rt_a.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        expected_no_eco
    );
    assert_eq!(st_a.lock().unwrap().mask_calls, 1);

    rt_a.coordinator_mut()
        .backend_mut()
        .refresh_identity(None, None, Some("1.09".into()));
    assert_eq!(
        rt_a.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        PowerMode::ALL.to_vec()
    );
    assert_eq!(st_a.lock().unwrap().mask_calls, 2);

    // Part B: Fallback PowerMode::ALL is cleared on notify_resume() so 0x000A is retried.
    let st_b = Arc::new(Mutex::new(SupportedModesState {
        mask_reply: Err("transient 0x000A failure".into()),
        mask_calls: 0,
        power_mode_calls: 0,
    }));
    let mut sub_b = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub_b.wmi_session = Some(Box::new(ScriptedSupportedModesWmi(st_b.clone())));
    let mut rt_b = make_runtime(make_phn16s71_config(clock), sub_b);

    assert_eq!(
        rt_b.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        PowerMode::ALL.to_vec()
    );
    assert_eq!(st_b.lock().unwrap().mask_calls, 1);
    assert_eq!(st_b.lock().unwrap().power_mode_calls, 1);

    st_b.lock().unwrap().mask_reply = Ok(0x33u64 << 8);
    // Cached fallback stays until resume/refresh.
    assert_eq!(
        rt_b.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        PowerMode::ALL.to_vec()
    );
    assert_eq!(st_b.lock().unwrap().mask_calls, 1);

    rt_b.notify_resume().unwrap();
    assert_eq!(
        rt_b.coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes(),
        expected_no_eco
    );
    assert_eq!(st_b.lock().unwrap().mask_calls, 2);
}

#[test]
fn auto_max_and_restore_switch_wmi_to_auto_before_restoring_owned_compass_table() {
    use preysense_core::fans::references::FactoryFanReference;
    use preysense_core::fans::types::{FactoryFanTable, FanCurveProfile, FanFamilyId};

    struct AutoRequiredCompassAdapter {
        owned: bool,
        auto_mode: Arc<Mutex<bool>>,
    }
    impl FanHardwareAdapter for AutoRequiredCompassAdapter {
        fn family(&self) -> FanFamilyId {
            FanFamilyId::Compass
        }
        fn has_owned_table(&self) -> bool {
            self.owned
        }
        fn requires_resume_ownership_proof(&self) -> bool {
            false
        }
        fn try_read_live_factory_table(
            &mut self,
            wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<FactoryFanTable, String> {
            FactoryFanReference::create_compass_table(wmi_mode, None)
                .ok_or_else(|| "missing compass table".into())
        }
        fn try_verify_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            Ok(())
        }
        fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
            self.owned = true;
            Ok(())
        }
        fn try_restore_factory_table(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
        ) -> Result<(), String> {
            if !*self.auto_mode.lock().unwrap() {
                return Err(
                    "Compass factory fan-table restoration requires both fans in OEM Auto."
                        .to_string(),
                );
            }
            self.owned = false;
            Ok(())
        }
        fn try_encode_firmware_profile(
            &self,
            _profile: &FanCurveProfile,
            _factory: &FactoryFanTable,
        ) -> Result<Vec<u8>, String> {
            Ok(vec![0u8; 110])
        }
        fn verify_owned_table_after_resume(
            &mut self,
            _wmi_mode: u8,
            _variant_bit: i32,
            _expected_owned_table132: &[u8],
        ) -> bool {
            false
        }
    }

    struct TrackingFanWmi {
        auto_mode: Arc<Mutex<bool>>,
        writes: Arc<Mutex<Vec<u64>>>,
    }
    impl WmiSession for TrackingFanWmi {
        fn namespace(&self) -> &str {
            "root\\WMI"
        }
        fn get_object(&mut self, _path: &str) -> Result<WmiObject, WmiError> {
            Ok(WmiObject::default())
        }
        fn exec_query(&mut self, _wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            Ok(Vec::new())
        }
        fn exec_method(
            &mut self,
            _object_path: &str,
            method_name: &str,
            inputs: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            let arg = inputs
                .first()
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or_default();
            let mut out = WmiObject::default();
            match method_name {
                "GetGamingMiscSetting" => {
                    out.properties.insert(
                        "gmOutput".into(),
                        WmiValue::U64((PowerMode::Turbo.to_wmi_byte() as u64) << 8),
                    );
                }
                "SetGamingFanBehavior" => {
                    self.writes.lock().unwrap().push(arg);
                    *self.auto_mode.lock().unwrap() = arg == 0x41_0009;
                    out.properties.insert("gmOutput".into(), WmiValue::U64(0));
                }
                _ => {}
            }
            Ok(out)
        }
    }

    let clock = Arc::new(FakeClock::new(0, 0));
    let auto_mode = Arc::new(Mutex::new(false));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16-71", clock.clone());
    cfg.bios_version = Some("V1.20".into());
    cfg.ec_version = Some("1.05".into());
    let mut sub = RuntimeSubsystems::with_providers(
        clock,
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.wmi_session = Some(Box::new(TrackingFanWmi {
        auto_mode: auto_mode.clone(),
        writes: writes.clone(),
    }));
    sub.fan_adapter = Some(Box::new(AutoRequiredCompassAdapter {
        owned: false,
        auto_mode: auto_mode.clone(),
    }));
    let mut rt = make_runtime(cfg, sub);

    // 1. Owned table while fans are in Max/non-Auto -> SetMode(Auto) must send Auto FIRST and restore cleanly.
    let subs = rt.coordinator_mut().backend_mut().subsystems_mut();
    let adapter = subs.fan_adapter.as_deref_mut().unwrap();
    subs.fan_coordinator
        .try_apply_native_table(adapter, PowerMode::Turbo.to_wmi_byte(), &[0u8; 110])
        .unwrap();
    *auto_mode.lock().unwrap() = false;
    writes.lock().unwrap().clear();
    assert_eq!(
        rt.handle_command(env(
            1,
            None,
            HardwareCommand::Fan(FanCommand::SetMode(preysense_contracts::FanControlMode::Auto)),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(*writes.lock().unwrap(), vec![0x41_0009]);
    assert!(!rt
        .coordinator()
        .backend()
        .subsystems()
        .fan_coordinator
        .is_native_ec_table_applied());

    // 2. Owned table while fans are in non-Auto -> SetMode(Max) must transition Auto -> restore -> Max.
    let subs = rt.coordinator_mut().backend_mut().subsystems_mut();
    let adapter = subs.fan_adapter.as_deref_mut().unwrap();
    subs.fan_coordinator
        .try_apply_native_table(adapter, PowerMode::Turbo.to_wmi_byte(), &[0u8; 110])
        .unwrap();
    *auto_mode.lock().unwrap() = false;
    writes.lock().unwrap().clear();
    assert_eq!(
        rt.handle_command(env(
            2,
            None,
            HardwareCommand::Fan(FanCommand::SetMode(preysense_contracts::FanControlMode::Max)),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(*writes.lock().unwrap(), vec![0x41_0009, 0x82_0009]);
    assert!(!rt
        .coordinator()
        .backend()
        .subsystems()
        .fan_coordinator
        .is_native_ec_table_applied());

    // 3. Owned table while fans are in non-Auto -> RestoreFactory must send Auto FIRST and restore cleanly.
    let subs = rt.coordinator_mut().backend_mut().subsystems_mut();
    let adapter = subs.fan_adapter.as_deref_mut().unwrap();
    subs.fan_coordinator
        .try_apply_native_table(adapter, PowerMode::Turbo.to_wmi_byte(), &[0u8; 110])
        .unwrap();
    *auto_mode.lock().unwrap() = false;
    writes.lock().unwrap().clear();
    assert_eq!(
        rt.handle_command(env(
            3,
            None,
            HardwareCommand::Fan(FanCommand::RestoreFactory),
        ))
        .outcome,
        CommandOutcome::Applied
    );
    assert_eq!(*writes.lock().unwrap(), vec![0x41_0009]);
    assert!(!rt
        .coordinator()
        .backend()
        .subsystems()
        .fan_coordinator
        .is_native_ec_table_applied());
}
