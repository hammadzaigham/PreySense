//! Demand-driven lighting work. All models keep the OEM controller's existing
//! discovery and write gates, including legacy WMI and HID-only targets.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use preysense_config::schema::DeviceLightingConfig;
use preysense_lighting::devices::OemLightingController;

use super::keyboard_activity::{InputClock, Win32InputClock};
use super::latest_background_worker::{CancellationToken, LatestBackgroundWorker};

#[derive(Debug, PartialEq)]
pub enum LightingHostCommand {
    ApplyDevice {
        device_id: String,
        settings: Box<DeviceLightingConfig>,
    },
    ApplyOff {
        device_id: String,
    },
    ReassertResume,
    RefreshBrightness {
        device_id: String,
    },
}

impl LightingHostCommand {
    // Resume invalidates cached enablement before writes. Readback runs last.
    fn slot(&self) -> (u8, &str) {
        match self {
            Self::ReassertResume => (0, ""),
            Self::ApplyDevice { device_id, .. } | Self::ApplyOff { device_id } => (1, device_id),
            Self::RefreshBrightness { device_id } => (2, device_id),
        }
    }
}

pub trait LightingBackend: Send + Sync + 'static {
    /// Only brightness reads return a value.
    fn execute(
        &self,
        command: &LightingHostCommand,
        cancel: &CancellationToken,
    ) -> Result<Option<u8>, String>;
}

impl LightingBackend for OemLightingController {
    fn execute(
        &self,
        command: &LightingHostCommand,
        cancel: &CancellationToken,
    ) -> Result<Option<u8>, String> {
        let (device_id, settings) = match command {
            LightingHostCommand::ReassertResume => {
                self.reassert_platform_enablement();
                return Ok(None);
            }
            LightingHostCommand::RefreshBrightness { device_id } => {
                return self
                    .try_get_device_brightness(device_id)
                    .map(Some)
                    .ok_or_else(|| "Lighting brightness unavailable".to_owned());
            }
            LightingHostCommand::ApplyDevice {
                device_id,
                settings,
            } => (device_id, settings.as_ref()),
            LightingHostCommand::ApplyOff { device_id } => (
                device_id,
                &DeviceLightingConfig {
                    enabled: false,
                    ..Default::default()
                },
            ),
        };
        self.discover(false).map_err(|e| e.to_string())?;
        if !cancel.is_cancelled() {
            self.apply(device_id, settings).map_err(|e| e.to_string())?;
        }
        Ok(None)
    }
}

#[derive(Debug, Default)]
struct Status {
    started_ms: Option<u64>,
    error: Option<String>,
    brightness: BTreeMap<String, u8>,
}

struct Batch {
    // LatestBackgroundWorker joins on drop. Keep it alive through execution so
    // a wedged driver cannot force the UI to perform that join. Cancellation
    // clears pending batches. The active batch releases its owner on the worker
    // itself, where LatestBackgroundWorker explicitly skips self-join.
    _owner: Arc<LatestBackgroundWorker<Batch>>,
    commands: Vec<LightingHostCommand>,
}

impl Batch {
    fn merge(mut self, next: Self) -> Self {
        for command in next.commands {
            match self
                .commands
                .binary_search_by_key(&command.slot(), LightingHostCommand::slot)
            {
                Ok(i) => self.commands[i] = command,
                Err(i) => self.commands.insert(i, command),
            }
        }
        self
    }
}

#[derive(Debug)]
pub struct LightingHost {
    worker: Arc<LatestBackgroundWorker<Batch>>,
    status: Arc<Mutex<Status>>,
}

impl LightingHost {
    pub fn new(backend: Arc<dyn LightingBackend>) -> Self {
        let status = Arc::new(Mutex::new(Status::default()));
        let working = status.clone();
        let worker = LatestBackgroundWorker::with_cancel(
            move |batch: Batch, cancel| {
                for command in batch.commands {
                    if cancel.is_cancelled() {
                        break;
                    }
                    working.lock().unwrap_or_else(|e| e.into_inner()).started_ms =
                        Some(Win32InputClock.tick_count_ms());
                    let outcome = backend.execute(&command, cancel);
                    let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                    state.started_ms = None;
                    if let LightingHostCommand::RefreshBrightness { device_id } = command {
                        if let Ok(Some(level)) = outcome {
                            state.brightness.insert(device_id, level);
                        } else {
                            state.brightness.remove(&device_id);
                        }
                    }
                    if let Err(error) = outcome {
                        state.error = Some(error);
                    }
                }
            },
            Batch::merge,
        );
        let failed = status.clone();
        worker.set_on_panic(move |_| {
            let mut state = failed.lock().unwrap_or_else(|e| e.into_inner());
            state.started_ms = None;
            state.error = Some("Lighting operation panicked".into());
        });
        Self {
            worker: Arc::new(worker),
            status,
        }
    }

    pub fn submit(&self, command: LightingHostCommand) -> bool {
        self.worker.submit(Batch {
            _owner: self.worker.clone(),
            commands: vec![command],
        })
    }

    pub fn take_error(&self) -> Option<String> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .take()
    }

    pub fn cached_brightness(&self, device_id: &str) -> Option<u8> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .brightness
            .get(device_id)
            .copied()
    }

    /// Use the same monotonic GetTickCount64 domain as the input services.
    pub fn in_flight_elapsed_ms(&self, now_ms: u64) -> Option<u64> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .started_ms
            .map(|start| now_ms.saturating_sub(start))
    }

    pub fn is_stalled(&self, now_ms: u64, timeout_ms: u64) -> bool {
        self.in_flight_elapsed_ms(now_ms)
            .is_some_and(|elapsed| elapsed >= timeout_ms)
    }

    /// False means the existing owner is still finishing. Never replace it.
    pub fn shutdown(&self) -> bool {
        self.worker.cancel();
        self.worker.wait_idle_timeout(Duration::from_millis(50))
    }
}

impl Drop for LightingHost {
    fn drop(&mut self) {
        self.worker.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_lighting::devices::{LightingControllerBackends, LightingDiscoveryState};
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(3);

    struct Fake {
        writes: mpsc::Sender<(String, u32, String)>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl LightingBackend for Fake {
        fn execute(
            &self,
            command: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            match command {
                LightingHostCommand::ApplyDevice {
                    device_id,
                    settings,
                } => {
                    self.writes
                        .send((
                            device_id.clone(),
                            settings.brightness,
                            settings.color_hex.clone(),
                        ))
                        .unwrap();
                    if settings.brightness == 1 {
                        self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
                    }
                    Ok(None)
                }
                LightingHostCommand::RefreshBrightness { .. } => Ok(Some(64)),
                _ => Err("unavailable".into()),
            }
        }
    }

    fn gated() -> (
        LightingHost,
        mpsc::Receiver<(String, u32, String)>,
        mpsc::Sender<()>,
    ) {
        let (writes, seen) = mpsc::channel();
        let (tx, release) = mpsc::channel();
        let host = LightingHost::new(Arc::new(Fake {
            writes,
            release: Mutex::new(release),
        }));
        (host, seen, tx)
    }

    fn apply(id: &str, brightness: u32) -> LightingHostCommand {
        LightingHostCommand::ApplyDevice {
            device_id: id.into(),
            settings: Box::new(DeviceLightingConfig {
                brightness,
                color_hex: format!("#{brightness:06x}"),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn lazy_startup_and_idle_shutdown_never_discover() {
        let backend = Arc::new(OemLightingController::new(
            LightingControllerBackends::default(),
        ));
        let host = LightingHost::new(backend.clone());
        assert!(!host.worker.is_running());
        assert_eq!(host.in_flight_elapsed_ms(0), None);
        assert!(host.shutdown());
        assert!(host.shutdown());
        assert!(!host.submit(apply("kb", 10)));
        assert_eq!(backend.discovery_state(), LightingDiscoveryState::Unknown);
    }

    #[test]
    fn coalesces_per_device_without_losing_readback() {
        let (host, seen, release) = gated();
        assert!(host.submit(apply("kb", 1)));
        assert_eq!(seen.recv_timeout(WAIT).unwrap().1, 1);
        assert!(host.submit(LightingHostCommand::RefreshBrightness {
            device_id: "kb".into()
        }));
        assert!(host.submit(apply("logo", 44)));
        assert!(host.submit(LightingHostCommand::ApplyOff {
            device_id: "kb".into()
        }));
        for n in 2..=100 {
            assert!(host.submit(apply("kb", n)));
        }
        release.send(()).unwrap();
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            [
                ("kb".into(), 100, "#000064".into()),
                ("logo".into(), 44, "#00002c".into())
            ]
        );
        assert_eq!(host.cached_brightness("kb"), Some(64));
        assert_eq!(host.take_error(), None);
        assert!(host.shutdown());
    }

    #[test]
    fn reports_controller_errors_without_stopping_worker() {
        let backend = Arc::new(OemLightingController::new(
            LightingControllerBackends::default(),
        ));
        let host = LightingHost::new(backend);
        assert!(host.submit(apply("missing", 30)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(host.take_error().is_some());
        assert!(host.submit(LightingHostCommand::ReassertResume));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(host.take_error().is_none());
    }

    #[test]
    fn stalled_call_retains_sole_worker_and_shutdown_discards_pending() {
        let (host, seen, release) = gated();
        let worker = Arc::downgrade(&host.worker);
        host.submit(apply("kb", 1));
        seen.recv_timeout(WAIT).unwrap();
        let start = host.status.lock().unwrap().started_ms.unwrap();
        assert!(!host.is_stalled(start + 99, 100));
        assert!(host.is_stalled(start + 100, 100));
        host.submit(apply("kb", 2));
        assert!(!host.shutdown());
        assert!(!host.submit(apply("kb", 3)));
        drop(host);
        assert!(worker.upgrade().is_some());
        release.send(()).unwrap();
        assert_eq!(
            seen.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(worker.upgrade().is_none());
    }
}
