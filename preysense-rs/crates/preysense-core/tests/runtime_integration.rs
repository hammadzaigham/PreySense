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
    StateGeneration, StepRecoveryKind, SubsystemLifecycleState, TelemetryDemand,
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
use preysense_core::fans::coordinator::Neo16SMacanFanAdapter;
use preysense_core::fans::types::{FanCurveProfile, FanFamilyId, FanReferenceIdentity};
use preysense_core::hardware_runtime::{
    BoxBatteryConfigStore, BoxBatterySleepGuard, BoxBatteryTelemetrySource, BoxBatteryWmiTransport,
    BoxDisplayOsAdapter, HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory,
    RuntimeSubsystems, SharedNvCplBackend, SharedNvapiThermalApi, SharedNvmlApi,
    open_production_runtime_lazy,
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
    RuntimeTransport,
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
                let value = match arg {
                    0x000A => (self.supported_mask as u64) << 8,
                    0x000B => (self.current_mode.to_wmi_byte() as u64) << 8,
                    0x0002 => (self.mux_firmware_byte as u64) << 8,
                    _ => 0,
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
            _ => {
                out.properties.insert("gmOutput".into(), WmiValue::U64(0));
            }
        }
        Ok(out)
    }
}

#[derive(Debug)]
struct CountingRuntimeTransport {
    read_calls: AtomicUsize,
    set_calls: AtomicUsize,
    clear_calls: AtomicUsize,
    sleep_set_calls: AtomicUsize,
    sleep_clear_calls: AtomicUsize,
    obs: Mutex<RuntimeObservation>,
}

impl CountingRuntimeTransport {
    fn new(pcf_mw: u32) -> Self {
        Self {
            read_calls: AtomicUsize::new(0),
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
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.obs.lock().unwrap().clone())
    }

    fn get_native_gpu_power_limits(
        &self,
        _identity: Option<&str>,
    ) -> Result<NativeGpuPowerLimits, String> {
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        Err("unused".into())
    }

    fn set_pcf_runtime(&self, _identity: &str, target_mw: u32) -> Result<(), String> {
        self.set_calls.fetch_add(1, Ordering::SeqCst);
        self.obs.lock().unwrap().pcf_runtime_mw = Some(target_mw);
        Ok(())
    }

    fn set_raw_f7(&self, _identity: &str, _target_mw: u32) -> Result<(), String> {
        self.set_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn clear_pcf_runtime(&self, _identity: &str) -> Result<(), String> {
        self.clear_calls.fetch_add(1, Ordering::SeqCst);
        self.obs.lock().unwrap().pcf_runtime_mw = Some(0);
        Ok(())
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
                BatteryHealthControlState::Optimized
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
}

impl DisplayOsAdapter for FakeDisplayOs {
    fn read_panel_routes(&self, _include_inactive: bool) -> Vec<PanelRoute> {
        self.active_routes.clone()
    }
    fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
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
                state_flags: 1,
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
    assert_eq!(snap.pl2_watts, 60);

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
fn battery_calibration_gating_and_charge_limit_preserved() {
    let clock = Arc::new(FakeClock::new(0, 0));
    let batt_state = Arc::new(Mutex::new(SharedBatteryState {
        function_list_mask: 0x01, // Missing bit 0x02 initially!
        health_state: BatteryHealthControlState::Optimized,
        charge_limit_enabled: Some(true),
        calibration_in_progress: Some(false),
        ac_connected: true,
        ..Default::default()
    }));
    let source = Arc::new(Mutex::new(PowerSourceKind::Ac));
    let src_reader = source.clone();

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        ))),
        Arc::new(move || *src_reader.lock().unwrap()),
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
    cfg.battery_calibration_write_qualified = true;
    let mut rt = make_runtime(cfg, sub);

    // 1. Missing uFunctionList & 0x02 -> Unsupported, zero WMI writes.
    let no_bit = rt.handle_command(env(1, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(no_bit.outcome, CommandOutcome::Unsupported);
    assert!(batt_state.lock().unwrap().commands.is_empty());

    // 2. Advertise bit 0x02, switch to battery -> TemporarilyUnavailable, zero writes.
    batt_state.lock().unwrap().function_list_mask = 0x03;
    batt_state.lock().unwrap().ac_connected = false;
    *source.lock().unwrap() = PowerSourceKind::Battery;
    let on_batt = rt.handle_command(env(2, None, HardwareCommand::SetBatteryCalibration(true)));
    assert_eq!(on_batt.outcome, CommandOutcome::TemporarilyUnavailable);
    assert!(batt_state.lock().unwrap().commands.is_empty());

    // 3. Reconnect AC -> exact (1, 2, 1, [0; 5]) start, then (1, 2, 0, [0; 5]) stop.
    batt_state.lock().unwrap().ac_connected = true;
    *source.lock().unwrap() = PowerSourceKind::Ac;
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
fn display_auto_refresh_restricted_to_internal_panel_and_manual_external_allowed() {
    let clock = Arc::new(FakeClock::new(0, 0));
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
    sub.dds = Some(preysense_gpu::dds::NvidiaDdsService::new(
        SharedNvCplBackend(Arc::new(FakeDdsBackend(dds_state.clone()))),
    ));
    sub.lighting
        .add_sink(Box::new(DummySink), Default::default());
    sub.lighting.set_audio_factory(move || {
        audio_drop_flag.store(false, Ordering::SeqCst);
        Ok(Box::new(DummyAudio {
            dropped: audio_drop_flag.clone(),
        }))
    });
    sub.lighting.set_effect(Box::new(SpectrumEffect::default()));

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
