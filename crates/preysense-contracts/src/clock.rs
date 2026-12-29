use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Monotonic time and wall-clock abstraction for deterministic testing.
pub trait Clock: Send + Sync + std::fmt::Debug {
    fn monotonic_nanos(&self) -> u64;
    fn unix_millis(&self) -> u64;
}

#[derive(Debug)]
pub struct SystemClock {
    origin: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn monotonic_nanos(&self) -> u64 {
        self.origin.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    fn unix_millis(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64
    }
}

#[derive(Debug)]
pub struct FakeClock {
    monotonic_ns: AtomicU64,
    unix_ms: AtomicU64,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new(0, 1_700_000_000_000)
    }
}

impl FakeClock {
    pub fn new(initial_monotonic_ns: u64, initial_unix_ms: u64) -> Self {
        Self {
            monotonic_ns: AtomicU64::new(initial_monotonic_ns),
            unix_ms: AtomicU64::new(initial_unix_ms),
        }
    }

    pub fn advance_ms(&self, ms: u64) {
        self.monotonic_ns
            .fetch_add(ms.saturating_mul(1_000_000), Ordering::AcqRel);
        self.unix_ms.fetch_add(ms, Ordering::AcqRel);
    }
}

impl Clock for FakeClock {
    fn monotonic_nanos(&self) -> u64 {
        self.monotonic_ns.load(Ordering::Acquire)
    }

    fn unix_millis(&self) -> u64 {
        self.unix_ms.load(Ordering::Acquire)
    }
}
