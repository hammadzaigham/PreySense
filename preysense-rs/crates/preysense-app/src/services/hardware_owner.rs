//! Dedicated hardware owner thread for `HardwareRuntime`.
//!
//! The runtime is built, used, and dropped on one worker thread, so it never has to cross
//! threads. Hosts submit closures; demand-driven telemetry (and the software fan tick that
//! follows each sample) runs on the owner's own deadline, independent of UI message loops.
//! With empty demand the worker blocks on its queue and never wakes on a timer.
//!
//! Snapshots and command results reach the host through the runtime's existing
//! `HardwareEvent` channel; `notify` fires after every tick that produced a snapshot.
//!
//! A panic inside a job or tick stops the owner after a best-effort `shutdown_and_restore`,
//! so firmware fan control is handed back instead of continuing on inconsistent state.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use preysense_core::hardware_runtime::HardwareRuntime;

/// Runtime surface the owner drives on its own schedule.
pub trait OwnedRuntime: 'static {
    fn telemetry_demanded(&self) -> bool;
    /// Samples demanded telemetry, including the dependent software fan tick.
    /// Returns `true` when a snapshot was produced.
    fn tick_telemetry(&mut self) -> bool;
    fn shutdown_and_restore(&mut self) -> Result<(), String>;
}

impl OwnedRuntime for HardwareRuntime {
    fn telemetry_demanded(&self) -> bool {
        !self.coordinator().state().telemetry_demand.is_empty()
    }

    fn tick_telemetry(&mut self) -> bool {
        self.poll_telemetry_if_demanded().is_some()
    }

    fn shutdown_and_restore(&mut self) -> Result<(), String> {
        HardwareRuntime::shutdown_and_restore(self).map_err(|e| format!("{e:?}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerError {
    /// The owner shut down or stopped after a panic; the request did not run to completion.
    Stopped,
}

type Job<R> = Box<dyn FnOnce(&mut R) + Send>;

enum Msg<R> {
    Job(Job<R>),
    Interval(Duration),
    Shutdown(Sender<Result<(), String>>),
}

/// Reply to a submitted job; poll it from the UI thread or block on it where acceptable.
#[derive(Debug)]
pub struct Pending<T>(Receiver<T>);

impl<T> Pending<T> {
    pub fn try_take(&self) -> Result<Option<T>, OwnerError> {
        match self.0.try_recv() {
            Ok(value) => Ok(Some(value)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(OwnerError::Stopped),
        }
    }

    pub fn wait(self) -> Result<T, OwnerError> {
        self.0.recv().map_err(|_| OwnerError::Stopped)
    }
}

#[derive(Debug)]
pub struct HardwareOwner<R: OwnedRuntime = HardwareRuntime> {
    tx: Sender<Msg<R>>,
    thread: Option<JoinHandle<()>>,
    running: Arc<std::sync::atomic::AtomicBool>,
}

impl<R: OwnedRuntime> HardwareOwner<R> {
    /// Spawns the owner thread and builds the runtime on it. `R` does not need to be `Send`.
    pub fn spawn<B, N>(build: B, interval: Duration, notify: N) -> io::Result<Self>
    where
        B: FnOnce() -> R + Send + 'static,
        N: Fn() + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let live = Arc::clone(&running);
        let thread = thread::Builder::new()
            .name("preysense-hw-owner".into())
            .spawn(move || {
                run(build, interval, &rx, &notify);
                // Publish termination before waking an idle message loop.
                live.store(false, std::sync::atomic::Ordering::Release);
                notify();
            })?;
        Ok(Self {
            tx,
            thread: Some(thread),
            running,
        })
    }

    /// Queues `f` behind earlier jobs and returns without waiting for telemetry IO.
    /// Returns `Err(OwnerError::Stopped)` if the worker thread has exited.
    pub fn submit<T, F>(&self, f: F) -> Pending<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut R) -> T + Send + 'static,
    {
        let (reply, rx) = mpsc::sync_channel(1);
        let _ = self.tx.send(Msg::Job(Box::new(move |runtime| {
            let _ = reply.send(f(runtime));
        })));
        Pending(rx)
    }

    fn try_submit_detached<F>(&self, f: F) -> Result<(), OwnerError>
    where
        F: FnOnce(&mut R) + Send + 'static,
    {
        self.tx
            .send(Msg::Job(Box::new(f)))
            .map_err(|_| OwnerError::Stopped)
    }

    /// Runs `f` on the owner and blocks for the result. Not for the UI thread's hot path.
    pub fn call<T, F>(&self, f: F) -> Result<T, OwnerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut R) -> T + Send + 'static,
    {
        self.submit(f).wait()
    }

    /// Changes the telemetry cadence; takes effect no later than the new interval from now.
    pub fn set_interval(&self, interval: Duration) {
        let _ = self.tx.send(Msg::Interval(interval));
    }

    pub fn is_running(&self) -> bool {
        self.running.load(std::sync::atomic::Ordering::Acquire)
            && self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Runs `shutdown_and_restore` on the owner after queued jobs, drops the runtime there,
    /// and joins the thread.
    pub fn shutdown(mut self) -> Result<(), String> {
        self.stop()
    }

    fn stop(&mut self) -> Result<(), String> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let (reply, rx) = mpsc::channel();
        let res = match self.tx.send(Msg::Shutdown(reply)) {
            Ok(()) => rx
                .recv()
                .unwrap_or_else(|_| Err("hardware owner stopped during shutdown".into())),
            Err(_) => Err("hardware owner already stopped".into()),
        };
        let _ = thread.join();
        res
    }
}

impl<R: OwnedRuntime> Drop for HardwareOwner<R> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

fn restore<R: OwnedRuntime>(runtime: &mut R) -> Result<(), String> {
    guarded(|| runtime.shutdown_and_restore())
        .unwrap_or_else(|| Err("shutdown_and_restore panicked".into()))
}

fn run<R: OwnedRuntime, B: FnOnce() -> R>(
    build: B,
    mut interval: Duration,
    rx: &Receiver<Msg<R>>,
    notify: &dyn Fn(),
) {
    let Some(mut runtime) = guarded(build) else {
        return;
    };
    let mut next_tick: Option<Instant> = None;
    if !reschedule(&runtime, &mut next_tick) {
        let _ = restore(&mut runtime);
        notify();
        return;
    }
    loop {
        let msg = match next_tick {
            None => rx.recv().ok(),
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Disconnected) => None,
                Err(RecvTimeoutError::Timeout) => {
                    // A late wake must not cause catch-up samples back to back.
                    let started = Instant::now();
                    let Some(produced) = guarded(|| runtime.tick_telemetry()) else {
                        let _ = restore(&mut runtime);
                        notify();
                        return;
                    };
                    if produced {
                        notify();
                    }
                    let now = Instant::now();
                    let next = started + interval;
                    next_tick = Some(if next > now { next } else { now + interval });
                    if !reschedule(&runtime, &mut next_tick) {
                        let _ = restore(&mut runtime);
                        notify();
                        return;
                    }
                    continue;
                }
            },
        };
        match msg {
            None => {
                let _ = restore(&mut runtime);
                return;
            }
            Some(Msg::Job(job)) => {
                if guarded(|| job(&mut runtime)).is_none() {
                    let _ = restore(&mut runtime);
                    notify();
                    return;
                }
            }
            Some(Msg::Interval(d)) => {
                interval = d;
                let cap = Instant::now() + d;
                next_tick = next_tick.map(|at| at.min(cap));
            }
            Some(Msg::Shutdown(reply)) => {
                let res = restore(&mut runtime);
                let _ = guarded(move || drop(runtime));
                let _ = reply.send(res);
                return;
            }
        }
        if !reschedule(&runtime, &mut next_tick) {
            let _ = restore(&mut runtime);
            notify();
            return;
        }
    }
}

/// Ticks immediately when demand appears and idles when it clears. `false` means it panicked.
fn reschedule<R: OwnedRuntime>(runtime: &R, next_tick: &mut Option<Instant>) -> bool {
    match guarded(|| runtime.telemetry_demanded()) {
        Some(false) => *next_tick = None,
        Some(true) => *next_tick = next_tick.or_else(|| Some(Instant::now())),
        None => return false,
    }
    true
}

// The host still has synchronous command transactions. Give those exclusive
// access between samples, without making the window procedure wait for IO.
use std::sync::{Arc, Mutex, TryLockError, Weak};

use preysense_config::logger::BoundedFileLogger;

static OWNER_LOGGER: Mutex<Option<Weak<BoundedFileLogger>>> = Mutex::new(None);

/// Installs a weak reference to the active app logger for diagnostic warnings.
pub(crate) fn install_logger(logger: Arc<BoundedFileLogger>) {
    if let Ok(mut slot) = OWNER_LOGGER.lock() {
        *slot = Some(Arc::downgrade(&logger));
    }
}

fn log_warn(msg: &str) {
    let logger = OWNER_LOGGER
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(Weak::upgrade));
    if let Some(logger) = logger {
        logger.warn(msg);
    }
}

type RuntimeJob = Box<dyn FnOnce(&mut HardwareRuntime) + Send>;

#[derive(Default)]
struct Parked {
    runtime: Option<Box<HardwareRuntime>>,
    jobs: Vec<RuntimeJob>,
    suspended: bool,
    restored: bool,
}

pub struct RuntimeSlot {
    local: Option<Box<HardwareRuntime>>,
    parked: Arc<Mutex<Parked>>,
    jobs: Vec<RuntimeJob>,
    wake: isize,
    owner: Option<HardwareOwner<TelemetryLane>>,
    active: bool,
    failed: bool,
    restored: bool,
}

impl std::fmt::Debug for RuntimeSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeSlot")
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

struct TelemetryLane {
    runtime: Arc<Mutex<Parked>>,
    active: bool,
}

impl OwnedRuntime for TelemetryLane {
    fn telemetry_demanded(&self) -> bool {
        self.active
    }

    fn tick_telemetry(&mut self) -> bool {
        let mut slot = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if !slot.suspended
            && let Some(rt) = slot.runtime.as_mut()
        {
            rt.poll_telemetry_if_demanded();
        }
        // Wake even if a suspend or a demand change suppressed this sample.
        // The UI may have deferred dispatch because the runtime was in use.
        true
    }

    fn shutdown_and_restore(&mut self) -> Result<(), String> {
        let mut slot = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if slot.restored {
            return Ok(());
        }
        if let Some(rt) = slot.runtime.as_mut() {
            let res = rt.shutdown_and_restore().map_err(|e| format!("{e:?}"));
            slot.restored = true;
            res?;
        }
        Ok(())
    }
}

impl RuntimeSlot {
    pub fn new(runtime: Box<HardwareRuntime>) -> Self {
        Self {
            local: Some(runtime),
            parked: Arc::default(),
            owner: None,
            failed: false,
            restored: false,
            active: false,
            jobs: Vec::new(),
            wake: 0,
        }
    }

    pub fn start(&mut self, interval: Duration, wake: isize) -> io::Result<()> {
        self.wake = wake;
        let runtime = Arc::clone(&self.parked);
        self.owner = Some(HardwareOwner::spawn(
            move || TelemetryLane {
                runtime,
                active: false,
            },
            interval,
            move || crate::tray_host::post_tray_wake(wake),
        )?);
        Ok(())
    }

    /// Run read-only work between UI dispatches, serialized with telemetry.
    /// Replacing the receiver makes an older response harmless.
    pub fn query<T: Send + 'static>(
        &mut self,
        f: impl FnOnce(&mut HardwareRuntime) -> T + Send + 'static,
    ) -> Receiver<T> {
        self.transaction(f)
    }

    /// Run an ordered transaction on the owner between UI dispatches.
    pub fn transaction<T: Send + 'static>(
        &mut self,
        f: impl FnOnce(&mut HardwareRuntime) -> T + Send + 'static,
    ) -> Receiver<T> {
        let (tx, rx) = mpsc::channel();
        self.jobs.push(Box::new(move |rt| {
            let _ = tx.send(f(rt));
        }));
        rx
    }

    pub fn park(&mut self, suspended: bool) {
        let Some(rt) = self.local.take() else { return };
        let active = !suspended && rt.telemetry_demanded();
        let work = !self.jobs.is_empty();
        {
            // The worker cannot be performing IO here. Its slot was empty while
            // the event handler had exclusive ownership of the runtime.
            let mut parked = self.parked.lock().unwrap_or_else(|e| e.into_inner());
            parked.runtime = Some(rt);
            parked.suspended = suspended;
            parked.jobs.extend(std::mem::take(&mut self.jobs));
        }
        if active != self.active || work {
            self.active = active;
            if let Some(owner) = &self.owner {
                let wake = self.wake;
                let parked_on_err = Arc::clone(&self.parked);
                if owner
                    .try_submit_detached(move |lane| {
                        lane.active = active;
                        if work {
                            let mut slot = lane.runtime.lock().unwrap_or_else(|e| e.into_inner());
                            let jobs = std::mem::take(&mut slot.jobs);
                            if !slot.suspended
                                && let Some(rt) = slot.runtime.as_mut()
                            {
                                for job in jobs {
                                    job(rt);
                                }
                            } else if !jobs.is_empty() {
                                log_warn(&format!(
                                    "Dropped {} queued hardware job(s) (suspended={}, runtime_present={}).",
                                    jobs.len(),
                                    slot.suspended,
                                    slot.runtime.is_some()
                                ));
                            }
                            drop(slot);
                            crate::tray_host::post_tray_wake(wake);
                        }
                    })
                    .is_err()
                {
                    let mut slot = parked_on_err.lock().unwrap_or_else(|e| e.into_inner());
                    slot.jobs.clear();
                }
            }
        }
    }

    /// Returns `true` when the runtime is currently owned locally on the UI thread
    /// (safe to dereference without panicking).
    pub fn is_locally_owned(&self) -> bool {
        self.local.is_some()
    }

    pub fn try_resume(&mut self) -> bool {
        if self.local.is_some() {
            return true;
        }
        let mut slot = match self.parked.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
        };
        if !slot.jobs.is_empty() && self.owner.is_some() {
            return false;
        }
        self.restored |= slot.restored;
        self.local = slot.runtime.take();
        self.local.is_some()
    }

    /// Returns `true` if `shutdown_and_restore` has already been executed by the owner thread.
    pub fn was_restored(&self) -> bool {
        self.restored
            || self
                .parked
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .restored
    }

    pub fn wake_host(&self) {
        crate::tray_host::post_tray_wake(self.wake);
    }

    pub fn running(&self) -> bool {
        self.owner.as_ref().is_some_and(HardwareOwner::is_running)
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn stop(&mut self) {
        if let Some(owner) = self.owner.take() {
            self.failed = owner.shutdown().is_err();
            self.parked.lock().unwrap_or_else(|e| e.into_inner()).jobs.clear();
            self.jobs.clear();
            self.try_resume();
        }
    }
}

impl std::ops::Deref for RuntimeSlot {
    type Target = Box<HardwareRuntime>;
    fn deref(&self) -> &Self::Target {
        self.local.as_ref().expect("host dispatch owns runtime")
    }
}
impl std::ops::DerefMut for RuntimeSlot {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.local.as_mut().expect("host dispatch owns runtime")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Probe {
        ticks: Mutex<Vec<Instant>>,
        restores: AtomicUsize,
        notifies: AtomicUsize,
        built_on: Mutex<Option<String>>,
        dropped_on: Mutex<Option<String>>,
        panic_on_tick: AtomicBool,
    }

    impl Probe {
        fn ticks(&self) -> usize {
            self.ticks.lock().unwrap().len()
        }
    }

    // `Rc` keeps the fake `!Send`, matching a runtime that must stay on its owner thread.
    struct FakeRuntime {
        probe: Arc<Probe>,
        demanded: bool,
        _not_send: Rc<()>,
    }

    impl OwnedRuntime for FakeRuntime {
        fn telemetry_demanded(&self) -> bool {
            self.demanded
        }

        fn tick_telemetry(&mut self) -> bool {
            assert!(
                !self.probe.panic_on_tick.load(Ordering::SeqCst),
                "tick failure"
            );
            self.probe.ticks.lock().unwrap().push(Instant::now());
            true
        }

        fn shutdown_and_restore(&mut self) -> Result<(), String> {
            self.probe.restores.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Drop for FakeRuntime {
        fn drop(&mut self) {
            *self.probe.dropped_on.lock().unwrap() = thread::current().name().map(str::to_owned);
        }
    }

    fn spawn(probe: &Arc<Probe>, demanded: bool, interval_ms: u64) -> HardwareOwner<FakeRuntime> {
        let build_probe = Arc::clone(probe);
        let notify_probe = Arc::clone(probe);
        HardwareOwner::spawn(
            move || {
                *build_probe.built_on.lock().unwrap() = thread::current().name().map(str::to_owned);
                FakeRuntime {
                    probe: build_probe,
                    demanded,
                    _not_send: Rc::new(()),
                }
            },
            Duration::from_millis(interval_ms),
            move || {
                notify_probe.notifies.fetch_add(1, Ordering::SeqCst);
            },
        )
        .unwrap()
    }

    fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(2));
        }
        cond()
    }

    #[test]
    fn runtime_is_built_used_and_dropped_on_owner_thread() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, false, 10);
        let job_thread = owner
            .call(|_| thread::current().name().map(str::to_owned))
            .unwrap();
        assert_eq!(job_thread.as_deref(), Some("preysense-hw-owner"));
        owner.shutdown().unwrap();
        assert_eq!(
            probe.built_on.lock().unwrap().as_deref(),
            Some("preysense-hw-owner")
        );
        assert_eq!(
            probe.dropped_on.lock().unwrap().as_deref(),
            Some("preysense-hw-owner")
        );
    }

    #[test]
    fn idle_demand_never_ticks() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, false, 5);
        owner.call(|_| ()).unwrap();
        thread::sleep(Duration::from_millis(80));
        assert_eq!(probe.ticks(), 0);
        assert_eq!(probe.notifies.load(Ordering::SeqCst), 0);
        owner.shutdown().unwrap();
    }

    #[test]
    fn ticks_follow_deadline_while_caller_is_blocked() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, true, 20);
        // The caller blocking (as a nested modal loop would) must not stall the owner's cadence.
        thread::sleep(Duration::from_millis(150));
        owner.shutdown().unwrap();
        let ticks = probe.ticks.lock().unwrap().clone();
        assert!(ticks.len() >= 4, "only {} ticks", ticks.len());
        assert!(
            ticks.len() <= 10,
            "{} ticks exceeds the cadence",
            ticks.len()
        );
        for pair in ticks.windows(2) {
            assert!(pair[1] - pair[0] >= Duration::from_millis(15));
        }
        assert!(probe.notifies.load(Ordering::SeqCst) >= ticks.len());
    }

    #[test]
    fn demand_changes_start_and_stop_ticking() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, false, 10);
        owner.call(|rt| rt.demanded = true).unwrap();
        assert!(wait_until(Duration::from_millis(500), || probe.ticks() >= 1));
        assert!(wait_until(Duration::from_millis(500), || probe.ticks() >= 3));
        owner.call(|rt| rt.demanded = false).unwrap();
        let stopped_at = probe.ticks();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(probe.ticks(), stopped_at);
        owner.shutdown().unwrap();
    }

    #[test]
    fn interval_change_shortens_pending_deadline() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, true, 10_000);
        assert!(wait_until(Duration::from_millis(500), || probe.ticks() == 1));
        owner.set_interval(Duration::from_millis(10));
        assert!(wait_until(Duration::from_millis(500), || probe.ticks() >= 3));
        owner.shutdown().unwrap();
    }

    #[test]
    fn submit_does_not_block_and_preserves_order() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, false, 10);
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let first = owner.submit(move |_| gate_rx.recv().is_ok());
        let second = owner.submit(|_| 2);
        assert_eq!(first.try_take(), Ok(None));
        assert_eq!(second.try_take(), Ok(None));
        gate_tx.send(()).unwrap();
        assert_eq!(second.wait(), Ok(2));
        assert_eq!(first.wait(), Ok(true));
        owner.shutdown().unwrap();
    }

    #[test]
    fn shutdown_runs_queued_jobs_then_restores_once() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, true, 10);
        let queued = owner.submit(|rt| rt.probe.restores.load(Ordering::SeqCst));
        owner.shutdown().unwrap();
        assert_eq!(queued.wait(), Ok(0));
        assert_eq!(probe.restores.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn drop_restores_and_joins() {
        let probe = Arc::new(Probe::default());
        drop(spawn(&probe, true, 10));
        assert_eq!(probe.restores.load(Ordering::SeqCst), 1);
        assert!(probe.dropped_on.lock().unwrap().is_some());
    }

    #[test]
    fn panicking_job_restores_and_stops_owner() {
        let probe = Arc::new(Probe::default());
        let owner = spawn(&probe, false, 10);
        let failed = owner.call(|_| -> () { panic!("job failure") });
        assert_eq!(failed, Err(OwnerError::Stopped));
        assert!(wait_until(Duration::from_millis(500), || !owner.is_running()));
        assert_eq!(probe.restores.load(Ordering::SeqCst), 1);
        assert_eq!(owner.call(|_| ()), Err(OwnerError::Stopped));
        assert!(owner.shutdown().is_err());
        assert_eq!(probe.restores.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn panicking_tick_restores_and_stops_owner() {
        let probe = Arc::new(Probe::default());
        probe.panic_on_tick.store(true, Ordering::SeqCst);
        let owner = spawn(&probe, true, 10);
        assert!(wait_until(Duration::from_millis(500), || !owner.is_running()));
        assert_eq!(probe.restores.load(Ordering::SeqCst), 1);
        assert!(probe.notifies.load(Ordering::SeqCst) >= 1);
        assert_eq!(owner.call(|_| ()), Err(OwnerError::Stopped));
    }
}
