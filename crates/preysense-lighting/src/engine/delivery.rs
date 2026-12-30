// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One outstanding transaction per device. Only the worker owns the sink during
//! native I/O. A timeout stops waiting for a reply and never releases ownership.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use preysense_contracts::traits::LightingTransportSink;
use preysense_contracts::transport_health::{
    TransportDomain, TransportHealthTracker, TransportLaneSnapshot, TransportPermit,
};

#[cfg(test)]
mod tests;

use super::{FRAME_CELL_COUNT, LastHardwareState, RGB_BLACK, Rgb};
use crate::devices::{DeviceTiming, default_timing};

type Sink = Box<dyn LightingTransportSink>;

// Inline the fixed-size frame so streaming never boxes or allocates a message.
#[allow(clippy::large_enum_variant)]
#[derive(PartialEq)]
pub(super) enum Output {
    Frame([Rgb; FRAME_CELL_COUNT], u8),
    Static(Vec<Rgb>, u8),
    Hardware(LastHardwareState),
    Off,
}

impl Output {
    fn apply(&self, sink: &mut dyn LightingTransportSink) -> bool {
        match self {
            Self::Frame(cells, brightness) => sink.apply_frame(cells, *brightness),
            Self::Static(colors, brightness) => sink.apply_static(colors, *brightness),
            Self::Hardware(req) if req.is_built_in => sink.apply_built_in_hardware_effect(
                req.mode_id,
                req.color,
                req.speed,
                req.brightness,
                req.direction,
                req.random_colors,
            ),
            Self::Hardware(req) => sink.apply_hardware_effect(
                req.mode_id,
                req.color,
                req.speed,
                req.brightness,
                req.direction,
                req.random_colors,
            ),
            Self::Off => sink.apply_static(&[RGB_BLACK], 0),
        }
    }
}

// Preserve the interlock across remove/add, controller rebuilds and engine drop.
// Weak entries are pruned on registration. No registry lock spans I/O.
struct Lane {
    tracker: TransportHealthTracker,
    domain: TransportDomain,
    clock: Arc<dyn DeviceTiming>,
}

impl Lane {
    fn for_device(id: &str, clock: Arc<dyn DeviceTiming>) -> Arc<Self> {
        static LANES: OnceLock<Mutex<HashMap<String, Weak<Lane>>>> = OnceLock::new();
        let mut lanes = LANES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(lane) = lanes.get(id).and_then(Weak::upgrade) {
            return lane;
        }
        lanes.retain(|_, lane| lane.strong_count() != 0);
        // The contracts have no separate service-pipe domain. Track each
        // service endpoint independently from direct HID and EC-WMI devices.
        let domain = if id.starts_with("acer-ec-") {
            TransportDomain::Wmi
        } else if id.starts_with("acer-service:") {
            TransportDomain::Driver
        } else {
            TransportDomain::Hid
        };
        let lane = Arc::new(Self {
            tracker: TransportHealthTracker::default(),
            domain,
            clock,
        });
        lanes.insert(id.to_owned(), Arc::downgrade(&lane));
        lane
    }
}

struct Job {
    sink: Sink,
    output: Output,
    permit: TransportPermit,
}

struct Worker {
    requests: Option<SyncSender<Job>>,
    results: Receiver<(Sink, Output, bool, Duration, std::time::Instant)>,
}

impl Worker {
    fn start(lane: Arc<Lane>) -> std::io::Result<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Job>(1);
        let (results_tx, results) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("PreySense lighting output".into())
            .spawn(move || {
                while let Ok(Job {
                    mut sink,
                    output,
                    permit,
                }) = jobs.recv()
                {
                    let started = std::time::Instant::now();
                    let ok = output.apply(sink.as_mut());
                    let completed_at = std::time::Instant::now();
                    let elapsed = completed_at.saturating_duration_since(started);
                    let now = lane.clock.now_ms();
                    if ok {
                        permit.complete_ok(now);
                    } else {
                        permit.complete_err(now);
                    }
                    if results_tx
                        .try_send((sink, output, ok, elapsed, completed_at))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            results,
        })
    }
}

pub(super) struct Delivery {
    pub id: String,
    pub max_fps: u32,
    pub supports_hardware: bool,
    lane: Arc<Lane>,
    sink: Option<Sink>,
    worker: Option<Worker>,
}

impl Delivery {
    pub fn new(sink: Sink) -> Self {
        Self {
            id: sink.device_id().to_owned(),
            max_fps: sink.max_target_fps().max(1),
            supports_hardware: sink.supports_hardware_effects(),
            lane: Lane::for_device(sink.device_id(), default_timing()),
            sink: Some(sink),
            worker: None,
        }
    }

    pub fn health(&self) -> TransportLaneSnapshot {
        let mut health = self
            .lane
            .tracker
            .snapshot(self.lane.domain, self.lane.clock.now_ms());
        if self.sink.is_none() && self.worker.is_none() {
            health.state = super::TransportHealthState::Unavailable;
        }
        health
    }

    pub fn pending(&self) -> bool {
        self.sink.is_none() && self.worker.is_some()
    }

    pub fn submit(&mut self, output: Output) -> bool {
        let Some(sink) = self.sink.take() else {
            return false;
        };
        let Ok(permit) = self
            .lane
            .tracker
            .try_acquire(self.lane.domain, self.lane.clock.now_ms())
        else {
            self.sink = Some(sink);
            return false;
        };
        if self.worker.is_none() {
            self.worker = Worker::start(Arc::clone(&self.lane)).ok();
        }
        let Some(tx) = self.worker.as_ref().and_then(|w| w.requests.as_ref()) else {
            self.sink = Some(sink);
            return false;
        };
        if let Err(err) = tx.try_send(Job {
            sink,
            output,
            permit,
        }) {
            let (mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) = err;
            self.sink = Some(job.sink);
            self.worker = None;
            return false;
        }
        true
    }

    pub fn collect(
        &mut self,
        wait: Duration,
    ) -> Option<Result<(Output, Duration, std::time::Instant), ()>> {
        let worker = self.worker.as_ref()?;
        match worker.results.recv_timeout(wait) {
            Ok((sink, output, ok, elapsed, completed_at)) => {
                self.sink = Some(sink);
                if worker.requests.is_none() {
                    self.worker = None;
                }
                Some(if ok {
                    Ok((output, elapsed, completed_at))
                } else {
                    Err(())
                })
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                // A panicked worker lost the sink. Only re-registration can replace it.
                self.worker = None;
                Some(Err(()))
            }
        }
    }

    pub fn retire(&mut self) {
        // Disconnect the idle receiver, or let the one outstanding call return
        // its sink before exiting. Never join a potentially wedged native call.
        if self.pending() {
            if let Some(worker) = &mut self.worker {
                worker.requests = None;
            }
        } else {
            self.worker = None;
        }
    }
}
