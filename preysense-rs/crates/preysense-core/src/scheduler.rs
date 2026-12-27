//! Centralized demand-driven background scheduler.
//!
//! Consolidates recurring work behind a single event-driven condvar wakeup loop
//! (zero threads per feature/sensor/window, zero global `timeBeginPeriod` boost),
//! coalesces dirty debounced tasks, enforces formal `SubsystemLifecycleState`
//! transitions, and sleeps indefinitely when zero active consumers require polling.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use preysense_contracts::{Clock, StartupTier, SubsystemLifecycleState, TelemetryDemand};

/// Stable identifier for a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScheduledTaskId(pub u64);

/// Scheduling policy for a consolidated background task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSchedule {
    /// Fires at most once per `interval_ms` while demand requirements are met.
    Periodic { interval_ms: u64 },
    /// Coalesces repeated `mark_dirty` calls and fires once `debounce_ms` after the latest mark.
    CoalescedDebounced { debounce_ms: u64 },
    /// Fires once at or after `due_ms`.
    OneShot { due_ms: u64 },
}

/// Metadata registered for a task inside `DemandScheduler`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRegistration {
    pub id: ScheduledTaskId,
    pub name: String,
    pub schedule: TaskSchedule,
    /// When non-empty, the task only runs if the active `TelemetryDemand` intersects this mask.
    pub required_demand_any: TelemetryDemand,
    pub next_due_ms: Option<u64>,
    pub dirty: bool,
    pub run_count: u64,
}

/// Tracked subsystem lifecycle entry enforcing formal transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubsystemEntry {
    pub id: String,
    pub tier: StartupTier,
    pub state: SubsystemLifecycleState,
}

/// Error returned on illegal lifecycle transitions or duplicate registration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchedulerError {
    #[error("subsystem '{0}' is not registered")]
    UnknownSubsystem(String),
    #[error("illegal lifecycle transition for '{id}': {from:?} -> {to:?}")]
    IllegalTransition {
        id: String,
        from: SubsystemLifecycleState,
        to: SubsystemLifecycleState,
    },
    #[error("task '{0:?}' is not registered")]
    UnknownTask(ScheduledTaskId),
}

#[derive(Debug, Default)]
struct SchedulerInner {
    next_task_id: u64,
    telemetry_demand: TelemetryDemand,
    tasks: BTreeMap<ScheduledTaskId, TaskRegistration>,
    dirty_coalesced_keys: HashSet<String>,
    named_dirty_map: BTreeMap<String, ScheduledTaskId>,
    subsystems: BTreeMap<String, SubsystemEntry>,
    shutdown: bool,
    wakeup_count: u64,
}

/// Shared demand-driven scheduler consolidating timers, dirty coalescing, and subsystem lifecycles.
#[derive(Debug, Clone)]
pub struct DemandScheduler {
    clock: Arc<dyn Clock>,
    inner: Arc<(Mutex<SchedulerInner>, Condvar)>,
}

impl DemandScheduler {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            inner: Arc::new((Mutex::new(SchedulerInner::default()), Condvar::new())),
        }
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// Registers a managed subsystem starting in `SubsystemLifecycleState::Uninitialized`.
    pub fn register_subsystem(&self, id: impl Into<String>, tier: StartupTier) {
        let id = id.into();
        let mut inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .subsystems
            .entry(id.clone())
            .or_insert(SubsystemEntry {
                id,
                tier,
                state: SubsystemLifecycleState::Uninitialized,
            });
    }

    /// Transitions a subsystem strictly according to `SubsystemLifecycleState::can_transition_to`.
    pub fn transition_subsystem(
        &self,
        id: &str,
        next: SubsystemLifecycleState,
    ) -> Result<(), SchedulerError> {
        let mut inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        let entry = inner
            .subsystems
            .get_mut(id)
            .ok_or_else(|| SchedulerError::UnknownSubsystem(id.to_string()))?;
        if entry.state == next {
            return Ok(());
        }
        if !entry.state.can_transition_to(next) {
            return Err(SchedulerError::IllegalTransition {
                id: id.to_string(),
                from: entry.state,
                to: next,
            });
        }
        entry.state = next;
        Ok(())
    }

    pub fn subsystem_state(&self, id: &str) -> Option<SubsystemLifecycleState> {
        let inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.subsystems.get(id).map(|e| e.state)
    }

    pub fn subsystems_holding_resources(&self) -> Vec<String> {
        let inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .subsystems
            .values()
            .filter(|e| e.state.is_holding_resources())
            .map(|e| e.id.clone())
            .collect()
    }

    /// Registers a consolidated task. Periodic tasks do NOT schedule wakeups while demand is zero.
    pub fn register_task(
        &self,
        name: impl Into<String>,
        schedule: TaskSchedule,
        required_demand_any: TelemetryDemand,
    ) -> ScheduledTaskId {
        let now_ms = self.clock.monotonic_nanos() / 1_000_000;
        let name = name.into();
        let (lock, cv) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.next_task_id += 1;
        let id = ScheduledTaskId(inner.next_task_id);
        let next_due_ms = match schedule {
            TaskSchedule::Periodic { interval_ms } => {
                if demand_satisfied(inner.telemetry_demand, required_demand_any) {
                    Some(now_ms.saturating_add(interval_ms))
                } else {
                    None
                }
            }
            TaskSchedule::CoalescedDebounced { .. } => None,
            TaskSchedule::OneShot { due_ms } => Some(due_ms),
        };
        inner.named_dirty_map.insert(name.clone(), id);
        inner.tasks.insert(
            id,
            TaskRegistration {
                id,
                name,
                schedule,
                required_demand_any,
                next_due_ms,
                dirty: false,
                run_count: 0,
            },
        );
        cv.notify_all();
        id
    }

    /// Updates global telemetry demand, immediately disarming zero-demand periodic tasks.
    pub fn set_telemetry_demand(&self, demand: TelemetryDemand) {
        let now_ms = self.clock.monotonic_nanos() / 1_000_000;
        let (lock, cv) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        if inner.telemetry_demand == demand {
            return;
        }
        inner.telemetry_demand = demand;
        for task in inner.tasks.values_mut() {
            if let TaskSchedule::Periodic { interval_ms } = task.schedule {
                if demand_satisfied(demand, task.required_demand_any) {
                    if task.next_due_ms.is_none() {
                        task.next_due_ms = Some(now_ms.saturating_add(interval_ms));
                    }
                } else {
                    task.next_due_ms = None;
                }
            }
        }
        inner.wakeup_count += 1;
        cv.notify_all();
    }

    pub fn telemetry_demand(&self) -> TelemetryDemand {
        self.inner
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .telemetry_demand
    }

    /// Marks a debounced task dirty (coalescing repeated bursts, e.g., config writes).
    pub fn mark_dirty(&self, name: &str) -> Result<(), SchedulerError> {
        let now_ms = self.clock.monotonic_nanos() / 1_000_000;
        let (lock, cv) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = *inner
            .named_dirty_map
            .get(name)
            .ok_or(SchedulerError::UnknownTask(ScheduledTaskId(0)))?;
        if let Some(task) = inner.tasks.get_mut(&id) {
            task.dirty = true;
            if let TaskSchedule::CoalescedDebounced { debounce_ms } = task.schedule {
                task.next_due_ms = Some(now_ms.saturating_add(debounce_ms));
            }
            inner.dirty_coalesced_keys.insert(name.to_string());
        }
        inner.wakeup_count += 1;
        cv.notify_all();
        Ok(())
    }

    /// Returns the shortest duration until the next task is due, or `None` when completely idle
    /// (allowing zero-wakeup sleep on the condvar).
    pub fn next_wakeup_delay(&self, now_ms: u64) -> Option<Duration> {
        let inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        if inner.shutdown {
            return Some(Duration::ZERO);
        }
        let earliest = inner
            .tasks
            .values()
            .filter(|t| is_task_armed(t, inner.telemetry_demand))
            .filter_map(|t| t.next_due_ms)
            .min()?;
        Some(Duration::from_millis(earliest.saturating_sub(now_ms)))
    }

    /// Returns how many wakeups/dispatches occurred (useful for idle zero-wakeup tests).
    pub fn wakeup_count(&self) -> u64 {
        self.inner
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wakeup_count
    }

    pub fn task_run_count(&self, id: ScheduledTaskId) -> Option<u64> {
        self.inner
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tasks
            .get(&id)
            .map(|t| t.run_count)
    }

    /// Collects and advances all tasks due at `now_ms`, then invokes `runner` outside the lock.
    pub fn tick_due<F>(&self, now_ms: u64, mut runner: F) -> usize
    where
        F: FnMut(ScheduledTaskId, &str),
    {
        let due: Vec<(ScheduledTaskId, String)> = {
            let mut inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            let demand = inner.telemetry_demand;
            let mut ready = Vec::new();
            let mut remove_ids = Vec::new();
            let mut cleared_names = Vec::new();

            for task in inner.tasks.values_mut() {
                if !is_task_armed(task, demand) {
                    continue;
                }
                let Some(due_ms) = task.next_due_ms else {
                    continue;
                };
                if due_ms > now_ms {
                    continue;
                }
                ready.push((task.id, task.name.clone()));
                task.run_count += 1;
                task.dirty = false;
                match task.schedule {
                    TaskSchedule::Periodic { interval_ms } => {
                        task.next_due_ms = Some(now_ms.saturating_add(interval_ms.max(1)));
                    }
                    TaskSchedule::CoalescedDebounced { .. } => {
                        task.next_due_ms = None;
                        cleared_names.push(task.name.clone());
                    }
                    TaskSchedule::OneShot { .. } => {
                        task.next_due_ms = None;
                        remove_ids.push(task.id);
                    }
                }
            }
            for name in cleared_names {
                inner.dirty_coalesced_keys.remove(&name);
            }
            for id in remove_ids {
                if let Some(removed) = inner.tasks.remove(&id) {
                    inner.named_dirty_map.remove(&removed.name);
                }
            }
            ready
        };

        let count = due.len();
        for (id, name) in due {
            // Isolate panicking callbacks so one failure cannot drop remaining due tasks
            // or terminate the shared scheduler thread.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runner(id, &name)));
        }
        count
    }

    /// Signals the background scheduler thread to exit cleanly.
    pub fn request_shutdown(&self) {
        let (lock, cv) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.shutdown = true;
        cv.notify_all();
    }

    /// Spawns a single shared event-driven scheduler thread (never one per feature/sensor).
    pub fn spawn<F>(self, mut runner: F) -> std::io::Result<JoinHandle<()>>
    where
        F: FnMut(ScheduledTaskId, &str) + Send + 'static,
    {
        thread::Builder::new()
            .name("preysense-scheduler".into())
            .spawn(move || {
                loop {
                    let delay = {
                        let (lock, cv) = &*self.inner;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if guard.shutdown {
                                return;
                            }
                            let now_ms = self.clock.monotonic_nanos() / 1_000_000;
                            let earliest = guard
                                .tasks
                                .values()
                                .filter(|t| is_task_armed(t, guard.telemetry_demand))
                                .filter_map(|t| t.next_due_ms)
                                .min();
                            match earliest {
                                Some(due_ms) if due_ms <= now_ms => break None,
                                Some(due_ms) => {
                                    let wait = Duration::from_millis(due_ms.saturating_sub(now_ms));
                                    let (g, _) = cv
                                        .wait_timeout(guard, wait)
                                        .unwrap_or_else(|e| e.into_inner());
                                    guard = g;
                                    break Some(());
                                }
                                None => {
                                    // Zero active consumers: block indefinitely with zero wakeups.
                                    guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                                }
                            }
                        }
                    };
                    if delay.is_none() {
                        let run_ms = self.clock.monotonic_nanos() / 1_000_000;
                        self.tick_due(run_ms, &mut runner);
                    }
                }
            })
    }
}

const fn demand_satisfied(active: TelemetryDemand, required_any: TelemetryDemand) -> bool {
    required_any.is_empty() || (active.0 & required_any.0) != 0
}

const fn is_task_armed(task: &TaskRegistration, active_demand: TelemetryDemand) -> bool {
    match task.schedule {
        TaskSchedule::Periodic { .. } => {
            task.next_due_ms.is_some() && demand_satisfied(active_demand, task.required_demand_any)
        }
        TaskSchedule::CoalescedDebounced { .. } => task.dirty && task.next_due_ms.is_some(),
        TaskSchedule::OneShot { .. } => task.next_due_ms.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::FakeClock;

    #[test]
    fn idle_scheduler_has_no_wakeup_and_stops_when_demand_released() {
        let clock = Arc::new(FakeClock::new(0, 1_700_000_000_000));
        let sched = DemandScheduler::new(clock.clone());
        let poll_id = sched.register_task(
            "telemetry-poll",
            TaskSchedule::Periodic { interval_ms: 1000 },
            TelemetryDemand::MAIN_WINDOW.union(TelemetryDemand::FAN_CONTROLLER),
        );

        assert_eq!(sched.next_wakeup_delay(0), None);
        let mut ran = Vec::new();
        assert_eq!(sched.tick_due(10_000, |id, _| ran.push(id)), 0);
        assert!(ran.is_empty());

        sched.set_telemetry_demand(TelemetryDemand::MAIN_WINDOW);
        assert_eq!(
            sched.next_wakeup_delay(0),
            Some(Duration::from_millis(1000))
        );
        assert_eq!(sched.tick_due(999, |id, _| ran.push(id)), 0);
        assert_eq!(sched.tick_due(1000, |id, _| ran.push(id)), 1);
        assert_eq!(ran, vec![poll_id]);
        assert_eq!(sched.task_run_count(poll_id), Some(1));

        sched.set_telemetry_demand(TelemetryDemand::NONE);
        assert_eq!(sched.next_wakeup_delay(2000), None);
        assert_eq!(sched.tick_due(5000, |id, _| ran.push(id)), 0);
    }

    #[test]
    fn coalesced_dirty_task_collapses_burst_into_single_run() {
        let clock = Arc::new(FakeClock::new(0, 1_700_000_000_000));
        let sched = DemandScheduler::new(clock.clone());
        let save_id = sched.register_task(
            "config-save",
            TaskSchedule::CoalescedDebounced { debounce_ms: 250 },
            TelemetryDemand::NONE,
        );

        sched.mark_dirty("config-save").unwrap();
        clock.advance_ms(100);
        sched.mark_dirty("config-save").unwrap();
        clock.advance_ms(100);
        sched.mark_dirty("config-save").unwrap();

        let mut runs = 0;
        assert_eq!(sched.tick_due(400, |_, _| runs += 1), 0);
        assert_eq!(sched.tick_due(450, |_, _| runs += 1), 1);
        assert_eq!(runs, 1);
        assert_eq!(sched.task_run_count(save_id), Some(1));
        assert_eq!(sched.next_wakeup_delay(500), None);
    }

    #[test]
    fn subsystem_lifecycle_enforces_valid_transitions() {
        let clock = Arc::new(FakeClock::new(0, 0));
        let sched = DemandScheduler::new(clock);
        sched.register_subsystem("overlay", StartupTier::OnDemand);
        assert_eq!(
            sched.subsystem_state("overlay"),
            Some(SubsystemLifecycleState::Uninitialized)
        );
        assert!(
            sched
                .transition_subsystem("overlay", SubsystemLifecycleState::Active)
                .is_err()
        );
        sched
            .transition_subsystem("overlay", SubsystemLifecycleState::Starting)
            .unwrap();
        sched
            .transition_subsystem("overlay", SubsystemLifecycleState::Active)
            .unwrap();
        assert_eq!(sched.subsystems_holding_resources(), vec!["overlay"]);
        sched
            .transition_subsystem("overlay", SubsystemLifecycleState::Suspended)
            .unwrap();
        sched
            .transition_subsystem("overlay", SubsystemLifecycleState::Stopped)
            .unwrap();
        assert!(sched.subsystems_holding_resources().is_empty());
    }

    #[test]
    fn spawned_scheduler_refreshes_now_after_idle_and_survives_callback_panic() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let clock = Arc::new(FakeClock::new(0, 1_700_000_000_000));
        let sched = DemandScheduler::new(clock.clone());
        let first = sched.register_task(
            "panic-first",
            TaskSchedule::CoalescedDebounced { debounce_ms: 10 },
            TelemetryDemand::NONE,
        );
        let second = sched.register_task(
            "after-panic",
            TaskSchedule::CoalescedDebounced { debounce_ms: 10 },
            TelemetryDemand::NONE,
        );

        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = ran.clone();
        let handle = sched
            .clone()
            .spawn(move |_, name| {
                if name == "panic-first" {
                    panic!("simulated callback panic");
                }
                ran_clone.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();

        // Advance clock dramatically while the worker thread sleeps idle at t = 0.
        std::thread::sleep(Duration::from_millis(20));
        clock.advance_ms(600_000);
        sched.mark_dirty("panic-first").unwrap();
        sched.mark_dirty("after-panic").unwrap();
        // Advance past the 10 ms debounce (far less than the 600 s idle gap).
        clock.advance_ms(20);
        // Trigger a condvar wakeup so the worker re-evaluates with the FakeClock advanced.
        sched.set_telemetry_demand(TelemetryDemand::MAIN_WINDOW);

        for _ in 0..100 {
            if ran.load(Ordering::SeqCst) >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        sched.request_shutdown();
        handle.join().unwrap();
        assert_eq!(sched.task_run_count(first), Some(1));
        assert_eq!(sched.task_run_count(second), Some(1));
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }
}
