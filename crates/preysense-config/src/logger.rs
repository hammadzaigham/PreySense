//! Single bounded `preysense.log` logger beside `PreySense.exe`
//! (`%LOCALAPPDATA%\PreySense` fallback only when the primary folder is unwritable).
//!
//! - Hard cap: 20 MB (`preysense_defs::LOG_MAX_BYTES`), trimmed on line boundaries to ~10 MB.
//! - Zero rotations, zero `logs/` subdirectory.
//! - Background writer thread spawns **lazily** on first accepted log message (or `start()`).
//! - Redacts secrets, API keys, Bearer tokens, serial/UUID identifiers, GUIDs, and user paths.
//! - Gates debug formatting behind `is_debug_enabled()` / `debug_lazy`.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use preysense_defs::{LOG_MAX_BYTES, LOG_TRIM_TARGET_BYTES};
use preysense_platform::windows::Win32::System::SystemInformation::GetLocalTime;

/// Default log filename inside the executable (or fallback) directory.
pub const DEFAULT_LOG_FILE_NAME: &str = "preysense.log";
/// Bounded async queue capacity matching C# `RollingFileLogger.DefaultQueueCapacity`.
pub const DEFAULT_QUEUE_CAPACITY: usize = 2048;
const MAX_RECENT_ISSUES: usize = 16;
const MAX_RATE_LIMIT_KEYS: usize = 128;
const REDACTED: &str = "<redacted>";

/// Log severity levels matching C# `PreySense.LogLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum LogLevel {
    Debug = 0,
    Information = 1,
    Warning = 2,
    Error = 3,
    Critical = 4,
}

impl LogLevel {
    const fn tag(self) -> &'static str {
        match self {
            Self::Debug => "DBG",
            Self::Information => "INF",
            Self::Warning => "WRN",
            Self::Error => "ERR",
            Self::Critical => "CRT",
        }
    }

    const fn from_u8(val: u8) -> Self {
        match val {
            0 => Self::Debug,
            1 => Self::Information,
            2 => Self::Warning,
            3 => Self::Error,
            _ => Self::Critical,
        }
    }
}

/// Optional identity context used by `sanitize_log_message` beyond pattern-based redaction.
#[derive(Debug, Clone, Default)]
pub struct SanitizeContext {
    pub user_profile: Option<String>,
    pub local_app_data: Option<String>,
    pub app_data: Option<String>,
    pub user_name: Option<String>,
    pub machine_name: Option<String>,
}

impl SanitizeContext {
    /// Captures process environment paths/names once for reuse across log lines.
    pub fn from_env() -> Self {
        Self {
            user_profile: env::var("USERPROFILE").ok().filter(|s| s.len() >= 4),
            local_app_data: env::var("LOCALAPPDATA").ok().filter(|s| s.len() >= 4),
            app_data: env::var("APPDATA").ok().filter(|s| s.len() >= 4),
            user_name: env::var("USERNAME").ok().filter(|s| s.len() >= 3),
            machine_name: env::var("COMPUTERNAME").ok().filter(|s| s.len() >= 3),
        }
    }
}

/// Configuration for constructing a `BoundedFileLogger`.
#[derive(Debug, Clone)]
pub struct LoggerConfig {
    pub primary_dir: PathBuf,
    pub fallback_dir: Option<PathBuf>,
    pub max_file_bytes: u64,
    pub trim_target_bytes: u64,
    pub queue_capacity: usize,
    pub rate_limit_window: Duration,
    pub sanitize_context: SanitizeContext,
}

impl LoggerConfig {
    pub fn new(primary_dir: impl Into<PathBuf>) -> Self {
        Self {
            primary_dir: primary_dir.into(),
            fallback_dir: None,
            max_file_bytes: LOG_MAX_BYTES,
            trim_target_bytes: LOG_TRIM_TARGET_BYTES,
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
            rate_limit_window: Duration::from_secs(10),
            sanitize_context: SanitizeContext::from_env(),
        }
    }

    /// Uses the current executable's directory with `%LOCALAPPDATA%\PreySense` as fallback.
    pub fn default_beside_exe() -> Self {
        let primary = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let fallback = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("PreySense"));
        let mut cfg = Self::new(primary);
        cfg.fallback_dir = fallback;
        cfg
    }
}

enum WorkerMsg {
    Entry {
        seq: u64,
        timestamp: [u8; 23],
        level: LogLevel,
        message: String,
    },
    Clear {
        seq: u64,
    },
    Shutdown,
}

struct RateLimitState {
    last_logged: Instant,
    suppressed: u32,
}

struct ProgressState {
    processed_seq: u64,
    completed: bool,
}

struct SharedState {
    active_dir: Mutex<PathBuf>,
    recent_issues: Mutex<VecDeque<String>>,
    progress: Mutex<ProgressState>,
    progress_cv: Condvar,
    dropped_count: AtomicU64,
    sanitize_context: SanitizeContext,
    fallback_dir: Option<PathBuf>,
    max_file_bytes: u64,
    trim_target_bytes: u64,
}

struct WorkerHandle {
    sender: SyncSender<WorkerMsg>,
    thread: Option<JoinHandle<()>>,
}

/// Bounded, lazy-spawning, single-file logger with secret/PII redaction and rate limiting.
pub struct BoundedFileLogger {
    shared: Arc<SharedState>,
    min_level: AtomicU8,
    disposed: AtomicBool,
    enqueued_seq: AtomicU64,
    queue_capacity: usize,
    rate_limit_window: Duration,
    rate_limits: Mutex<[HashMap<String, RateLimitState>; 5]>,
    worker: Mutex<Option<WorkerHandle>>,
}

impl std::fmt::Debug for BoundedFileLogger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundedFileLogger")
            .field("active_log_path", &self.active_log_path())
            .field("minimum_level", &self.minimum_level())
            .field("worker_started", &self.is_worker_started())
            .field("dropped_count", &self.dropped_count())
            .finish()
    }
}

impl BoundedFileLogger {
    /// Creates a logger without spawning a background thread or touching disk until first write.
    pub fn new(config: LoggerConfig) -> Self {
        let max_file_bytes = config.max_file_bytes.max(512);
        let trim_target_bytes = config.trim_target_bytes.clamp(256, max_file_bytes);
        let shared = Arc::new(SharedState {
            active_dir: Mutex::new(config.primary_dir),
            recent_issues: Mutex::new(VecDeque::with_capacity(MAX_RECENT_ISSUES)),
            progress: Mutex::new(ProgressState {
                processed_seq: 0,
                completed: false,
            }),
            progress_cv: Condvar::new(),
            dropped_count: AtomicU64::new(0),
            sanitize_context: config.sanitize_context,
            fallback_dir: config.fallback_dir.filter(|p| !p.as_os_str().is_empty()),
            max_file_bytes,
            trim_target_bytes,
        });

        Self {
            shared,
            min_level: AtomicU8::new(LogLevel::Information as u8),
            disposed: AtomicBool::new(false),
            enqueued_seq: AtomicU64::new(0),
            queue_capacity: config.queue_capacity.max(16),
            rate_limit_window: config.rate_limit_window,
            rate_limits: Mutex::new(std::array::from_fn(|_| HashMap::new())),
            worker: Mutex::new(None),
        }
    }

    pub fn minimum_level(&self) -> LogLevel {
        LogLevel::from_u8(self.min_level.load(Ordering::Relaxed))
    }

    pub fn set_minimum_level(&self, level: LogLevel) {
        self.min_level.store(level as u8, Ordering::Relaxed);
    }

    pub fn is_debug_enabled(&self) -> bool {
        self.minimum_level() <= LogLevel::Debug
    }

    pub fn is_enabled(&self, level: LogLevel) -> bool {
        level >= self.minimum_level()
    }

    pub fn is_worker_started(&self) -> bool {
        self.worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn active_dir(&self) -> PathBuf {
        self.shared
            .active_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn active_log_path(&self) -> PathBuf {
        self.active_dir().join(DEFAULT_LOG_FILE_NAME)
    }

    pub fn dropped_count(&self) -> u64 {
        self.shared.dropped_count.load(Ordering::Relaxed)
    }

    /// Explicitly starts the background writer thread before any log entry is emitted.
    pub fn start(&self) {
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(self.spawn_worker());
        }
    }

    pub fn debug(&self, message: &str) {
        if self.is_debug_enabled() {
            self.log(LogLevel::Debug, message);
        }
    }

    /// Invokes `factory` only when `LogLevel::Debug` is enabled.
    pub fn debug_lazy<F>(&self, factory: F)
    where
        F: FnOnce() -> String,
    {
        if self.is_debug_enabled() {
            self.log(LogLevel::Debug, &factory());
        }
    }

    pub fn info(&self, message: &str) {
        self.log(LogLevel::Information, message);
    }

    pub fn warn(&self, message: &str) {
        self.log(LogLevel::Warning, message);
    }

    pub fn error(&self, message: &str) {
        self.log(LogLevel::Error, message);
    }

    pub fn critical(&self, message: &str) {
        self.log(LogLevel::Critical, message);
    }

    /// Best-effort non-blocking log for panic hooks; skips writing if the worker mutex is held
    /// by the current thread to avoid self-deadlock.
    pub fn try_critical(&self, message: &str) {
        if self.disposed.load(Ordering::Acquire) || !self.is_enabled(LogLevel::Critical) {
            return;
        }
        if message.trim().is_empty() {
            return;
        }
        let Ok(mut guard) = self.worker.try_lock() else {
            return;
        };
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        if guard.is_none() {
            *guard = Some(self.spawn_worker());
        }
        let handle = guard.as_ref().expect("worker initialized");
        let seq = self.enqueued_seq.load(Ordering::Acquire) + 1;
        let msg = WorkerMsg::Entry {
            seq,
            timestamp: format_local_timestamp(),
            level: LogLevel::Critical,
            message: message.to_owned(),
        };
        match handle.sender.try_send(msg) {
            Ok(()) => {
                self.enqueued_seq.store(seq, Ordering::Release);
            }
            Err(TrySendError::Full(_)) => {
                self.shared.dropped_count.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    pub fn log(&self, level: LogLevel, message: &str) {
        if self.disposed.load(Ordering::Acquire) || !self.is_enabled(level) {
            return;
        }
        if message.trim().is_empty() {
            return;
        }

        let text = if level >= LogLevel::Warning && !self.rate_limit_window.is_zero() {
            match self.check_rate_limit(level, message) {
                None => return,
                Some(0) => message.to_owned(),
                Some(suppressed) => format!("{message} (suppressed {suppressed} similar)"),
            }
        } else {
            message.to_owned()
        };

        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        if guard.is_none() {
            *guard = Some(self.spawn_worker());
        }

        let handle = guard.as_ref().expect("worker initialized");
        let seq = self.enqueued_seq.load(Ordering::Acquire) + 1;
        let msg = WorkerMsg::Entry {
            seq,
            timestamp: format_local_timestamp(),
            level,
            message: text,
        };
        match handle.sender.try_send(msg) {
            Ok(()) => {
                self.enqueued_seq.store(seq, Ordering::Release);
            }
            Err(TrySendError::Full(_)) => {
                self.shared.dropped_count.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Blocks until all previously enqueued entries have been flushed or `timeout` elapses.
    pub fn flush(&self, timeout: Duration) -> bool {
        if !self.is_worker_started() {
            return true;
        }
        self.flush_started(timeout)
    }

    /// Non-reentrant flush for panic hooks; skips if the worker mutex cannot be acquired.
    pub fn try_flush(&self, timeout: Duration) -> bool {
        let Ok(guard) = self.worker.try_lock() else {
            return false;
        };
        let started = guard.is_some();
        drop(guard);
        if !started {
            return true;
        }
        self.flush_started(timeout)
    }

    fn flush_started(&self, timeout: Duration) -> bool {
        let target = self.enqueued_seq.load(Ordering::Acquire);
        let deadline = Instant::now() + timeout;
        let mut progress = self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        while !progress.completed && progress.processed_seq < target {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline - now;
            let (next, _) = self
                .shared
                .progress_cv
                .wait_timeout(progress, remaining)
                .unwrap_or_else(|e| e.into_inner());
            progress = next;
        }
        true
    }

    /// Returns up to `max_count` recent sanitized warnings/errors.
    pub fn recent_warnings_and_errors(&self, max_count: usize) -> Vec<String> {
        if max_count == 0 {
            return Vec::new();
        }
        let guard = self
            .shared
            .recent_issues
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let skip = guard.len().saturating_sub(max_count);
        guard.iter().skip(skip).cloned().collect()
    }

    /// Truncates `preysense.log` to zero bytes without deleting unrelated files.
    pub fn clear(&self) {
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        let _ = self.flush(Duration::from_secs(1));
        {
            let guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref handle) = *guard {
                let seq = self.enqueued_seq.load(Ordering::Acquire) + 1;
                if handle.sender.send(WorkerMsg::Clear { seq }).is_ok() {
                    self.enqueued_seq.store(seq, Ordering::Release);
                }
                drop(guard);
                let _ = self.flush(Duration::from_secs(2));
                return;
            }
        }
        truncate_log_file(&self.active_log_path());
        if let Some(ref fallback) = self.shared.fallback_dir {
            truncate_log_file(&fallback.join(DEFAULT_LOG_FILE_NAME));
        }
        self.shared
            .recent_issues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Flushes remaining queued messages and joins the writer thread cleanly.
    pub fn shutdown(&self) {
        if self.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        let taken = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut handle) = taken {
            let _ = handle.sender.send(WorkerMsg::Shutdown);
            drop(handle.sender);
            if let Some(join) = handle.thread.take() {
                let _ = join.join();
            }
        }
    }

    fn spawn_worker(&self) -> WorkerHandle {
        let (sender, receiver) = mpsc::sync_channel::<WorkerMsg>(self.queue_capacity);
        let shared = Arc::clone(&self.shared);
        let join = thread::Builder::new()
            .name("preysense-logger".to_owned())
            .spawn(move || {
                let mut sink = FileSink::new(shared.clone());
                while let Ok(msg) = receiver.recv() {
                    match msg {
                        WorkerMsg::Entry {
                            seq,
                            timestamp,
                            level,
                            message,
                        } => {
                            sink.flush_dropped();
                            sink.write_entry(timestamp_as_str(&timestamp), level, &message);
                            let mut latest_seq = seq;

                            // Drain immediately available messages in one flush batch.
                            let mut clear_seq: Option<u64> = None;
                            let mut shutdown_after = false;
                            while let Ok(next) = receiver.try_recv() {
                                match next {
                                    WorkerMsg::Entry {
                                        seq: next_seq,
                                        timestamp: ts,
                                        level: lv,
                                        message: m,
                                    } => {
                                        sink.flush_dropped();
                                        sink.write_entry(timestamp_as_str(&ts), lv, &m);
                                        latest_seq = next_seq;
                                    }
                                    WorkerMsg::Clear { seq: next_seq } => {
                                        clear_seq = Some(next_seq);
                                        break;
                                    }
                                    WorkerMsg::Shutdown => {
                                        shutdown_after = true;
                                        break;
                                    }
                                }
                            }
                            sink.flush();
                            notify_progress(&shared, latest_seq, false);
                            if let Some(cseq) = clear_seq {
                                sink.clear();
                                notify_progress(&shared, cseq, false);
                            }
                            if shutdown_after {
                                break;
                            }
                        }
                        WorkerMsg::Clear { seq } => {
                            sink.clear();
                            notify_progress(&shared, seq, false);
                        }
                        WorkerMsg::Shutdown => break,
                    }
                }
                sink.flush_dropped();
                sink.flush();
                notify_progress(&shared, u64::MAX, true);
            })
            .expect("spawn logger thread");

        WorkerHandle {
            sender,
            thread: Some(join),
        }
    }

    fn check_rate_limit(&self, level: LogLevel, message: &str) -> Option<u32> {
        let prefix = truncate_utf8_prefix(message, 160);
        let now = Instant::now();
        let mut buckets = self.rate_limits.lock().unwrap_or_else(|e| e.into_inner());
        let map = &mut buckets[level as usize];
        if let Some(state) = map.get_mut(prefix) {
            if now.duration_since(state.last_logged) < self.rate_limit_window {
                state.suppressed = state.suppressed.saturating_add(1);
                return None;
            }
            let suppressed = state.suppressed;
            state.last_logged = now;
            state.suppressed = 0;
            return Some(suppressed);
        }
        if map.len() >= MAX_RATE_LIMIT_KEYS {
            map.retain(|_, v| now.duration_since(v.last_logged) < self.rate_limit_window);
            if map.len() >= MAX_RATE_LIMIT_KEYS {
                map.clear();
            }
        }
        map.insert(
            prefix.to_owned(),
            RateLimitState {
                last_logged: now,
                suppressed: 0,
            },
        );
        Some(0)
    }
}

fn truncate_utf8_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

impl Drop for BoundedFileLogger {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn notify_progress(shared: &SharedState, processed_seq: u64, completed: bool) {
    let mut state = shared.progress.lock().unwrap_or_else(|e| e.into_inner());
    if processed_seq > state.processed_seq {
        state.processed_seq = processed_seq;
    }
    if completed {
        state.completed = true;
    }
    shared.progress_cv.notify_all();
}

struct FileSink {
    shared: Arc<SharedState>,
    file: Option<File>,
    current_bytes: u64,
    disabled: bool,
    line_buf: String,
}

impl FileSink {
    fn new(shared: Arc<SharedState>) -> Self {
        Self {
            shared,
            file: None,
            current_bytes: 0,
            disabled: false,
            line_buf: String::with_capacity(256),
        }
    }

    fn flush_dropped(&mut self) {
        let dropped = self.shared.dropped_count.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let msg = format!("Log queue overflow: dropped {dropped} entries.");
            let ts = format_local_timestamp();
            self.write_entry(timestamp_as_str(&ts), LogLevel::Warning, &msg);
        }
    }

    fn write_entry(&mut self, timestamp: &str, level: LogLevel, message: &str) {
        let sanitized = sanitize_log_message_cow(message, &self.shared.sanitize_context);
        let tag = level.tag();
        self.line_buf.clear();
        self.line_buf.push('[');
        self.line_buf.push_str(timestamp);
        self.line_buf.push_str("] [");
        self.line_buf.push_str(tag);
        self.line_buf.push_str("] ");
        self.line_buf.push_str(&sanitized);
        self.line_buf.push_str("\r\n");

        if level >= LogLevel::Warning {
            let mut recent = self
                .shared
                .recent_issues
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if recent.len() >= MAX_RECENT_ISSUES {
                recent.pop_front();
            }
            let mut issue = String::with_capacity(tag.len() + sanitized.len() + 3);
            issue.push('[');
            issue.push_str(tag);
            issue.push_str("] ");
            issue.push_str(&sanitized);
            recent.push_back(issue);
        }

        if self.disabled {
            return;
        }

        let line_len = self.line_buf.len() as u64;
        if !self.ensure_open(line_len) {
            return;
        }
        if let Some(ref mut file) = self.file {
            if file.write_all(self.line_buf.as_bytes()).is_ok() {
                self.current_bytes = self.current_bytes.saturating_add(line_len);
                return;
            }
            self.close();
            if self.switch_to_fallback()
                && self.ensure_open(line_len)
                && let Some(ref mut fb_file) = self.file
                && fb_file.write_all(self.line_buf.as_bytes()).is_ok()
            {
                self.current_bytes = self.current_bytes.saturating_add(line_len);
                return;
            }
            self.close();
            self.disabled = true;
        }
    }

    fn ensure_open(&mut self, incoming_bytes: u64) -> bool {
        if self.file.is_some() {
            if self.current_bytes > 0
                && self.current_bytes.saturating_add(incoming_bytes) > self.shared.max_file_bytes
            {
                let path = self.current_path();
                self.close();
                self.current_bytes = trim_oldest_entries(&path, self.shared.trim_target_bytes);
                return self.open_current(incoming_bytes, true);
            }
            return true;
        }
        self.open_current(incoming_bytes, false)
    }

    fn open_current(&mut self, incoming_bytes: u64, already_trimmed: bool) -> bool {
        for attempt in 0..2 {
            let dir = self
                .shared
                .active_dir
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if fs::create_dir_all(&dir).is_ok() {
                let path = dir.join(DEFAULT_LOG_FILE_NAME);
                let existing_len = fs::metadata(&path).map_or(0, |m| m.len());
                if !already_trimmed
                    && existing_len > 0
                    && existing_len.saturating_add(incoming_bytes) > self.shared.max_file_bytes
                {
                    self.current_bytes = trim_oldest_entries(&path, self.shared.trim_target_bytes);
                } else {
                    self.current_bytes = existing_len;
                }

                if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
                    self.file = Some(file);
                    return true;
                }
            }
            self.close();
            if attempt == 0 && self.switch_to_fallback() {
                continue;
            }
            self.disabled = true;
            return false;
        }
        false
    }

    fn switch_to_fallback(&mut self) -> bool {
        let Some(ref fallback) = self.shared.fallback_dir else {
            return false;
        };
        let mut active = self
            .shared
            .active_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active
            .as_os_str()
            .eq_ignore_ascii_case(fallback.as_os_str())
        {
            return false;
        }
        *active = fallback.clone();
        self.current_bytes = 0;
        true
    }

    fn current_path(&self) -> PathBuf {
        self.shared
            .active_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .join(DEFAULT_LOG_FILE_NAME)
    }

    fn flush(&mut self) {
        if let Some(ref mut file) = self.file {
            let _ = file.flush();
        }
    }

    fn clear(&mut self) {
        self.close();
        self.current_bytes = 0;
        self.disabled = false;
        self.shared
            .recent_issues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        truncate_log_file(&self.current_path());
        if let Some(ref fallback) = self.shared.fallback_dir {
            truncate_log_file(&fallback.join(DEFAULT_LOG_FILE_NAME));
        }
    }

    fn close(&mut self) {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
    }
}

fn trim_oldest_entries(path: &Path, retain_bytes: u64) -> u64 {
    let Ok(mut reader) = File::open(path) else {
        return 0;
    };
    let Ok(meta) = reader.metadata() else {
        return 0;
    };
    let len = meta.len();
    if len <= retain_bytes {
        return len;
    }

    let start_offset = len.saturating_sub(retain_bytes);
    if reader.seek(SeekFrom::Start(start_offset)).is_err() {
        return 0;
    }

    let mut tail = Vec::with_capacity((len - start_offset) as usize);
    if reader.read_to_end(&mut tail).is_err() {
        return 0;
    }

    // Advance past the next '\n' so we never split a UTF-8 code point or log line.
    let slice = if start_offset > 0
        && let Some(pos) = tail.iter().position(|&b| b == b'\n')
    {
        &tail[pos + 1..]
    } else {
        &tail[..]
    };

    let Ok(mut writer) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
    else {
        return 0;
    };
    if writer.write_all(slice).is_err() || writer.flush().is_err() {
        return 0;
    }
    slice.len() as u64
}

fn truncate_log_file(path: &Path) {
    if !path.is_file() {
        return;
    }
    if let Ok(file) = OpenOptions::new().write(true).truncate(true).open(path) {
        drop(file);
    }
}

fn format_local_timestamp() -> [u8; 23] {
    // SAFETY: `GetLocalTime` writes into a valid stack-allocated `SYSTEMTIME` struct.
    let st = unsafe { GetLocalTime() };
    let y = st.wYear;
    let mo = st.wMonth;
    let d = st.wDay;
    let h = st.wHour;
    let mi = st.wMinute;
    let s = st.wSecond;
    let ms = st.wMilliseconds;
    [
        b'0' + ((y / 1000) % 10) as u8,
        b'0' + ((y / 100) % 10) as u8,
        b'0' + ((y / 10) % 10) as u8,
        b'0' + (y % 10) as u8,
        b'-',
        b'0' + ((mo / 10) % 10) as u8,
        b'0' + (mo % 10) as u8,
        b'-',
        b'0' + ((d / 10) % 10) as u8,
        b'0' + (d % 10) as u8,
        b' ',
        b'0' + ((h / 10) % 10) as u8,
        b'0' + (h % 10) as u8,
        b':',
        b'0' + ((mi / 10) % 10) as u8,
        b'0' + (mi % 10) as u8,
        b':',
        b'0' + ((s / 10) % 10) as u8,
        b'0' + (s % 10) as u8,
        b'.',
        b'0' + ((ms / 100) % 10) as u8,
        b'0' + ((ms / 10) % 10) as u8,
        b'0' + (ms % 10) as u8,
    ]
}

fn timestamp_as_str(buf: &[u8; 23]) -> &str {
    std::str::from_utf8(buf).expect("ASCII timestamp")
}

/// Redacts personal paths, API keys, secrets, Bearer tokens, serial/UUID identifiers,
/// GUIDs, usernames, and machine names from diagnostic/log text.
pub fn sanitize_log_message(input: &str, ctx: &SanitizeContext) -> String {
    sanitize_log_message_cow(input, ctx).into_owned()
}

fn sanitize_log_message_cow<'a>(input: &'a str, ctx: &SanitizeContext) -> Cow<'a, str> {
    if input.is_empty() {
        return Cow::Borrowed("");
    }

    let mut text = Cow::Borrowed(input);
    if let Some(ref p) = ctx.local_app_data {
        text = apply_pass(text, |s| replace_ascii_ci(s, p, "%LOCALAPPDATA%"));
    }
    if let Some(ref p) = ctx.app_data {
        text = apply_pass(text, |s| replace_ascii_ci(s, p, "%APPDATA%"));
    }
    if let Some(ref p) = ctx.user_profile {
        text = apply_pass(text, |s| replace_ascii_ci(s, p, "%USERPROFILE%"));
    }

    text = apply_pass(text, redact_windows_paths);
    text = apply_pass(text, redact_key_value_secrets);
    text = apply_pass(text, redact_cli_secrets);
    text = apply_pass(text, redact_bearer_tokens);
    text = apply_pass(text, redact_serial_identifiers);
    text = apply_pass(text, redact_guids);

    if let Some(ref user) = ctx.user_name
        && user.len() >= 3
    {
        text = apply_pass(text, |s| replace_word_ci(s, user, REDACTED));
    }
    if let Some(ref machine) = ctx.machine_name
        && machine.len() >= 3
    {
        text = apply_pass(text, |s| replace_word_ci(s, machine, REDACTED));
    }

    text
}

fn apply_pass<'a>(current: Cow<'a, str>, pass: impl FnOnce(&str) -> Cow<'_, str>) -> Cow<'a, str> {
    match current {
        Cow::Borrowed(s) => match pass(s) {
            Cow::Borrowed(_) => Cow::Borrowed(s),
            Cow::Owned(next) => Cow::Owned(next),
        },
        Cow::Owned(s) => match pass(&s) {
            Cow::Borrowed(_) => Cow::Owned(s),
            Cow::Owned(next) => Cow::Owned(next),
        },
    }
}

fn replace_ascii_ci<'a>(haystack: &'a str, needle: &str, replacement: &str) -> Cow<'a, str> {
    if needle.len() < 4 || haystack.len() < needle.len() {
        return Cow::Borrowed(haystack);
    }
    if needle.is_ascii() {
        let h_bytes = haystack.as_bytes();
        let n_bytes = needle.as_bytes();
        let mut out = None::<String>;
        let mut last_copied = 0;
        let mut i = 0;
        while i + n_bytes.len() <= h_bytes.len() {
            if h_bytes[i..i + n_bytes.len()].eq_ignore_ascii_case(n_bytes) {
                let buf = out.get_or_insert_with(|| String::with_capacity(haystack.len()));
                buf.push_str(&haystack[last_copied..i]);
                buf.push_str(replacement);
                i += n_bytes.len();
                last_copied = i;
            } else {
                let ch = haystack[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
        return match out {
            Some(mut buf) => {
                buf.push_str(&haystack[last_copied..]);
                Cow::Owned(buf)
            }
            None => Cow::Borrowed(haystack),
        };
    }

    // Unicode-safe case-insensitive match for non-ASCII paths (avoids byte-offset mismatches
    // on chars like Turkish 'İ' whose lowercasing expands UTF-8 byte length).
    let n_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut chars = haystack.char_indices().peekable();
    while let Some((start_idx, _)) = chars.peek().copied() {
        if let Some(matched_len) = match_lower_prefix(&haystack[start_idx..], &n_lower) {
            let buf = out.get_or_insert_with(|| String::with_capacity(haystack.len()));
            buf.push_str(&haystack[last_copied..start_idx]);
            buf.push_str(replacement);
            last_copied = start_idx + matched_len;
            while chars.peek().is_some_and(|&(idx, _)| idx < last_copied) {
                chars.next();
            }
        } else {
            chars.next();
        }
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&haystack[last_copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(haystack),
    }
}

fn match_lower_prefix(slice: &str, needle_lower: &[char]) -> Option<usize> {
    let mut needle_idx = 0;
    for (byte_offset, ch) in slice.char_indices() {
        for lower_ch in ch.to_lowercase() {
            if needle_lower.get(needle_idx) != Some(&lower_ch) {
                return None;
            }
            needle_idx += 1;
        }
        if needle_idx == needle_lower.len() {
            return Some(byte_offset + ch.len_utf8());
        }
    }
    None
}

fn finish_cow<'a>(input: &'a str, out: Option<String>, last_copied: usize) -> Cow<'a, str> {
    match out {
        Some(mut buf) => {
            buf.push_str(&input[last_copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(input),
    }
}

fn push_redacted(out: &mut Option<String>, input: &str, last_copied: &mut usize, val_start: usize) {
    let buf = out.get_or_insert_with(|| String::with_capacity(input.len()));
    buf.push_str(&input[*last_copied..val_start]);
    buf.push_str(REDACTED);
    *last_copied = val_start;
}

fn replace_word_ci<'a>(haystack: &'a str, word: &str, replacement: &str) -> Cow<'a, str> {
    if word.is_empty() || haystack.is_empty() {
        return Cow::Borrowed(haystack);
    }
    let word_folded: String = word.chars().flat_map(char::to_lowercase).collect();
    let word_chars: Vec<char> = word_folded.chars().collect();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;
    while i < haystack.len() {
        let prev_is_word = haystack[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !prev_is_word {
            let mut cursor = haystack[i..].char_indices();
            let mut matched_len = None;
            let mut wi = 0usize;
            let mut end_rel = 0usize;
            let mut ok = true;
            while wi < word_chars.len() {
                let Some((off, ch)) = cursor.next() else {
                    ok = false;
                    break;
                };
                end_rel = off + ch.len_utf8();
                for lc in ch.to_lowercase() {
                    if wi >= word_chars.len() || lc != word_chars[wi] {
                        ok = false;
                        break;
                    }
                    wi += 1;
                }
                if !ok {
                    break;
                }
            }
            if ok && wi == word_chars.len() {
                let next_is_word = haystack[i + end_rel..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
                if !next_is_word {
                    matched_len = Some(end_rel);
                }
            }
            if let Some(len) = matched_len {
                let buf = out.get_or_insert_with(|| String::with_capacity(haystack.len()));
                buf.push_str(&haystack[last_copied..i]);
                buf.push_str(replacement);
                i += len;
                last_copied = i;
                continue;
            }
        }
        let ch = haystack[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    finish_cow(haystack, out, last_copied)
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn redact_windows_paths(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        // A drive letter must start a token, or the "s:/" in https:// would match.
        if i > 0 && is_word_byte(bytes[i - 1]) {
            i += 1;
            continue;
        }
        let root_len = match &bytes[i..] {
            [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic() => 3,
            [b'\\', b'\\', b'?', b'\\', _, b':', b'\\', ..] => 7,
            [b'\\', b'\\', ..] => 2,
            [b'/', b'/', ..] if i == 0 || !matches!(bytes[i - 1], b':' | b'/') => 2,
            [b'%', ..] => {
                let Some(root) = match_prefix_ci(
                    &bytes[i..],
                    &["%USERPROFILE%", "%LOCALAPPDATA%", "%APPDATA%"],
                ) else {
                    i += 1;
                    continue;
                };
                root.len()
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let quote = input[..i]
            .chars()
            .next_back()
            .filter(|c| matches!(c, '"' | '\''));
        let tail = &input[i + root_len..];
        let len = match quote {
            Some(q) => tail.find([q, '\r', '\n']).unwrap_or(tail.len()),
            None => unquoted_path_len(tail),
        };
        let end = i + root_len + len;
        // Keep established environment aliases for diagnostics, but never expose
        // an executable's relative path after the profile prefix was replaced.
        if bytes[i] != b'%' || ends_with_exe(&input[i..end]) {
            push_redacted(&mut out, input, &mut last_copied, i);
            last_copied = end;
        }
        i = end;
    }
    finish_cow(input, out, last_copied)
}

fn ends_with_exe(value: &str) -> bool {
    value
        .get(value.len().saturating_sub(4)..)
        .is_some_and(|s| s.eq_ignore_ascii_case(".exe"))
}

fn unquoted_path_len(tail: &str) -> usize {
    // Spaces are legal inside a path. Continue through a later directory
    // separator or executable suffix, stopping before the next log field.
    const SEPARATORS: [char; 12] = [
        ' ', '"', '\r', '\n', '\t', '|', '<', '>', ':', '=', ';', ',',
    ];
    let mut offset = 0;
    let mut end = 0;
    for part in tail.split_inclusive(SEPARATORS) {
        if offset > 0 && (part.starts_with(r"\\") || part.starts_with("//")) {
            break;
        }
        let word = part
            .trim_end_matches(SEPARATORS)
            .trim_end_matches(['.', ')', ']', '}', '\'']);
        let executable = ends_with_exe(word);
        if offset == 0 || word.contains(['\\', '/']) || executable {
            end = offset + word.len();
        }
        if executable || !part.ends_with([' ', ',']) {
            break;
        }
        offset += part.len();
    }
    end
}

fn redact_key_value_secrets(input: &str) -> Cow<'_, str> {
    const KEYS: &[&str] = &[
        "steamgriddb_api_key",
        "steamgriddbapikey",
        "steamgriddb_key",
        "x-api-key",
        "api_key",
        "api-key",
        "apikey",
        "credential",
        "password",
        "passwd",
        "secret",
        "token",
    ];
    redact_named_values(input, KEYS, true)
}

fn redact_serial_identifiers(input: &str) -> Cow<'_, str> {
    const KEYS: &[&str] = &[
        "serial number",
        "serialnumber",
        "machine guid",
        "machine id",
        "system uuid",
        "bios uuid",
        "serial",
        "s/n",
        "sn",
    ];
    redact_named_values(input, KEYS, false)
}

fn redact_named_values<'a>(
    input: &'a str,
    keys: &[&str],
    allow_any_value_char: bool,
) -> Cow<'a, str> {
    let bytes = input.as_bytes();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;

    while i < bytes.len() {
        let at_boundary = i == 0 || !is_word_byte(bytes[i - 1]);
        if at_boundary && let Some(matched) = match_prefix_ci(&bytes[i..], keys) {
            let mut j = i + matched.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b':' | b'=') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let quote = if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                    let q = bytes[j];
                    j += 1;
                    Some(q)
                } else {
                    None
                };
                let val_start = j;
                while j < bytes.len() {
                    let b = bytes[j];
                    let stop = if let Some(q) = quote {
                        b == q
                    } else if allow_any_value_char {
                        b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b',' | b';')
                    } else {
                        !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'{' | b'}'))
                    };
                    if stop {
                        break;
                    }
                    j += 1;
                }
                let min_len = if allow_any_value_char { 1 } else { 4 };
                if j - val_start >= min_len {
                    push_redacted(&mut out, input, &mut last_copied, val_start);
                    last_copied = j;
                    i = j;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    finish_cow(input, out, last_copied)
}

fn redact_cli_secrets(input: &str) -> Cow<'_, str> {
    const FLAGS: &[&str] = &[
        "--steamgriddb-key",
        "--steamgriddb_key",
        "-steamgriddb-key",
        "--api-key",
        "--api_key",
        "-api-key",
        "--apikey",
        "--password",
        "-password",
        "--passwd",
        "-passwd",
        "--secret",
        "-secret",
        "--token",
        "-token",
    ];
    let bytes = input.as_bytes();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;

    while i < bytes.len() {
        let at_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if at_boundary && let Some(matched) = match_prefix_ci(&bytes[i..], FLAGS) {
            let mut j = i + matched.len();
            if j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                    j += 1;
                }
                let val_start = j;
                while j < bytes.len()
                    && !bytes[j].is_ascii_whitespace()
                    && !matches!(bytes[j], b'"' | b'\'')
                {
                    j += 1;
                }
                if j > val_start {
                    push_redacted(&mut out, input, &mut last_copied, val_start);
                    last_copied = j;
                    i = j;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    finish_cow(input, out, last_copied)
}

fn redact_bearer_tokens(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;

    while i < bytes.len() {
        if i + 7 <= bytes.len()
            && (i == 0 || !is_word_byte(bytes[i - 1]))
            && bytes[i..i + 6].eq_ignore_ascii_case(b"Bearer")
            && bytes[i + 6].is_ascii_whitespace()
        {
            let mut j = i + 6;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let val_start = j;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric()
                    || matches!(bytes[j], b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'='))
            {
                j += 1;
            }
            if j - val_start >= 6 {
                push_redacted(&mut out, input, &mut last_copied, val_start);
                last_copied = j;
                i = j;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    finish_cow(input, out, last_copied)
}

fn redact_guids(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut out = None::<String>;
    let mut last_copied = 0;
    let mut i = 0;

    while i < bytes.len() {
        if let Some(len) = guid_len_at(&bytes[i..]) {
            push_redacted(&mut out, input, &mut last_copied, i);
            last_copied = i + len;
            i += len;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    finish_cow(input, out, last_copied)
}

fn guid_len_at(s: &[u8]) -> Option<usize> {
    let (offset, has_brace) = if s.first() == Some(&b'{') {
        (1, true)
    } else {
        (0, false)
    };
    if s.len() < offset + 36 {
        return None;
    }
    let body = &s[offset..offset + 36];
    for (idx, &b) in body.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    if has_brace {
        if s.get(offset + 36) == Some(&b'}') {
            Some(38)
        } else {
            None
        }
    } else {
        Some(36)
    }
}

fn match_prefix_ci<'a>(slice: &[u8], candidates: &[&'a str]) -> Option<&'a str> {
    for &cand in candidates {
        let cb = cand.as_bytes();
        if slice.len() >= cb.len() && slice[..cb.len()].eq_ignore_ascii_case(cb) {
            return Some(cand);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_redacts_drive_and_unc_paths_without_losing_diagnostics() {
        let message = r"[2026-12-27 18:23:45.123] v4.0.0 target=D:\Games\MyFolder\game.exe, fallback=e:/Steam/bin/game.exe; source=\\server\share\game.exe status=0x80070002 https://example.org/releases/v4.0.0";
        assert_eq!(
            sanitize_log_message(message, &SanitizeContext::default()),
            "[2026-12-27 18:23:45.123] v4.0.0 target=<redacted>, fallback=<redacted>; source=<redacted> status=0x80070002 https://example.org/releases/v4.0.0"
        );
    }

    #[test]
    fn logger_redacts_paths_with_spaces_and_unicode() {
        let message = r#"Launch "D:\Private Games\日本語\Game Client.exe" via '\\server\Shared Games\client.exe' or E:/Program Files (x86)/Steam/My Game.exe failed (code 2)"#;
        assert_eq!(
            sanitize_log_message(message, &SanitizeContext::default()),
            r#"Launch "<redacted>" via '<redacted>' or <redacted> failed (code 2)"#
        );
    }

    #[test]
    fn logger_hides_executable_suffix_after_profile_substitution() {
        let ctx = SanitizeContext {
            user_profile: Some(r"C:\Users\Alice".into()),
            ..SanitizeContext::default()
        };
        assert_eq!(
            sanitize_log_message(r"target=C:\Users\Alice\Secret Games\play.EXE code=2", &ctx),
            "target=<redacted> code=2"
        );
    }

    #[test]
    fn logger_handles_extended_paths_and_unc_shares_alongside_https() {
        assert_eq!(
            sanitize_log_message(
                r"\\?\D:\Games, Inc\game.exe //server/share/data.bin https://example.org/download?version=4.0.0",
                &SanitizeContext::default()
            ),
            "<redacted> <redacted> https://example.org/download?version=4.0.0"
        );
    }
}
