//! Zero-polling HID interface arrival/removal watcher wrapping
//! `preysense_platform::hid::{HidArrivalHub, OwnedDeviceNotification}`
//! (`RegisterDeviceNotificationW` / `UnregisterDeviceNotification`) and matching
//! `PreySense.Frontend/Services/HidDeviceArrivalWatcher.cs`.
//!
//! Safety invariants:
//! - Window registration, `WM_DEVICECHANGE` dispatch, and `OwnedDeviceNotification`
//!   teardown run on a single dedicated `HWND_MESSAGE` thread (`Send + Sync` safe).
//! - Callbacks are token-guarded, weakly attached to `HidArrivalHub`, and invoked
//!   outside locks inside `catch_unwind` — zero use-after-free on drop.
//! - `CreateParams` hands ownership of `WindowContext` to `WM_NCCREATE` via `.take()`
//!   and `WM_NCDESTROY` zeroes `GWLP_USERDATA` before dropping, eliminating leaks and
//!   double-frees even on failed window creation.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use preysense_platform::hid::{
    DeviceChangeKind, HidArrivalHub, OwnedDeviceNotification, decode_wm_devicechange,
};
use preysense_platform::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use preysense_platform::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use preysense_platform::windows::Win32::System::Threading::GetCurrentThreadId;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_HDR, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE,
    MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RegisterClassExW, SetWindowLongPtrW,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DEVICECHANGE, WM_NCCREATE, WM_NCDESTROY,
    WM_QUIT, WNDCLASSEXW,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR};

const HID_ARRIVAL_CLASS_NAME: &str = "PreySense.HidArrivalWatcher";

type ChangeCallback = Arc<dyn Fn(DeviceChangeKind) + Send + Sync>;

struct DispatchCore {
    alive: AtomicBool,
    hub: Arc<HidArrivalHub>,
    next_token: AtomicU64,
    subscribers: Mutex<Vec<(u64, ChangeCallback)>>,
}

impl DispatchCore {
    fn new(hub: Arc<HidArrivalHub>) -> Self {
        Self {
            alive: AtomicBool::new(true),
            hub,
            next_token: AtomicU64::new(1),
            subscribers: Mutex::new(Vec::new()),
        }
    }

    fn subscribe(&self, callback: ChangeCallback) -> u64 {
        if !self.alive.load(Ordering::Acquire) {
            return 0;
        }
        let token = self.next_token.fetch_add(1, Ordering::AcqRel);
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        if self.alive.load(Ordering::Acquire) {
            subs.push((token, callback));
            token
        } else {
            0
        }
    }

    fn unsubscribe(&self, token: u64) {
        if token == 0 {
            return;
        }
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|(t, _)| *t != token);
    }

    fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.clear();
    }

    fn notify(&self, kind: DeviceChangeKind) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        let snapshot: Vec<ChangeCallback> = {
            let subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            if !self.alive.load(Ordering::Acquire) {
                return;
            }
            subs.iter().map(|(_, cb)| Arc::clone(cb)).collect()
        };
        for cb in snapshot {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(kind)));
        }
        // Preserve C# parity: both arrival and removal wake hub waiters so they re-enumerate.
        if matches!(kind, DeviceChangeKind::Arrived | DeviceChangeKind::Removed) {
            self.hub.notify_arrived();
        }
    }
}

/// Owned RAII guard that removes a token-guarded subscriber on drop.
pub struct ArrivalSubscription {
    token: u64,
    core: Arc<DispatchCore>,
}

impl core::fmt::Debug for ArrivalSubscription {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ArrivalSubscription")
            .field("token", &self.token)
            .finish()
    }
}

impl ArrivalSubscription {
    pub const fn token(&self) -> u64 {
        self.token
    }
}

impl Drop for ArrivalSubscription {
    fn drop(&mut self) {
        self.core.unsubscribe(self.token);
    }
}

struct WindowContext {
    core: Arc<DispatchCore>,
}

struct CreateParams {
    ctx: Option<Box<WindowContext>>,
}

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

fn ensure_class_registered() {
    CLASS_REGISTERED.get_or_init(|| {
        let class_name = HSTRING::from(HID_ARRIVAL_CLASS_NAME);
        // SAFETY: Registers a static process-wide hidden message window class once.
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(hid_arrival_wndproc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        }
    });
}

unsafe extern "system" fn hid_arrival_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `WindowContext` is transferred in `WM_NCCREATE` and reclaimed in `WM_NCDESTROY`.
        unsafe { dispatch_hid_arrival_message(hwnd, msg, wparam, lparam) }
    }));
    outcome.unwrap_or(LRESULT(0))
}

/// # Safety
/// Must only be invoked by Win32 as the window procedure of `HID_ARRIVAL_CLASS_NAME`.
unsafe fn dispatch_hid_arrival_message(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let params = cs.lpCreateParams as *mut CreateParams;
        if !params.is_null() {
            // SAFETY: Takes ownership exactly once; caller drops any unclaimed `Option`.
            if let Some(ctx) = unsafe { (*params).ctx.take() } {
                let raw = Box::into_raw(ctx);
                // SAFETY: Installs owned pointer in `GWLP_USERDATA` until `WM_NCDESTROY`.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
            }
        }
        // SAFETY: Allows window creation to continue.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Reads the `WindowContext` pointer stored in `WM_NCCREATE`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowContext;
    if raw.is_null() {
        // SAFETY: No attached context; delegate cleanly.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if msg == WM_NCDESTROY {
        // SAFETY: Clears `GWLP_USERDATA` before dropping so re-entrant calls cannot double-free.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(raw));
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
    }

    if msg == WM_DEVICECHANGE {
        // SAFETY: `raw` remains live until `WM_NCDESTROY` zeroes `GWLP_USERDATA`.
        let core = unsafe { &(*raw).core };
        if let Some(kind) = decode_device_interface_broadcast(wparam.0, lparam.0) {
            core.notify(kind);
        }
        return LRESULT(1);
    }

    // SAFETY: Delegates unhandled messages cleanly to `DefWindowProcW`.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Decodes a `WM_DEVICECHANGE` message if it describes a `DBT_DEVTYP_DEVICEINTERFACE`
/// arrival or removal event.
pub fn decode_device_interface_broadcast(wparam: usize, lparam: isize) -> Option<DeviceChangeKind> {
    if lparam == 0 {
        return None;
    }
    let kind = decode_wm_devicechange(wparam);
    if !matches!(kind, DeviceChangeKind::Arrived | DeviceChangeKind::Removed) {
        return None;
    }
    // SAFETY: Win32 guarantees `lparam` points to `DEV_BROADCAST_HDR` for arrival/removal
    // notifications when non-null.
    let hdr = unsafe { &*(lparam as *const DEV_BROADCAST_HDR) };
    if hdr.dbch_devicetype == DBT_DEVTYP_DEVICEINTERFACE {
        Some(kind)
    } else {
        None
    }
}

/// Zero-polling HID arrival/removal watcher owning an optional hidden `HWND_MESSAGE`
/// notification window and token-guarded callback registry.
pub struct HidDeviceArrivalWatcher {
    core: Arc<DispatchCore>,
    thread_id: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for HidDeviceArrivalWatcher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HidDeviceArrivalWatcher")
            .field("active", &self.is_active())
            .field("has_window_thread", &self.join.is_some())
            .field("thread_id", &self.thread_id.load(Ordering::Acquire))
            .finish()
    }
}

impl HidDeviceArrivalWatcher {
    /// Creates a passive watcher without spawning a message-loop thread.
    /// Pair with `handle_device_change` when forwarding `WM_DEVICECHANGE` from an existing HWND.
    pub fn new_passive(hub: Arc<HidArrivalHub>) -> Self {
        Self {
            core: Arc::new(DispatchCore::new(hub)),
            thread_id: Arc::new(AtomicU32::new(0)),
            active: Arc::new(AtomicBool::new(true)),
            join: None,
        }
    }

    /// Spawns a dedicated `HWND_MESSAGE` thread registering `RegisterDeviceNotificationW`
    /// for the HID device interface class and forwarding arrivals/removals to `hub` and
    /// token-guarded subscribers.
    pub fn spawn(hub: Arc<HidArrivalHub>) -> Result<Self, String> {
        ensure_class_registered();
        let core = Arc::new(DispatchCore::new(hub));
        let thread_id = Arc::new(AtomicU32::new(0));
        let active = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let core_bg = Arc::clone(&core);
        let tid_bg = Arc::clone(&thread_id);
        let active_bg = Arc::clone(&active);

        let join = thread::Builder::new()
            .name("PreySense.HidArrival".to_owned())
            .spawn(move || {
                // SAFETY: Captures OS thread ID so `Drop` can post `WM_QUIT` safely.
                let tid = unsafe { GetCurrentThreadId() };
                tid_bg.store(tid, Ordering::Release);

                // Ensure the thread message queue exists before signaling readiness.
                let mut peek = MSG::default();
                // SAFETY: Standard queue initialization on the owning thread.
                unsafe {
                    let _ = PeekMessageW(&mut peek, None, 0, 0, PM_NOREMOVE);
                }

                let mut params = CreateParams {
                    ctx: Some(Box::new(WindowContext {
                        core: Arc::clone(&core_bg),
                    })),
                };
                let class_name = HSTRING::from(HID_ARRIVAL_CLASS_NAME);
                let title = HSTRING::from("PreySense.HidArrivalWatcher");
                // SAFETY: Creates hidden `HWND_MESSAGE` window; `params` outlives `CreateWindowExW`
                // and ownership of `ctx` moves into `GWLP_USERDATA` iff `WM_NCCREATE` runs.
                let hwnd = unsafe {
                    let hinst = GetModuleHandleW(None).unwrap_or_default();
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        &class_name,
                        &title,
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        Some(hinst.into()),
                        Some((&mut params as *mut CreateParams).cast()),
                    )
                };
                let hwnd = match hwnd {
                    Ok(h) if !h.is_invalid() => h,
                    Ok(_) | Err(_) => {
                        let _ = ready_tx
                            .try_send(Err("CreateWindowExW(HidArrivalWatcher) failed.".to_owned()));
                        return;
                    }
                };

                let notify = match OwnedDeviceNotification::register_hid_interface(hwnd) {
                    Ok(n) => n,
                    Err(err) => {
                        // SAFETY: Balances successful `CreateWindowExW` before exiting.
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                        let _ = ready_tx.try_send(Err(err.to_string()));
                        return;
                    }
                };

                active_bg.store(true, Ordering::Release);
                let _ = ready_tx.try_send(Ok(()));

                let mut msg = MSG::default();
                loop {
                    // SAFETY: Blocking message pump on the dedicated notification thread.
                    let status = unsafe { GetMessageW(&mut msg, None, 0, 0).0 };
                    if status <= 0 {
                        break;
                    }
                    // SAFETY: Dispatches window messages for this thread.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                active_bg.store(false, Ordering::Release);
                // Unregister notification before destroying the recipient window.
                drop(notify);
                // SAFETY: `hwnd` was created on this exact thread and destroyed once on exit.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            })
            .map_err(|e| format!("Failed to spawn HID arrival thread: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                core,
                thread_id,
                active,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                core.shutdown();
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                core.shutdown();
                let _ = join.join();
                Err("HID arrival watcher thread exited before initialization.".to_owned())
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire) && self.core.alive.load(Ordering::Acquire)
    }

    /// Returns a reference to the shared `HidArrivalHub`.
    pub fn hub(&self) -> &Arc<HidArrivalHub> {
        &self.core.hub
    }

    /// Registers a token-guarded arrival/removal callback that is automatically cleared on drop.
    pub fn subscribe<F>(&self, callback: F) -> ArrivalSubscription
    where
        F: Fn(DeviceChangeKind) + Send + Sync + 'static,
    {
        let token = self.core.subscribe(Arc::new(callback));
        ArrivalSubscription {
            token,
            core: Arc::clone(&self.core),
        }
    }

    /// Weakly bridges an external `HidArrivalHub` notification into this watcher without
    /// extending the watcher's lifetime (zero UAF / no dangling callback state after drop).
    pub fn attach_weak_hub_bridge(&self, source_hub: &HidArrivalHub) {
        let weak = Arc::downgrade(&self.core);
        source_hub.subscribe(move || {
            if let Some(core) = weak.upgrade() {
                core.notify(DeviceChangeKind::Arrived);
            }
        });
    }

    /// Handles a raw `WM_DEVICECHANGE` message forwarded from an existing window procedure.
    /// Returns `true` when the broadcast matched a HID device interface arrival/removal.
    pub fn handle_device_change(&self, wparam: usize, lparam: isize) -> bool {
        if let Some(kind) = decode_device_interface_broadcast(wparam, lparam) {
            self.core.notify(kind);
            true
        } else {
            false
        }
    }

    /// Explicitly dispatches a decoded `DeviceChangeKind` (useful for tests and forwarding).
    pub fn notify_kind(&self, kind: DeviceChangeKind) {
        self.core.notify(kind);
    }

    /// Stops notifications, clears all callbacks, and joins the dedicated message thread if any.
    pub fn shutdown(&mut self) {
        self.active.store(false, Ordering::Release);
        self.core.shutdown();
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: Posts `WM_QUIT` to terminate the message loop on the owning thread.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread_id.store(0, Ordering::Release);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for HidDeviceArrivalWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
        DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    };

    #[test]
    fn decodes_device_interface_broadcasts_and_ignores_non_interface_or_null() {
        assert_eq!(
            decode_device_interface_broadcast(DBT_DEVICEARRIVAL as usize, 0),
            None
        );

        let iface_hdr = DEV_BROADCAST_HDR {
            dbch_size: core::mem::size_of::<DEV_BROADCAST_HDR>() as u32,
            dbch_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
            dbch_reserved: 0,
        };
        let ptr = (&iface_hdr as *const DEV_BROADCAST_HDR) as isize;
        assert_eq!(
            decode_device_interface_broadcast(DBT_DEVICEARRIVAL as usize, ptr),
            Some(DeviceChangeKind::Arrived)
        );
        assert_eq!(
            decode_device_interface_broadcast(DBT_DEVICEREMOVECOMPLETE as usize, ptr),
            Some(DeviceChangeKind::Removed)
        );
        assert_eq!(decode_device_interface_broadcast(0x1234, ptr), None);

        let volume_hdr = DEV_BROADCAST_HDR {
            dbch_size: core::mem::size_of::<DEV_BROADCAST_HDR>() as u32,
            dbch_devicetype:
                preysense_platform::windows::Win32::UI::WindowsAndMessaging::DBT_DEVTYP_VOLUME,
            dbch_reserved: 0,
        };
        let vol_ptr = (&volume_hdr as *const DEV_BROADCAST_HDR) as isize;
        assert_eq!(
            decode_device_interface_broadcast(DBT_DEVICEARRIVAL as usize, vol_ptr),
            None
        );
    }

    #[test]
    fn token_guarded_subscriptions_and_weak_hub_bridge_prevent_stale_dispatch() {
        let hub = Arc::new(HidArrivalHub::new());
        let hub_hits = Arc::new(AtomicU32::new(0));
        let hh = Arc::clone(&hub_hits);
        hub.subscribe(move || {
            hh.fetch_add(1, Ordering::Relaxed);
        });

        let external_hub = HidArrivalHub::new();
        let watcher = HidDeviceArrivalWatcher::new_passive(Arc::clone(&hub));
        watcher.attach_weak_hub_bridge(&external_hub);

        let received = Arc::new(Mutex::new(Vec::new()));
        let rec = Arc::clone(&received);
        let sub = watcher.subscribe(move |kind| {
            rec.lock().unwrap().push(kind);
        });
        let _panic_sub = watcher.subscribe(|_| panic!("isolated arrival panic"));

        let hdr = DEV_BROADCAST_HDR {
            dbch_size: core::mem::size_of::<DEV_BROADCAST_HDR>() as u32,
            dbch_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
            dbch_reserved: 0,
        };
        let ptr = (&hdr as *const DEV_BROADCAST_HDR) as isize;
        assert!(watcher.handle_device_change(DBT_DEVICEARRIVAL as usize, ptr));
        assert!(watcher.handle_device_change(DBT_DEVICEREMOVECOMPLETE as usize, ptr));
        assert_eq!(hub_hits.load(Ordering::Relaxed), 2);
        assert_eq!(
            *received.lock().unwrap(),
            vec![DeviceChangeKind::Arrived, DeviceChangeKind::Removed]
        );

        // Unsubscribing via token guard stops future callbacks.
        drop(sub);
        external_hub.notify_arrived();
        assert_eq!(hub_hits.load(Ordering::Relaxed), 3);
        assert_eq!(received.lock().unwrap().len(), 2);

        // Dropping watcher neutralizes weak bridge without panic or UAF.
        drop(watcher);
        external_hub.notify_arrived();
        assert_eq!(hub_hits.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn spawn_registers_notification_and_drops_cleanly_across_threads() {
        let hub = Arc::new(HidArrivalHub::new());
        let watcher = HidDeviceArrivalWatcher::spawn(Arc::clone(&hub)).expect("spawn watcher");
        assert!(watcher.is_active());

        // Dropping from another thread must still tear down window and HDEVNOTIFY cleanly.
        thread::spawn(move || {
            drop(watcher);
        })
        .join()
        .expect("drop thread joins cleanly");

        // Re-spawning confirms class registration and cleanup leave no stale state.
        let watcher2 = HidDeviceArrivalWatcher::spawn(hub).expect("respawn watcher");
        assert!(watcher2.is_active());
        drop(watcher2);
    }
}
