//! Latest-value coalescing background worker matching
//! `PreySense.Frontend/Services/LatestBackgroundWorker.cs`.
//!
//! Runs at most one operation at a time, merges queued updates in place so bursts
//! never build a backlog, keeps zero threads alive when idle, isolates panics via
//! `catch_unwind`, exposes cooperative cancellation, and joins cleanly on `Drop`.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Cooperative cancellation token passed to cancellable worker closures.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

type ExecuteFn<T> = Arc<dyn Fn(T, &CancellationToken) + Send + Sync>;
type MergeFn<T> = Arc<dyn Fn(T, T) -> T + Send + Sync>;
type PanicCallback = Arc<dyn Fn(&str) + Send + Sync>;

struct WorkerState<T> {
    pending: Option<T>,
    running: bool,
    active_worker_id: u64,
    stopped: bool,
    drain_pending: bool,
    join: Option<JoinHandle<()>>,
    on_panic: Option<PanicCallback>,
}

struct Shared<T> {
    state: Mutex<WorkerState<T>>,
    wake: Condvar,
    cancel: CancellationToken,
    execute: ExecuteFn<T>,
    merge: MergeFn<T>,
}

impl<T> Shared<T> {
    fn report_panic(&self, message: &str) {
        let cb = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_panic
            .clone();
        if let Some(cb) = cb {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(message)));
        }
    }
}

/// Serializes asynchronous updates on demand, coalescing pending values via `merge`.
pub struct LatestBackgroundWorker<T: Send + 'static> {
    inner: Arc<Shared<T>>,
}

impl<T: Send + 'static> core::fmt::Debug for LatestBackgroundWorker<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LatestBackgroundWorker")
            .field("running", &self.is_running())
            .field("stopped", &self.is_stopped())
            .field("has_pending", &self.has_pending())
            .field("cancelled", &self.cancel_token().is_cancelled())
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> LatestBackgroundWorker<T> {
    /// Creates a worker matching `LatestBackgroundWorker<T>(execute, merge)`.
    pub fn new<E, M>(execute: E, merge: M) -> Self
    where
        E: Fn(T) + Send + Sync + 'static,
        M: Fn(T, T) -> T + Send + Sync + 'static,
    {
        Self::with_cancel(move |value, _token| execute(value), merge)
    }

    /// Creates a worker whose `execute` closure receives a cooperative [`CancellationToken`].
    pub fn with_cancel<E, M>(execute: E, merge: M) -> Self
    where
        E: Fn(T, &CancellationToken) + Send + Sync + 'static,
        M: Fn(T, T) -> T + Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(Shared {
                state: Mutex::new(WorkerState {
                    pending: None,
                    running: false,
                    active_worker_id: 0,
                    stopped: false,
                    drain_pending: false,
                    join: None,
                    on_panic: None,
                }),
                wake: Condvar::new(),
                cancel: CancellationToken::default(),
                execute: Arc::new(execute),
                merge: Arc::new(merge),
            }),
        }
    }

    /// Installs a panic observer invoked when `execute` or `merge` panics.
    pub fn set_on_panic<F>(&self, callback: F)
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_panic = Some(Arc::new(callback));
    }

    /// Returns a cloneable handle to the cooperative cancellation token.
    pub fn cancel_token(&self) -> CancellationToken {
        self.inner.cancel.clone()
    }

    pub fn is_running(&self) -> bool {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .running
    }

    pub fn is_stopped(&self) -> bool {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopped
    }

    pub fn has_pending(&self) -> bool {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .is_some()
    }

    /// Enqueues `request`, merging with any unstarted pending item.
    /// Returns `false` if the worker is stopped, `merge` panicked, or thread spawn failed.
    /// If `merge` panics, both consumed values are dropped, the lock stays unpoisoned,
    /// the panic is reported via `on_panic`, and the worker remains usable.
    pub fn submit(&self, request: T) -> bool {
        let mut prev_join: Option<JoinHandle<()>> = None;
        let accepted = {
            let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped {
                return false;
            }
            let next = match st.pending.take() {
                Some(prev) => {
                    match catch_unwind(AssertUnwindSafe(|| (self.inner.merge)(prev, request))) {
                        Ok(merged) => merged,
                        Err(payload) => {
                            let msg = panic_payload_message(payload.as_ref());
                            drop(st);
                            self.inner.report_panic(&msg);
                            return false;
                        }
                    }
                }
                None => request,
            };
            st.pending = Some(next);
            if st.running {
                true
            } else {
                prev_join = st.join.take();
                let worker_id = st.active_worker_id.wrapping_add(1);
                st.active_worker_id = worker_id;
                st.running = true;
                let shared = Arc::clone(&self.inner);
                match thread::Builder::new()
                    .name("PreySense.LatestWorker".to_owned())
                    .spawn(move || drain_loop(shared, worker_id))
                {
                    Ok(handle) => {
                        st.join = Some(handle);
                        true
                    }
                    Err(_) => {
                        st.running = false;
                        st.pending = None;
                        self.inner.wake.notify_all();
                        false
                    }
                }
            }
        };
        if let Some(handle) = prev_join {
            let _ = handle.join();
        }
        accepted
    }

    /// Non-blocking cancellation discarding any unstarted pending item.
    pub fn cancel(&self) {
        self.stop(false);
    }

    /// Stops accepting new submissions without blocking for thread exit.
    /// When `drain_pending` is `false`, cancels the token and clears unstarted work.
    pub fn stop(&self, drain_pending: bool) {
        let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.stopped {
            st.drain_pending &= drain_pending;
        } else {
            st.stopped = true;
            st.drain_pending = drain_pending;
        }
        if !st.drain_pending {
            st.pending = None;
            self.inner.cancel.cancel();
        }
        self.inner.wake.notify_all();
    }

    /// Stops accepting new submissions and joins the active worker thread (if any).
    pub fn stop_and_join(&self, drain_pending: bool) {
        let handle = {
            let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped {
                st.drain_pending &= drain_pending;
            } else {
                st.stopped = true;
                st.drain_pending = drain_pending;
            }
            if !st.drain_pending {
                st.pending = None;
                self.inner.cancel.cancel();
            }
            self.inner.wake.notify_all();
            match st.join.take() {
                Some(h) if h.thread().id() == thread::current().id() => {
                    // Avoid self-deadlock when called re-entrantly from inside `execute`.
                    st.join = Some(h);
                    None
                }
                other => other,
            }
        };
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Blocks until the worker has no active execution thread.
    pub fn wait_idle(&self) {
        let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        while st.running {
            st = self.inner.wake.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Waits up to `timeout` for the worker to become idle; returns `true` when idle.
    pub fn wait_idle_timeout(&self, timeout: Duration) -> bool {
        let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = std::time::Instant::now().checked_add(timeout);
        while st.running {
            let Some(deadline) = deadline else {
                st = self.inner.wake.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, _) = self
                .inner
                .wake
                .wait_timeout(st, remaining)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
        true
    }
}

impl<T: Send + 'static> Drop for LatestBackgroundWorker<T> {
    fn drop(&mut self) {
        self.stop_and_join(false);
    }
}

struct RunningResetGuard<T> {
    shared: Arc<Shared<T>>,
    worker_id: u64,
    active: bool,
}

impl<T> Drop for RunningResetGuard<T> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.active_worker_id == self.worker_id {
            st.running = false;
            self.shared.wake.notify_all();
        }
    }
}

fn drain_loop<T>(shared: Arc<Shared<T>>, worker_id: u64) {
    let mut guard = RunningResetGuard {
        shared: Arc::clone(&shared),
        worker_id,
        active: true,
    };
    loop {
        let request = {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped && !st.drain_pending {
                if st.active_worker_id == worker_id {
                    st.running = false;
                    shared.wake.notify_all();
                }
                guard.active = false;
                return;
            }
            let Some(next) = st.pending.take() else {
                if st.active_worker_id == worker_id {
                    st.running = false;
                    shared.wake.notify_all();
                }
                guard.active = false;
                return;
            };
            next
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            (shared.execute)(request, &shared.cancel);
        }));
        if let Err(payload) = outcome {
            shared.report_panic(&panic_payload_message(payload.as_ref()));
        }
    }
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn coalesces_bursts_into_single_follow_up_execution() {
        let first_entered = Arc::new(Barrier::new(2));
        let release_first = Arc::new(Barrier::new(2));
        let executed = Arc::new(Mutex::new(Vec::<Vec<u32>>::new()));

        let fe = Arc::clone(&first_entered);
        let rf = Arc::clone(&release_first);
        let ex = Arc::clone(&executed);
        let worker = LatestBackgroundWorker::new(
            move |batch: Vec<u32>| {
                if batch == vec![1] {
                    fe.wait();
                    rf.wait();
                }
                ex.lock().unwrap().push(batch);
            },
            |mut prev, mut next| {
                prev.append(&mut next);
                prev
            },
        );

        assert!(worker.submit(vec![1]));
        first_entered.wait();

        // Burst while item 1 is executing merges into a single follow-up batch.
        assert!(worker.submit(vec![2]));
        assert!(worker.submit(vec![3]));
        assert!(worker.submit(vec![4]));
        assert!(worker.has_pending());

        release_first.wait();
        worker.wait_idle();
        assert!(!worker.is_running());
        assert!(!worker.has_pending());
        assert_eq!(*executed.lock().unwrap(), vec![vec![1], vec![2, 3, 4]]);
    }

    #[test]
    fn isolates_panics_in_execute_and_merge() {
        let panic_msgs = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::new(Mutex::new(Vec::<u32>::new()));
        let first_entered = Arc::new(Barrier::new(2));
        let release_first = Arc::new(Barrier::new(2));

        let fe = Arc::clone(&first_entered);
        let rf = Arc::clone(&release_first);
        let sn = Arc::clone(&seen);
        let worker = LatestBackgroundWorker::new(
            move |v: u32| {
                if v == 1 {
                    fe.wait();
                    rf.wait();
                }
                if v == 2 {
                    panic!("boom execute");
                }
                sn.lock().unwrap().push(v);
            },
            |prev, next| {
                if next == 99 {
                    panic!("boom merge");
                }
                let _ = prev;
                next
            },
        );
        let pm = Arc::clone(&panic_msgs);
        worker.set_on_panic(move |msg| pm.lock().unwrap().push(msg.to_owned()));

        assert!(worker.submit(1));
        first_entered.wait();
        assert!(worker.submit(2)); // queued for execute -> panics with "boom execute"
        release_first.wait();
        worker.wait_idle();

        // Now block on 3 so 4 is pending when merge(4, 99) panics.
        let second_entered = Arc::new(Barrier::new(2));
        let release_second = Arc::new(Barrier::new(2));
        let se = Arc::clone(&second_entered);
        let rs = Arc::clone(&release_second);
        let sn2 = Arc::clone(&seen);
        let pm2 = Arc::clone(&panic_msgs);
        let merge_worker = LatestBackgroundWorker::new(
            move |v: u32| {
                if v == 3 {
                    se.wait();
                    rs.wait();
                }
                sn2.lock().unwrap().push(v);
            },
            |prev, next| {
                if next == 99 {
                    panic!("boom merge");
                }
                let _ = prev;
                next
            },
        );
        merge_worker.set_on_panic(move |msg| pm2.lock().unwrap().push(msg.to_owned()));
        assert!(merge_worker.submit(3));
        second_entered.wait();
        assert!(merge_worker.submit(4));
        assert!(!merge_worker.submit(99)); // merge panic isolated and returns false
        release_second.wait();
        merge_worker.wait_idle();

        assert!(worker.submit(5));
        worker.wait_idle();
        assert!(merge_worker.submit(6));
        merge_worker.wait_idle();

        assert_eq!(*seen.lock().unwrap(), vec![1, 3, 5, 6]);
        let msgs = panic_msgs.lock().unwrap().clone();
        assert!(msgs.iter().any(|m| m.contains("boom execute")));
        assert!(msgs.iter().any(|m| m.contains("boom merge")));
    }

    #[test]
    fn supports_drain_stop_cancel_token_and_drop_join() {
        // Drain stop executes merged pending work before returning.
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let ran = Arc::new(Mutex::new(Vec::<u32>::new()));
        let e = Arc::clone(&entered);
        let r = Arc::clone(&release);
        let out = Arc::clone(&ran);
        let drain_worker = LatestBackgroundWorker::new(
            move |v: u32| {
                if v == 1 {
                    e.wait();
                    r.wait();
                }
                out.lock().unwrap().push(v);
            },
            |_, next| next,
        );
        assert!(drain_worker.submit(1));
        entered.wait();
        assert!(drain_worker.submit(2));
        assert!(drain_worker.submit(3));
        release.wait();
        drain_worker.stop_and_join(true);
        assert!(!drain_worker.submit(4));
        assert_eq!(*ran.lock().unwrap(), vec![1, 3]);

        // Drop cancels token and joins active worker cleanly before returning.
        let started = Arc::new(Barrier::new(2));
        let finished = Arc::new(AtomicBool::new(false));
        let s = Arc::clone(&started);
        let f = Arc::clone(&finished);
        let worker = LatestBackgroundWorker::with_cancel(
            move |_v: u32, token: &CancellationToken| {
                s.wait();
                while !token.is_cancelled() {
                    thread::yield_now();
                }
                f.store(true, Ordering::Release);
            },
            |_, next| next,
        );
        assert!(worker.submit(10));
        started.wait();
        drop(worker);
        assert!(finished.load(Ordering::Acquire));
    }

    #[test]
    fn reentrant_submit_inside_execute_completes_without_deadlock() {
        let seen = Arc::new(Mutex::new(Vec::<u32>::new()));
        let worker: Arc<Mutex<Option<Arc<LatestBackgroundWorker<u32>>>>> =
            Arc::new(Mutex::new(None));
        let w_ref = Arc::clone(&worker);
        let s = Arc::clone(&seen);
        let created = Arc::new(LatestBackgroundWorker::new(
            move |v: u32| {
                s.lock().unwrap().push(v);
                if v == 1
                    && let Some(w) = w_ref.lock().unwrap().clone()
                {
                    assert!(w.submit(2));
                }
            },
            |_, next| next,
        ));
        *worker.lock().unwrap() = Some(Arc::clone(&created));
        assert!(created.submit(1));
        created.wait_idle();
        assert_eq!(*seen.lock().unwrap(), vec![1, 2]);
        *worker.lock().unwrap() = None;
    }

    #[test]
    fn stale_running_guard_stop_monotonicity_and_reentrant_stop_are_safe() {
        let shared = Arc::new(Shared::<u32> {
            state: Mutex::new(WorkerState {
                pending: None,
                running: true,
                active_worker_id: 2,
                stopped: false,
                drain_pending: false,
                join: None,
                on_panic: None,
            }),
            wake: Condvar::new(),
            cancel: CancellationToken::default(),
            execute: Arc::new(|_, _| {}),
            merge: Arc::new(|_, next| next),
        });
        // Dropping a stale guard from worker 1 must not clear worker 2's running flag.
        drop(RunningResetGuard {
            shared: Arc::clone(&shared),
            worker_id: 1,
            active: true,
        });
        assert!(shared.state.lock().unwrap().running);
        // Dropping the matching guard clears running.
        drop(RunningResetGuard {
            shared: Arc::clone(&shared),
            worker_id: 2,
            active: true,
        });
        assert!(!shared.state.lock().unwrap().running);

        // stop(false) followed by stop(true) stays non-draining and wait_idle_timeout(MAX) is safe.
        let worker = LatestBackgroundWorker::new(|_: u32| {}, |_, next| next);
        assert!(worker.wait_idle_timeout(Duration::MAX));
        worker.stop(false);
        worker.stop(true);
        assert!(worker.is_stopped());
        assert!(!worker.inner.state.lock().unwrap().drain_pending);

        // Re-entrant stop_and_join from inside execute does not self-deadlock.
        let holder: Arc<Mutex<Option<Arc<LatestBackgroundWorker<u32>>>>> =
            Arc::new(Mutex::new(None));
        let h_ref = Arc::clone(&holder);
        let ran = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&ran);
        let self_stop = Arc::new(LatestBackgroundWorker::new(
            move |_| {
                if let Some(w) = h_ref.lock().unwrap().clone() {
                    w.stop_and_join(false);
                }
                r.store(true, Ordering::Release);
            },
            |_, next| next,
        ));
        *holder.lock().unwrap() = Some(Arc::clone(&self_stop));
        assert!(self_stop.submit(1));
        self_stop.wait_idle();
        assert!(ran.load(Ordering::Acquire));
        *holder.lock().unwrap() = None;
    }
}
