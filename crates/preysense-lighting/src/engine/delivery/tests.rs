// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use preysense_contracts::capability::RuntimeCapabilityState;
use preysense_contracts::lighting::LightingSinkKind;
use preysense_contracts::transport_health::TransportHealthState;

use super::*;
use crate::devices::{
    HidReportTransport, LightingDeviceError, OemUsbLightingDevice, OemUsbPerKeySink,
};
use crate::engine::UnifiedLightingEngine;
use crate::transports::{NamedRecordingSink, OemUsbKeyboardFamily};

#[derive(Debug, Default)]
struct Clock(AtomicU64);

impl DeviceTiming for Clock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    fn sleep(&self, duration: Duration) {
        self.0
            .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct StalledHid {
    entered: SyncSender<()>,
    release: Receiver<()>,
    writes: Arc<AtomicUsize>,
    dropped: SyncSender<()>,
}

impl HidReportTransport for StalledHid {
    fn path(&self) -> &str {
        "fake-0117"
    }
    fn get_feature(&mut self, _: &mut [u8]) -> Result<(), LightingDeviceError> {
        unreachable!()
    }
    fn set_feature(&mut self, _: &[u8]) -> Result<(), LightingDeviceError> {
        Ok(())
    }
    fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError> {
        if self.writes.fetch_add(1, Ordering::Relaxed) == 0 {
            self.entered.send(()).unwrap();
            // Remain wedged until teardown. A failed test cannot strand the worker.
            self.release.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        Ok(report.len())
    }
}

impl Drop for StalledHid {
    fn drop(&mut self) {
        let _ = self.dropped.try_send(());
    }
}

fn finish_ready(engine: &mut UnifiedLightingEngine, index: usize) {
    let entry = &mut engine.sinks[index];
    if entry.delivery.pending() {
        entry.collect(Duration::from_secs(2), engine.clock_seconds);
        assert!(!entry.delivery.pending());
    }
}

#[test]
fn stalled_0117_keeps_ownership_across_restart_and_replacement_until_native_return() {
    let (entered, started) = mpsc::sync_channel(1);
    let (unblock, release) = mpsc::sync_channel(1);
    let (dropped, finished) = mpsc::sync_channel(1);
    let writes = Arc::new(AtomicUsize::new(0));
    let clock = Arc::new(Clock::default());
    let device = Arc::new(
        OemUsbLightingDevice::new(
            "fake-0117",
            Box::new(StalledHid {
                entered,
                release,
                writes: writes.clone(),
                dropped,
            }),
            OemUsbKeyboardFamily::Acer,
            0x0117,
            None,
            Some(clock.clone()),
        )
        .unwrap(),
    );
    let usb = OemUsbPerKeySink::new(device.clone());
    let id = usb.device_id().to_owned();
    let lane = Lane::for_device(&id, clock.clone());
    let peer = NamedRecordingSink::new("acer-ec-test-bar", LightingSinkKind::LightBar, 4, 10);
    let mut engine = UnifiedLightingEngine::new();
    engine.add_sink(Box::new(usb), Default::default());
    drop(lane); // Only the real device and worker should keep the registry entry alive.
    engine.add_sink(Box::new(peer.clone()), Default::default());
    engine.start();
    engine.step_once(0.0);
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    finish_ready(&mut engine, 1);
    assert_eq!(peer.inner.lock().unwrap().frame_calls(), 1);
    assert!(matches!(
        device.apply_colors(&[], 0),
        Err(LightingDeviceError::Busy(_))
    ));
    assert_eq!(device.try_read_brightness(), None);
    device.reset_session_state();
    drop(device);

    clock.0.store(1000, Ordering::Relaxed);
    assert_eq!(
        engine.sink_health(&id).unwrap().state,
        TransportHealthState::Slow
    );
    clock.0.store(5000, Ordering::Relaxed);
    let health = engine.sink_health(&id).unwrap();
    assert_eq!(
        health.capability_state(),
        RuntimeCapabilityState::TemporarilyInaccessible
    );
    assert_eq!(health.stalled_count, 1);
    engine.suspend();
    engine.start();
    engine.set_brightness_percent(42);
    for _ in 0..2400 {
        engine.step_once(1.0);
    }
    finish_ready(&mut engine, 1);
    assert_eq!(peer.inner.lock().unwrap().frame_calls(), 2);
    assert_eq!(engine.sink_health(&id).unwrap().stalled_count, 1);
    assert_eq!(writes.load(Ordering::Relaxed), 1);
    engine.stop();
    drop(engine);

    let replacement = NamedRecordingSink::new(&id, LightingSinkKind::PerKeyKeyboard, 128, 60);
    let mut engine = UnifiedLightingEngine::new();
    engine.start();
    for _ in 0..32 {
        engine.add_sink(Box::new(replacement.clone()), Default::default());
        engine.step_once(2.0);
        assert!(engine.sinks[0].delivery.worker.is_none());
        assert!(engine.sink_health(&id).unwrap().in_flight);
    }
    assert_eq!(replacement.inner.lock().unwrap().frame_calls(), 0);
    unblock.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(writes.load(Ordering::Relaxed), 9); // one init + one complete batch
    assert_eq!(
        engine.sink_health(&id).unwrap().state,
        TransportHealthState::Healthy
    );
    engine.step_once(2.0);
    finish_ready(&mut engine, 0);
    assert_eq!(replacement.inner.lock().unwrap().frame_calls(), 1);
    assert!(engine.sinks[0].delivery.worker.is_none());
}

#[test]
fn failed_static_delivery_reports_deadlines_and_parks_after_recovery_budget() {
    let sink = NamedRecordingSink::new("failure-test", LightingSinkKind::LightBar, 4, 60);
    sink.inner.lock().unwrap().next_result = false;
    let mut engine = UnifiedLightingEngine::new();
    engine.add_sink(Box::new(sink.clone()), Default::default());
    engine.start();
    let first = engine.step_once(0.0);
    assert!(first.min_next_retry_at.is_some());
    finish_ready(&mut engine, 0);
    assert_eq!(engine.step_once(0.01).min_next_retry_at, Some(0.05));
    for _ in 0..17 {
        engine.step_once(6.0);
        finish_ready(&mut engine, 0);
    }
    for _ in 0..500 {
        assert_eq!(engine.step_once(10.0).min_next_retry_at, None);
    }
    assert_eq!(sink.inner.lock().unwrap().frame_calls(), 18);
    sink.inner.lock().unwrap().next_result = true;
    engine.invalidate_all_sinks();
    engine.step_once(0.0);
    finish_ready(&mut engine, 0);
    engine.step_once(1.0);
    assert_eq!(sink.inner.lock().unwrap().frame_calls(), 19);
}
