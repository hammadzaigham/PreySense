//! Demand-driven ETW DXGI/DxgKrnl Present FPS & frametime monitor.
//!
//! Mirrors `PreySense.Overlay/EtwFpsMonitor.cs`:
//! - Strictly demand-driven: constructing `EtwFpsMonitor` creates **zero** ETW
//!   sessions, allocates **zero** trace buffers, and spawns **zero** threads.
//! - Uses kernel-side PID + DXGI EventId=42 filters so system-wide graphics
//!   events are never enabled when there is no foreground target.
//! - Prefers DXGI PresentStart (filtering out `DXGI_PRESENT_TEST`) and avoids
//!   double-counting DxgKrnl Flip events when DXGI is active for the same PID.
//! - Computes trailing 1 s FPS, average frame time (ms), and 1% low FPS from a
//!   360-frame QPC ring buffer with a 2 s staleness cutoff.
//! - Wraps the Win32 `EVENT_RECORD` callback in `std::panic::catch_unwind`.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use preysense_platform::windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND, GetLastError, SYSTEMTIME,
    WIN32_ERROR,
};
use preysense_platform::windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, ENABLE_TRACE_PARAMETERS,
    ENABLE_TRACE_PARAMETERS_VERSION_2, EVENT_CONTROL_CODE_DISABLE_PROVIDER,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_TYPE_EVENT_ID,
    EVENT_FILTER_TYPE_PID, EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_RECORD, EVENT_TRACE,
    EVENT_TRACE_CONTROL_FLUSH, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP,
    EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2,
    PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_RAW_TIMESTAMP,
    PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE, ProcessTrace, StartTraceW, StopTraceW,
    WNODE_FLAG_TRACED_GUID, WNODE_HEADER,
};
use preysense_platform::windows_core::{GUID, PCWSTR};

/// ETW session name matching `PreySense.Overlay/EtwFpsMonitor.cs`.
pub const SESSION_NAME: &str = "FpsMonitorSession";

/// `Microsoft-Windows-DXGI` provider GUID (DX11 + some DX12 user-mode swapchains).
pub const DXGI_PROVIDER_ID: GUID = GUID::from_u128(0xCA11C036_0102_4A2D_A6AD_F03CFED5D3C9);
/// `Microsoft-Windows-DxgKrnl` provider GUID (DX12 flip-model + Vulkan kernel presents).
pub const DXGKRNL_PROVIDER_ID: GUID = GUID::from_u128(0x802EC45A_1E99_4B83_9920_87C98277BA9D);

pub const EVENT_DXGI_PRESENT_START: u16 = 42;
pub const DXGKRNL_TASK_FLIP: u16 = 14;
pub const DXGKRNL_OPCODE_START: u8 = 1;
pub const DXGKRNL_KEYWORD_PRESENT: u64 = 0x0000_0400_0000_0000;
const DXGI_PRESENT_TEST: u32 = 0x1;
const TRACE_LEVEL_INFORMATION: u8 = 4;

/// Maximum age in seconds before the last asynchronous ETW batch expires.
pub const MAX_SAMPLE_AGE_SECONDS: i64 = 2;
/// Rolling frame timestamp buffer capacity (holds a full 1 s window up to 360 FPS).
pub const ROLLING_WINDOW_SIZE: usize = 360;
const MAX_SESSION_NAME_CHARS: usize = 1024;
const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;

/// Computed FPS and frametime statistics from the rolling present ring buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameRateSample {
    pub fps: f64,
    pub frame_time_ms: f64,
    pub avg_frame_time_ms: f64,
    pub one_percent_low_fps: Option<f64>,
    pub point_one_percent_low_fps: Option<f64>,
    pub sample_count: usize,
}

/// Pure, lock-free-friendly present-timestamp ring buffer suitable for deterministic
/// unit tests with synthetic QPC timestamps and frequencies.
#[derive(Debug, Clone)]
pub struct FrameTimestampBuffer {
    frame_times: [i64; ROLLING_WINDOW_SIZE],
    head: usize,
    filled: usize,
    last_target_pid: u32,
    dxgi_active_for_current_pid: bool,
}

impl Default for FrameTimestampBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTimestampBuffer {
    pub const fn new() -> Self {
        Self {
            frame_times: [0; ROLLING_WINDOW_SIZE],
            head: 0,
            filled: 0,
            last_target_pid: 0,
            dxgi_active_for_current_pid: false,
        }
    }

    pub fn reset(&mut self) {
        self.head = 0;
        self.filled = 0;
        self.dxgi_active_for_current_pid = false;
    }

    pub fn clear_for_pid_switch(&mut self, new_pid: u32) {
        self.last_target_pid = new_pid;
        self.reset();
    }

    pub const fn filled(&self) -> usize {
        self.filled
    }

    pub const fn is_dxgi_active(&self) -> bool {
        self.dxgi_active_for_current_pid
    }

    /// Records one present event timestamp (in raw QPC ticks).
    /// When both DXGI and DxgKrnl fire for the same PID, DXGI wins and DxgKrnl
    /// events are ignored to prevent double counting.
    pub fn record_present(&mut self, target_pid: u32, is_dxgi_present: bool, timestamp_qpc: i64) {
        if target_pid != self.last_target_pid {
            self.last_target_pid = target_pid;
            self.head = 0;
            self.filled = 0;
            self.dxgi_active_for_current_pid = is_dxgi_present;
        } else if is_dxgi_present {
            self.dxgi_active_for_current_pid = true;
        } else if self.dxgi_active_for_current_pid {
            return;
        }

        self.frame_times[self.head] = timestamp_qpc;
        self.head = (self.head + 1) % ROLLING_WINDOW_SIZE;
        if self.filled < ROLLING_WINDOW_SIZE {
            self.filled += 1;
        }
    }

    /// Computes instantaneous trailing 1 s FPS, matching `EtwFpsMonitor.SampleFps()`.
    /// Avoids allocating/sorting per-frame deltas when only FPS is needed.
    pub fn sample_fps(&self, now_qpc: i64, qpc_frequency: i64) -> Option<f64> {
        if self.filled < 2 || qpc_frequency <= 0 {
            return None;
        }

        let newest_idx = (self.head + ROLLING_WINDOW_SIZE - 1) % ROLLING_WINDOW_SIZE;
        let newest = self.frame_times[newest_idx];
        let max_age = MAX_SAMPLE_AGE_SECONDS.saturating_mul(qpc_frequency);
        if now_qpc.saturating_sub(newest) > max_age {
            return None;
        }

        let cutoff = newest.saturating_sub(qpc_frequency);
        let mut count = 1usize;
        let mut oldest = newest;

        for i in 2..=self.filled {
            let idx = (self.head + ROLLING_WINDOW_SIZE - i) % ROLLING_WINDOW_SIZE;
            let t = self.frame_times[idx];
            if t < cutoff {
                break;
            }
            oldest = t;
            count += 1;
        }

        if count < 2 {
            return None;
        }
        let elapsed = (newest - oldest) as f64 / (qpc_frequency as f64);
        if !elapsed.is_finite() || elapsed <= 0.0 {
            return None;
        }

        let fps = (count - 1) as f64 / elapsed;
        (fps.is_finite() && fps > 0.0).then_some(fps)
    }

    /// Computes trailing 1 s FPS, frametime (ms), and 1% low FPS from QPC timestamps.
    pub fn sample_metrics(&self, now_qpc: i64, qpc_frequency: i64) -> Option<FrameRateSample> {
        if self.filled < 2 || qpc_frequency <= 0 {
            return None;
        }

        let newest_idx = (self.head + ROLLING_WINDOW_SIZE - 1) % ROLLING_WINDOW_SIZE;
        let newest = self.frame_times[newest_idx];
        let max_age = MAX_SAMPLE_AGE_SECONDS.saturating_mul(qpc_frequency);
        if now_qpc.saturating_sub(newest) > max_age {
            return None;
        }

        let cutoff = newest.saturating_sub(qpc_frequency);
        let mut count = 1usize;
        let mut oldest = newest;
        let mut delta_ticks = [0_i64; ROLLING_WINDOW_SIZE];
        let mut delta_count = 0usize;
        let mut sum_ticks = 0_i128;
        let mut prev = newest;
        let freq_f = qpc_frequency as f64;

        for i in 2..=self.filled {
            let idx = (self.head + ROLLING_WINDOW_SIZE - i) % ROLLING_WINDOW_SIZE;
            let t = self.frame_times[idx];
            if t < cutoff {
                break;
            }
            if prev > t {
                let dt = prev - t;
                delta_ticks[delta_count] = dt;
                delta_count += 1;
                sum_ticks += i128::from(dt);
            }
            prev = t;
            oldest = t;
            count += 1;
        }

        if count < 2 {
            return None;
        }
        let elapsed = (newest - oldest) as f64 / freq_f;
        if !elapsed.is_finite() || elapsed <= 0.0 {
            return None;
        }

        let fps = (count - 1) as f64 / elapsed;
        if !fps.is_finite() || fps <= 0.0 {
            return None;
        }
        let frame_time_ms = 1000.0 / fps;
        let inv_freq_ms = 1000.0 / freq_f;
        let deltas = &mut delta_ticks[..delta_count];
        let avg_frame_time_ms = if !deltas.is_empty() {
            ((sum_ticks as f64) * inv_freq_ms) / deltas.len() as f64
        } else {
            frame_time_ms
        };

        let one_percent_low_fps = if deltas.len() >= 2 {
            let idx = ((((deltas.len() - 1) as f64) * 0.99).ceil() as usize).min(deltas.len() - 1);
            let (_, &mut p99_ticks, _) = deltas.select_nth_unstable(idx);
            let p99_ms = (p99_ticks as f64) * inv_freq_ms;
            if p99_ms.is_finite() && p99_ms > 0.0 {
                Some(1000.0 / p99_ms)
            } else {
                None
            }
        } else {
            None
        };

        let point_one_percent_low_fps = if deltas.len() >= 100 {
            let idx = ((((deltas.len() - 1) as f64) * 0.999).ceil() as usize).min(deltas.len() - 1);
            let (_, &mut p999_ticks, _) = deltas.select_nth_unstable(idx);
            let p999_ms = (p999_ticks as f64) * inv_freq_ms;
            if p999_ms.is_finite() && p999_ms > 0.0 {
                Some(1000.0 / p999_ms)
            } else {
                None
            }
        } else {
            None
        };

        Some(FrameRateSample {
            fps,
            frame_time_ms,
            avg_frame_time_ms,
            one_percent_low_fps,
            point_one_percent_low_fps,
            sample_count: count,
        })
    }
}

/// Checks whether a raw `EVENT_RECORD` corresponds to a DXGI PresentStart or
/// DxgKrnl Flip Start event for `target_pid`.
///
/// # Safety
/// `record` must point to a valid `EVENT_RECORD` whose `UserData` (when non-null)
/// is readable for at least `UserDataLength` bytes.
pub unsafe fn classify_event_record(record: &EVENT_RECORD, target_pid: u32) -> Option<(bool, i64)> {
    if target_pid == 0 {
        return None;
    }

    let hdr = &record.EventHeader;
    if hdr.ProcessId != target_pid {
        return None;
    }

    let is_dxgi_present =
        hdr.ProviderId == DXGI_PROVIDER_ID && hdr.EventDescriptor.Id == EVENT_DXGI_PRESENT_START;
    let is_dxgkrnl_present = !is_dxgi_present
        && hdr.ProviderId == DXGKRNL_PROVIDER_ID
        && hdr.EventDescriptor.Task == DXGKRNL_TASK_FLIP
        && hdr.EventDescriptor.Opcode == DXGKRNL_OPCODE_START;

    if !is_dxgi_present && !is_dxgkrnl_present {
        return None;
    }

    if is_dxgi_present {
        let ptr_size: usize = if (hdr.Flags as u32 & EVENT_HEADER_FLAG_32_BIT_HEADER) != 0 {
            4
        } else {
            8
        };
        if usize::from(record.UserDataLength) >= ptr_size + 4 && !record.UserData.is_null() {
            // SAFETY: Caller guarantees `UserData` is readable for `UserDataLength` bytes,
            // and we verified `UserDataLength >= ptr_size + 4`. `read_unaligned` handles
            // arbitrary alignment inside ETW payload buffers.
            let flags = unsafe {
                let ptr = (record.UserData as *const u8).add(ptr_size) as *const u32;
                ptr.read_unaligned()
            };
            if (flags & DXGI_PRESENT_TEST) != 0 {
                return None;
            }
        }
    }

    Some((is_dxgi_present, hdr.TimeStamp))
}

// ---------------------------------------------------------------------------
// ABI-verified `EVENT_TRACE_LOGFILEW` / `OpenTraceW` bindings (needed because
// `preysense-platform` does not enable `Win32_System_Time`).
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct RawTimeZoneInformation {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SYSTEMTIME,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SYSTEMTIME,
    daylight_bias: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawTraceLogfileHeader {
    buffer_size: u32,
    version: u32,
    provider_version: u32,
    number_of_processors: u32,
    end_time: i64,
    timer_resolution: u32,
    maximum_file_size: u32,
    log_file_mode: u32,
    buffers_written: u32,
    log_instance_guid: GUID,
    logger_name: *mut u16,
    log_file_name: *mut u16,
    time_zone: RawTimeZoneInformation,
    boot_time: i64,
    perf_freq: i64,
    start_time: i64,
    reserved_flags: u32,
    buffers_lost: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawEventTraceLogfileW {
    log_file_name: *mut u16,
    logger_name: *mut u16,
    current_time: i64,
    buffers_read: u32,
    process_trace_mode: u32,
    current_event: EVENT_TRACE,
    logfile_header: RawTraceLogfileHeader,
    buffer_callback: Option<unsafe extern "system" fn(*mut RawEventTraceLogfileW) -> u32>,
    buffer_size: u32,
    filled: u32,
    events_lost: u32,
    event_record_callback: Option<unsafe extern "system" fn(*mut EVENT_RECORD)>,
    is_kernel_trace: u32,
    context: *mut c_void,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<RawTimeZoneInformation>() == 172);
    assert!(size_of::<RawTraceLogfileHeader>() == 280);
    assert!(size_of::<RawEventTraceLogfileW>() == 448);
    assert!(offset_of!(RawEventTraceLogfileW, logger_name) == 8);
    assert!(offset_of!(RawEventTraceLogfileW, process_trace_mode) == 28);
    assert!(offset_of!(RawEventTraceLogfileW, buffer_callback) == 400);
    assert!(offset_of!(RawEventTraceLogfileW, event_record_callback) == 424);
    assert!(offset_of!(RawEventTraceLogfileW, context) == 440);
};

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenTraceW(logfile: *mut RawEventTraceLogfileW) -> PROCESSTRACE_HANDLE;
}

// ---------------------------------------------------------------------------
// Demand-driven ETW session state & monitor
// ---------------------------------------------------------------------------

struct EtwSharedState {
    target_pid: AtomicU32,
    stopped: AtomicBool,
    cancel_requested: AtomicBool,
    ring: Mutex<FrameTimestampBuffer>,
}

struct SessionHandles {
    session_handle: CONTROLTRACE_HANDLE,
    trace_handle: PROCESSTRACE_HANDLE,
    worker: Option<JoinHandle<()>>,
    flush_props: Option<Box<SessionPropertiesBuffer>>,
}

impl Default for SessionHandles {
    fn default() -> Self {
        Self {
            session_handle: CONTROLTRACE_HANDLE { Value: 0 },
            trace_handle: PROCESSTRACE_HANDLE { Value: 0 },
            worker: None,
            flush_props: None,
        }
    }
}

/// Demand-driven real-time ETW FPS monitor for DXGI and DxgKrnl present events.
///
/// Creating an `EtwFpsMonitor` performs zero allocations, starts no ETW session,
/// and spawns no thread. Call [`start`](Self::start) only while an active overlay
/// FPS consumer is visible, and [`stop`](Self::stop) (or drop) as soon as it stops.
pub struct EtwFpsMonitor {
    shared: Arc<EtwSharedState>,
    session_gate: Mutex<SessionHandles>,
    running: AtomicBool,
    flush_pending: AtomicBool,
    last_enable_error: AtomicU32,
}

impl std::fmt::Debug for EtwFpsMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EtwFpsMonitor")
            .field("target_pid", &self.target_pid())
            .field("running", &self.is_running())
            .field("stopped", &self.is_stopped())
            .finish()
    }
}

impl Default for EtwFpsMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl EtwFpsMonitor {
    /// Creates an idle monitor with no ETW session, no buffers, and no worker thread.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(EtwSharedState {
                target_pid: AtomicU32::new(0),
                stopped: AtomicBool::new(false),
                cancel_requested: AtomicBool::new(false),
                ring: Mutex::new(FrameTimestampBuffer::new()),
            }),
            session_gate: Mutex::new(SessionHandles::default()),
            running: AtomicBool::new(false),
            flush_pending: AtomicBool::new(false),
            last_enable_error: AtomicU32::new(0),
        }
    }

    pub fn try_claim_flush(&self) -> bool {
        !self.is_cancel_requested()
            && !self.is_stopped()
            && !self.flush_pending.swap(true, Ordering::AcqRel)
    }

    pub fn finish_claimed_flush(&self) {
        // Coalesce samples throughout an in-flight ControlTraceW, including time
        // spent waiting for the session gate during startup or teardown.
        if !self.is_cancel_requested() {
            self.flush_pending_frames();
        }
        self.flush_pending.store(false, Ordering::Release);
    }

    /// Returns the most recent non-zero `EnableTraceEx2` failure status, if any.
    pub fn last_enable_error(&self) -> Option<u32> {
        let code = self.last_enable_error.load(Ordering::Acquire);
        (code != 0).then_some(code)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Acquire)
    }

    /// Marks this monitor for cancellation so a queued or in-flight [`start`](Self::start)
    /// aborts promptly without blocking the UI thread. [`stop`](Self::stop) still performs
    /// full handle teardown when invoked.
    pub fn request_stop(&self) {
        self.shared.cancel_requested.store(true, Ordering::Release);
    }

    pub fn is_cancel_requested(&self) -> bool {
        self.shared.cancel_requested.load(Ordering::Acquire)
    }

    pub fn target_pid(&self) -> u32 {
        self.shared.target_pid.load(Ordering::Acquire)
    }

    /// Updates the tracked foreground PID, resets the rolling frame window, and
    /// re-applies kernel PID/EventId filters if a live ETW session is open.
    pub fn set_target_pid(&self, pid: u32) {
        let handles = self.session_gate.lock().unwrap_or_else(|e| e.into_inner());
        let prev = self.shared.target_pid.swap(pid, Ordering::AcqRel);
        if prev == pid {
            return;
        }
        {
            let mut ring = self.shared.ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.reset();
        }
        if self.shared.stopped.load(Ordering::Acquire) || handles.session_handle.Value == 0 {
            return;
        }
        if pid != 0 {
            let err = apply_kernel_filters(handles.session_handle, pid).err().unwrap_or(0);
            self.last_enable_error.store(err, Ordering::Release);
        } else {
            disable_providers(handles.session_handle);
            self.last_enable_error.store(0, Ordering::Release);
        }
    }

    /// Records a synthetic or real present timestamp directly into the rolling buffer.
    pub fn record_present_timestamp(
        &self,
        target_pid: u32,
        is_dxgi_present: bool,
        timestamp_qpc: i64,
    ) {
        let mut ring = self.shared.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.record_present(target_pid, is_dxgi_present, timestamp_qpc);
    }

    /// Starts the ETW session and spawns the background `ProcessTrace` thread.
    /// Returns `Ok(())` if the session started, or an error describing why ETW could
    /// not be started (e.g. non-elevated process lacking trace privilege).
    pub fn start<F>(&self, target_pid: u32, on_ready: Option<F>) -> Result<(), u32>
    where
        F: FnOnce() + Send + 'static,
    {
        {
            let mut handles = self.session_gate.lock().unwrap_or_else(|e| e.into_inner());
            if self.shared.stopped.load(Ordering::Acquire)
                || self.shared.cancel_requested.load(Ordering::Acquire)
            {
                return Err(ERROR_WMI_INSTANCE_NOT_FOUND.0);
            }
            if handles.worker.is_some() || handles.trace_handle.Value != 0 {
                return Ok(());
            }
            if target_pid != 0 {
                self.shared.target_pid.store(target_pid, Ordering::Release);
            }

            force_stop_stale_session();

            if self.shared.stopped.load(Ordering::Acquire)
                || self.shared.cancel_requested.load(Ordering::Acquire)
            {
                return Err(ERROR_WMI_INSTANCE_NOT_FOUND.0);
            }

            let mut props_buf = build_session_properties_buffer();
            let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };

            // SAFETY: `props_buf` is an 8-byte-aligned `EVENT_TRACE_PROPERTIES` buffer
            // with trailing space for the wide session name and log file name.
            let mut status = unsafe {
                StartTraceW(
                    &mut session_handle,
                    SESSION_NAME_PCWSTR,
                    &mut props_buf.props,
                )
            };

            if status == ERROR_ALREADY_EXISTS {
                reset_session_properties_buffer(&mut props_buf);
                // SAFETY: `props_buf` is a properly sized, 8-byte-aligned `EVENT_TRACE_PROPERTIES` buffer.
                let query_status = unsafe {
                    ControlTraceW(
                        CONTROLTRACE_HANDLE { Value: 0 },
                        SESSION_NAME_PCWSTR,
                        &mut props_buf.props,
                        EVENT_TRACE_CONTROL_QUERY,
                    )
                };
                if query_status == ERROR_SUCCESS {
                    // SAFETY: `ControlTraceW(EVENT_TRACE_CONTROL_QUERY)` populates
                    // `Wnode.HistoricalContext` in the aligned `EVENT_TRACE_PROPERTIES` struct.
                    let historical_ctx =
                        unsafe { props_buf.props.Wnode.Anonymous1.HistoricalContext };
                    session_handle = CONTROLTRACE_HANDLE {
                        Value: historical_ctx,
                    };
                    status = ERROR_SUCCESS;
                } else {
                    status = query_status;
                }
            }

            if status != ERROR_SUCCESS {
                return Err(status.0);
            }

            if self.shared.stopped.load(Ordering::Acquire)
                || self.shared.cancel_requested.load(Ordering::Acquire)
            {
                reset_session_properties_buffer(&mut props_buf);
                // SAFETY: Stops the session we just started before returning early on cancellation.
                unsafe {
                    let _ = StopTraceW(session_handle, SESSION_NAME_PCWSTR, &mut props_buf.props);
                }
                return Err(ERROR_WMI_INSTANCE_NOT_FOUND.0);
            }

            let active_pid = self.shared.target_pid.load(Ordering::Acquire);
            if active_pid != 0 {
                let err = apply_kernel_filters(session_handle, active_pid)
                    .err()
                    .unwrap_or(0);
                self.last_enable_error.store(err, Ordering::Release);
            } else {
                self.last_enable_error.store(0, Ordering::Release);
            }

            let mut logger_name_w = SESSION_NAME_WIDE;
            let raw_ctx = Arc::into_raw(Arc::clone(&self.shared)) as *mut c_void;
            // SAFETY: `RawEventTraceLogfileW` is POD with zeroed unused fields and
            // exact Windows x64 ABI layout verified by compile-time assertions.
            let mut logfile: RawEventTraceLogfileW = unsafe { core::mem::zeroed() };
            logfile.logger_name = logger_name_w.as_mut_ptr();
            logfile.process_trace_mode = PROCESS_TRACE_MODE_REAL_TIME
                | PROCESS_TRACE_MODE_EVENT_RECORD
                | PROCESS_TRACE_MODE_RAW_TIMESTAMP;
            logfile.event_record_callback = Some(event_record_callback);
            logfile.context = raw_ctx;

            // SAFETY: `logger_name_w` outlives the `OpenTraceW` call and `raw_ctx` stays
            // alive until reclaimed after `ProcessTrace` returns.
            let trace_handle = unsafe { OpenTraceW(&mut logfile) };
            if trace_handle.Value == 0 || trace_handle.Value == INVALID_PROCESSTRACE_HANDLE {
                // SAFETY: Reads the last Win32 error immediately after `OpenTraceW` fails.
                let open_err = unsafe { GetLastError().0 };
                // SAFETY: `OpenTraceW` failed so no callback will ever observe `raw_ctx`.
                unsafe {
                    drop(Arc::from_raw(raw_ctx as *const EtwSharedState));
                }
                reset_session_properties_buffer(&mut props_buf);
                // SAFETY: Stops the session we just acquired so nothing leaks.
                unsafe {
                    let _ = StopTraceW(session_handle, SESSION_NAME_PCWSTR, &mut props_buf.props);
                }
                return Err(if open_err != 0 {
                    open_err
                } else {
                    ERROR_WMI_INSTANCE_NOT_FOUND.0
                });
            }

            // Spawn the worker while holding `session_gate` so `stop()` cannot race
            // ahead of thread registration and leave the worker unjoined/detached.
            let context_addr = raw_ctx as usize;
            let worker = thread::Builder::new()
                .name("preysense-etw-fps".to_owned())
                .spawn(move || {
                    let handle = [trace_handle];
                    // SAFETY: `handle` is valid and `context_addr` remains alive until
                    // `ProcessTrace` returns, after which we reclaim the `Arc`.
                    unsafe {
                        let _ = ProcessTrace(&handle, None, None);
                        drop(Arc::from_raw(context_addr as *const EtwSharedState));
                    }
                });

            match worker {
                Ok(join) => {
                    handles.session_handle = session_handle;
                    handles.trace_handle = trace_handle;
                    handles.worker = Some(join);
                    handles.flush_props = Some(props_buf);
                    self.running.store(true, Ordering::Release);
                }
                Err(_) => {
                    // SAFETY: Worker never started, so close trace and reclaim `Arc`.
                    unsafe {
                        let _ = CloseTrace(trace_handle);
                        drop(Arc::from_raw(raw_ctx as *const EtwSharedState));
                    }
                    reset_session_properties_buffer(&mut props_buf);
                    // SAFETY: Clean up the orphaned session handle.
                    unsafe {
                        let _ =
                            StopTraceW(session_handle, SESSION_NAME_PCWSTR, &mut props_buf.props);
                    }
                    return Err(ERROR_WMI_INSTANCE_NOT_FOUND.0);
                }
            }
        }

        // Invoke `on_ready` after releasing `session_gate` so callbacks may call `set_target_pid`.
        if let Some(cb) = on_ready
            && !self.shared.stopped.load(Ordering::Acquire)
        {
            let _ = catch_unwind(AssertUnwindSafe(cb));
        }

        Ok(())
    }

    /// Flushes pending real-time buffers. Called only by the shared 1 s telemetry
    /// producer — no independent flush timer exists.
    pub fn flush_pending_frames(&self) {
        let mut handles = self.session_gate.lock().unwrap_or_else(|e| e.into_inner());
        let session_handle = handles.session_handle;
        if self.shared.stopped.load(Ordering::Acquire) || session_handle.Value == 0 {
            return;
        }
        let props_buf = handles
            .flush_props
            .get_or_insert_with(build_session_properties_buffer);
        reset_session_properties_buffer(props_buf);
        // SAFETY: `props_buf` is a valid, 8-byte-aligned `EVENT_TRACE_PROPERTIES` buffer.
        unsafe {
            let _ = ControlTraceW(
                session_handle,
                PCWSTR::null(),
                &mut props_buf.props,
                EVENT_TRACE_CONTROL_FLUSH,
            );
        }
    }

    /// Samples instantaneous FPS using the system QPC clock.
    pub fn sample_fps(&self) -> Option<f64> {
        let (now, freq) = query_qpc_now_and_freq()?;
        let ring = self.shared.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.sample_fps(now, freq)
    }

    /// Samples full FPS / frametime / 1% low metrics using the system QPC clock.
    pub fn sample_metrics(&self) -> Option<FrameRateSample> {
        let (now, freq) = query_qpc_now_and_freq()?;
        let ring = self.shared.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.sample_metrics(now, freq)
    }

    /// Samples FPS / frametime against synthetic QPC ticks (useful for tests & replay).
    pub fn sample_metrics_at(&self, now_qpc: i64, qpc_frequency: i64) -> Option<FrameRateSample> {
        let ring = self.shared.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.sample_metrics(now_qpc, qpc_frequency)
    }

    /// Cleanly tears down the trace handle, stops the ETW session, and joins the
    /// worker thread. Safe to call multiple times or on an unstarted monitor.
    pub fn stop(&self) {
        let (trace_handle, session_handle, worker, flush_props) = {
            let mut handles = self.session_gate.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.cancel_requested.store(true, Ordering::Release);
            if self.shared.stopped.swap(true, Ordering::AcqRel) {
                return;
            }
            let th = handles.trace_handle;
            handles.trace_handle = PROCESSTRACE_HANDLE { Value: 0 };
            let sh = handles.session_handle;
            handles.session_handle = CONTROLTRACE_HANDLE { Value: 0 };
            let w = handles.worker.take();
            let fp = handles.flush_props.take();
            (th, sh, w, fp)
        };

        if trace_handle.Value != 0 && trace_handle.Value != INVALID_PROCESSTRACE_HANDLE {
            // SAFETY: Closes the live `OpenTraceW` handle so `ProcessTrace` unblocks.
            unsafe {
                let _ = CloseTrace(trace_handle);
            }
        }
        if session_handle.Value != 0 {
            let mut props_buf = flush_props.unwrap_or_else(build_session_properties_buffer);
            reset_session_properties_buffer(&mut props_buf);
            // SAFETY: Stops the ETW session owned by this monitor.
            unsafe {
                let _ = StopTraceW(session_handle, SESSION_NAME_PCWSTR, &mut props_buf.props);
            }
        }
        if let Some(join) = worker {
            let _ = join.join();
        }
        self.last_enable_error.store(0, Ordering::Release);
        self.running.store(false, Ordering::Release);
    }
}

impl Drop for EtwFpsMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe extern "system" fn event_record_callback(record: *mut EVENT_RECORD) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if record.is_null() {
            return;
        }
        // SAFETY: ETW guarantees `record` is valid for the duration of this callback,
        // and `UserContext` holds a valid `Arc<EtwSharedState>` raw pointer kept alive
        // until after `ProcessTrace` returns.
        let rec = unsafe { &*record };
        if rec.UserContext.is_null() {
            return;
        }
        // SAFETY: Borrowed reference does not decrement the `Arc` strong count.
        let state = unsafe { &*(rec.UserContext as *const EtwSharedState) };
        if state.stopped.load(Ordering::Acquire) {
            return;
        }
        let target_pid = state.target_pid.load(Ordering::Acquire);
        // SAFETY: `rec` originates from ETW with valid `UserData`/`UserDataLength`.
        let Some((is_dxgi, timestamp)) = (unsafe { classify_event_record(rec, target_pid) }) else {
            return;
        };
        if let Ok(mut ring) = state.ring.lock() {
            // Re-check target PID while holding `ring` so a concurrent `set_target_pid`
            // reset cannot let an in-flight event from the previous process repopulate it.
            if state.stopped.load(Ordering::Acquire)
                || state.target_pid.load(Ordering::Acquire) != target_pid
            {
                return;
            }
            ring.record_present(target_pid, is_dxgi, timestamp);
        }
    }));
}

fn disable_providers(session_handle: CONTROLTRACE_HANDLE) {
    // SAFETY: Disables providers on a valid active ETW session handle.
    unsafe {
        let _ = EnableTraceEx2(
            session_handle,
            &DXGI_PROVIDER_ID,
            EVENT_CONTROL_CODE_DISABLE_PROVIDER.0,
            0,
            0,
            0,
            0,
            None,
        );
        let _ = EnableTraceEx2(
            session_handle,
            &DXGKRNL_PROVIDER_ID,
            EVENT_CONTROL_CODE_DISABLE_PROVIDER.0,
            0,
            0,
            0,
            0,
            None,
        );
    }
}

fn apply_kernel_filters(session_handle: CONTROLTRACE_HANDLE, pid: u32) -> Result<(), u32> {
    let dxgi_status =
        enable_provider_with_filters(session_handle, &DXGI_PROVIDER_ID, 0, pid, true);
    let dxgkrnl_status = enable_provider_with_filters(
        session_handle,
        &DXGKRNL_PROVIDER_ID,
        DXGKRNL_KEYWORD_PRESENT,
        pid,
        false,
    );
    if dxgi_status != ERROR_SUCCESS.0 {
        Err(dxgi_status)
    } else if dxgkrnl_status != ERROR_SUCCESS.0 {
        Err(dxgkrnl_status)
    } else {
        Ok(())
    }
}

#[repr(C)]
struct EventFilterEventId {
    filter_in: u8,
    reserved: u8,
    count: u16,
    events: [u16; 1],
}

const _: () = {
    assert!(size_of::<EventFilterEventId>() == 6);
};

fn enable_provider_with_filters(
    session_handle: CONTROLTRACE_HANDLE,
    provider_id: &GUID,
    keyword: u64,
    pid: u32,
    apply_dxgi_event_id_filter: bool,
) -> u32 {
    let pid_val = pid;
    let event_id_filter = EventFilterEventId {
        filter_in: 1,
        reserved: 0,
        count: 1,
        events: [EVENT_DXGI_PRESENT_START],
    };

    let mut descs = [EVENT_FILTER_DESCRIPTOR::default(); 2];
    descs[0] = EVENT_FILTER_DESCRIPTOR {
        Ptr: ptr::addr_of!(pid_val) as u64,
        Size: size_of::<u32>() as u32,
        Type: EVENT_FILTER_TYPE_PID,
    };
    let filter_count = if apply_dxgi_event_id_filter {
        descs[1] = EVENT_FILTER_DESCRIPTOR {
            Ptr: ptr::addr_of!(event_id_filter) as u64,
            Size: size_of::<EventFilterEventId>() as u32,
            Type: EVENT_FILTER_TYPE_EVENT_ID,
        };
        2
    } else {
        1
    };

    let params = ENABLE_TRACE_PARAMETERS {
        Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
        EnableProperty: 0,
        ControlFlags: 0,
        SourceId: GUID::zeroed(),
        EnableFilterDesc: descs.as_mut_ptr(),
        FilterDescCount: filter_count,
    };

    // SAFETY: `pid_val`, `event_id_buf`, `descs`, and `params` remain live for the entire
    // synchronous `EnableTraceEx2` call.
    unsafe {
        EnableTraceEx2(
            session_handle,
            provider_id,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            TRACE_LEVEL_INFORMATION,
            keyword,
            0,
            0,
            Some(&params),
        )
        .0
    }
}

fn force_stop_stale_session() {
    let mut ctrl_buf = build_session_properties_buffer();
    // SAFETY: Attempts to stop any orphaned session with the same name before starting.
    let status: WIN32_ERROR = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE { Value: 0 },
            SESSION_NAME_PCWSTR,
            &mut ctrl_buf.props,
            EVENT_TRACE_CONTROL_STOP,
        )
    };
    if status != ERROR_SUCCESS && status != ERROR_WMI_INSTANCE_NOT_FOUND {
        reset_session_properties_buffer(&mut ctrl_buf);
        // SAFETY: Fallback StopTraceW call for stale session cleanup.
        unsafe {
            let _ = StopTraceW(
                CONTROLTRACE_HANDLE { Value: 0 },
                SESSION_NAME_PCWSTR,
                &mut ctrl_buf.props,
            );
        }
    }
}

#[repr(C, align(8))]
struct SessionPropertiesBuffer {
    props: EVENT_TRACE_PROPERTIES,
    logger_name: [u16; MAX_SESSION_NAME_CHARS],
    log_file_name: [u16; MAX_SESSION_NAME_CHARS],
}

// SAFETY: `SessionPropertiesBuffer` is an owned POD scratch buffer passed to ETW Win32 APIs.
// Its `EVENT_TRACE_PROPERTIES` fields contain no Rust-owned pointers or thread-affine handles.
unsafe impl Send for SessionPropertiesBuffer {}

const _: () = {
    assert!(
        offset_of!(SessionPropertiesBuffer, logger_name) == size_of::<EVENT_TRACE_PROPERTIES>()
    );
    assert!(
        std::mem::align_of::<SessionPropertiesBuffer>()
            >= std::mem::align_of::<EVENT_TRACE_PROPERTIES>()
    );
};

fn build_session_properties_buffer() -> Box<SessionPropertiesBuffer> {
    let mut buf = Box::new(SessionPropertiesBuffer {
        props: EVENT_TRACE_PROPERTIES::default(),
        logger_name: [0; MAX_SESSION_NAME_CHARS],
        log_file_name: [0; MAX_SESSION_NAME_CHARS],
    });
    reset_session_properties_buffer(&mut buf);
    buf
}

fn reset_session_properties_buffer(buf: &mut SessionPropertiesBuffer) {
    let total_size = size_of::<SessionPropertiesBuffer>();
    let logger_offset = offset_of!(SessionPropertiesBuffer, logger_name);
    buf.props = EVENT_TRACE_PROPERTIES {
        Wnode: WNODE_HEADER {
            BufferSize: total_size as u32,
            Flags: WNODE_FLAG_TRACED_GUID,
            ClientContext: 0,
            ..Default::default()
        },
        LogFileMode: EVENT_TRACE_REAL_TIME_MODE,
        LogFileNameOffset: 0,
        LoggerNameOffset: logger_offset as u32,
        BufferSize: 8,
        MinimumBuffers: 8,
        MaximumBuffers: 16,
        ..Default::default()
    };
    buf.logger_name[0] = 0;
    buf.log_file_name[0] = 0;
}

const SESSION_NAME_WIDE: [u16; SESSION_NAME.len() + 1] = {
    let bytes = SESSION_NAME.as_bytes();
    let mut out = [0u16; SESSION_NAME.len() + 1];
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] < 0x80, "SESSION_NAME must be ASCII");
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
};

const SESSION_NAME_PCWSTR: PCWSTR = PCWSTR(SESSION_NAME_WIDE.as_ptr());

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(lpperformancecount: *mut i64) -> i32;
    fn QueryPerformanceFrequency(lpfrequency: *mut i64) -> i32;
}

fn query_qpc_now_and_freq() -> Option<(i64, i64)> {
    static CACHED_QPC_FREQ: AtomicI64 = AtomicI64::new(0);
    let mut now = 0i64;
    // SAFETY: Writes into valid stack-allocated `i64` output.
    unsafe {
        if QueryPerformanceCounter(&mut now) == 0 {
            return None;
        }
    }
    let mut freq = CACHED_QPC_FREQ.load(Ordering::Relaxed);
    if freq <= 0 {
        // SAFETY: `QueryPerformanceFrequency` is constant for the entire Windows boot session.
        unsafe {
            if QueryPerformanceFrequency(&mut freq) == 0 || freq <= 0 {
                return None;
            }
        }
        CACHED_QPC_FREQ.store(freq, Ordering::Relaxed);
    }
    Some((now, freq))
}
