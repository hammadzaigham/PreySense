//! Deterministic C# reference cases. All registers and WMI handoffs are in memory.
use preysense_core::cpu::{self, AdapterPowerLimitService, PhysicalMemoryByteAccess};
use preysense_core::fans::{FanHardwareProfileRegistry, FanReferenceIdentity};
use preysense_driver::driver_abi::{
    CpuDriverBackend, DriverBackend, FakeDriverDeviceOps, IOCTL_MSR_WRITE, IOCTL_PHYS_WRITE,
};
use preysense_driver::eram::{AcerEramRegion, NoopAcpiTableProvider};
use std::sync::{Arc, Mutex};

const ERAM: u64 = 0xFE80_0500;
const ERM4: u64 = ERAM - 0x100;
const NEO: &str = "Predator PHN16S-71";

fn fake_driver(ops: FakeDriverDeviceOps) -> (DriverBackend, Arc<Mutex<FakeDriverDeviceOps>>) {
    let ops = Arc::new(Mutex::new(ops));
    let driver = DriverBackend::new("PreySenseDriver", ops.clone(), None).unwrap();
    driver.initialize(false).unwrap();
    (driver, ops)
}

fn assert_read_only(ops: &Mutex<FakeDriverDeviceOps>) {
    assert!(
        ops.lock()
            .unwrap()
            .recorded_ioctls
            .iter()
            .all(|io| !matches!(io.code, IOCTL_MSR_WRITE | IOCTL_PHYS_WRITE))
    );
}

// PantherLakeI51QualificationTests
mod panther_lake {
    use super::*;
    use preysense_driver::eram::{
        AcerErm4Table, EUBC_OFFSET_FROM_ERAM, EcDiagnosticsReader as Reader,
        EcPowerInletTelemetrySelection as Inlet, EramPowerReadingStatus::OutOfRange,
        PowerInletKind, try_decode_eram_power_watts, try_read_eram_u16_be,
    };
    use preysense_driver::msr::{CpuPowerLimitController as Limits, DriverFactoryCalibration};

    const MODEL: &str = "Predator PHN16S-I51";
    const MCHBAR: u64 = 0x2_FEDC_0000;
    const UNITS: u64 = (10 << 16) | 3;

    fn fixture() -> (DriverBackend, Arc<Mutex<FakeDriverDeviceOps>>) {
        let mut ops = FakeDriverDeviceOps::new_running();
        // Issue #104, FPACE_PTB BIOS V1.04 / EC 1.02. The same 256 bytes
        // were observed in Quiet, Balanced and Turbo.
        let mut image = [0xff; 256];
        image[..26].copy_from_slice(b"Predator Helios Neo 16S AI");
        image[32..51].copy_from_slice(b"Predator PHN16S-I51");
        image[0x91] = 2;
        let modes = [
            [25, 40, 28, 80, 0, 0, 25, 255],   // Quiet
            [35, 50, 28, 80, 15, 0, 35, 255],  // Balanced
            [35, 60, 28, 80, 15, 15, 35, 255], // Performance
            [35, 70, 28, 80, 15, 30, 35, 255], // Turbo
            [25, 55, 28, 80, 0, 0, 25, 255],   // Eco
        ];
        image[0xa0..0xc8].copy_from_slice(modes.as_flattened());
        image[254..].fill(0xbb);
        ops.seed_physical_bytes(ERM4, &image);
        ops.seed_physical_bytes(ERAM + 0x14, &[0x30, 2, 0x80, 2]);
        ops.seed_physical_bytes(ERAM + 0xa4, &[0x78, 7]);
        ops.seed_physical_bytes(ERAM + 0x4e, &[0x10]);
        ops.seed_physical_bytes(ERAM + 0x55, &[0]);
        ops.seed_physical_bytes(ERAM + 0x58, &[40, 36]);
        ops.seed_physical_bytes(ERAM + 0x5c, &[0, 0]);
        ops.seed_physical_bytes(ERAM + 0x6a, &[0, 0]);
        ops.seed_physical_bytes(ERAM + 0x6d, &[8]);
        let eubc = ERAM + EUBC_OFFSET_FROM_ERAM;
        ops.seed_physical_bytes(eubc + 0x16, &[0]);
        ops.seed_physical_bytes(eubc + 0x27, &[0]);
        ops.seed_physical_bytes(eubc + 0x40, &[0; 10]);
        ops.seed_physical_bytes(eubc + 0x4a, &[3]);
        ops.seed_physical_bytes(eubc + 0x4c, &[0, 3]);
        ops.enable_ite_super_io(0x1367, false);
        ops.port_4e_regs.extend([(0x20, 0xff), (0x21, 0xff)]);
        ops.pci_registers.extend([
            (0, 0xB002_8086),
            (0x48 << 32, 0xFEDC_8001),
            (0x4c << 32, 0x8000_0002),
        ]);
        ops.msr_registers.extend([
            (0x606, UNITS),
            (
                0x610,
                (70 * 8) | 0x8000 | (0x62 << 17) | (((80 * 8) | 0x8000) << 32),
            ),
            (0x65c, (310 * 8) | 0x8000 | (((310 * 8) | 0x8000) << 32)),
        ]);
        ops.physical_dwords.extend([
            (MCHBAR + 0x59a0, (50 * 8) | 0x8000 | (5 << 17)),
            (MCHBAR + 0x59a4, (80 * 8) | 0x8000),
        ]);
        fake_driver(ops)
    }

    #[test]
    fn erm4_snapshot_qualifies_all_five_modes_and_gpu_offsets() {
        let (driver, ops) = fixture();
        let mut erm4 = AcerErm4Table::new();
        erm4.set_base(ERM4);
        assert!(AcerErm4Table::has_predator_signature(&driver, ERM4));
        assert_eq!(
            AcerEramRegion::new()
                .try_resolve_verified(&driver, &NoopAcpiTableProvider, Some(MODEL))
                .unwrap()
                .base_address,
            ERAM
        );
        let result = DriverFactoryCalibration::capture(
            &driver,
            &driver,
            &NoopAcpiTableProvider,
            &mut erm4,
            Some(70),
            None,
            &|| panic!("no mode change expected"),
        )
        .unwrap();
        assert!(result.captured_gpu_profiles);
        assert_eq!(
            (result.static_cpu_pl1_watts, result.static_cpu_pl2_watts),
            (70, 80)
        );
        assert_eq!(result.modes.len(), 5);
        for (mode, pl1, gpu) in [
            ("Eco", 55, 70),
            ("Quiet", 40, 70),
            ("Balanced", 50, 85),
            ("Performance", 60, 100),
            ("Turbo", 70, 115),
        ] {
            let m = result.modes.iter().find(|m| m.mode_name == mode).unwrap();
            assert_eq!(
                (m.cpu_pl1_watts, m.cpu_pl2_watts, m.tau_seconds, m.gpu_watts),
                (pl1, 80, 28, Some(gpu)),
                "{mode}"
            );
        }
        assert_read_only(&ops);
    }

    #[test]
    fn b002_mchbar_and_package_rapl_track_quiet_and_turbo() {
        let (driver, ops) = fixture();
        assert_eq!(driver.try_read_mchbar(), Some(MCHBAR));
        for pl1 in [40, 70] {
            ops.lock()
                .unwrap()
                .physical_dwords
                .insert(MCHBAR + 0x59a0, (pl1 * 8) | 0x8000 | (5 << 17));
            let mmio = Limits::read_mmio_power_limits(&driver, MCHBAR);
            assert!(mmio.success && !mmio.mmio_locked);
            assert_eq!((mmio.pl1_watts, mmio.pl2_watts), (pl1 as i32, 80));
            assert_eq!(Limits::decode_tau(mmio.pl1_tau_raw, UNITS), 0.03125);
        }
        for (limit, pair) in [
            (Limits::read_msr_power_limits(&driver), (70, 80)),
            (Limits::read_msr_platform_power_limits(&driver), (310, 310)),
        ] {
            assert!(limit.success && !limit.msr_locked);
            assert_eq!((limit.pl1_watts, limit.pl2_watts), pair);
        }
        assert_read_only(&ops);
    }

    #[test]
    fn eram_power_and_hybrid_staging_remain_out_of_range() {
        let (driver, ops) = fixture();
        for (offset, raw) in [(0x14, 0x3002), (0x16, 0x8002), (0xa4, 0x7807)] {
            let word = try_read_eram_u16_be(&driver, ERAM + offset);
            assert_eq!(word, Some(raw));
            assert_eq!(try_decode_eram_power_watts(word), (OutOfRange, None));
        }
        assert_read_only(&ops);
    }

    #[test]
    fn non_ite_super_io_keeps_ec2i_gated() {
        let (driver, ops) = fixture();
        assert!(driver.try_read_ite_ec_chip_id().is_none());
        let detail = driver
            .try_read_ite_ec_xram_bytes(0x0800, &mut [0; 132])
            .unwrap_err();
        assert!(detail.contains("No supported ITE EC2I Super I/O chip detected"));
        assert_read_only(&ops);
    }

    #[test]
    fn verified_eram_thermal_and_eubc_barrel_decode_without_ec2i() {
        let (driver, ops) = fixture();
        let mut resolver = AcerEramRegion::new();
        let thermal = Reader::try_read_thermal_telemetry_eram(
            &driver,
            &NoopAcpiTableProvider,
            &mut resolver,
            Some(MODEL),
        )
        .unwrap();
        assert!(thermal.dgpu_active);
        assert_eq!(
            (thermal.cpu_temp_c, thermal.gpu_temp_c),
            (Some(40), Some(36))
        );
        assert_eq!(
            (thermal.cpu_rpm, thermal.gpu_rpm, thermal.fan_stage),
            (Some(0), Some(0), Some(0))
        );
        let inlet = Reader::try_read_power_inlet_telemetry(
            &driver,
            &NoopAcpiTableProvider,
            &mut resolver,
            Some(MODEL),
        )
        .unwrap();
        assert!(inlet.supported);
        assert_eq!(inlet.inlet, PowerInletKind::Barrel);
        assert_eq!(
            Inlet::format_inlet_label(inlet.inlet, &inlet.contract),
            "Barrel adapter"
        );
        assert_read_only(&ops);
    }

    #[test]
    fn snapshot_and_combined_b002_transaction_respect_static_floor_and_gated_fields() {
        let (driver, ops) = fixture();
        assert_eq!(driver.try_read_mchbar(), Some(MCHBAR));
        let s = Reader::read_snapshot(
            &driver,
            &NoopAcpiTableProvider,
            &mut AcerEramRegion::new(),
            Some(MODEL),
        );
        assert!(s.ec_chip_id.is_none());
        assert_eq!(
            s.access_mechanism.as_deref(),
            Some("ERAM MMIO (0xFE800500)")
        );
        assert_eq!((s.raw_actp_code, s.adapter_wattage_watts), (Some(8), None));
        assert_eq!(
            (s.ec_requested_pl1_raw, s.ec_requested_pl2_raw),
            (Some(0x3002), Some(0x8002))
        );
        assert_eq!(
            (s.ec_requested_pl1_status, s.ec_requested_pl2_status),
            (OutOfRange, OutOfRange)
        );
        assert_eq!(
            (s.ec_requested_pl1_watts, s.ec_requested_pl2_watts),
            (None, None)
        );
        assert_eq!(s.hybrid_peci_limit_05a4_raw, Some(0x7807));
        assert_eq!(s.power_inlet.unwrap().inlet, PowerInletKind::Barrel);
        let id = FanReferenceIdentity::new(MODEL, Some("V1.04"), Some("1.02"), Some("FPACE_PTB"));
        assert!(FanHardwareProfileRegistry::try_resolve(Some(&id)).is_none());
        let service = AdapterPowerLimitService::for_identity(MODEL, Some(&id));
        assert!(service.profile().is_none());
        let mut memory = Registers::default();
        assert!(
            !service
                .apply_preset(&mut memory, Some(barrel()), 330, true)
                .success
        );
        assert!(memory.writes.is_empty());
        assert_read_only(&ops);
        for (pl1, pl2, raise) in [(40, 80, false), (90, 100, true)] {
            let result = Limits::execute_combined_transaction(
                &driver,
                MCHBAR,
                pl1,
                pl2,
                true,
                28.0,
                Some(70),
                Some(80),
                false,
            );
            assert!(result.success && result.mmio_updated, "{result:?}");
            assert_eq!(result.msr_updated, raise);
            let mmio = Limits::read_mmio_power_limits(&driver, MCHBAR);
            let msr = Limits::read_msr_power_limits(&driver);
            assert!(mmio.success && msr.success);
            assert_eq!((mmio.pl1_watts, mmio.pl2_watts), (pl1, pl2));
            assert_eq!((msr.pl1_watts, msr.pl2_watts), (pl1.max(70), pl2));
        }
    }
}

#[derive(Default)]
struct Registers {
    bytes: std::collections::HashMap<u64, u8>,
    ownership: Arc<Mutex<(u8, u8)>>,
    reads: std::cell::RefCell<Vec<u64>>,
    writes: Vec<(u64, u8)>,
    fail_gpu_read: bool,
    drop_gpu_write: bool,
}

impl preysense_core::diagnostics::PhysicalMemoryByteAccess for Registers {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        self.reads.borrow_mut().push(address);
        match address {
            0xfe80_0564 => Some(self.ownership.lock().unwrap().0),
            0xfe80_0af0 => Some(self.ownership.lock().unwrap().1),
            0xfe80_054a if self.fail_gpu_read => None,
            _ => self.bytes.get(&address).copied(),
        }
    }
}

impl PhysicalMemoryByteAccess for Registers {
    fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
        self.writes.push((address, value));
        if !(self.drop_gpu_write && address == 0xfe80_054a) {
            self.bytes.insert(address, value);
        }
        true
    }
    fn read_ite_chip_id(&self) -> Option<u16> {
        Some(0x5570)
    }
    fn read_ite_xram_byte(&self, addr: u16) -> Option<u8> {
        // Charger staging observed on PHN16S-71 for 180 W and 230 W.
        let current: u16 = match self.bytes.get(&cpu::ACTP_PHYSICAL_ADDRESS)? {
            7 => 4480,
            8 => 5632,
            _ => return None,
        };
        match addr {
            0x05de => Some(current as u8),
            0x05df => Some((current >> 8) as u8),
            _ => None,
        }
    }
}

fn barrel() -> cpu::EcPowerInletTelemetry {
    cpu::EcPowerInletTelemetry {
        supported: true,
        inlet: cpu::PowerInletKind::Barrel,
        source_mirror_matches: true,
        negotiated_watts: None,
    }
}

// AdapterPowerLimitHardwareTests: register readback only, no electrical claims.
#[test]
fn adapter_power_limit_read_apply_restore_and_abort() {
    let service = AdapterPowerLimitService::for_product(NEO);
    let mut memory = Registers::default();
    memory.bytes.insert(0xfe80_056d, 8);
    let initial = service.read_preset(&memory);
    assert!(initial.success);
    assert_eq!((initial.watts, initial.raw_code), (Some(230), Some(8)));
    assert!(cpu::evaluate_barrel_preset_applicability(service.profile(), Some(barrel())).can_apply);
    for (target, confirmed) in [(180, true), (230, true), (230, false)] {
        let applied = service.apply_preset(&mut memory, Some(barrel()), target, confirmed);
        assert!(applied.success, "{}", applied.status);
        assert_eq!(applied.readback_watts, Some(target));
    }
    let restored = service.read_preset(&memory);
    assert!(restored.success);
    assert_eq!(
        (restored.watts, restored.raw_code),
        (initial.watts, initial.raw_code)
    );
    memory.bytes.insert(0xfe80_056d, 0xff);
    assert!(
        !service
            .apply_preset(&mut memory, Some(barrel()), 180, true)
            .success
    );
    assert_eq!(memory.writes, [(0xfe80_056d, 7), (0xfe80_056d, 8)]);
}

// AllDeviceModeLightingTests. Persistence only. MainViewModel reapplication
// and Fn-key handling require the application layer.
#[test]
fn shared_mode_palette_and_brightness_survive_without_overwriting_device_profiles() {
    use preysense_config::schema::parse_config_str;
    let json = r##"{
        "SchemaVersion":5,
        "Lighting":{
            "Keyboard":{"EffectTag":"MODE","Brightness":90},
            "Devices":{
                "Keyboard":{"Mode":-2,"Brightness":22},
                "static-test":{"Mode":0,"Brightness":22,"ColorHex":"#111111"},
                "Hotkey":{"Mode":2,"SyncWithKeyboard":true,"Brightness":80}
            }
        }
    }"##;
    let mut config = parse_config_str(json).unwrap();
    config.lighting.mode_brightness = 25;
    config
        .lighting
        .power_mode_colors
        .insert("05".into(), "#123456".into());
    let reloaded = parse_config_str(&config.to_pretty_json().unwrap()).unwrap();
    let saved = reloaded.lighting;
    assert_eq!(saved.mode_brightness, 25);
    assert_eq!(saved.power_mode_colors["05"], "#123456");
    assert_eq!(saved.keyboard.brightness, 90);
    assert_eq!(saved.devices["Keyboard"].brightness, 22);
    assert_eq!(saved.devices["static-test"].brightness, 22);
    assert_eq!(saved.devices["static-test"].color_hex, "#111111");
    assert_eq!(saved.devices["Hotkey"].mode, 2);
    assert!(saved.devices["Hotkey"].sync_with_keyboard);
}

#[test]
fn missing_lighting_properties_default_to_mode_and_explicit_choices_survive() {
    use preysense_config::schema::{DeviceLightingConfig, LightingSection};
    let defaults: LightingSection = serde_json::from_str("{}").unwrap();
    assert_eq!(defaults.keyboard.effect_tag, "MODE");
    assert_eq!(defaults.keyboard.preset_theme, "Mode");
    assert_eq!(defaults.cover.mode, 4);
    assert_eq!(defaults.mode_brightness, 100);
    assert_eq!(
        serde_json::from_str::<DeviceLightingConfig>("{}")
            .unwrap()
            .mode,
        -2
    );
    let explicit: LightingSection = serde_json::from_str(
        r#"{"Keyboard":{"EffectTag":"HW:0"},"Cover":{"Mode":2},"Devices":{"bar":{"Mode":-1}}}"#,
    )
    .unwrap();
    assert_eq!(explicit.keyboard.effect_tag, "HW:0");
    assert_eq!(explicit.cover.mode, 2);
    assert_eq!(explicit.devices["bar"].mode, -1);
}

// FanHotPathLatencyTests and the offline portions of LiveFanHardwareValidationTests.
mod fans {
    use super::*;
    use preysense_contracts::traits::HardwareBackendError;
    use preysense_contracts::{FakeClock, HardwareBackend, PowerSourceKind, TelemetryDemand};
    use preysense_core::fans::{
        DirectEcBoostWmiAdapter, DirectEcFanBoostController as Boost, FactoryFanReference,
        FanCurveFollower, FanCurveProfile, NativeEcFanTableController as Native,
        SoftwareCoolingPoint, SoftwareGpuThermalPolicy,
    };
    use preysense_core::hardware_runtime::{
        HardwareRuntimeConfig, ProductionHardwareBackend, RuntimeSubsystems,
    };
    use preysense_driver::driver_abi::IOCTL_PHYS_READ;
    use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D3};

    #[derive(Default)]
    struct Handoff {
        ownership: Arc<Mutex<(u8, u8)>>,
        stuck: bool,
        enters: usize,
        invalidations: usize,
        notes: usize,
        last: Option<(u8, u8)>,
    }

    impl DirectEcBoostWmiAdapter for Handoff {
        fn system_identity(&self) -> FanReferenceIdentity {
            FanReferenceIdentity::new(NEO, Some("V1.28"), Some("1.08"), None)
        }
        fn ensure_custom_fan_behavior(&mut self) -> bool {
            self.enters += 1;
            if !self.stuck {
                *self.ownership.lock().unwrap() = (0x71, 0xf);
            }
            true
        }
        fn last_custom_speeds(&self) -> Option<(u8, u8)> {
            self.last
        }
        fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
            self.notes += 1;
            self.last = Some((cpu, gpu));
        }
        fn invalidate_fan_targets(&mut self) {
            self.invalidations += 1;
            self.last = None;
        }
    }
    fn auto_handoff() -> (Registers, Handoff) {
        let memory = Registers::default();
        *memory.ownership.lock().unwrap() = (0x41, 5);
        let adapter = Handoff {
            ownership: memory.ownership.clone(),
            ..Default::default()
        };
        (memory, adapter)
    }

    #[test]
    fn direct_eram_ownership_suppresses_unchanged_channel_writes() {
        let (mut mem, mut wmi) = auto_handoff();
        let controller = Boost::new(ERAM, true);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 30, 10));
        assert_eq!(
            mem.writes,
            [
                (0xfe80_0af1, 30),
                (0xfe80_0af2, 10),
                (0xfe80_0af1, 30),
                (0xfe80_0af2, 10),
                (0xfe80_0549, 30),
                (0xfe80_054a, 10)
            ]
        );
        assert_eq!((wmi.enters, wmi.notes), (1, 1));
        mem.writes.clear();
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 45, 10));
        assert_eq!(mem.writes, [(0xfe80_0af1, 45), (0xfe80_0549, 45)]);
        assert_eq!((wmi.enters, wmi.notes), (1, 2));
        mem.writes.clear();
        mem.reads.get_mut().clear();
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 45, 10));
        assert_eq!(mem.reads.into_inner(), [0xfe80_0564, 0xfe80_0af0]);
        assert!(mem.writes.is_empty());
        assert_eq!((wmi.enters, wmi.notes), (1, 2));
    }

    #[test]
    fn zbj_failed_or_stale_applied_efn_readback_invalidates_without_success() {
        for fail_read in [false, true] {
            let (mut mem, mut wmi) = auto_handoff();
            mem.bytes.insert(0xfe80_054a, 10);
            mem.fail_gpu_read = fail_read;
            mem.drop_gpu_write = !fail_read;
            assert!(!Boost::new(ERAM, false).set_fan_speeds(&mut mem, &mut wmi, 35, 20));
            assert_eq!(mem.writes.last(), Some(&(0xfe80_054a, 20)));
            assert!(mem.reads.borrow().contains(&0xfe80_054a));
            assert_eq!((wmi.invalidations, wmi.notes, wmi.last), (1, 0, None));
        }
    }

    #[test]
    fn external_auto_and_max_takeovers_require_custom_reentry() {
        let (mut mem, mut wmi) = auto_handoff();
        let controller = Boost::new(ERAM, true);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 40, 30));
        mem.writes.clear();
        *mem.ownership.lock().unwrap() = (0x41, 5);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 40, 30));
        assert_eq!((wmi.enters, wmi.invalidations, wmi.notes), (2, 1, 2));
        assert_eq!(mem.writes, [(0xfe80_0af1, 40), (0xfe80_0af2, 30)]);
        *mem.ownership.lock().unwrap() = (0x71, 0x0a);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 40, 30));
        assert_eq!((wmi.enters, wmi.invalidations, wmi.notes), (3, 2, 3));
        let (mut mem, mut stuck) = auto_handoff();
        stuck.stuck = true;
        assert!(!controller.set_fan_speeds(&mut mem, &mut stuck, 55, 45));
        assert_eq!(stuck.notes, 0);
        assert!(!mem.bytes.contains_key(&0xfe80_0549));
        assert!(!mem.bytes.contains_key(&0xfe80_054a));
    }

    fn backend(model: &str, driver: Option<DriverBackend>) -> ProductionHardwareBackend {
        let clock = Arc::new(FakeClock::new(0, 0));
        let mut config = HardwareRuntimeConfig::new(model, clock.clone());
        if model == NEO {
            config.bios_version = Some("V1.28".into());
            config.ec_version = Some("1.08".into());
            config.board_product = Some("FTYPE_ARX".into());
        }
        let mut sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.driver = driver.map(Arc::new);
        sub.direct_ec_fan_boost = Some(Boost::new(ERAM, true));
        sub.direct_ec_wmi_adapter = Some(Box::new(Handoff::default()));
        ProductionHardwareBackend::new(config, sub)
    }

    #[test]
    fn factory_boost_driver_loss_never_falls_back_to_wmi_speed() {
        for model in [
            "Predator PH16-72",
            "Predator PHN16-72",
            "Predator PT314-51s",
        ] {
            let mut runtime = backend(model, None);
            assert!(
                matches!(runtime.set_fan_boost(30,70),
                    Err(HardwareBackendError::TemporarilyUnavailable(reason)) if reason.contains("Driver backend")
                ),
                "{model}"
            );
        }
    }

    fn physical_reads(ops: &Mutex<FakeDriverDeviceOps>) -> Vec<u64> {
        ops.lock()
            .unwrap()
            .recorded_ioctls
            .iter()
            .filter(|io| io.code == IOCTL_PHYS_READ)
            .map(|io| u64::from_le_bytes(io.in_data[..8].try_into().unwrap()))
            .collect()
    }

    #[test]
    fn unverified_eram_signature_rejects_boost_without_ownership_or_target_access() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.seed_physical_bytes(ERAM + 0x6d, &[8]);
        fake.seed_physical_bytes(ERAM + 0x5f0, &[0xf]);
        fake.ec_xram.insert(0x564, 0x71);
        let (driver, ops) = fake_driver(fake);
        assert!(
            AcerEramRegion::new()
                .try_resolve_verified(&driver, &NoopAcpiTableProvider, Some(NEO))
                .is_none()
        );
        ops.lock().unwrap().recorded_ioctls.clear();
        let mut runtime = backend(NEO, Some(driver));
        assert!(matches!(runtime.set_fan_boost(50,40),
            Err(HardwareBackendError::TemporarilyUnavailable(reason)) if reason.contains("Verified ERAM")
        ));
        let reads = physical_reads(&ops);
        assert!(reads.contains(&ERM4));
        assert!(!reads.iter().any(|a| matches!(
            a,
            0xfe80_0564 | 0xfe80_0549 | 0xfe80_054a | 0xfe80_0af0..=0xfe80_0af2
        )));
        assert_read_only(&ops);
    }

    #[test]
    fn steady_state_fan_capability_and_telemetry_do_not_reprobe_signature() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.seed_physical_bytes(ERM4, b"Predator");
        fake.seed_physical_bytes(ERAM + 0x6d, &[8]);
        fake.seed_physical_bytes(ERAM + 0x4e, &[0x30]);
        fake.seed_physical_bytes(ERAM + 0x58, &[60, 55]);
        fake.seed_physical_bytes(ERAM + 0x55, &[2]);
        fake.seed_physical_bytes(ERAM + 0x5c, &2100u16.to_be_bytes());
        fake.seed_physical_bytes(ERAM + 0x6a, &2000u16.to_be_bytes());
        let (driver, ops) = fake_driver(fake);
        let mut runtime = backend(NEO, Some(driver));
        ops.lock().unwrap().recorded_ioctls.clear();
        for _ in 0..50 {
            assert!(runtime.fan_profile().is_some());
        }
        assert!(ops.lock().unwrap().recorded_ioctls.is_empty());
        for tick in 0..2 {
            ops.lock().unwrap().recorded_ioctls.clear();
            let sample = runtime.sample_telemetry(TelemetryDemand::MAIN_WINDOW, tick);
            assert_eq!(sample.cpu.temp_celsius.value, Some(60));
            assert_eq!(sample.fans.cpu_rpm.value, Some(2100));
            assert_eq!(sample.fans.gpu_rpm.value, Some(2000));
            assert_eq!(sample.fans.native_stage.value, Some(2));
            let reads = physical_reads(&ops);
            assert_eq!(reads.contains(&ERM4), tick == 0);
            assert!(reads.contains(&(ERAM + 0x58)));
            assert_read_only(&ops);
        }
    }

    #[test]
    fn seeded_discovery_cache_verifies_signature_and_falls_back_when_stale() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.seed_physical_bytes(ERM4, b"Predator");
        fake.seed_physical_bytes(ERAM + 0x58, &[52]);
        fake.seed_physical_bytes(ERAM + 0x5c, &1800u16.to_be_bytes());
        fake.seed_physical_bytes(ERAM + 0x6a, &1700u16.to_be_bytes());
        let (driver, ops) = fake_driver(fake);
        let mut runtime = backend(NEO, Some(driver));
        runtime.seed_discovery_cache(Some(ERAM), None, Some(0));
        ops.lock().unwrap().recorded_ioctls.clear();
        let sample = runtime.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 1);
        assert_eq!(sample.cpu.temp_celsius.value, Some(52));
        assert_eq!(runtime.discovery_cache_snapshot().0, Some(ERAM));
        assert!(physical_reads(&ops).contains(&ERM4));
        assert_read_only(&ops);

        // Stale seeded base must fall back to verified discovery instead of failing permanently.
        let mut fake2 = FakeDriverDeviceOps::new_running();
        fake2.seed_physical_bytes(ERM4, b"Predator");
        fake2.seed_physical_bytes(ERAM + 0x58, &[53]);
        fake2.seed_physical_bytes(ERAM + 0x5c, &1900u16.to_be_bytes());
        fake2.seed_physical_bytes(ERAM + 0x6a, &1800u16.to_be_bytes());
        let (driver2, _ops2) = fake_driver(fake2);
        let mut runtime2 = backend(NEO, Some(driver2));
        runtime2.seed_discovery_cache(Some(ERAM + 0x1000), None, None);
        let sample2 = runtime2.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 2);
        assert_eq!(sample2.cpu.temp_celsius.value, Some(53));
        assert_eq!(runtime2.discovery_cache_snapshot().0, Some(ERAM));
    }

    #[test]
    fn zero_stage_11_round_trip_orders_targets_before_lowering_and_after_raising() {
        let factory = FactoryFanReference::get_table(1, 0).unwrap();
        let original = Native::encode_factory_table(&factory);
        let mut stages = FanCurveProfile::default_native_stages(&factory);
        for stage in &mut stages {
            stage.cpu_target_rpm = 0;
        }
        let zero = Native::try_encode_native_stages(&stages, &factory, Some(0), None).unwrap();
        let mut live = original.clone();
        for (desired, lowering) in [(&zero, true), (&original, false)] {
            let plan = Native::build_ordered_write_plan(&live, desired).unwrap();
            let is_ceiling = |addr| matches!(addr, 0x87f | 0x880);
            // The Rust planner skips unchanged bytes. Check the entire order,
            // without requiring C#'s bulk write of the unchanged stage 0 header.
            let boundary = plan.partition_point(|&(addr, _)| is_ceiling(addr) != lowering);
            assert!(boundary > 0 && boundary < plan.len());
            assert!(
                plan[..boundary]
                    .iter()
                    .all(|&(a, _)| is_ceiling(a) != lowering)
            );
            assert!(
                plan[boundary..]
                    .iter()
                    .all(|&(a, _)| is_ceiling(a) == lowering)
            );
            for (addr, value) in plan {
                live[usize::from(addr - 0x800)] = value;
            }
            assert_eq!(&live, desired);
        }
    }

    // Also covers Phn16s71HardwareValidationTests' 4500 RPM raw terminal update.
    #[test]
    fn stage_11_ceiling_sweep_preserves_structure_and_restores_exact_factory_bytes() {
        let factory = FactoryFanReference::get_table(1, 0).unwrap();
        let original = Native::encode_factory_table(&factory);
        let mut live = original.clone();
        for (cpu, gpu) in [
            (3000, 3000),
            (2000, 2000),
            (0, 0),
            (0, 2500),
            (2500, 0),
            (1000, 1000),
            (1500, 1500),
            (4500, 4500),
        ] {
            let mut stages = FanCurveProfile::default_native_stages(&factory);
            for stage in &mut stages {
                stage.cpu_target_rpm = stage.cpu_target_rpm.min(cpu);
                stage.gpu_target_rpm = stage.gpu_target_rpm.min(gpu);
            }
            let table =
                Native::try_encode_native_stages(&stages, &factory, Some(cpu), Some(gpu)).unwrap();
            for (addr, value) in Native::build_ordered_write_plan(&live, &table).unwrap() {
                live[usize::from(addr - 0x800)] = value;
            }
            assert_eq!(live, table);
            assert_eq!(&live[127..129], &(cpu as u16).to_be_bytes());
            assert_eq!(&live[129..131], &(gpu as u16).to_be_bytes());
            assert!(Native::matches_terminal_structure(&live, &original));
        }
        for (addr, value) in Native::build_ordered_write_plan(&live, &original).unwrap() {
            live[usize::from(addr - 0x800)] = value;
        }
        assert_eq!(live, original);
    }

    #[test]
    fn hybrid_maintains_nonzero_first_point_recovers_takeover_and_accepts_zero() {
        let factory = FactoryFanReference::get_table(1, 0).unwrap();
        let hybrid = Native::build_absolute_hybrid_baseline(&factory);
        assert_eq!(
            &hybrid[121..],
            &Native::encode_factory_table(&factory)[121..]
        );
        let profile = FanCurveProfile {
            software_cooling_points: [(70, 2400, 2200), (85, 4500, 4200)]
                .map(|(temp, cpu, gpu)| SoftwareCoolingPoint {
                    cpu_temp_c: temp,
                    gpu_temp_c: temp,
                    cpu_target_rpm: Some(cpu),
                    gpu_target_rpm: Some(gpu),
                    ..Default::default()
                })
                .into(),
            ..FanCurveProfile::generic_default()
        };
        let policy = SoftwareGpuThermalPolicy::UseMeasuredTemperature;
        let (cpu, gpu, _) = FanCurveFollower::new().evaluate_absolute_rpm_profile(
            60,
            60,
            &profile,
            0,
            factory.max_cpu_rpm(),
            0,
            factory.max_gpu_rpm(),
            policy,
        );
        assert_eq!((cpu, gpu), (2400, 2200));
        let (cpu, gpu, _) = FanCurveFollower::new().evaluate_profile(
            60,
            60,
            &profile,
            Some(&factory),
            true,
            policy,
        );
        assert!(cpu > 0 && gpu > 0);
        let (mut mem, mut wmi) = auto_handoff();
        let controller = Boost::new(ERAM, true);
        for _ in 0..2 {
            assert!(controller.set_fan_speeds(&mut mem, &mut wmi, cpu as u8, gpu as u8));
        }
        assert_eq!(wmi.notes, 1);
        *mem.ownership.lock().unwrap() = (0x41, 5);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, cpu as u8, gpu as u8));
        assert_eq!(wmi.notes, 2);
        assert!(controller.set_fan_speeds(&mut mem, &mut wmi, 0, 0));
        assert_eq!(wmi.last, Some((0, 0)));
    }
}

// LightingEditorUiTests: the core test target has serde_json for export/import.
#[test]
fn lighting_library_round_trips_favorites_swatches_and_pulse_without_overwriting() {
    use preysense_config::lighting_doc::LightingDocumentStore;
    use preysense_contracts::lighting::LightingRgb;
    use preysense_lighting::effects::AnimationStarters;
    use preysense_lighting::{
        LightingLibrary, animation_to_doc, import_animation_json_to_store, save_animation_to_store,
    };

    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.artifacts/dev");
    std::fs::create_dir_all(&directory).unwrap();
    let store = LightingDocumentStore::open(
        directory.join(format!("lighting-reference-{}.json", std::process::id())),
    );
    assert!(!store.exists());
    let mut library = LightingLibrary::default();
    library.favorites.toggle("rainbow");
    library.swatches.add("0A141E");
    library.swatches.add("28323C");
    library.save_to_store(&store).unwrap();
    let mut loaded = LightingLibrary::load_from_store(&store).unwrap();
    assert!(loaded.favorites.contains("rainbow"));
    assert_eq!(loaded.swatches.items(), ["0A141E", "28323C"]);
    loaded.favorites.toggle("rainbow");
    loaded.save_to_store(&store).unwrap();
    assert!(AnimationStarters::NAMES.contains(&"Rainbow Drift"));
    let pulse = AnimationStarters::create("Pulse", LightingRgb::PREDATOR_TEAL).unwrap();
    assert_eq!(pulse.frames.len(), 2);
    save_animation_to_store(&store, &pulse).unwrap();
    let exported = serde_json::to_string(&animation_to_doc(&pulse)).unwrap();
    let imported = import_animation_json_to_store(&store, &exported, "pulse-export").unwrap();
    let final_library = LightingLibrary::load_from_store(&store).unwrap();
    std::fs::remove_file(store.path()).unwrap();
    assert_eq!(imported.name, "Pulse 2");
    assert_eq!(imported.frames, pulse.frames);
    assert!(!final_library.favorites.contains("rainbow"));
    assert_eq!(final_library.animations, [pulse, imported]);
}

#[test]
fn individual_zone_brightness_scales_rgb_and_preserves_saved_base_hue() {
    use preysense_config::schema::KeyboardLightingConfig;
    use preysense_lighting::effects::{rgb_format_hex, rgb_parse_hex, rgb_scale};
    let mut keyboard = KeyboardLightingConfig {
        effect_tag: "HW:0".into(),
        sync_zones: false,
        selected_zone: 2,
        zone_brightness: Some(vec![100; 4]),
        zone_base_colors: Some(
            ["#00AEC7", "#FF0000", "#00FF00", "#0000FF"]
                .map(String::from)
                .into(),
        ),
        ..Default::default()
    };
    let base = rgb_parse_hex(&keyboard.zone_base_colors.as_ref().unwrap()[1]).unwrap();
    for (brightness, expected) in [(50, "#800000"), (0, "#000000"), (80, "#CC0000")] {
        keyboard.zone_brightness.as_mut().unwrap()[1] = brightness;
        keyboard.zone2_color_hex = format!(
            "#{}",
            rgb_format_hex(rgb_scale(base, f64::from(brightness) / 100.0))
        );
        assert_eq!(keyboard.zone2_color_hex, expected);
    }
    let json = serde_json::to_string(&keyboard).unwrap();
    let reloaded: KeyboardLightingConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(reloaded.zone1_color_hex, "#00AEC7");
    assert_eq!(reloaded.zone2_color_hex, "#CC0000");
    assert_eq!(reloaded.zone_brightness.unwrap(), [100, 80, 100, 100]);
    assert_eq!(reloaded.zone_base_colors.unwrap()[1], "#FF0000");
}

// Read-only portions of the PECI and USB-C PD live capture tests, using
// synthetic values to distinguish the two ports and the big-endian words.
mod capture {
    use super::*;
    use preysense_driver::{
        eram::{EcDiagnosticsReader, PowerInletKind},
        msr::CpuPowerLimitController,
        peci,
    };

    fn neo_fixture() -> FakeDriverDeviceOps {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.seed_physical_bytes(ERM4, b"Predator");
        fake.seed_physical_bytes(ERAM + 0x6d, &[8]);
        fake.enable_ite_super_io(0x5570, false);
        fake
    }

    #[test]
    fn peci_mailbox_staging_and_host_65c_are_read_only() {
        let mut fake = neo_fixture();
        fake.ec_xram
            .extend([(0x754, 0xa5), (0x757, 1), (0x75b, 0xa0), (0x763, 0xa0)]);
        for (addr, word) in [(0x8c2, 0x123u16), (0x8c4, 0x234), (0x8c6, 0x345)] {
            let [hi, lo] = word.to_be_bytes();
            fake.ec_xram.extend([(addr, hi), (addr + 1, lo)]);
        }
        fake.msr_registers
            .extend([(0x606, (10 << 16) | 3), (0x65c, 0x0000_89b0_0000_89b0)]);
        let baseline = fake.ec_xram.clone();
        let (driver, ops) = fake_driver(fake);
        let read = |addr| driver.try_read_ite_ec_xram_byte(addr).unwrap();
        assert!(peci::is_long_wr_pkg_config_command(read(
            peci::STAGING_COMMAND
        )));
        assert!(peci::explain_long_path_staging_byte(read(peci::STAGING_INDEX_CANDIDATE)).0);
        assert!(peci::explain_short_path_mailbox_byte(read(peci::MAILBOX_CLIENT_OR_INDEX)).0);
        let s = EcDiagnosticsReader::read_snapshot(
            &driver,
            &NoopAcpiTableProvider,
            &mut AcerEramRegion::new(),
            Some(NEO),
        );
        assert_eq!(
            [
                s.platform_peci_limit_08c2_raw,
                s.platform_peci_limit_08c4_raw,
                s.platform_peci_limit_08c6_raw
            ],
            [Some(0x123), Some(0x234), Some(0x345)]
        );
        let host = CpuPowerLimitController::read_msr_platform_power_limits(&driver);
        assert!(host.success);
        assert_eq!((host.pl1_watts, host.pl2_watts), (310, 310));
        assert_eq!(ops.lock().unwrap().ec_xram, baseline);
        assert_read_only(&ops);
    }

    #[test]
    fn usb_c_pd_eubc_arbitration_uses_the_active_port_and_matching_mirror() {
        let mut fake = neo_fixture();
        let eubc = 0xfe80_0b00;
        fake.seed_physical_bytes(eubc + 0x16, &[1]);
        fake.seed_physical_bytes(eubc + 0x27, &[1]);
        // Port 0 = 20 V, 5 A. Port 1 = 15 V, 3 A.
        fake.seed_physical_bytes(eubc + 0x40, &[1, 244, 1, 44, 1, 144, 1, 44, 100, 45]);
        fake.seed_physical_bytes(eubc + 0x4c, &[0]);
        let (driver, ops) = fake_driver(fake);
        let mut region = AcerEramRegion::new();
        for (source, mirror, kind, port, watts) in [
            (0, 0, PowerInletKind::Battery, None, None),
            (1, 1, PowerInletKind::UsbCPd, Some(0), Some(100)),
            (2, 2, PowerInletKind::UsbCPd, Some(1), Some(45)),
            (3, 3, PowerInletKind::Barrel, None, None),
            (1, 2, PowerInletKind::Unknown, None, None),
        ] {
            ops.lock()
                .unwrap()
                .physical_bytes
                .extend([(eubc + 0x4d, source), (eubc + 0x4a, mirror)]);
            let inlet = EcDiagnosticsReader::try_read_power_inlet_telemetry(
                &driver,
                &NoopAcpiTableProvider,
                &mut region,
                Some(NEO),
            )
            .unwrap();
            assert!(inlet.supported && inlet.port0_attached && inlet.port1_attached);
            assert_eq!(inlet.inlet, kind);
            assert_eq!(inlet.source_mirror_matches, source == mirror);
            assert_eq!(inlet.contract.active_port, port);
            assert_eq!(inlet.contract.negotiated_watts, watts);
        }
        assert_read_only(&ops);
    }

    // FanHotPathLatencyTests: isolate the cached EC2I read from the C#-only
    // automatic MMIO fallback path.
    #[test]
    fn cached_ec2i_ownership_read_does_not_repeat_chip_detection() {
        let mut fake = neo_fixture();
        fake.ec_xram.insert(0x564, 0x71);
        let (driver, ops) = fake_driver(fake);
        assert_eq!(driver.try_read_ite_ec_chip_id().unwrap().chip_id, 0x5570);
        ops.lock().unwrap().recorded_ioctls.clear();
        assert_eq!(driver.try_read_ite_ec_xram_byte_fast(0x564), Some(0x71));
        assert_eq!(ops.lock().unwrap().recorded_ioctls.len(), 12);
        assert_read_only(&ops);
    }
}

// Table checks from FanControlSanityHardwareTests and Phn16s71HardwareValidationTests.
// The simulator returns EC targets. It cannot measure physical tachometer response.
mod native_tables {
    use preysense_core::fans::{
        FactoryFanReference, FanControlCoordinator, FanCurveProfile, FanFamilyId,
        FanHardwareAdapter, NativeEcFanTableController as Native, NativeEcSimulator,
        Neo16SMacanFanAdapter,
    };

    #[test]
    fn all_five_modes_preserve_the_terminal_record_including_hybrid() {
        for variant in [0, 1] {
            let turbo = FactoryFanReference::get_table(5, variant).unwrap();
            let reference = Native::encode_factory_table(&turbo);
            for (mode, fanm) in [(6, 4), (0, 3), (1, 2), (4, 1), (5, 0)] {
                let table = FactoryFanReference::get_table(mode, variant).unwrap();
                assert_eq!(table.ec_mode_code, fanm);
                let factory = Native::encode_factory_table(&table);
                assert_eq!(&factory[121..], &reference[121..]);
                assert_eq!(
                    &factory[127..129],
                    &(table.max_cpu_rpm() as u16).to_be_bytes()
                );
                assert_eq!(
                    &factory[129..131],
                    &(table.max_gpu_rpm() as u16).to_be_bytes()
                );
                let hybrid = Native::build_absolute_hybrid_baseline(&table);
                assert_eq!(&hybrid[121..], &factory[121..]);
                for stage in hybrid[..121].as_chunks::<11>().0 {
                    assert_eq!(&stage[6..10], &[0; 4]);
                }
            }
        }
    }

    #[test]
    fn balanced_lead_in_and_above_factory_targets_preserve_terminal_and_restore() {
        let table = FactoryFanReference::get_table(1, 0).unwrap();
        let factory = Native::encode_factory_table(&table);
        let mut stages = FanCurveProfile::default_native_stages(&table);
        for (index, stage) in stages.iter_mut().enumerate() {
            stage.transition_counter = 0xff;
            if index == 10 {
                stage.cpu_target_rpm = (stage.cpu_target_rpm + 500)
                    .max(5200)
                    .min(table.max_cpu_rpm());
                stage.gpu_target_rpm = (stage.gpu_target_rpm + 500)
                    .max(5000)
                    .min(table.max_gpu_rpm());
            } else {
                stage.cpu_target_rpm = stage.cpu_target_rpm.max(2800);
                stage.gpu_target_rpm = stage.gpu_target_rpm.max(2600);
            }
        }
        let mut encoded = Native::try_encode_native_stages(&stages, &table, None, None).unwrap();
        let decoded =
            FactoryFanReference::try_decode_live_xram_table(&encoded, 1, 0, false).unwrap();
        for (index, cpu, gpu) in [(0, 2800, 2600), (10, 5200, 5000)] {
            let stage = &decoded.stages[index];
            assert_eq!((stage.cpu_target_rpm, stage.gpu_target_rpm), (cpu, gpu));
        }
        assert_eq!(&encoded[121..], &factory[121..]);
        for (addr, value) in Native::build_ordered_write_plan(&encoded, &factory).unwrap() {
            encoded[usize::from(addr - 0x800)] = value;
        }
        assert_eq!(encoded, factory);
    }

    #[test]
    fn uniform_firmware_targets_stop_restart_and_reconcile_after_resume() {
        let factory = FactoryFanReference::get_table(1, 0).unwrap();
        let coordinator = FanControlCoordinator::new();
        let mut adapter = Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap();
        let below = (factory.stages[3].cpu_target_rpm - 600).max(1600);
        for (cpu, gpu) in [
            (2200, 2000),
            (below, below - 100),
            (2000, 1900),
            (0, 0),
            (2000, 1900),
            (1800, 1700),
        ] {
            let mut stages = FanCurveProfile::default_native_stages(&factory);
            for stage in &mut stages {
                stage.cpu_target_rpm = cpu;
                stage.gpu_target_rpm = gpu;
                stage.transition_counter = 0xff;
            }
            let table = Native::try_encode_native_stages(&stages, &factory, None, None).unwrap();
            coordinator
                .try_apply_native_table(&mut adapter, 1, &table)
                .unwrap();
            assert!(coordinator.matches_owned_table(1, &table));
            let mut sim = NativeEcSimulator::new(&table).unwrap();
            let (_, observed_cpu, observed_gpu) = sim.step(50, 45);
            assert_eq!((observed_cpu, observed_gpu), (cpu, gpu));
        }
        let mut auto_calls = 0;
        coordinator
            .reconcile_after_resume(Some(&mut adapter), Some(1), 0, || {
                auto_calls += 1;
                true
            })
            .unwrap();
        assert_eq!(auto_calls, 1);
        assert!(!coordinator.is_native_ec_table_applied());
        assert!(!adapter.has_owned_table());
        adapter.try_verify_factory_table(1, 0).unwrap();
    }

    #[test]
    fn unowned_restore_is_a_noop_and_verification_preserves_altered_ceiling() {
        let mut adapter = Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap();
        let coordinator = FanControlCoordinator::new();
        adapter.try_verify_factory_table(1, 0).unwrap();
        // An invalid mode would fail if restore were called while unowned.
        coordinator
            .try_restore_factory_table_if_owned(&mut adapter, 0xff, 0)
            .unwrap();
        assert!(!adapter.has_owned_table());
        // The public adapter only accepts simulated table contents via apply.
        // Verify the differing bytes without invoking a restore on this fixture.
        let factory = FactoryFanReference::get_table(1, 0).unwrap();
        let mut altered = Native::encode_factory_table(&factory);
        altered[127] ^= 1;
        adapter.try_apply_table(1, &altered).unwrap();
        assert!(adapter.try_verify_factory_table(1, 0).is_err());
        assert!(adapter.verify_owned_table_after_resume(1, 0, &altered));
    }
}
