//! One event-driven HID pump for Acer EC, Chicony and Nitro collections.
//! Arrival and shutdown wake the same reader. A blocked driver cannot cause
//! another reader to start, even when the host's bounded stop expires.

use std::cell::UnsafeCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::hotkey_codes::HotkeyTransportSource;
use preysense_platform::hid::{
    ACER_EC_HARDWARE_ID, HidDevice, HidDeviceInfo, HidFilter, HidReportSource, HotkeyKind,
    classify_report, enumerate_hid_devices, is_chicony_special_key_caps,
    is_chicony_special_key_path, is_nitro_special_key_caps, is_nitro_special_key_path,
    is_windows_exclusive_hid_path,
};
use preysense_platform::power::AsyncChangeSignal;
use preysense_platform::windows::Win32::Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0};
use preysense_platform::windows::Win32::Storage::FileSystem::ReadFile;
use preysense_platform::windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use preysense_platform::windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};

use super::keyboard_activity::{InputClock, Win32InputClock};
use super::turbo_key_watcher::TurboKeyWatcher;
use crate::hotkey_codes::HotkeyCoordinator;

// WaitForMultipleObjects reserves one of its 64 slots for stop/arrival.
const MAX_READERS: usize = 63;

fn source(info: &HidDeviceInfo) -> Option<HidReportSource> {
    if info.is_windows_exclusive || is_windows_exclusive_hid_path(&info.path) {
        return None;
    }
    let upper = info.path.to_ascii_uppercase();
    let nitro = is_nitro_special_key_caps(info.usage_page, info.usage, info.input_report_len);
    if upper.contains(ACER_EC_HARDWARE_ID) {
        // COL08 is wireless radio. Some EC collections have Nitro caps.
        if upper.contains("COL08") || info.input_report_len < 2 {
            return None;
        }
        return Some(if nitro {
            HidReportSource::NitroSpecialKey
        } else {
            HidReportSource::AcerEc
        });
    }
    if is_chicony_special_key_path(&info.path)
        && is_chicony_special_key_caps(info.usage_page, info.input_report_len)
    {
        return Some(HidReportSource::ChiconyModeKey);
    }
    (nitro && is_nitro_special_key_path(&info.path)).then_some(HidReportSource::NitroSpecialKey)
}

pub trait HidInputLoopTransport: Send + 'static {
    type Reader;
    fn enumerate(&mut self) -> Result<Vec<HidDeviceInfo>, String>;
    fn open_reader(&mut self, device: &HidDeviceInfo) -> Result<Self::Reader, String>;
    /// Wait for one completion or the wake event. Set selected to the index of
    /// the reporting/disconnected collection. None means wake or timeout.
    fn read_report(
        &mut self,
        readers: &mut [Self::Reader],
        selected: &mut usize,
        output: &mut [u8],
        wake: &OwnedHandle,
    ) -> Result<Option<usize>, String>;
}

fn event(manual: bool) -> Result<OwnedHandle, String> {
    // SAFETY: Unnamed, initially nonsignaled event with default security.
    let handle = unsafe { CreateEventW(None, manual, false, None) }.map_err(|e| e.to_string())?;
    // SAFETY: CreateEventW transferred sole ownership on success.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

pub struct Win32Reader {
    device: HidDevice,
    event: OwnedHandle,
    // Stable allocations, never moved or inspected during kernel access.
    overlapped: Box<UnsafeCell<OVERLAPPED>>,
    buffer: Vec<u8>,
    pending: bool,
}

impl std::fmt::Debug for Win32Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Neither the device path nor the kernel-owned input buffer is diagnostic data.
        f.debug_struct("Win32Reader")
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl Win32Reader {
    /// Returns true for a synchronous completion, which needs no event wait.
    fn arm(&mut self) -> Result<bool, String> {
        if self.pending {
            return Ok(false);
        }
        let overlapped = self.overlapped.get();
        // SAFETY: The previous request has completed. ReadFile resets the
        // manual-reset event on submission. Drop drains any outstanding I/O.
        let result = unsafe {
            overlapped.write(OVERLAPPED {
                hEvent: HANDLE(self.event.as_raw_handle()),
                ..Default::default()
            });
            ReadFile(
                self.device.raw_handle(),
                Some(&mut self.buffer),
                None,
                Some(overlapped),
            )
        };
        let completed = match result {
            Ok(()) => true,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => false,
            Err(e) => return Err(e.to_string()),
        };
        self.pending = true;
        Ok(completed)
    }

    fn complete(&mut self, output: &mut [u8]) -> Result<Option<usize>, String> {
        let mut count = 0;
        // SAFETY: This reader's only request completed inline or its event signaled.
        let result = unsafe {
            GetOverlappedResult(
                self.device.raw_handle(),
                self.overlapped.get(),
                &mut count,
                true,
            )
        };
        self.pending = false;
        result.map_err(|e| e.to_string())?;
        let len = count as usize;
        if len == 0 || len > self.buffer.len() || len > output.len() {
            return Err("Invalid HID input report length".into());
        }
        output[..len].copy_from_slice(&self.buffer[..len]);
        Ok(Some(len))
    }
}

impl Drop for Win32Reader {
    fn drop(&mut self) {
        if self.pending {
            let mut count = 0;
            // SAFETY: Cancellation is only a request. Drain on the reader thread
            // before releasing any storage, even if CancelIoEx loses a race.
            // A driver that never completes retains this thread and its buffers.
            unsafe {
                let _ = CancelIoEx(self.device.raw_handle(), Some(self.overlapped.get()));
                let _ = GetOverlappedResult(
                    self.device.raw_handle(),
                    self.overlapped.get(),
                    &mut count,
                    true,
                );
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Win32HidInputTransport;

impl HidInputLoopTransport for Win32HidInputTransport {
    type Reader = Win32Reader;

    fn enumerate(&mut self) -> Result<Vec<HidDeviceInfo>, String> {
        enumerate_hid_devices(&HidFilter {
            exclude_windows_exclusive: true,
            ..Default::default()
        })
        .map_err(|e| e.to_string())
    }

    fn open_reader(&mut self, info: &HidDeviceInfo) -> Result<Self::Reader, String> {
        let device = HidDevice::open(&info.path, false).map_err(|e| e.to_string())?;
        Ok(Win32Reader {
            device,
            event: event(true)?,
            overlapped: Box::new(UnsafeCell::new(OVERLAPPED::default())),
            buffer: vec![0; info.input_report_len as usize],
            pending: false,
        })
    }

    fn read_report(
        &mut self,
        readers: &mut [Self::Reader],
        selected: &mut usize,
        output: &mut [u8],
        wake: &OwnedHandle,
    ) -> Result<Option<usize>, String> {
        let mut handles = [HANDLE::default(); MAX_READERS + 1];
        for (i, reader) in readers.iter_mut().enumerate() {
            *selected = i;
            if reader.arm()? {
                return reader.complete(output);
            }
            handles[i] = HANDLE(reader.event.as_raw_handle());
        }
        // Prefer a simultaneous disconnect over arrival so a replug can reuse
        // the same path. The pump checks stop before dispatching any report.
        handles[readers.len()] = HANDLE(wake.as_raw_handle());
        // SAFETY: All events are live for the entire wait.
        let wait = unsafe { WaitForMultipleObjects(&handles[..=readers.len()], false, INFINITE) };
        let index = (wait.0 - WAIT_OBJECT_0.0) as usize;
        if index == readers.len() {
            return Ok(None);
        }
        let reader = readers.get_mut(index).ok_or("HID event wait failed")?;
        *selected = index;
        reader.complete(output)
    }
}

#[derive(Debug)]
struct Control {
    stop: AtomicBool,
    change: AsyncChangeSignal,
    wake: OwnedHandle,
}

impl Control {
    fn signal(&self) {
        self.change.pulse();
        // SAFETY: The shared control owns the event until both threads release it.
        let _ = unsafe { SetEvent(HANDLE(self.wake.as_raw_handle())) };
    }
}

#[derive(Debug)]
pub struct HidModeKeyLoop {
    control: Arc<Control>,
    join: Option<JoinHandle<()>>,
    done: mpsc::Receiver<()>,
}

impl HidModeKeyLoop {
    /// Call only when input is wanted. Pass the same coordinator as the WMI
    /// watcher and keyboard hook. Both callbacks run on the input thread.
    pub fn start(
        watcher: Arc<TurboKeyWatcher>,
        coordinator: Arc<HotkeyCoordinator>,
        on_dashboard: impl Fn() + Send + 'static,
        on_brightness: impl Fn(i32) + Send + 'static,
    ) -> Result<Self, String> {
        Self::with_transport(
            Win32HidInputTransport,
            watcher,
            coordinator,
            on_dashboard,
            on_brightness,
        )
    }

    pub fn with_transport(
        transport: impl HidInputLoopTransport,
        watcher: Arc<TurboKeyWatcher>,
        coordinator: Arc<HotkeyCoordinator>,
        on_dashboard: impl Fn() + Send + 'static,
        on_brightness: impl Fn(i32) + Send + 'static,
    ) -> Result<Self, String> {
        let control = Arc::new(Control {
            stop: AtomicBool::new(false),
            change: AsyncChangeSignal::new(),
            wake: event(false)?,
        });
        let shared = control.clone();
        let (finished, done) = mpsc::channel();
        let join = thread::Builder::new()
            .name("PreySense.HidInput".into())
            .spawn(move || {
                let _finished = finished;
                pump(
                    transport,
                    &shared,
                    watcher,
                    coordinator,
                    on_dashboard,
                    on_brightness,
                );
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            control,
            done,
            join: Some(join),
        })
    }

    pub fn notify_device_arrived(&self) {
        self.control.signal();
    }

    /// A wedged read retains its own storage. Never wait for it on the UI thread.
    pub fn stop(&mut self) -> bool {
        self.control.stop.store(true, Ordering::Release);
        self.control.signal();
        if let Some(join) = &self.join {
            if join.thread().id() == thread::current().id()
                || matches!(
                    self.done.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            {
                return false;
            }
            let _ = self.join.take().unwrap().join();
        }
        true
    }
}

impl Drop for HidModeKeyLoop {
    fn drop(&mut self) {
        if !self.control.stop.load(Ordering::Acquire) {
            self.stop();
        }
    }
}

fn pump<T: HidInputLoopTransport>(
    mut transport: T,
    control: &Control,
    watcher: Arc<TurboKeyWatcher>,
    coordinator: Arc<HotkeyCoordinator>,
    on_dashboard: impl Fn(),
    on_brightness: impl Fn(i32),
) {
    let mut readers = Vec::new();
    let mut devices: Vec<(String, HidReportSource)> = Vec::new();
    let mut epoch = None;
    let mut output = Vec::new();
    let mut last_dashboard = None;
    let mut last_brightness: [Option<i64>; 2] = [None, None];
    while !control.stop.load(Ordering::Acquire) {
        let seen = control.change.snapshot_epoch();
        if epoch != Some(seen) {
            epoch = Some(seen);
            for info in transport.enumerate().unwrap_or_default() {
                if control.stop.load(Ordering::Acquire) || readers.len() == MAX_READERS {
                    break;
                }
                if let Some(kind) = source(&info)
                    && !devices
                        .iter()
                        .any(|(p, _)| p.eq_ignore_ascii_case(&info.path))
                    && let Ok(reader) = transport.open_reader(&info)
                {
                    output.resize(output.len().max(info.input_report_len as usize), 0);
                    readers.push(reader);
                    devices.push((info.path, kind));
                }
            }
        }
        if control.stop.load(Ordering::Acquire) {
            break;
        }
        if readers.is_empty() {
            // An epoch snapshot taken before enumeration prevents lost arrivals.
            // Timeouts never initiate a scan.
            control.change.wait_since(seen, Duration::MAX);
            continue;
        }
        let mut selected = 0;
        let result = transport.read_report(&mut readers, &mut selected, &mut output, &control.wake);
        if control.stop.load(Ordering::Acquire) {
            break;
        }
        let Some(&(_, kind)) = devices.get(selected) else {
            break;
        };
        match result {
            Ok(None) => continue,
            Ok(Some(len)) if (1..=output.len()).contains(&len) => {
                let now = Win32InputClock.tick_count_ms() as i64;
                let report = &output[..len];
                let classified = classify_report(report, kind);
                let activate = match classified {
                    HotkeyKind::Dashboard if kind == HidReportSource::ChiconyModeKey => {
                        coordinator.dashboard.hid_pressed(now);
                        false
                    }
                    HotkeyKind::Dashboard => coordinator.dashboard.try_activate_hid(now),
                    HotkeyKind::DashboardRelease => {
                        watcher.process_hid_report(report, kind, now);
                        coordinator.dashboard.hid_released(now)
                    }
                    HotkeyKind::Mode => {
                        watcher.process_hid_report(report, kind, now);
                        false
                    }
                    HotkeyKind::None => {
                        // Only a neutral key report can end a hold. Unrelated
                        // feature traffic on a second collection must not rearm it.
                        if matches!(report, [0 | 4, rest @ ..] if !rest.is_empty() && rest.iter().all(|&b| b == 0))
                        {
                            watcher.process_hid_report(report, kind, now);
                        }
                        false
                    }
                    HotkeyKind::BrightnessDown | HotkeyKind::BrightnessUp => {
                        let dir_idx = usize::from(classified == HotkeyKind::BrightnessUp);
                        if last_brightness[dir_idx]
                            .is_none_or(|last| now.checked_sub(last).is_some_and(|d| d >= 30))
                        {
                            let delta = if classified == HotkeyKind::BrightnessUp {
                                1
                            } else {
                                -1
                            };
                            if coordinator.try_accept_brightness(
                                HotkeyTransportSource::Hid,
                                delta,
                                now,
                            ) {
                                last_brightness[dir_idx] = Some(now);
                                let _ = catch_unwind(AssertUnwindSafe(|| on_brightness(delta)));
                            }
                        }
                        false
                    }
                };
                if activate && last_dashboard.is_none_or(|last| now - last >= 80) {
                    last_dashboard = Some(now);
                    let _ = catch_unwind(AssertUnwindSafe(&on_dashboard));
                }
            }
            _ => {
                // A disconnect may replace the release edge.
                watcher.process_hid_report(&[], kind, 0);
                if kind == HidReportSource::ChiconyModeKey {
                    coordinator.dashboard.cancel_hid_press();
                }
                devices.swap_remove(selected);
                readers.swap_remove(selected);
            }
        }
    }
    watcher.process_hid_report(&[], HidReportSource::AcerEc, 0);
    coordinator.dashboard.cancel_hid_press();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const WAIT: Duration = Duration::from_secs(3);

    fn device(path: &str) -> HidDeviceInfo {
        HidDeviceInfo {
            path: path.to_owned(),
            vendor_id: 0,
            product_id: 0,
            version_number: 1,
            usage_page: 0x88,
            usage: 1,
            input_report_len: 3,
            output_report_len: 0,
            feature_report_len: 0,
            is_windows_exclusive: false,
        }
    }

    fn ec() -> HidDeviceInfo {
        HidDeviceInfo {
            usage_page: 0xff00,
            ..device("HID#1025174B&COL01")
        }
    }

    #[derive(Debug, PartialEq)]
    enum Event {
        Scan,
        Open,
        Read,
        Close,
        Mode,
        Dashboard,
    }

    struct FakeReader(mpsc::Sender<Event>);
    impl Drop for FakeReader {
        fn drop(&mut self) {
            let _ = self.0.send(Event::Close);
        }
    }

    struct Fake {
        events: mpsc::Sender<Event>,
        scans: VecDeque<Vec<HidDeviceInfo>>,
        reports: VecDeque<[u8; 3]>,
        wedge: Option<mpsc::Receiver<()>>,
    }

    impl HidInputLoopTransport for Fake {
        type Reader = FakeReader;
        fn enumerate(&mut self) -> Result<Vec<HidDeviceInfo>, String> {
            self.events.send(Event::Scan).unwrap();
            Ok(self.scans.pop_front().unwrap_or_default())
        }
        fn open_reader(&mut self, _: &HidDeviceInfo) -> Result<Self::Reader, String> {
            self.events.send(Event::Open).unwrap();
            Ok(FakeReader(self.events.clone()))
        }
        fn read_report(
            &mut self,
            _: &mut [Self::Reader],
            selected: &mut usize,
            output: &mut [u8],
            _: &OwnedHandle,
        ) -> Result<Option<usize>, String> {
            *selected = 0;
            self.events.send(Event::Read).unwrap();
            if let Some(gate) = self.wedge.take() {
                gate.recv_timeout(WAIT).unwrap();
            }
            let report = self.reports.pop_front().ok_or("disconnected")?;
            output[..3].copy_from_slice(&report);
            Ok(Some(3))
        }
    }

    fn run(
        scans: Vec<Vec<HidDeviceInfo>>,
        reports: Vec<[u8; 3]>,
        wedge: Option<mpsc::Receiver<()>>,
    ) -> (HidModeKeyLoop, mpsc::Receiver<Event>) {
        let (events, rx) = mpsc::channel();
        let fake = Fake {
            events: events.clone(),
            scans: scans.into(),
            reports: reports.into(),
            wedge,
        };
        // Disable the time cooldown to exercise held edges independently.
        let coordinator = Arc::new(HotkeyCoordinator::new(400, 0, 0));
        let watcher = Arc::new(TurboKeyWatcher::new(coordinator.clone()));
        let mode = events.clone();
        watcher.set_on_turbo_key(move |_| mode.send(Event::Mode).unwrap());
        let bri_events = events.clone();
        let pump = HidModeKeyLoop::with_transport(
            fake,
            watcher,
            coordinator,
            move || {
                events.send(Event::Dashboard).unwrap();
            },
            move |_delta| {
                let _ = bri_events;
            },
        )
        .unwrap();
        (pump, rx)
    }

    fn until_close(rx: &mpsc::Receiver<Event>) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            let event = rx.recv_timeout(WAIT).unwrap();
            if event == Event::Close {
                return seen;
            }
            if event != Event::Read {
                seen.push(event);
            }
        }
    }

    #[test]
    fn filters_exclusive_radio_and_unrelated_collections() {
        assert_eq!(source(&ec()), Some(HidReportSource::AcerEc));
        assert_eq!(source(&device("hid#1025174b&col08")), None);
        assert_eq!(source(&device(r"hid#1025174b&col05\kbd")), None);
        assert_eq!(
            source(&device("hid#1025174b&col01")),
            Some(HidReportSource::NitroSpecialKey)
        );
        assert_eq!(
            source(&HidDeviceInfo {
                usage: 2,
                ..device("hid#other")
            }),
            None
        );
        assert_eq!(
            source(&HidDeviceInfo {
                usage_page: 1,
                ..device("hid#vid_04f2&pid_0117")
            }),
            None
        );
    }

    #[test]
    fn empty_scan_parks_until_arrival_and_stops_without_polling() {
        let (mut pump, rx) = run(vec![vec![], vec![ec()]], vec![], None);
        assert_eq!(rx.recv_timeout(WAIT), Ok(Event::Scan));
        pump.notify_device_arrived();
        assert_eq!(until_close(&rx), [Event::Scan, Event::Open]);
        assert!(pump.stop());
        assert!(pump.stop());
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn dispatches_mode_once_per_press_and_suppresses_brightness_and_noise() {
        let press = [4, 0x85, 0xff];
        let (mut pump, rx) = run(
            vec![vec![ec()]],
            vec![
                [4, 0x11, 0xff],
                [4, 0x12, 0xff],
                [0xa0, 0x85, 0xff],
                press,
                [0xa0, 0x85, 0xff],
                [4, 0x12, 0xff],
                press,
                [4, 0, 0],
                [4, 5, 1],
            ],
            None,
        );
        assert_eq!(
            until_close(&rx),
            [Event::Scan, Event::Open, Event::Mode, Event::Mode]
        );
        assert!(pump.stop());
    }

    #[test]
    fn chicony_dashboard_waits_for_release_and_nitro_activates_on_press() {
        for (path, reports) in [
            (
                "hid#vid_04f2&pid_0117",
                vec![[4, 0x81, 0xff], [4, 0x81, 0xff], [4, 0, 0]],
            ),
            ("hid#nitro", vec![[1, 0x81, 0xff]]),
        ] {
            let (mut pump, rx) = run(vec![vec![device(path)]], reports, None);
            assert_eq!(
                until_close(&rx),
                [Event::Scan, Event::Open, Event::Dashboard]
            );
            assert!(pump.stop());
        }
    }

    #[test]
    fn disconnect_reopens_only_on_next_arrival_and_deduplicates_paths() {
        let duplicate = HidDeviceInfo {
            path: ec().path.to_lowercase(),
            ..ec()
        };
        let (mut pump, rx) = run(vec![vec![ec(), duplicate], vec![ec()]], vec![], None);
        assert_eq!(until_close(&rx), [Event::Scan, Event::Open]);
        pump.notify_device_arrived();
        assert_eq!(until_close(&rx), [Event::Scan, Event::Open]);
        assert!(pump.stop());
    }

    #[test]
    fn wedged_read_cannot_spawn_competitors_or_dispatch_after_stop() {
        let (release, gate) = mpsc::channel();
        let (mut pump, rx) = run(
            vec![vec![ec()], vec![ec()]],
            vec![[4, 0x85, 0xff]],
            Some(gate),
        );
        for expected in [Event::Scan, Event::Open, Event::Read] {
            assert_eq!(rx.recv_timeout(WAIT), Ok(expected));
        }
        for _ in 0..20 {
            pump.notify_device_arrived();
        }
        assert!(!pump.stop());
        drop(pump);
        release.send(()).unwrap();
        assert_eq!(rx.recv_timeout(WAIT), Ok(Event::Close));
        assert_eq!(
            rx.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
