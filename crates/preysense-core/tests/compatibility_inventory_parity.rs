//! Qualification is per retail model. Neither a familiar EC address nor a
//! supported adapter preset grants native fan control.
use std::sync::Arc;

use preysense_contracts::{
    CommandOutcome, FakeClock, HardwareBackend, HardwareBackendError, PowerSourceKind, RequestId,
    StateGeneration,
};
use preysense_core::cpu::{
    AdapterPowerLimitService, EcPowerInletTelemetry, PhysicalMemoryByteAccess, PowerInletKind,
};
use preysense_core::fans::{
    FactoryFanReference, FanControlAuthority, FanCurveProfile, FanHardwareProfileRegistry,
    FanReferenceIdentity, FanReferenceResolver,
};
use preysense_core::hardware_runtime::{
    HardwareRuntimeConfig, ProductionHardwareBackend, RuntimeSubsystems,
};
use preysense_gpu::power_gate::FakePowerStateProvider;
use serde_json::Value;

const INVENTORY: &str = include_str!("../../../docs/hardware/compatibility-inventory.json");
const VERIFIED: &str = "actp_verified_wmi_fans";
const STATIC: &str = "actp_static_wmi_fans";

fn check_model(model: &str, tier: &str) {
    let inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    let mut rows = inventory["systems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["model"] == model);
    let row = rows.next().expect("missing compatibility inventory entry");
    assert!(
        rows.next().is_none(),
        "duplicate inventory entry for {model}"
    );
    assert_eq!(row["qualification_status"], tier);
    assert_eq!(row["software_fan_control"], "WMI fallback only");

    let id = FanReferenceIdentity::new(
        model,
        row["bios_version"].as_str(),
        row["ec_version"].as_str(),
        row["board_id"].as_str(),
    );
    assert!(FanHardwareProfileRegistry::try_resolve(Some(&id)).is_none());
    assert!(!FanHardwareProfileRegistry::supports_rom_boost(Some(&id)));
    // Even a plausible selector, measured maxima and an observed Predator
    // table cannot promote an unqualified fan identity.
    let resolved = FanReferenceResolver::resolve(
        Some(&id),
        Some(6000),
        Some(6100),
        Some(0),
        None,
        FactoryFanReference::get_table(1, 0),
    );
    assert!(!resolved.has_verified_reference);
    assert!(resolved.layout.is_none());
    assert_eq!(resolved.authority(), FanControlAuthority::none());
    assert!(resolved.try_get_table(1).is_none());

    let clock = Arc::new(FakeClock::new(0, 0));
    let mut config = HardwareRuntimeConfig::new(model, clock.clone());
    config.board_product = id.board_product.clone();
    config.bios_version = id.bios_version.clone();
    config.ec_version = id.ec_version.clone();
    let subsystems = RuntimeSubsystems::with_providers(
        clock,
        Arc::new(FakePowerStateProvider::with_power_state(None)),
        Arc::new(|| PowerSourceKind::Ac),
    );
    let mut backend = ProductionHardwareBackend::new(config, subsystems);
    assert!(backend.fan_profile().is_none());
    assert_eq!(
        backend
            .apply_native_fan_profile(
                RequestId(1),
                StateGeneration(0),
                1,
                &FanCurveProfile::generic_default()
            )
            .outcome,
        CommandOutcome::Unsupported
    );
    assert!(matches!(
        backend.set_fan_boost(30, 70),
        Err(HardwareBackendError::Unsupported(_))
    ));

    let service = AdapterPowerLimitService::for_identity(model, Some(&id));
    assert_eq!(
        service.profile(),
        AdapterPowerLimitService::for_product(model.to_ascii_lowercase()).profile()
    );
    let supported = matches!(tier, VERIFIED | STATIC);
    assert_eq!(
        AdapterPowerLimitService::is_known_actp_model_candidate(model),
        supported
    );
    let status = row["actp_status"].as_str().unwrap();
    if !supported {
        assert!(status.starts_with("unverified") || status.starts_with("candidate_unverified"));
        assert!(service.profile().is_none());
        assert_eq!(
            backend
                .set_adapter_power_limit_watts(RequestId(2), StateGeneration(0), Some(230))
                .outcome,
            CommandOutcome::Unsupported
        );
        // The transport rejects any access, including a speculative baseline read.
        let mut memory = Register::default();
        assert!(!service.read_preset(&memory).success);
        for watts in [135, 180, 230, 330] {
            let result = service.apply_preset(
                &mut memory,
                Some(inlet(PowerInletKind::Barrel)),
                watts,
                true,
            );
            assert!(!result.success);
            assert_eq!(result.requested_code, None);
        }
        return;
    }

    let profile = service.profile().unwrap();
    let token = model.strip_prefix("Nitro ").unwrap();
    assert_eq!(profile.model_id, token);
    assert!(
        AdapterPowerLimitService::for_product(format!("Nitro {token}X"))
            .profile()
            .is_none()
    );
    assert!(status.starts_with(if tier == VERIFIED {
        "verified_writable"
    } else {
        "statically_confirmed"
    }));
    assert_eq!(profile.factory_default_watts, 135);
    assert!(!profile.uses_charger_staging);
    assert!(!profile.is_predator_actp());

    let compal = token == "ANV16-61" || token == "ANV16-41";
    let (address, presets): (u64, &[(u32, u8)]) = if compal {
        assert!(row["board_id"].as_str().unwrap().starts_with("Compal"));
        assert_eq!(profile.register_name, "ProjectHook (0x04)");
        (0xFC7E_0804, &[(135, 0x06), (230, 0x0A)])
    } else {
        assert!(
            row["board_id"]
                .as_str()
                .unwrap()
                .starts_with("Quanta Nitro")
        );
        assert_eq!(profile.register_name, "ACTP (0x6D)");
        (0xFE70_856D, &[(135, 0x02), (180, 0x07), (230, 0x08)])
    };
    assert!(status.contains(&format!("0x{address:08X}")));
    assert_eq!(profile.physical_address, address);
    assert_eq!(profile.is_quanta_actp(), !compal);
    assert_eq!(profile.presets.len(), presets.len());
    for &(watts, code) in presets {
        assert_eq!(profile.encode_watts(watts), Some(code));
        assert_eq!(profile.decode_code(code), Some(watts));
        assert_eq!(
            profile
                .presets
                .iter()
                .find(|p| p.code == code)
                .unwrap()
                .is_experimental,
            watts != 135
        );
        // High bits cannot be discarded to manufacture a valid preset.
        assert_eq!(profile.decode_code(code | 0x80), None);
    }
    check_write_gates(&service, address, presets);
}

#[derive(Default)]
struct Register {
    address: Option<u64>,
    value: Option<u8>,
    writes: Vec<u8>,
    ignore_write: bool,
}

impl preysense_core::diagnostics::PhysicalMemoryByteAccess for Register {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        assert_eq!(Some(address), self.address);
        self.value
    }
}

impl PhysicalMemoryByteAccess for Register {
    fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
        assert_eq!(Some(address), self.address);
        self.writes.push(value);
        if !self.ignore_write {
            self.value = Some(value);
        }
        true
    }
    fn read_ite_chip_id(&self) -> Option<u16> {
        panic!("unexpected ITE probe")
    }
    fn read_ite_xram_byte(&self, _: u16) -> Option<u8> {
        panic!("unexpected Predator staging read")
    }
}

fn inlet(kind: PowerInletKind) -> EcPowerInletTelemetry {
    EcPowerInletTelemetry {
        supported: true,
        inlet: kind,
        source_mirror_matches: true,
        negotiated_watts: None,
    }
}

fn check_write_gates(service: &AdapterPowerLimitService, address: u64, presets: &[(u32, u8)]) {
    let barrel = Some(inlet(PowerInletKind::Barrel));
    let usb = Some(inlet(PowerInletKind::UsbCPd));
    let factory = presets[0].1;
    let mut reg = Register {
        address: Some(address),
        ..Default::default()
    };
    for invalid in [None, Some(0xff), Some(factory | 0x80)] {
        reg.value = invalid;
        assert!(!service.read_preset(&reg).success);
        assert!(!service.apply_preset(&mut reg, barrel, 230, true).success);
    }
    reg.value = Some(factory);
    assert_eq!(service.read_preset(&reg).watts, Some(135));
    assert!(!service.apply_preset(&mut reg, barrel, 330, true).success);
    assert!(reg.writes.is_empty());

    // Applying a valid preset on USB-C PD is allowed and restores cleanly.
    let usb_result = service.apply_preset(&mut reg, usb, 230, true);
    assert!(usb_result.success, "{}", usb_result.status);
    assert!(service.apply_preset(&mut reg, usb, 135, true).success);
    assert_eq!(reg.value, Some(factory));
    reg.writes.clear();

    // Static qualification permits the same checked sequence in the reference
    // service. It does not imply that the physical transition was measured.
    for &(watts, code) in &presets[1..] {
        let result = service.apply_preset(&mut reg, barrel, watts, true);
        assert!(result.success, "{}", result.status);
        assert_eq!(
            (result.readback_code, result.readback_watts),
            (Some(code), Some(watts))
        );
        assert!(service.apply_preset(&mut reg, barrel, watts, true).success);
        assert!(service.apply_preset(&mut reg, barrel, 135, true).success);
        assert_eq!(reg.writes, [code, factory]);
        assert_eq!(reg.value, Some(factory));
        reg.writes.clear();
    }
    reg.ignore_write = true;
    let result = service.apply_preset(&mut reg, barrel, 230, true);
    assert!(!result.success);
    assert_eq!(result.readback_watts, Some(135));
    assert_eq!(reg.writes, [presets.last().unwrap().1]);
}

macro_rules! inventory_case {
    ($name:ident, $model:literal, $tier:expr) => {
        #[test]
        fn $name() {
            check_model($model, $tier);
        }
    };
}

inventory_case!(
    pt14_52t_protected_sfx,
    "Predator PT14-52T",
    "blocked_protected_sfx"
);
inventory_case!(
    ph315_54_legacy_compal,
    "Predator PH315-54",
    "wmi_only_legacy_compal"
);
inventory_case!(
    ph315_53_legacy_ene,
    "Predator PH315-53",
    "wmi_only_legacy_ene"
);
inventory_case!(
    ph315_52_legacy_quanta,
    "Predator PH315-52",
    "wmi_only_legacy_quanta"
);
inventory_case!(anv15_41_quanta, "Nitro ANV15-41", VERIFIED);
inventory_case!(anv15_52_quanta, "Nitro ANV15-52", VERIFIED);
inventory_case!(anv15_42_quanta, "Nitro ANV15-42", STATIC);
inventory_case!(anv15_a31_quanta, "Nitro ANV15-A31", STATIC);
inventory_case!(anv16s_41_quanta, "Nitro ANV16S-41", STATIC);
inventory_case!(anv16s_61_quanta, "Nitro ANV16S-61", STATIC);
inventory_case!(anv16_72_quanta, "Nitro ANV16-72", STATIC);
inventory_case!(anv16_61_project_hook, "Nitro ANV16-61", STATIC);
inventory_case!(anv16_42_timeout, "Nitro ANV16-42", "unverified_candidate");

#[test]
fn verified_nitro_reference_models_follow_the_same_family_rules() {
    check_model("Nitro ANV15-51", VERIFIED);
    check_model("Nitro ANV16-41", VERIFIED);
}
