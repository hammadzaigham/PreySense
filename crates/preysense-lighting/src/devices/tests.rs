// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::sync::atomic::AtomicU8;

#[test]
fn disposal_wakes_pacing_while_the_transaction_still_owns_the_session() {
    let device = Arc::new(DeviceState::new(()));
    let (entered, started) = std::sync::mpsc::sync_channel(1);
    let (returned, finished) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
    let worker = {
        let device = device.clone();
        std::thread::spawn(move || {
            let _held = device.acquire().unwrap();
            entered.send(()).unwrap();
            // This long timeout must never elapse, even if close wins the race
            // just before the worker enters the interruptible wait.
            let result = device.cancellation.wait(&StdTiming::new(), 60_000);
            returned.send(result).unwrap();
            // Keep owning the session until the caller has observed close().
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
        })
    };
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(device.close().is_none());
    assert!(matches!(
        finished.recv_timeout(Duration::from_secs(2)).unwrap(),
        Err(LightingDeviceError::Closed(_))
    ));
    let _ = release_tx.send(());
    worker.join().unwrap();
    assert!(matches!(
        device.acquire(),
        Err(LightingDeviceError::Closed(_))
    ));
}

#[test]
fn gates_bound_contention_and_only_stateless_locks_can_recover_from_poison() {
    let gate = Mutex::new(());
    let held = gate.lock().unwrap();
    assert!(matches!(
        enter_gate(&gate),
        Err(LightingDeviceError::Busy(_))
    ));
    drop(held);
    let device = DeviceState::new(0);
    let result = std::panic::catch_unwind(|| {
        let _gate = gate.lock().unwrap();
        let _state = device.acquire().unwrap();
        panic!("simulated interrupted device operation");
    });
    assert!(result.is_err());
    assert!(enter_gate(&gate).is_ok());
    assert!(!gate.is_poisoned());
    assert!(matches!(device.acquire(), Err(LightingDeviceError::Io(_))));
}

#[derive(Debug)]
struct Register(AtomicU8);

impl PhysicalMemoryByteAccess for Register {
    fn read_physical_byte(&self, _: u64) -> Option<u8> {
        Some(self.0.load(Ordering::Acquire))
    }
    fn write_physical_byte(&self, _: u64, value: u8) -> bool {
        self.0.store(value, Ordering::Release);
        true
    }
}

#[test]
fn stalled_ec_transaction_finishes_before_disposal_restores_owned_psee() {
    let memory = Arc::new(Register(AtomicU8::new(0x81)));
    let device = AcerEcLightingDevice::new(
        AcerEcLightingCapabilities {
            major: 2,
            minor: 91,
            keyboard: true,
            lightbars: false,
            keyboard_zone_count: 3,
        },
        0,
        3,
        EcWmiSchema::default(),
        Arc::new(WmiSessionEcTransport::new(
            "fake",
            preysense_platform::wmi::MockWmiSession::default(),
        )),
        Some(memory.clone()),
        true,
        false,
        None,
    )
    .unwrap();
    let gate = EcGate::enter().unwrap();
    let mut state = device.acquire_state().unwrap();
    device.ensure_psee_enabled_locked(&mut state);
    assert_eq!(memory.0.load(Ordering::Acquire), 0x91);
    assert!(matches!(
        device.apply_frame_colors(&[0; 3], 100),
        Err(LightingDeviceError::Busy(_))
    ));
    device.dispose();
    assert_eq!(memory.0.load(Ordering::Acquire), 0x91);
    drop(state);
    drop(gate);
    assert_eq!(memory.0.load(Ordering::Acquire), 0x81);
    assert!(matches!(
        device.acquire_state(),
        Err(LightingDeviceError::Closed(_))
    ));
}

#[cfg(windows)]
#[test]
fn abandoned_vendor_mutex_is_released_before_rejecting_the_interrupted_batch() {
    use preysense_platform::win32::{OwnedHandle, to_wide_null};
    use preysense_platform::windows::Win32::System::Threading::CreateMutexW;
    use preysense_platform::windows_core::PCWSTR;

    let name = format!("Local\\PreySenseLightingTest-{}", std::process::id());
    let wide = to_wide_null(&name);
    // Keep the object alive after the creating thread exits while owning it.
    let _handle = std::thread::spawn(move || {
        // SAFETY: The private test name is NUL terminated and the handle is RAII owned.
        let raw = unsafe { CreateMutexW(None, true, PCWSTR(wide.as_ptr())) }.unwrap();
        OwnedHandle::new(raw).unwrap()
    })
    .join()
    .unwrap();
    let opener = Win32HidTransportOpener;
    assert!(matches!(opener.acquire_vendor_mutex(&name, Duration::ZERO),
        Err(LightingDeviceError::Busy(message)) if message.contains("abandoned")));
    // A different thread must acquire normally. Same-thread acquisition would be recursive.
    std::thread::spawn(move || {
        assert!(
            opener
                .acquire_vendor_mutex(&name, Duration::ZERO)
                .unwrap()
                .is_some()
        );
    })
    .join()
    .unwrap();
}
