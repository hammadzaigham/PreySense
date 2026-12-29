//! Sparse CPU power-limit writes through `HardwareRuntime` over fake driver transports.

use std::sync::{Arc, Mutex};

use preysense_contracts::{
    CommandEnvelope, CommandOutcome, FakeClock, HardwareCommand, PowerSourceKind, RequestId,
};
use preysense_core::hardware_runtime::{
    HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory, RuntimeSubsystems,
};
use preysense_driver::driver_abi::{
    DEFAULT_SERVICE_NAME, DriverBackend, FakeDriverDeviceOps, IOCTL_MSR_WRITE, IOCTL_PHYS_WRITE,
};
use preysense_driver::msr::{
    MMIO_ENABLE_BIT, MMIO_POWER_MASK, MMIO_TIME_SHIFT, MSR_610_PL1_ENABLE_BIT,
    MSR_610_PL1_TIME_SHIFT, MSR_610_PL2_ENABLE_BIT, MSR_610_PL2_POWER_MASK,
    MSR_610_PL2_POWER_SHIFT, MSR_PKG_POWER_LIMIT, MSR_RAPL_POWER_UNIT,
};
use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D3};

const REG1: u64 = 0xFED0_59A0;
const REG2: u64 = 0xFED0_59A4;
// PHN16S-71 firmware: MSR PL1 85 W / PL2 115 W, MMIO PL1 65 W / PL2 115 W.
const MSR_610: u64 = 680
    | MSR_610_PL1_ENABLE_BIT
    | (0x6E << MSR_610_PL1_TIME_SHIFT)
    | (920 << MSR_610_PL2_POWER_SHIFT)
    | MSR_610_PL2_ENABLE_BIT;
const MMIO_REG1: u32 = 520 | MMIO_ENABLE_BIT | (0x50 << MMIO_TIME_SHIFT);
const MMIO_REG2: u32 = 920 | MMIO_ENABLE_BIT;

fn phn16s_ops(seed_reg1: bool) -> FakeDriverDeviceOps {
    let mut ops = FakeDriverDeviceOps::new_running();
    ops.msr_registers
        .insert(MSR_RAPL_POWER_UNIT, (10 << 16) | 3);
    ops.msr_registers.insert(MSR_PKG_POWER_LIMIT, MSR_610);
    ops.pci_registers.insert(0, 0x7D14_8086);
    ops.pci_registers.insert(0x48u64 << 32, 0xFED0_0001);
    ops.pci_registers.insert(0x4Cu64 << 32, 0);
    if seed_reg1 {
        ops.physical_dwords.insert(REG1, MMIO_REG1);
    }
    ops.physical_dwords.insert(REG2, MMIO_REG2);
    ops
}

fn runtime(ops: Arc<Mutex<FakeDriverDeviceOps>>) -> HardwareRuntime {
    let clock = Arc::new(FakeClock::new(0, 0));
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
    let config = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
    HardwareRuntimeFactory::open_with_subsystems(config, sub).0
}

fn set_limits(
    rt: &mut HardwareRuntime,
    id: u64,
    pl1_watts: Option<u32>,
    pl2_watts: Option<u32>,
    tau_seconds: Option<u32>,
) -> CommandOutcome {
    rt.handle_command(CommandEnvelope {
        request_id: RequestId(id),
        expected_generation: None,
        supersede_key: None,
        command: HardwareCommand::SetCpuPowerLimits {
            pl1_watts,
            pl2_watts,
            tau_seconds,
        },
    })
    .outcome
}

fn write_count(ops: &Mutex<FakeDriverDeviceOps>) -> usize {
    ops.lock()
        .unwrap()
        .recorded_ioctls
        .iter()
        .filter(|io| matches!(io.code, IOCTL_MSR_WRITE | IOCTL_PHYS_WRITE))
        .count()
}

#[test]
fn pl2_only_request_keeps_mmio_pl1_and_tau_independent_of_msr() {
    let ops = Arc::new(Mutex::new(phn16s_ops(true)));
    let mut rt = runtime(ops.clone());

    assert_eq!(
        set_limits(&mut rt, 1, None, Some(120), None),
        CommandOutcome::Applied
    );
    {
        let ops = ops.lock().unwrap();
        let msr = ops.msr_registers[&MSR_PKG_POWER_LIMIT];
        assert_eq!(
            msr & !MSR_610_PL2_POWER_MASK,
            MSR_610 & !MSR_610_PL2_POWER_MASK
        );
        assert_eq!(
            (msr & MSR_610_PL2_POWER_MASK) >> MSR_610_PL2_POWER_SHIFT,
            960
        );
        assert_eq!(ops.physical_dwords[&REG1], MMIO_REG1);
        assert_eq!(ops.physical_dwords[&REG2], 960 | MMIO_ENABLE_BIT);
    }

    // Re-sending the applied value writes nothing.
    let writes = write_count(&ops);
    assert_eq!(
        set_limits(&mut rt, 2, None, Some(120), None),
        CommandOutcome::NoOp
    );
    assert_eq!(write_count(&ops), writes);

    // PL1-only keeps the new PL2 and both Tau fields raw.
    assert_eq!(
        set_limits(&mut rt, 3, Some(70), None, None),
        CommandOutcome::Applied
    );
    let ops = ops.lock().unwrap();
    assert_eq!(ops.physical_dwords[&REG1] & MMIO_POWER_MASK, 560);
    assert_eq!(
        ops.physical_dwords[&REG1] & !MMIO_POWER_MASK,
        MMIO_REG1 & !MMIO_POWER_MASK
    );
    assert_eq!(ops.physical_dwords[&REG2], 960 | MMIO_ENABLE_BIT);
    let msr = ops.msr_registers[&MSR_PKG_POWER_LIMIT];
    assert_eq!(msr & 0x7FFF, 680);
    assert_eq!(
        (msr >> MSR_610_PL1_TIME_SHIFT) & 0x7F,
        0x6E,
        "MSR Tau must stay raw"
    );
}

#[test]
fn below_equal_and_tau_never_own_msr_even_on_game_exit_or_shutdown() {
    use preysense_core::hardware_runtime::game_limits::GameCpuLimitFields;
    let ops = Arc::new(Mutex::new(phn16s_ops(true)));
    let mut rt = runtime(ops.clone());
    let game = rt.capture_game_cpu_limits().unwrap();
    for (i, (pl1, pl2, tau)) in [
        (Some(64), None, None),
        (Some(85), Some(115), None),
        (None, None, Some(16)),
        (None, Some(114), None),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            set_limits(&mut rt, i as u64 + 1, pl1, pl2, tau),
            CommandOutcome::Applied
        );
        assert_eq!(
            ops.lock().unwrap().msr_registers[&MSR_PKG_POWER_LIMIT],
            MSR_610
        );
    }
    let external = MSR_610 + 8;
    ops.lock()
        .unwrap()
        .msr_registers
        .insert(MSR_PKG_POWER_LIMIT, external);
    assert_eq!(
        rt.restore_game_cpu_limits(RequestId(5), &game, GameCpuLimitFields::ALL)
            .outcome,
        CommandOutcome::Applied
    );
    let count = write_count(&ops);
    rt.shutdown_and_restore().unwrap();
    assert_eq!(write_count(&ops), count);
    let state = ops.lock().unwrap();
    assert!(
        state
            .recorded_ioctls
            .iter()
            .all(|io| io.code != IOCTL_MSR_WRITE)
    );
    assert_eq!(state.msr_registers[&MSR_PKG_POWER_LIMIT], external);
    assert_eq!(state.physical_dwords[&REG1], MMIO_REG1);
    assert_eq!(state.physical_dwords[&REG2], MMIO_REG2);
}

#[test]
fn mixed_raise_preserves_the_other_msr_field_and_keeps_the_first_floor() {
    let ops = Arc::new(Mutex::new(phn16s_ops(true)));
    let mut rt = runtime(ops.clone());
    assert_eq!(
        set_limits(&mut rt, 1, Some(100), None, None),
        CommandOutcome::Applied
    );
    assert_eq!(
        set_limits(&mut rt, 2, Some(90), None, None),
        CommandOutcome::Applied
    );
    assert_eq!(
        set_limits(&mut rt, 3, Some(64), Some(130), None),
        CommandOutcome::Applied
    );
    {
        let state = ops.lock().unwrap();
        let msr = state.msr_registers[&MSR_PKG_POWER_LIMIT];
        assert_eq!(msr & 0x7fff, 720);
        assert_eq!((msr >> 32) & 0x7fff, 1040);
        assert_eq!(state.physical_dwords[&REG1] & MMIO_POWER_MASK, 512);
        assert_eq!(
            state
                .recorded_ioctls
                .iter()
                .filter(|io| io.code == IOCTL_MSR_WRITE)
                .count(),
            3
        );
    }
    rt.shutdown_and_restore().unwrap();
    assert_eq!(
        ops.lock().unwrap().msr_registers[&MSR_PKG_POWER_LIMIT],
        MSR_610
    );
}

#[test]
fn locked_msr_allows_mmio_reduction_but_blocks_a_raise() {
    let mut seed = phn16s_ops(true);
    seed.msr_registers
        .insert(MSR_PKG_POWER_LIMIT, MSR_610 | (1 << 63));
    let ops = Arc::new(Mutex::new(seed));
    let mut rt = runtime(ops.clone());
    assert_eq!(
        set_limits(&mut rt, 1, Some(64), None, None),
        CommandOutcome::Applied
    );
    assert_eq!(
        set_limits(&mut rt, 2, Some(86), None, None),
        CommandOutcome::Rejected
    );
    assert_eq!(write_count(&ops), 1);
}

#[test]
fn no_mmio_rejects_mixed_and_tau_without_partial_msr_write() {
    let mut seed = phn16s_ops(true);
    seed.pci_registers.clear();
    let ops = Arc::new(Mutex::new(seed));
    let mut rt = runtime(ops.clone());
    assert_eq!(
        set_limits(&mut rt, 1, Some(64), Some(130), None),
        CommandOutcome::Failed
    );
    assert_eq!(
        set_limits(&mut rt, 2, None, None, Some(16)),
        CommandOutcome::Failed
    );
    assert_eq!(write_count(&ops), 0);
}

#[test]
fn pre_write_mmio_read_failure_blocks_all_writes() {
    let ops = Arc::new(Mutex::new(phn16s_ops(false)));
    let mut rt = runtime(ops.clone());

    assert_eq!(
        set_limits(&mut rt, 1, None, Some(120), None),
        CommandOutcome::TemporarilyUnavailable
    );
    assert_eq!(write_count(&ops), 0);
    assert_eq!(
        ops.lock().unwrap().msr_registers[&MSR_PKG_POWER_LIMIT],
        MSR_610
    );
}
