// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reactive keyboard-press capture (`WindowsKeyHook`, `KeyEventRing`,
//! `SharedKeyPressFeed`, and `PreySenseKeyPressSource`).
//!
//! Design invariants:
//! - Lazy start: constructing `UnifiedLightingEngine` or calling `lazy_factory()`
//!   never spawns a thread or installs `WH_KEYBOARD_LL` until a typing-reactive
//!   effect actually requests a `KeyPressSource`.
//! - Zero raw-pointer UAF: the low-level hook callback only touches a `'static`
//!   bounded lock-free SPSC ring buffer guarded by an `AtomicBool` active flag
//!   and single-owner `HOOK_SLOT_OWNED` reservation.
//! - Zero allocation and zero locking inside `WH_KEYBOARD_LL`.
//! - Clean teardown: `Drop` marks inactive, posts `WM_QUIT` via
//!   `PostThreadMessageW`, joins the dedicated message-loop thread (which calls
//!   `UnhookWindowsHookEx` on the owning thread), clears the ring, and releases
//!   the hook slot.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use thiserror::Error;

use crate::engine::KeyPressSource;
use crate::layouts::{FRAME_CELL_COUNT, ScanCodes};

/// AltGr on some keyboard layouts emits a synthetic left-Ctrl event with this
/// scan code; ignore it so the wrong key cell is never lit.
pub const ALTGR_FAKE_CTRL_SCAN_CODE: u32 = 0x21D;

/// Fixed power-of-two capacity of the bounded lock-free key-event ring queue.
pub const KEY_EVENT_RING_CAPACITY: usize = 256;

const RING_MASK: usize = KEY_EVENT_RING_CAPACITY - 1;
const BIT_EXTENDED: u64 = 1u64 << 48;
const BIT_UP: u64 = 1u64 << 49;

/// Errors returned while installing the low-level reactive keyboard hook.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeyHookError {
    #[error("a WindowsKeyHook instance is already active in this process")]
    AlreadyActive,
    #[error("failed to install WH_KEYBOARD_LL keyboard hook: {0}")]
    InstallFailed(String),
    #[error("failed to spawn keyboard hook thread: {0}")]
    ThreadSpawnFailed(String),
    #[error("WindowsKeyHook is only supported on Windows")]
    UnsupportedPlatform,
}

/// Compact scan-code event captured by the keyboard hook or external Raw Input feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHookEvent {
    pub scan_code: u16,
    pub vk_code: u32,
    pub extended: bool,
    pub is_up: bool,
}

impl KeyHookEvent {
    pub const fn pack(self) -> u64 {
        (self.scan_code as u64)
            | ((self.vk_code as u64) << 16)
            | if self.extended { BIT_EXTENDED } else { 0 }
            | if self.is_up { BIT_UP } else { 0 }
    }

    pub const fn unpack(raw: u64) -> Self {
        Self {
            scan_code: (raw & 0xFFFF) as u16,
            vk_code: ((raw >> 16) & 0xFFFF_FFFF) as u32,
            extended: (raw & BIT_EXTENDED) != 0,
            is_up: (raw & BIT_UP) != 0,
        }
    }
}

/// Bounded lock-free SPSC ring buffer of packed [`KeyHookEvent`] scan-code entries.
///
/// Safe to share across a single producer (e.g. `WH_KEYBOARD_LL` thread) and a
/// single consumer (`UnifiedLightingEngine` thread) without locks or heap
/// allocations.
pub struct KeyEventRing {
    slots: [AtomicU64; KEY_EVENT_RING_CAPACITY],
    head: AtomicUsize,
    tail: AtomicUsize,
    dropped: AtomicU64,
}

impl fmt::Debug for KeyEventRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyEventRing")
            .field("len", &self.len())
            .field("capacity", &KEY_EVENT_RING_CAPACITY)
            .field("dropped", &self.dropped_count())
            .finish()
    }
}

impl Default for KeyEventRing {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyEventRing {
    pub const fn new() -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; KEY_EVENT_RING_CAPACITY],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// Enqueues an event without blocking. Returns `false` and increments
    /// [`Self::dropped_count`] if the bounded queue is full.
    pub fn try_push(&self, event: KeyHookEvent) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= KEY_EVENT_RING_CAPACITY {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.slots[head & RING_MASK].store(event.pack(), Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    /// Dequeues the oldest event, if any.
    pub fn try_pop(&self) -> Option<KeyHookEvent> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let raw = self.slots[tail & RING_MASK].load(Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(KeyHookEvent::unpack(raw))
    }

    pub fn len(&self) -> usize {
        // Load `tail` before `head` so a concurrent pop cannot make `head - tail` underflow to `usize::MAX`.
        let tail = self.tail.load(Ordering::Acquire);
        let head = self.head.load(Ordering::Acquire);
        head.wrapping_sub(tail).min(KEY_EVENT_RING_CAPACITY)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Clears queued events and resets the dropped counter (call when no
    /// concurrent producer/consumer is active).
    pub fn clear(&self) {
        self.head.store(0, Ordering::Release);
        self.tail.store(0, Ordering::Release);
        self.dropped.store(0, Ordering::Release);
    }
}

/// Converts raw scan-code events into pressed `KeyMap` cells with zero-allocation
/// held-key deduplication (ignoring key auto-repeat and `AltGr` fake Ctrl).
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyPressDecoder {
    held: [u64; 2],
}

impl KeyPressDecoder {
    pub const fn new() -> Self {
        Self { held: [0; 2] }
    }

    /// Processes a single event and returns `Some(cell)` only on initial key-down.
    pub fn process(&mut self, event: KeyHookEvent) -> Option<usize> {
        if event.scan_code as u32 == ALTGR_FAKE_CTRL_SCAN_CODE {
            return None;
        }
        let cell = ScanCodes::cell_for_with_vk(
            (event.scan_code & 0xFF) as i32,
            event.extended,
            event.vk_code,
        )?;
        if cell >= FRAME_CELL_COUNT {
            return None;
        }
        let word = cell / 64;
        let bit = 1u64 << (cell % 64);
        if event.is_up {
            self.held[word] &= !bit;
            None
        } else if (self.held[word] & bit) == 0 {
            self.held[word] |= bit;
            Some(cell)
        } else {
            None
        }
    }

    /// Drains all currently queued events from `ring`, appending newly pressed cells to `out`.
    pub fn drain_ring(&mut self, ring: &KeyEventRing, out: &mut Vec<usize>) {
        while let Some(event) = ring.try_pop() {
            if let Some(cell) = self.process(event) {
                out.push(cell);
            }
        }
    }

    pub fn reset(&mut self) {
        self.held = [0; 2];
    }
}

/// Shared bounded feed allowing an existing host Raw Input / global keyboard hook
/// to supply scan codes to reactive lighting without installing a duplicate
/// `WH_KEYBOARD_LL` hook.
#[derive(Debug)]
pub struct SharedKeyPressFeed {
    active: AtomicBool,
    ring: KeyEventRing,
}

impl Default for SharedKeyPressFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedKeyPressFeed {
    pub const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            ring: KeyEventRing::new(),
        }
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Pushes a raw physical key event from an external hook. Safe and non-blocking.
    pub fn push_physical_key(
        &self,
        scan_code: u32,
        extended: bool,
        vk_code: u32,
        is_up: bool,
    ) -> bool {
        if !self.is_active() || scan_code == ALTGR_FAKE_CTRL_SCAN_CODE {
            return false;
        }
        self.ring.try_push(KeyHookEvent {
            scan_code: (scan_code & 0xFFFF) as u16,
            vk_code,
            extended,
            is_up,
        })
    }

    pub fn dropped_count(&self) -> u64 {
        self.ring.dropped_count()
    }

    pub fn drain_into(&self, decoder: &mut KeyPressDecoder, out: &mut Vec<usize>) {
        decoder.drain_ring(&self.ring, out);
    }

    pub fn clear(&self) {
        self.ring.clear();
    }
}

/// Process-wide `'static` state shared with the `WH_KEYBOARD_LL` callback.
/// Never freed, so the callback can never dereference a dangling pointer.
#[cfg(windows)]
static HOOK_SLOT_OWNED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static HOOK_ACCEPTING: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static HOOK_RING: KeyEventRing = KeyEventRing::new();

#[cfg(windows)]
struct HookSlotGuard;

#[cfg(windows)]
impl HookSlotGuard {
    fn try_acquire() -> Option<Self> {
        HOOK_SLOT_OWNED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

#[cfg(windows)]
impl Drop for HookSlotGuard {
    fn drop(&mut self) {
        HOOK_ACCEPTING.store(false, Ordering::Release);
        HOOK_RING.clear();
        HOOK_SLOT_OWNED.store(false, Ordering::Release);
    }
}

/// Dedicated-thread `WH_KEYBOARD_LL` keyboard hook implementing [`KeyPressSource`].
///
/// Reads only scan codes, virtual-key codes, and extended/up flags, passing every
/// event untouched via `CallNextHookEx`. Create lazily via [`Self::lazy_factory`]
/// only while a typing-reactive effect is active.
pub struct WindowsKeyHook {
    decoder: KeyPressDecoder,
    thread_id: u32,
    active: bool,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    _slot: Option<HookSlotGuard>,
}

impl fmt::Debug for WindowsKeyHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsKeyHook")
            .field("active", &self.active)
            .field("thread_id", &self.thread_id)
            .field("dropped_events", &self.dropped_events())
            .finish()
    }
}

impl WindowsKeyHook {
    /// Returns a lazy factory suitable for
    /// `UnifiedLightingEngine::set_key_source_factory` so the hook thread starts
    /// strictly when a typing-reactive effect is active.
    pub fn lazy_factory() -> impl FnMut() -> Result<Box<dyn KeyPressSource>, String> + Send + 'static
    {
        || {
            Self::start()
                .map(|h| Box::new(h) as Box<dyn KeyPressSource>)
                .map_err(|e| e.to_string())
        }
    }

    /// Starts the dedicated `WH_KEYBOARD_LL` message-loop thread.
    #[cfg(windows)]
    pub fn start() -> Result<Self, KeyHookError> {
        use std::sync::mpsc;

        use preysense_platform::windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use preysense_platform::windows::Win32::System::Threading::GetCurrentThreadId;
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, HHOOK, MSG, PM_NOREMOVE, PeekMessageW,
            SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT,
        };

        struct OwnedHook(HHOOK);
        impl Drop for OwnedHook {
            fn drop(&mut self) {
                HOOK_ACCEPTING.store(false, Ordering::Release);
                // SAFETY: `self.0` was installed on this thread and is unhooked exactly once here.
                unsafe {
                    let _ = UnhookWindowsHookEx(self.0);
                }
            }
        }

        let slot = HookSlotGuard::try_acquire().ok_or(KeyHookError::AlreadyActive)?;
        HOOK_RING.clear();
        HOOK_ACCEPTING.store(true, Ordering::Release);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, KeyHookError>>(1);
        let thread = match std::thread::Builder::new()
            .name("PreySense lighting key hook".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // Ensure the thread message queue exists before advertising thread_id
                // so PostThreadMessageW(WM_QUIT) from Drop can never race queue creation.
                // SAFETY: `msg` is initialized valid output storage.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                // SAFETY: No pointer arguments.
                let tid = unsafe { GetCurrentThreadId() };
                // SAFETY: Passing `None` returns the current executable module handle.
                let module = unsafe { GetModuleHandleW(None) }.ok();
                // SAFETY: `low_level_keyboard_proc` is `extern "system"`, guarded against
                // unwinding, and touches only `'static` atomics.
                let hook = unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(low_level_keyboard_proc),
                        module.map(Into::into),
                        0,
                    )
                };
                let hook = match hook {
                    Ok(h) if !h.is_invalid() => h,
                    Ok(_) => {
                        let _ = ready_tx.send(Err(KeyHookError::InstallFailed(
                            "SetWindowsHookExW returned invalid handle".into(),
                        )));
                        return;
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(KeyHookError::InstallFailed(e.to_string())));
                        return;
                    }
                };
                let _hook = OwnedHook(hook);
                let _ = ready_tx.send(Ok(tid));

                // Pump messages until WM_QUIT is posted during Drop.
                loop {
                    // SAFETY: `msg` is valid writable storage for GetMessageW.
                    let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                    if ret.0 <= 0 || msg.message == WM_QUIT {
                        break;
                    }
                    // SAFETY: `msg` was just filled by GetMessageW on this thread.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }) {
            Ok(t) => t,
            Err(e) => {
                drop(slot);
                return Err(KeyHookError::ThreadSpawnFailed(e.to_string()));
            }
        };

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                decoder: KeyPressDecoder::new(),
                thread_id,
                active: true,
                thread: Some(thread),
                _slot: Some(slot),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                drop(slot);
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                drop(slot);
                Err(KeyHookError::ThreadSpawnFailed(
                    "hook thread exited before reporting readiness".into(),
                ))
            }
        }
    }

    #[cfg(not(windows))]
    pub fn start() -> Result<Self, KeyHookError> {
        Err(KeyHookError::UnsupportedPlatform)
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn thread_id(&self) -> u32 {
        self.thread_id
    }

    pub fn dropped_events(&self) -> u64 {
        #[cfg(windows)]
        {
            HOOK_RING.dropped_count()
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    fn shutdown(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        #[cfg(windows)]
        {
            use preysense_platform::windows::Win32::Foundation::{
                ERROR_INVALID_THREAD_ID, ERROR_NOT_ENOUGH_QUOTA, LPARAM, WPARAM,
            };
            use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
                PostThreadMessageW, WM_QUIT,
            };

            HOOK_ACCEPTING.store(false, Ordering::Release);
            if self.thread_id != 0 {
                for attempt in 0..10 {
                    // SAFETY: `thread_id` belongs to our hook thread whose message queue was
                    // initialized before `ready_tx.send`.
                    let res = unsafe {
                        PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0))
                    };
                    match res {
                        Ok(()) => break,
                        Err(e) if e.code() == ERROR_INVALID_THREAD_ID.to_hresult() => break,
                        Err(e)
                            if e.code() == ERROR_NOT_ENOUGH_QUOTA.to_hresult() && attempt < 9 =>
                        {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                        Err(_) => break,
                    }
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            self._slot = None;
        }
        self.decoder.reset();
    }
}

impl KeyPressSource for WindowsKeyHook {
    fn drain_presses(&mut self, out: &mut Vec<usize>) {
        if !self.active {
            return;
        }
        #[cfg(windows)]
        self.decoder.drain_ring(&HOOK_RING, out);
        #[cfg(not(windows))]
        let _ = out;
    }
}

impl Drop for WindowsKeyHook {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: preysense_platform::windows::Win32::Foundation::WPARAM,
    lparam: preysense_platform::windows::Win32::Foundation::LPARAM,
) -> preysense_platform::windows::Win32::Foundation::LRESULT {
    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_UP,
    };

    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if code == HC_ACTION as i32 && HOOK_ACCEPTING.load(Ordering::Acquire) && lparam.0 != 0 {
            // SAFETY: For WH_KEYBOARD_LL with `code == HC_ACTION`, Win32 guarantees `lparam`
            // points to a valid `KBDLLHOOKSTRUCT` for the duration of the callback.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            if kb.scanCode != ALTGR_FAKE_CTRL_SCAN_CODE {
                let flags = kb.flags.0;
                let event = KeyHookEvent {
                    scan_code: (kb.scanCode & 0xFFFF) as u16,
                    vk_code: kb.vkCode,
                    extended: (flags & LLKHF_EXTENDED.0) != 0,
                    is_up: (flags & LLKHF_UP.0) != 0,
                };
                let _ = HOOK_RING.try_push(event);
            }
        }
    }));

    // Passing `None` as the hook handle is documented safe on NT+ and avoids sharing
    // a mutable raw HHOOK across threads.
    // SAFETY: Forwards the keyboard event untouched to the next hook in the chain.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Parity port of `PreySenseKeyPressSource.cs`: reuses an active
/// [`SharedKeyPressFeed`] (Raw Input / existing global hook) so reactive typing
/// never installs a duplicate `WH_KEYBOARD_LL` hook, falling back to
/// [`WindowsKeyHook`] only when no external feed is active.
pub struct PreySenseKeyPressSource {
    decoder: KeyPressDecoder,
    external: Option<Arc<SharedKeyPressFeed>>,
    fallback: Option<Box<dyn KeyPressSource>>,
    disposed: bool,
}

impl fmt::Debug for PreySenseKeyPressSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreySenseKeyPressSource")
            .field("uses_external_feed", &self.external.is_some())
            .field("uses_fallback_hook", &self.fallback.is_some())
            .field("disposed", &self.disposed)
            .finish()
    }
}

impl PreySenseKeyPressSource {
    /// Creates a reactive source using `external` if active; otherwise installs
    /// the fallback produced by `fallback_factory`.
    pub fn open_with_fallback<F>(
        external: Option<Arc<SharedKeyPressFeed>>,
        fallback_factory: F,
    ) -> Result<Self, KeyHookError>
    where
        F: FnOnce() -> Result<Box<dyn KeyPressSource>, KeyHookError>,
    {
        if let Some(feed) = external
            && feed.is_active()
        {
            return Ok(Self {
                decoder: KeyPressDecoder::new(),
                external: Some(feed),
                fallback: None,
                disposed: false,
            });
        }
        let fallback = fallback_factory()?;
        Ok(Self {
            decoder: KeyPressDecoder::new(),
            external: None,
            fallback: Some(fallback),
            disposed: false,
        })
    }

    /// Standard constructor that reuses `external` when active and falls back to
    /// [`WindowsKeyHook::start`].
    pub fn open(external: Option<Arc<SharedKeyPressFeed>>) -> Result<Self, KeyHookError> {
        Self::open_with_fallback(external, || {
            WindowsKeyHook::start().map(|h| Box::new(h) as Box<dyn KeyPressSource>)
        })
    }

    /// Returns a lazy factory for `UnifiedLightingEngine::set_key_source_factory`.
    pub fn lazy_factory(
        external: Option<Arc<SharedKeyPressFeed>>,
    ) -> impl FnMut() -> Result<Box<dyn KeyPressSource>, String> + Send + 'static {
        move || {
            Self::open(external.clone())
                .map(|s| Box::new(s) as Box<dyn KeyPressSource>)
                .map_err(|e| e.to_string())
        }
    }

    pub fn uses_external_feed(&self) -> bool {
        self.external.is_some()
    }
}

impl KeyPressSource for PreySenseKeyPressSource {
    fn drain_presses(&mut self, out: &mut Vec<usize>) {
        if self.disposed {
            return;
        }
        if let Some(feed) = &self.external {
            feed.drain_into(&mut self.decoder, out);
        } else if let Some(fallback) = &mut self.fallback {
            fallback.drain_presses(out);
        }
    }
}

impl Drop for PreySenseKeyPressSource {
    fn drop(&mut self) {
        self.disposed = true;
        self.external = None;
        self.fallback = None;
        self.decoder.reset();
    }
}
