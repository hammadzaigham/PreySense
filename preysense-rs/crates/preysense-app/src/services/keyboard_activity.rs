//! OS keyboard/user idle tracking and physical scan-code transition deduplication
//! matching `PreySense.Core/Input/KeyboardActivity.cs`.
//!
//! Uses `GetLastInputInfo` + `GetTickCount64` behind the pluggable `InputClock`
//! trait for wrap-around-free idle millisecond math, idle backlight timeout
//! detection, `reset_on_wake()`, and deterministic unit tests.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use preysense_platform::windows::Win32::System::SystemInformation::GetTickCount64;
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, LASTINPUTINFO,
};

use crate::hotkey_codes::PREDATOR_SCAN_CODE;

/// Missed key-up recovery timeout in milliseconds matching `KeyboardActivity.HoldRecoveryTimeoutMs`.
pub const HOLD_RECOVERY_TIMEOUT_MS: u64 = 5000;
/// Fake Left-Ctrl scan code emitted by Windows for AltGr chords.
pub const ALT_GR_FAKE_CTRL_SCAN_CODE: u32 = 0x21D;
/// `LLKHF_INJECTED` (`0x10`) matching C# `KeyboardHook` injected-key filtering.
pub const KBD_LL_FLAG_INJECTED: u32 = 0x10;

/// Returns `true` when a `WH_KEYBOARD_LL` flags field marks a software-injected event.
pub const fn is_injected_ll_flags(flags: u32) -> bool {
    (flags & KBD_LL_FLAG_INJECTED) != 0
}
/// Total held-key recovery slots (`0x000..0x0FF` base, `0x100..0x1FF` extended, `0x200..0x2FF` VK).
const HELD_SCAN_SLOT_COUNT: usize = 768;

type PlainSubscriber = Arc<dyn Fn() + Send + Sync>;
type DetailSubscriber = Arc<dyn Fn(u32, bool, u32) + Send + Sync>;
type ScanSubscriber = Arc<dyn Fn(u32, bool) + Send + Sync>;

/// Abstraction over Win32 `GetLastInputInfo` and `GetTickCount64` for deterministic testing.
pub trait InputClock: Send + Sync {
    /// Returns the 32-bit `LASTINPUTINFO.dwTime` tick (matching Win32 `GetTickCount` domain),
    /// or `None` if the OS call fails.
    fn last_input_tick_ms(&self) -> Option<u32>;
    /// Returns the monotonic 64-bit tick count (`GetTickCount64` domain).
    fn tick_count_ms(&self) -> u64;
}

/// Production Win32 clock backed by `GetLastInputInfo` and `GetTickCount64`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32InputClock;

impl InputClock for Win32InputClock {
    fn last_input_tick_ms(&self) -> Option<u32> {
        let mut info = LASTINPUTINFO {
            cbSize: core::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is initialized with the exact `LASTINPUTINFO` struct size.
        let ok = unsafe { GetLastInputInfo(&mut info) };
        if ok.as_bool() {
            Some(info.dwTime)
        } else {
            None
        }
    }

    fn tick_count_ms(&self) -> u64 {
        // SAFETY: `GetTickCount64` has no preconditions and never fails.
        unsafe { GetTickCount64() }
    }
}

/// Computes elapsed milliseconds from a 32-bit `LASTINPUTINFO.dwTime` tick relative
/// to a 64-bit monotonic `GetTickCount64` timestamp without 49.7-day wrap-around bugs.
///
/// When `now_ms` wraps past `u32::MAX`, `wrapping_sub` recovers the exact elapsed interval.
/// If `now_ms < elapsed` (e.g. a slightly skewed future `dwTime` shortly after boot), clamps to `0`.
pub const fn elapsed_since_u32_tick_ms(now_ms: u64, last_input_tick: u32) -> u64 {
    let delta = (now_ms as u32).wrapping_sub(last_input_tick) as u64;
    if delta > now_ms { 0 } else { delta }
}

/// Outcome returned when processing a keyboard transition through `KeyboardActivityMonitor`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyTransitionOutcome {
    pub published_physical: bool,
    pub published_built_in: bool,
    pub masked_scan: u32,
    pub extended: bool,
    pub vk_code: u32,
}

#[derive(Default)]
struct Subscribers {
    next_token: u64,
    key_down: Vec<(u64, PlainSubscriber)>,
    built_in_key_down_details: Vec<(u64, DetailSubscriber)>,
    physical_key_scan_down: Vec<(u64, ScanSubscriber)>,
    physical_key_event_down: Vec<(u64, DetailSubscriber)>,
}

/// Tracks OS idle duration, built-in keyboard wake isolation, held scan-code recovery,
/// and subscriber dispatch with `catch_unwind` isolation.
pub struct KeyboardActivityMonitor<C: InputClock = Win32InputClock> {
    clock: C,
    last_key_tick_ms: AtomicU64,
    wake_floor_ms: AtomicU64,
    active_scan_hooks: AtomicUsize,
    built_in_wake_isolation_active: AtomicBool,
    // Stores `(tick_ms | 1)` while a physical scan slot is held so missed key-ups recover.
    held_scan_slots: Box<[AtomicU64; HELD_SCAN_SLOT_COUNT]>,
    subscribers: Mutex<Subscribers>,
}

impl<C: InputClock + core::fmt::Debug> core::fmt::Debug for KeyboardActivityMonitor<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KeyboardActivityMonitor")
            .field("clock", &self.clock)
            .field(
                "last_key_tick_ms",
                &self.last_key_tick_ms.load(Ordering::Acquire),
            )
            .field("wake_floor_ms", &self.wake_floor_ms.load(Ordering::Acquire))
            .field(
                "active_scan_hooks",
                &self.active_scan_hooks.load(Ordering::Acquire),
            )
            .field(
                "built_in_wake_isolation_active",
                &self.built_in_wake_isolation_active.load(Ordering::Acquire),
            )
            .finish_non_exhaustive()
    }
}

impl Default for KeyboardActivityMonitor<Win32InputClock> {
    fn default() -> Self {
        Self::new(Win32InputClock)
    }
}

impl<C: InputClock> KeyboardActivityMonitor<C> {
    /// Creates a new monitor anchored to `clock.tick_count_ms()`.
    pub fn new(clock: C) -> Self {
        let initial_tick = clock.tick_count_ms();
        Self {
            clock,
            last_key_tick_ms: AtomicU64::new(initial_tick),
            wake_floor_ms: AtomicU64::new(0),
            active_scan_hooks: AtomicUsize::new(0),
            built_in_wake_isolation_active: AtomicBool::new(false),
            held_scan_slots: Box::new(core::array::from_fn(|_| AtomicU64::new(0))),
            subscribers: Mutex::new(Subscribers::default()),
        }
    }

    /// Borrows the underlying clock/input reader.
    pub const fn clock(&self) -> &C {
        &self.clock
    }

    /// 32-bit projection of the last real key-down tick matching `KeyboardActivity.LastKeyTick`.
    pub fn last_key_tick_u32(&self) -> u32 {
        self.last_key_tick_ms.load(Ordering::Acquire) as u32
    }

    /// Monotonic 64-bit tick of the last real key-down (or wake reset).
    pub fn last_key_tick_ms(&self) -> u64 {
        self.last_key_tick_ms.load(Ordering::Acquire)
    }

    pub fn has_active_scan_hook(&self) -> bool {
        self.active_scan_hooks.load(Ordering::Acquire) > 0
    }

    pub fn is_built_in_wake_isolation_active(&self) -> bool {
        self.built_in_wake_isolation_active.load(Ordering::Acquire)
    }

    pub fn register_scan_hook(&self) {
        self.active_scan_hooks.fetch_add(1, Ordering::AcqRel);
    }

    pub fn unregister_scan_hook(&self) {
        let _ = self
            .active_scan_hooks
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                Some(count.saturating_sub(1))
            });
    }

    pub fn set_built_in_wake_isolation_active(&self, active: bool) {
        let prev = self
            .built_in_wake_isolation_active
            .swap(active, Ordering::AcqRel);
        if prev != active {
            self.reset_held_scan_keys();
        }
    }

    /// Clears all held scan-code slots so keys pressed across suspend/mode changes never stick.
    pub fn reset_held_scan_keys(&self) {
        for slot in self.held_scan_slots.iter() {
            slot.store(0, Ordering::Release);
        }
    }

    /// Resets idle timers and held-key state after system wake so pre-sleep inactivity
    /// does not immediately trigger an idle backlight timeout.
    pub fn reset_on_wake(&self) {
        let now = self.clock.tick_count_ms();
        self.wake_floor_ms.fetch_max(now, Ordering::AcqRel);
        self.last_key_tick_ms.fetch_max(now, Ordering::AcqRel);
        self.reset_held_scan_keys();
    }

    /// Records user keyboard activity at the current monotonic tick.
    pub fn note_activity(&self) {
        let now = self.clock.tick_count_ms();
        self.last_key_tick_ms.fetch_max(now, Ordering::AcqRel);
    }

    /// Computes total idle duration in milliseconds using `GetLastInputInfo` + `GetTickCount64`
    /// clamped by `note_activity()` and `reset_on_wake()`.
    ///
    /// Falls back to key-down / wake idle time when `last_input_tick_ms()` returns `None`.
    pub fn idle_duration_ms(&self) -> u64 {
        // Query `last_input_tick_ms` before `tick_count_ms` so the OS tick never runs ahead.
        let last_os = self.clock.last_input_tick_ms();
        let now = self.clock.tick_count_ms();
        let floor = self
            .last_key_tick_ms
            .load(Ordering::Acquire)
            .max(self.wake_floor_ms.load(Ordering::Acquire));
        let since_floor = now.saturating_sub(floor);
        match last_os {
            Some(last_tick) => elapsed_since_u32_tick_ms(now, last_tick).min(since_floor),
            None => since_floor,
        }
    }

    /// Computes key-down-only idle duration in milliseconds (ignoring mouse movement/clicks),
    /// matching keyboard backlight idle tracking in `ProductionHardwareService.cs`.
    pub fn key_idle_duration_ms(&self) -> u64 {
        let now = self.clock.tick_count_ms();
        let floor = self
            .last_key_tick_ms
            .load(Ordering::Acquire)
            .max(self.wake_floor_ms.load(Ordering::Acquire));
        now.saturating_sub(floor)
    }

    /// Returns `true` when overall OS idle time has reached `timeout`.
    /// A zero `timeout` disables idle detection and returns `false`.
    pub fn is_backlight_idle_timed_out(&self, timeout: Duration) -> bool {
        if timeout.is_zero() {
            return false;
        }
        let threshold_ms = timeout.as_millis().min(u64::MAX as u128) as u64;
        self.idle_duration_ms() >= threshold_ms
    }

    /// Returns `true` when key-down-only idle time has reached `timeout`.
    /// A zero `timeout` disables idle detection and returns `false`.
    pub fn is_key_idle_timed_out(&self, timeout: Duration) -> bool {
        if timeout.is_zero() {
            return false;
        }
        let threshold_ms = timeout.as_millis().min(u64::MAX as u128) as u64;
        self.key_idle_duration_ms() >= threshold_ms
    }

    pub fn subscribe_key_down<F>(&self, handler: F) -> u64
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.next_token = subs.next_token.wrapping_add(1).max(1);
        let token = subs.next_token;
        subs.key_down.push((token, Arc::new(handler)));
        token
    }

    pub fn subscribe_built_in_key_down_details<F>(&self, handler: F) -> u64
    where
        F: Fn(u32, bool, u32) + Send + Sync + 'static,
    {
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.next_token = subs.next_token.wrapping_add(1).max(1);
        let token = subs.next_token;
        subs.built_in_key_down_details
            .push((token, Arc::new(handler)));
        token
    }

    pub fn subscribe_physical_scan_down<F>(&self, handler: F) -> u64
    where
        F: Fn(u32, bool) + Send + Sync + 'static,
    {
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.next_token = subs.next_token.wrapping_add(1).max(1);
        let token = subs.next_token;
        subs.physical_key_scan_down.push((token, Arc::new(handler)));
        token
    }

    pub fn subscribe_physical_key_event_down<F>(&self, handler: F) -> u64
    where
        F: Fn(u32, bool, u32) + Send + Sync + 'static,
    {
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.next_token = subs.next_token.wrapping_add(1).max(1);
        let token = subs.next_token;
        subs.physical_key_event_down
            .push((token, Arc::new(handler)));
        token
    }

    pub fn unsubscribe(&self, token: u64) {
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.key_down.retain(|(t, _)| *t != token);
        subs.built_in_key_down_details.retain(|(t, _)| *t != token);
        subs.physical_key_scan_down.retain(|(t, _)| *t != token);
        subs.physical_key_event_down.retain(|(t, _)| *t != token);
    }

    /// Processes a single make/break transition matching `KeyboardActivity.NoteKeyboardTransition`.
    pub fn note_keyboard_transition(
        &self,
        scan_code: u32,
        extended: bool,
        is_key_down: bool,
        vk_code: u32,
        from_raw_input: bool,
        built_in: bool,
    ) -> KeyTransitionOutcome {
        if from_raw_input != self.is_built_in_wake_isolation_active() {
            return KeyTransitionOutcome::default();
        }
        let masked_scan = scan_code & 0xFF;
        let published_physical =
            self.try_publish_scan_down(scan_code, extended, is_key_down, vk_code);
        let mut published_built_in = false;
        if is_key_down && (!from_raw_input || built_in) {
            self.note_built_in_key_down(scan_code, extended, vk_code);
            published_built_in = true;
        }
        KeyTransitionOutcome {
            published_physical,
            published_built_in,
            masked_scan,
            extended,
            vk_code,
        }
    }

    /// Records the dedicated Predator key arriving through HID, hook, or both.
    pub fn note_predator_transition(&self, is_key_down: bool) -> KeyTransitionOutcome {
        let published = self.try_publish_scan_down(PREDATOR_SCAN_CODE, true, is_key_down, 0);
        if published {
            self.note_built_in_key_down(PREDATOR_SCAN_CODE, true, 0);
        }
        KeyTransitionOutcome {
            published_physical: published,
            published_built_in: published,
            masked_scan: PREDATOR_SCAN_CODE & 0xFF,
            extended: true,
            vk_code: 0,
        }
    }

    /// Records a key-down unless built-in wake isolation is active.
    pub fn note_key_down(&self, scan_code: u32, extended: bool, vk_code: u32) -> bool {
        if self.is_built_in_wake_isolation_active() {
            return false;
        }
        self.note_built_in_key_down(scan_code, extended, vk_code);
        true
    }

    /// True when built-in Raw Input isolation is unavailable and the global hook
    /// must update idle state and wake a dimmed software backlight.
    pub fn uses_global_keyboard_fallback(&self) -> bool {
        !self.is_built_in_wake_isolation_active()
    }

    /// Records a low-level hook transition matching C# `KeyboardHook.HandleHookTransition`.
    ///
    /// Injected events are ignored. When isolation is off, hook keys update idle
    /// and notify `KeyDown` subscribers. When isolation is on, unconsumed hook
    /// keys are ignored so only built-in Raw Input can wake. Consumed shortcuts
    /// still publish physical scan codes for reactive lighting; consumed Predator
    /// modifiers use [`Self::note_predator_transition`].
    pub fn note_global_hook_transition(
        &self,
        scan_code: u32,
        is_key_down: bool,
        vk_code: u32,
        flags: u32,
        consumed: bool,
        predator_modifier: bool,
    ) -> KeyTransitionOutcome {
        if is_injected_ll_flags(flags) {
            return KeyTransitionOutcome::default();
        }
        let extended = flags & 0x01 != 0; // LLKHF_EXTENDED
        if consumed && predator_modifier {
            return self.note_predator_transition(is_key_down);
        }
        if consumed && self.is_built_in_wake_isolation_active() {
            let published_physical =
                self.note_physical_scan_key(scan_code, extended, is_key_down, vk_code);
            return KeyTransitionOutcome {
                published_physical,
                published_built_in: false,
                masked_scan: scan_code & 0xFF,
                extended,
                vk_code,
            };
        }
        self.note_keyboard_transition(scan_code, extended, is_key_down, vk_code, false, false)
    }

    /// Records a built-in key-down, updates the idle timestamp, and notifies subscribers.
    pub fn note_built_in_key_down(&self, scan_code: u32, extended: bool, vk_code: u32) {
        self.note_activity();
        let masked_scan = scan_code & 0xFF;
        let (detail_cbs, key_cbs) = {
            let subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            let details = if scan_code != 0 || vk_code != 0 {
                subs.built_in_key_down_details
                    .iter()
                    .map(|(_, cb)| Arc::clone(cb))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let plain = subs
                .key_down
                .iter()
                .map(|(_, cb)| Arc::clone(cb))
                .collect::<Vec<_>>();
            (details, plain)
        };

        for cb in detail_cbs {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(masked_scan, extended, vk_code)));
        }
        for cb in key_cbs {
            let _ = catch_unwind(AssertUnwindSafe(|| cb()));
        }
    }

    /// Broadcasts a physical scan-code transition (never characters or typed text),
    /// suppressing OS auto-repeat and recovering stuck slots after `HOLD_RECOVERY_TIMEOUT_MS`.
    pub fn note_physical_scan_key(
        &self,
        scan_code: u32,
        extended: bool,
        is_key_down: bool,
        vk_code: u32,
    ) -> bool {
        self.try_publish_scan_down(scan_code, extended, is_key_down, vk_code)
    }

    fn try_publish_scan_down(
        &self,
        scan_code: u32,
        extended: bool,
        is_key_down: bool,
        vk_code: u32,
    ) -> bool {
        if scan_code == ALT_GR_FAKE_CTRL_SCAN_CODE {
            return false;
        }
        let masked_scan = scan_code & 0xFF;
        let slot = if masked_scan != 0 {
            (masked_scan | if extended { 0x100 } else { 0 }) as usize
        } else {
            0x200 + (vk_code & 0xFF) as usize
        };

        if !is_key_down {
            self.held_scan_slots[slot].store(0, Ordering::Release);
            return false;
        }

        let now = self.clock.tick_count_ms() | 1;
        let held_at = self.held_scan_slots[slot].swap(now, Ordering::AcqRel);
        if held_at != 0 && now.saturating_sub(held_at) <= HOLD_RECOVERY_TIMEOUT_MS {
            return false;
        }

        let (scan_cbs, event_cbs) = {
            let subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            let scan = if masked_scan != 0 {
                subs.physical_key_scan_down
                    .iter()
                    .map(|(_, cb)| Arc::clone(cb))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let events = subs
                .physical_key_event_down
                .iter()
                .map(|(_, cb)| Arc::clone(cb))
                .collect::<Vec<_>>();
            (scan, events)
        };

        for cb in scan_cbs {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(masked_scan, extended)));
        }
        for cb in event_cbs {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(masked_scan, extended, vk_code)));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[derive(Debug)]
    struct FakeInputClock {
        last_input: Mutex<Option<u32>>,
        now_ms: AtomicU64,
    }

    impl FakeInputClock {
        fn new(last_input: Option<u32>, now_ms: u64) -> Self {
            Self {
                last_input: Mutex::new(last_input),
                now_ms: AtomicU64::new(now_ms),
            }
        }

        fn set(&self, last_input: Option<u32>, now_ms: u64) {
            *self.last_input.lock().unwrap() = last_input;
            self.now_ms.store(now_ms, Ordering::Release);
        }

        fn advance_now(&self, delta_ms: u64) {
            self.now_ms.fetch_add(delta_ms, Ordering::AcqRel);
        }
    }

    impl InputClock for Arc<FakeInputClock> {
        fn last_input_tick_ms(&self) -> Option<u32> {
            *self.last_input.lock().unwrap()
        }

        fn tick_count_ms(&self) -> u64 {
            self.now_ms.load(Ordering::Acquire)
        }
    }

    #[test]
    fn wrap_around_free_idle_math_handles_49_day_boundary() {
        let just_before_wrap = u32::MAX - 999;
        let just_after_wrap = (1u64 << 32) + 500;
        assert_eq!(
            elapsed_since_u32_tick_ms(just_after_wrap, just_before_wrap),
            1500
        );
        assert_eq!(elapsed_since_u32_tick_ms(500, 600), 0);
        assert_eq!(elapsed_since_u32_tick_ms(10_000, 4_000), 6_000);
        assert_eq!(elapsed_since_u32_tick_ms(10_000, 10_000), 0);
    }

    #[test]
    fn detects_backlight_idle_timeout_and_resets_on_wake() {
        let clock = Arc::new(FakeInputClock::new(Some(10_000), 10_000));
        let monitor = KeyboardActivityMonitor::new(Arc::clone(&clock));

        assert!(!monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));
        assert!(!monitor.is_backlight_idle_timed_out(Duration::ZERO));

        clock.advance_now(29_999);
        assert!(!monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));

        clock.advance_now(1);
        assert!(monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));
        assert!(monitor.is_key_idle_timed_out(Duration::from_secs(30)));

        // Mouse movement resets OS idle but does not reset key-down-only idle.
        clock.set(Some(45_000), 50_000);
        assert_eq!(monitor.idle_duration_ms(), 5_000);
        assert_eq!(monitor.key_idle_duration_ms(), 40_000);
        assert!(!monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));
        assert!(monitor.is_key_idle_timed_out(Duration::from_secs(30)));

        // Simulate sleep/wake while OS last-input remains stale from before suspend.
        clock.set(Some(10_000), 610_000);
        assert!(monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));
        monitor.reset_on_wake();
        assert_eq!(monitor.last_key_tick_ms(), 610_000);
        assert_eq!(monitor.last_key_tick_u32(), 610_000);
        assert_eq!(monitor.idle_duration_ms(), 0);
        assert_eq!(monitor.key_idle_duration_ms(), 0);
        assert!(!monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));

        // A delayed/stale note_activity tick never regresses last_key_tick_ms backward.
        clock.set(Some(10_000), 605_000);
        monitor.note_activity();
        assert_eq!(monitor.last_key_tick_ms(), 610_000);
        clock.set(Some(10_000), 610_000);

        clock.advance_now(12_000);
        assert_eq!(monitor.idle_duration_ms(), 12_000);
        assert_eq!(monitor.key_idle_duration_ms(), 12_000);

        // Fallback when GetLastInputInfo returns None still computes elapsed time safely.
        clock.set(None, 645_000);
        assert_eq!(monitor.idle_duration_ms(), 35_000);
        assert!(monitor.is_backlight_idle_timed_out(Duration::from_secs(30)));
    }

    #[test]
    fn suppresses_auto_repeat_altgr_and_external_wake_isolation() {
        let clock = Arc::new(FakeInputClock::new(Some(1_000), 1_000));
        let monitor = KeyboardActivityMonitor::new(Arc::clone(&clock));

        let key_downs = Arc::new(AtomicU32::new(0));
        let scan_downs = Arc::new(AtomicU32::new(0));
        let kd = Arc::clone(&key_downs);
        let sd = Arc::clone(&scan_downs);
        let t1 = monitor.subscribe_key_down(move || {
            kd.fetch_add(1, Ordering::Relaxed);
        });
        let t2 = monitor.subscribe_physical_scan_down(move |_s, _e| {
            sd.fetch_add(1, Ordering::Relaxed);
        });
        let _t_panic = monitor.subscribe_key_down(|| panic!("isolated subscriber panic"));

        // AltGr fake Ctrl never publishes.
        assert!(!monitor.note_physical_scan_key(ALT_GR_FAKE_CTRL_SCAN_CODE, true, true, 0));
        assert_eq!(scan_downs.load(Ordering::Relaxed), 0);

        // Held key refreshes the `tick | 1` sentinel and suppresses repeat within 5000 ms,
        // then recovers once elapsed time exceeds HOLD_RECOVERY_TIMEOUT_MS.
        assert!(monitor.note_physical_scan_key(0x1E, false, true, 0x41));
        clock.advance_now(100);
        assert!(!monitor.note_physical_scan_key(0x1E, false, true, 0x41));
        clock.advance_now(HOLD_RECOVERY_TIMEOUT_MS + 2);
        assert!(monitor.note_physical_scan_key(0x1E, false, true, 0x41));
        assert_eq!(scan_downs.load(Ordering::Relaxed), 2);

        // Explicit key-up immediately allows the next press.
        assert!(!monitor.note_physical_scan_key(0x1E, false, false, 0x41));
        assert!(monitor.note_physical_scan_key(0x1E, false, true, 0x41));
        assert_eq!(scan_downs.load(Ordering::Relaxed), 3);

        // Wake isolation ignores non-RawInput stream and blocks external RawInput from waking.
        monitor.set_built_in_wake_isolation_active(true);
        let before_key_downs = key_downs.load(Ordering::Relaxed);
        assert!(
            !monitor
                .note_keyboard_transition(0x1F, false, true, 0x53, false, true)
                .published_built_in
        );
        let ext = monitor.note_keyboard_transition(0x1F, false, true, 0x53, true, false);
        assert!(ext.published_physical);
        assert!(!ext.published_built_in);
        assert_eq!(key_downs.load(Ordering::Relaxed), before_key_downs);

        let built_in = monitor.note_keyboard_transition(0x20, false, true, 0x44, true, true);
        assert!(built_in.published_physical);
        assert!(built_in.published_built_in);
        assert_eq!(key_downs.load(Ordering::Relaxed), before_key_downs + 1);

        // Predator transition deduplicates across hook and HID.
        assert!(monitor.note_predator_transition(true).published_built_in);
        assert!(!monitor.note_predator_transition(true).published_built_in);
        assert!(!monitor.note_predator_transition(false).published_built_in);
        assert!(monitor.note_predator_transition(true).published_built_in);

        // Scan hook refcount never underflows.
        monitor.unregister_scan_hook();
        assert!(!monitor.has_active_scan_hook());
        monitor.register_scan_hook();
        assert!(monitor.has_active_scan_hook());
        monitor.unregister_scan_hook();
        assert!(!monitor.has_active_scan_hook());

        monitor.unsubscribe(t1);
        monitor.unsubscribe(t2);
    }

    #[test]
    fn global_hook_fallback_updates_idle_and_wakes_when_isolation_unavailable() {
        let clock = Arc::new(FakeInputClock::new(Some(1_000), 1_000));
        let monitor = KeyboardActivityMonitor::new(Arc::clone(&clock));
        let key_downs = Arc::new(AtomicU32::new(0));
        let kd = Arc::clone(&key_downs);
        let token = monitor.subscribe_key_down(move || {
            kd.fetch_add(1, Ordering::Relaxed);
        });

        clock.advance_now(8_000);
        assert_eq!(monitor.key_idle_duration_ms(), 8_000);
        assert!(monitor.uses_global_keyboard_fallback());

        let injected = monitor.note_global_hook_transition(
            0x1E,
            true,
            0x41,
            KBD_LL_FLAG_INJECTED,
            false,
            false,
        );
        assert!(!injected.published_built_in);
        assert_eq!(monitor.key_idle_duration_ms(), 8_000);
        assert_eq!(key_downs.load(Ordering::Relaxed), 0);

        let wake = monitor.note_global_hook_transition(0x1E, true, 0x41, 0, false, false);
        assert!(wake.published_built_in);
        assert_eq!(monitor.key_idle_duration_ms(), 0);
        assert_eq!(key_downs.load(Ordering::Relaxed), 1);

        let _ = monitor.note_global_hook_transition(0x1E, false, 0x41, 0, false, false);
        monitor.unsubscribe(token);
    }

    #[test]
    fn built_in_isolation_ignores_global_hook_idle_and_wake() {
        let clock = Arc::new(FakeInputClock::new(Some(2_000), 2_000));
        let monitor = KeyboardActivityMonitor::new(Arc::clone(&clock));
        let key_downs = Arc::new(AtomicU32::new(0));
        let scan_downs = Arc::new(AtomicU32::new(0));
        let kd = Arc::clone(&key_downs);
        let sd = Arc::clone(&scan_downs);
        let t1 = monitor.subscribe_key_down(move || {
            kd.fetch_add(1, Ordering::Relaxed);
        });
        let t2 = monitor.subscribe_physical_scan_down(move |_s, _e| {
            sd.fetch_add(1, Ordering::Relaxed);
        });

        monitor.set_built_in_wake_isolation_active(true);
        assert!(!monitor.uses_global_keyboard_fallback());
        clock.advance_now(5_000);

        let ignored = monitor.note_global_hook_transition(0x20, true, 0x44, 0, false, false);
        assert!(!ignored.published_built_in);
        assert!(!ignored.published_physical);
        assert_eq!(monitor.key_idle_duration_ms(), 5_000);
        assert_eq!(key_downs.load(Ordering::Relaxed), 0);

        // Consumed shortcuts never reach Raw Input; light the key without waking.
        let consumed = monitor.note_global_hook_transition(0x22, true, 0x47, 0, true, false);
        assert!(consumed.published_physical);
        assert!(!consumed.published_built_in);
        assert_eq!(scan_downs.load(Ordering::Relaxed), 1);
        assert_eq!(key_downs.load(Ordering::Relaxed), 0);
        assert_eq!(monitor.key_idle_duration_ms(), 5_000);

        let predator = monitor.note_global_hook_transition(0x75, true, 0xFF, 0x01, true, true);
        assert!(predator.published_built_in);
        assert_eq!(key_downs.load(Ordering::Relaxed), 1);
        assert_eq!(monitor.key_idle_duration_ms(), 0);

        let built_in = monitor.note_keyboard_transition(0x20, false, true, 0x44, true, true);
        assert!(built_in.published_built_in);
        assert_eq!(key_downs.load(Ordering::Relaxed), 2);

        monitor.unsubscribe(t1);
        monitor.unsubscribe(t2);
    }
}
