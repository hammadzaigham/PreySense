//! Advanced Optimus display-return deferral through `ProductionHardwareBackend`
//! (issues #95, #154 and #159) over deterministic fakes with no real hardware access.

use std::sync::{Arc, Mutex};

use preysense_contracts::{
    CommandEnvelope, FakeClock, GpuSensorSupply, HardwareCommand, PowerSourceKind, RequestId,
    TelemetryDemand, TelemetrySnapshot,
};
use preysense_core::display::{
    DisplayDeviceInfo, DisplayManager, DisplayMode, DisplayOsAdapter, PanelRoute,
};
use preysense_core::hardware_runtime::{
    BoxDisplayOsAdapter, HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory,
    RuntimeSubsystems, SharedNvCplBackend, SharedNvapiThermalApi, SharedNvmlApi,
};
use preysense_core::telemetry::{DisplayReturnContext, DisplayReturnRouting};
use preysense_driver::driver_abi::{DEFAULT_SERVICE_NAME, DriverBackend, FakeDriverDeviceOps};
use preysense_driver::eram::{ERAM_PHN16S_71_BASE, ERM4_PHN16S_71_BASE};
use preysense_gpu::dds::{
    DdsActiveMux, DdsDisplayMode, DdsStatus, NvCplBackend, NvCplSession, NvidiaDdsService,
};
use preysense_gpu::nvapi_thermal::{FakeNvapiThermalApi, NvapiThermalReader};
use preysense_gpu::nvml::{FakeNvmlApi, NvmlManager};
use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D0, POWER_DEVICE_D3};

const INTEL_SOURCE: &str = r"\\.\DISPLAY1";
const NVIDIA_SOURCE: &str = r"\\.\DISPLAY2";

/// Built-in eDP panel routed through `source`; DISPLAY1 is Intel and DISPLAY2 is NVIDIA.
#[derive(Debug)]
struct PanelOn(&'static str);

impl DisplayOsAdapter for PanelOn {
    fn read_panel_routes(&self, _include_inactive: bool) -> Vec<PanelRoute> {
        vec![PanelRoute {
            source: Some(self.0.into()),
            technology: 11,
            base_technology: 11,
            device_path: Some(r"\\?\DISPLAY#INT#1#{g}".into()),
            friendly_name: Some("Built-in".into()),
            source_adapter: 1,
            source_id: 0,
            target_adapter: 1,
            target_id: 10,
            target_available: true,
        }]
    }
    fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
        vec![
            DisplayDeviceInfo {
                device_name: INTEL_SOURCE.into(),
                device_string: "Intel(R) Graphics".into(),
                state_flags: 5,
                device_id: r"PCI\VEN_8086&DEV_7D67".into(),
                device_key: String::new(),
            },
            DisplayDeviceInfo {
                device_name: NVIDIA_SOURCE.into(),
                device_string: "NVIDIA GeForce RTX 5090 Laptop GPU".into(),
                state_flags: 1,
                device_id: r"PCI\VEN_10DE&DEV_2C58".into(),
                device_key: String::new(),
            },
        ]
    }
    fn enum_monitor_interfaces(&self, _adapter: &str) -> Vec<DisplayDeviceInfo> {
        Vec::new()
    }
    fn current_display_mode(&self, _device_name: &str) -> Option<DisplayMode> {
        None
    }
    fn enumerate_display_modes(&self, _device_name: &str) -> Vec<DisplayMode> {
        Vec::new()
    }
    fn change_display_frequency(
        &mut self,
        _device_name: &str,
        _mode: &DisplayMode,
        _hz: u32,
    ) -> Result<(), i32> {
        panic!("display return must not write display modes")
    }
    fn read_monitor_edid(&self, _device_path: &str) -> Option<Vec<u8>> {
        None
    }
    fn read_active_internal_monitor_instances(&self) -> Vec<String> {
        Vec::new()
    }
}

fn panel_on(source: &'static str) -> Option<DisplayManager<BoxDisplayOsAdapter>> {
    Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(PanelOn(
        source,
    )))))
}

#[derive(Debug, Default)]
struct DdsCalls {
    opens: usize,
    status: Option<DdsStatus>,
}

#[derive(Debug)]
struct CountingDds(Arc<Mutex<DdsCalls>>);
struct CountingDdsSession(Arc<Mutex<DdsCalls>>);

impl NvCplSession for CountingDdsSession {
    fn get_status(&mut self) -> Result<DdsStatus, i32> {
        self.0.lock().unwrap().status.ok_or(1)
    }
    fn has_blocking_apps(&mut self) -> bool {
        false
    }
    fn set_mode(&mut self, _mode: DdsDisplayMode) -> Result<(), (i32, u32)> {
        panic!("display return protection must not change DDS")
    }
    fn commit(&mut self) -> Result<(), i32> {
        panic!("display return protection must not commit DDS")
    }
    fn close(&mut self) {}
}

impl NvCplBackend for CountingDds {
    fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
        self.0.lock().unwrap().opens += 1;
        Ok(Box::new(CountingDdsSession(self.0.clone())))
    }
}

struct Fixture {
    clock: Arc<FakeClock>,
    power: Arc<FakePowerStateProvider>,
    nvml: Arc<Mutex<FakeNvmlApi>>,
    nvapi: Arc<Mutex<FakeNvapiThermalApi>>,
    dds: Arc<Mutex<DdsCalls>>,
    rt: HardwareRuntime,
}

fn fixture(panel_source: &'static str, ec_gpu_temp: Option<u8>) -> Fixture {
    let clock = Arc::new(FakeClock::new(1_000_000_000, 0));
    let power = Arc::new(FakePowerStateProvider::with_power_state(Some(
        POWER_DEVICE_D0,
    )));
    let nvml = Arc::new(Mutex::new(FakeNvmlApi {
        temp_c: 61,
        power_mw: 40_000,
        ..Default::default()
    }));
    let nvapi = Arc::new(Mutex::new(FakeNvapiThermalApi {
        hotspot_raw: Some(0x4000_0000 | (72 * 256)),
        ..Default::default()
    }));
    let dds = Arc::new(Mutex::new(DdsCalls::default()));

    let mut sub = RuntimeSubsystems::with_providers(
        clock.clone(),
        power.clone(),
        Arc::new(|| PowerSourceKind::Ac),
    );
    sub.nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(nvml.clone()))));
    sub.nvapi_thermal = Some(Arc::new(NvapiThermalReader::new(SharedNvapiThermalApi(
        nvapi.clone(),
    ))));
    sub.dds = Some(Arc::new(NvidiaDdsService::new(SharedNvCplBackend(
        Arc::new(CountingDds(dds.clone())),
    ))));
    sub.display_manager = panel_on(panel_source);
    if let Some(gtmp) = ec_gpu_temp {
        let mut ops = FakeDriverDeviceOps::new_running();
        ops.seed_physical_bytes(ERM4_PHN16S_71_BASE, b"Predator");
        ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x4E, 0x10); // VGAF: dGPU active
        ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x58, 52);
        ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x59, gtmp);
        ops.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x6D, 0x08);
        let driver = Arc::new(
            DriverBackend::new(DEFAULT_SERVICE_NAME, Arc::new(Mutex::new(ops)), None).unwrap(),
        );
        driver.initialize(false).unwrap();
        sub.driver = Some(driver);
    }

    let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock.clone());
    cfg.board_product = Some("FTYPE_ARX".into());
    cfg.bios_version = Some("V1.28".into());
    cfg.ec_version = Some("1.08".into());
    cfg.intel_cpu_family_model = Some((6, 0xC6));
    cfg.has_known_tcc_offset_width = true;
    cfg.epo_config_path = None;
    let rt = HardwareRuntimeFactory::open_with_subsystems(cfg, sub).0;
    Fixture {
        clock,
        power,
        nvml,
        nvapi,
        dds,
        rt,
    }
}

impl Fixture {
    fn demand(&mut self, demand: TelemetryDemand) {
        let _ = self.rt.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::UpdateTelemetryDemand(demand),
        });
    }

    fn poll(&mut self) -> TelemetrySnapshot {
        self.clock.advance_ms(1_000);
        self.rt
            .poll_telemetry_if_demanded()
            .expect("demanded snapshot")
    }

    fn nvidia_calls(&self) -> (usize, usize, usize) {
        let nvml = self.nvml.lock().unwrap();
        let nvapi = self.nvapi.lock().unwrap();
        (nvml.init_calls, nvml.query_calls, nvapi.init_calls)
    }
}

const DASHBOARD: TelemetryDemand = TelemetryDemand::MAIN_WINDOW;

#[test]
fn grace_publishes_no_nvidia_metrics_until_the_panel_returns() {
    let mut f = fixture(NVIDIA_SOURCE, None);
    let guard = f.rt.coordinator().backend().display_return_guard();
    f.demand(DASHBOARD.union(TelemetryDemand::METRICS_WINDOW));
    guard.begin().complete();

    let snap = f.poll();
    assert_eq!(snap.gpu.supply, GpuSensorSupply::Unknown);
    assert_eq!(snap.gpu.temp_celsius.value, None);
    assert_eq!(snap.gpu.power_watts.value, None);
    assert_eq!(f.nvidia_calls(), (0, 0, 0));
    assert!(guard.is_engaged());

    // Advanced Optimus moved the panel back to the iGPU: early release.
    f.rt.coordinator_mut()
        .backend_mut()
        .subsystems_mut()
        .display_manager = panel_on(INTEL_SOURCE);
    let snap = f.poll();
    assert!(!guard.is_engaged());
    assert_eq!(snap.gpu.supply, GpuSensorSupply::Available);
    assert_eq!(snap.gpu.temp_celsius.value, Some(61));
    assert_eq!(snap.gpu.power_watts.value, Some(40.0));
}

#[test]
fn software_fans_keep_only_the_native_temperature_during_grace() {
    let mut f = fixture(NVIDIA_SOURCE, None);
    let guard = f.rt.coordinator().backend().display_return_guard();
    f.demand(
        DASHBOARD
            .union(TelemetryDemand::METRICS_WINDOW)
            .union(TelemetryDemand::FAN_CONTROLLER),
    );
    guard.begin().complete();

    let snap = f.poll();
    assert_eq!(snap.gpu.supply, GpuSensorSupply::Available);
    assert_eq!(snap.gpu.temp_celsius.value, Some(61));
    assert_eq!(snap.gpu.power_watts.value, None);
    assert_eq!(snap.gpu.usage_percent.value, None);
    assert_eq!(snap.gpu.power_limit_watts.value, None);
    assert_eq!(f.nvidia_calls(), (1, 1, 0), "handle lookup, no power query");
    assert_eq!(f.nvapi.lock().unwrap().init_calls, 0);
    assert!(guard.is_engaged());
}

#[test]
fn fan_only_demand_skips_full_nvml_sampling() {
    let mut f = fixture(INTEL_SOURCE, None);
    f.demand(TelemetryDemand::FAN_CONTROLLER);
    let snap = f.poll();
    assert_eq!(snap.gpu.temp_celsius.value, Some(61));
    assert_eq!(snap.gpu.power_watts.value, None);
    assert_eq!(f.nvidia_calls(), (1, 1, 0));
}

#[test]
fn ec_gpu_temperature_is_skipped_and_fan_loop_uses_native_nvidia_temperature() {
    let mut f = fixture(NVIDIA_SOURCE, Some(47));
    let guard = f.rt.coordinator().backend().display_return_guard();
    f.demand(DASHBOARD.union(TelemetryDemand::FAN_CONTROLLER));
    let transition = guard.begin();

    let snap = f.poll();
    assert_eq!(snap.gpu.supply, GpuSensorSupply::Available);
    assert_eq!(snap.gpu.temp_celsius.value, Some(61));
    assert_eq!(snap.gpu.power_watts.value, None);
    assert_eq!(f.nvapi.lock().unwrap().init_calls, 0);
    drop(transition);
    assert!(guard.is_engaged());
}

#[test]
fn sleeping_adapter_and_safety_ceiling_end_the_grace_window() {
    let mut f = fixture(NVIDIA_SOURCE, None);
    let guard = f.rt.coordinator().backend().display_return_guard();
    f.demand(DASHBOARD);

    guard.begin().complete();
    f.power.set_power_state(Some(POWER_DEVICE_D3));
    let snap = f.poll();
    assert_eq!(snap.gpu.supply, GpuSensorSupply::ConfirmedAsleep);
    assert!(
        !f.rt
            .coordinator_mut()
            .backend_mut()
            .should_defer_background_nvidia_access()
    );
    assert!(!guard.is_engaged());

    f.power.set_power_state(Some(POWER_DEVICE_D0));
    guard.begin().complete();
    assert!(
        f.rt.coordinator_mut()
            .backend_mut()
            .should_defer_background_nvidia_access()
    );
    f.clock.advance_ms(15_000);
    assert!(
        !f.rt
            .coordinator_mut()
            .backend_mut()
            .should_defer_background_nvidia_access()
    );
    assert!(!guard.is_engaged());
}

#[test]
fn game_activation_context_releases_grace() {
    let mut f = fixture(NVIDIA_SOURCE, None);
    let guard = f.rt.coordinator().backend().display_return_guard();
    guard.begin().complete();
    assert!(
        f.rt.coordinator_mut()
            .backend_mut()
            .should_defer_background_nvidia_access()
    );
    guard.set_context(DisplayReturnContext {
        game_session_engaged: true,
        ..Default::default()
    });
    assert!(
        !f.rt
            .coordinator_mut()
            .backend_mut()
            .should_defer_background_nvidia_access()
    );
}

#[test]
fn release_closes_the_nvml_session() {
    let mut f = fixture(INTEL_SOURCE, None);
    f.demand(DASHBOARD.union(TelemetryDemand::METRICS_WINDOW));
    f.poll();
    assert_eq!(f.nvml.lock().unwrap().init_calls, 1);
    f.rt.coordinator_mut()
        .backend_mut()
        .release_nvidia_resources_for_display_return();
    assert_eq!(f.nvml.lock().unwrap().shutdown_calls, 1);
}

fn forced_dgpu() -> DisplayReturnRouting {
    DisplayReturnRouting {
        nvidia_gpu_only: true,
        ..Default::default()
    }
}

fn live_status(automatic: bool) -> DdsStatus {
    DdsStatus {
        is_supported: true,
        is_automatic: automatic,
        active_mux: DdsActiveMux::Dgpu,
        kmd_response: 0,
        sr_type: 0,
    }
}

#[test]
fn manual_mode_protection_reads_dds_only_for_awake_forced_dgpu() {
    let mut f = fixture(NVIDIA_SOURCE, None);
    let backend = f.rt.coordinator_mut().backend_mut();

    f.dds.lock().unwrap().status = Some(live_status(false));
    assert!(!backend.manual_mode_needs_display_return_protection(forced_dgpu()));
    assert_eq!(f.dds.lock().unwrap().opens, 1);

    // NVIDIA Control Panel changed to Auto without moving the panel (#159).
    f.dds.lock().unwrap().status = Some(live_status(true));
    assert!(backend.manual_mode_needs_display_return_protection(forced_dgpu()));
    assert_eq!(f.dds.lock().unwrap().opens, 2);

    // Automatic selection on the NVIDIA panel needs no NVIDIA probe (#154).
    let automatic = DisplayReturnRouting {
        dds_automatic: true,
        ..Default::default()
    };
    assert!(backend.manual_mode_needs_display_return_protection(automatic));
    assert_eq!(f.dds.lock().unwrap().opens, 2);

    f.power.set_power_state(Some(POWER_DEVICE_D3));
    assert!(backend.manual_mode_needs_display_return_protection(forced_dgpu()));
    assert_eq!(f.dds.lock().unwrap().opens, 2);
    assert_eq!(f.nvidia_calls(), (0, 0, 0));
}

#[test]
fn manual_mode_protection_skips_igpu_panel_and_excluded_routing() {
    let mut f = fixture(INTEL_SOURCE, None);
    let backend = f.rt.coordinator_mut().backend_mut();
    assert!(!backend.manual_mode_needs_display_return_protection(forced_dgpu()));
    for routing in [
        DisplayReturnRouting {
            bios_discrete_active: true,
            ..forced_dgpu()
        },
        DisplayReturnRouting {
            igpu_only_active: true,
            ..Default::default()
        },
        DisplayReturnRouting {
            dds_unsupported: true,
            ..Default::default()
        },
    ] {
        assert!(!backend.manual_mode_needs_display_return_protection(routing));
    }
    assert_eq!(f.dds.lock().unwrap().opens, 0);
}

#[test]
fn game_exit_protection_follows_the_live_panel_adapter() {
    let auto = DisplayReturnRouting {
        dds_automatic: true,
        ..Default::default()
    };
    let mut f = fixture(NVIDIA_SOURCE, None);
    let backend = f.rt.coordinator_mut().backend_mut();
    assert!(backend.game_exit_needs_display_return_protection(DisplayReturnRouting::default()));
    assert!(
        !backend.game_exit_needs_display_return_protection(DisplayReturnRouting {
            bios_discrete_active: true,
            ..auto
        })
    );

    // Automatic DDS may still hand the panel back after the restore.
    let mut f = fixture(INTEL_SOURCE, None);
    let backend = f.rt.coordinator_mut().backend_mut();
    assert!(backend.game_exit_needs_display_return_protection(auto));
    assert!(!backend.game_exit_needs_display_return_protection(DisplayReturnRouting::default()));
    assert_eq!(f.dds.lock().unwrap().opens, 0);
    assert_eq!(f.nvidia_calls(), (0, 0, 0));
}
