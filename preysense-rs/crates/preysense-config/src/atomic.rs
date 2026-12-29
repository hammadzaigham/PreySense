//! Same-directory atomic JSON replacement with durable Win32 flushing,
//! byte-identical write skipping, orphan temp cleanup, and coalesced save timing.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_platform::windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2,
    HANDLE,
};
use preysense_platform::windows::Win32::Storage::FileSystem::{
    FILE_FLAG_WRITE_THROUGH, FlushFileBuffers, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW, REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW,
};
use preysense_platform::windows_core::HSTRING;
use thiserror::Error;

const MAX_REPLACE_ATTEMPTS: u32 = 5;
const RETRY_BASE_MS: u64 = 15;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Result of an atomic file write attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicWriteOutcome {
    /// Bytes were flushed to a temp file and atomically moved/replaced onto the target.
    Written,
    /// Existing target file was already byte-identical; no disk write occurred.
    SkippedUnchanged,
}

/// Errors produced by atomic persistence operations.
#[derive(Debug, Error)]
pub enum AtomicWriteError {
    #[error("target path must have a non-empty parent directory: {0}")]
    MissingDirectory(PathBuf),
    #[error("temp name prefix must not be empty")]
    EmptyPrefix,
    #[error("I/O error for '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Win32 atomic replace failed for '{path}': {source}")]
    Win32Replace {
        path: PathBuf,
        #[source]
        source: preysense_platform::windows_core::Error,
    },
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Atomically writes `bytes` to `target` using a same-directory temp file,
/// `FILE_FLAG_WRITE_THROUGH`, `FlushFileBuffers`, and `ReplaceFileW` / `MoveFileExW`.
///
/// Skips writing entirely when `target` already contains byte-identical content.
pub fn write_atomic(
    target: &Path,
    bytes: &[u8],
    temp_prefix: &str,
) -> Result<AtomicWriteOutcome, AtomicWriteError> {
    if temp_prefix.trim().is_empty() {
        return Err(AtomicWriteError::EmptyPrefix);
    }
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AtomicWriteError::MissingDirectory(target.to_path_buf()))?;

    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|source| AtomicWriteError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
    }

    if is_file_byte_identical(target, bytes) {
        return Ok(AtomicWriteOutcome::SkippedUnchanged);
    }

    cleanup_orphan_temps(dir, temp_prefix);

    let temp_path = unique_temp_path(dir, temp_prefix);
    let mut guard = TempFileGuard::new(temp_path.clone());

    write_and_flush_durable(&temp_path, bytes)?;
    replace_with_retries(&temp_path, target)?;
    guard.disarm();

    Ok(AtomicWriteOutcome::Written)
}

/// Writes `bytes` unconditionally to a brand-new temp file and replaces `target`,
/// returning an untouched backup path chosen without overwriting any different prior backup.
pub fn write_untouched_backup(
    target: &Path,
    backup_stem: &str,
    original_bytes: &[u8],
) -> Result<PathBuf, AtomicWriteError> {
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AtomicWriteError::MissingDirectory(target.to_path_buf()))?;

    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|source| AtomicWriteError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
    }

    let candidate = select_backup_path(dir, backup_stem, original_bytes);
    if is_file_byte_identical(&candidate, original_bytes) {
        return Ok(candidate);
    }

    let temp_prefix = format!("{backup_stem}.bak");
    let _ = write_atomic(&candidate, original_bytes, &temp_prefix)?;
    Ok(candidate)
}

/// Removes stale `{temp_prefix}.*.tmp` files in `directory` older than a grace window.
pub fn cleanup_orphan_temps(directory: &Path, temp_prefix: &str) {
    const ORPHAN_GRACE: Duration = Duration::from_secs(60);
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let now = SystemTime::now();
    let head = format!("{temp_prefix}.");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with(&head) && name_str.ends_with(".tmp") {
            let is_old = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age >= ORPHAN_GRACE);
            if is_old {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn select_backup_path(dir: &Path, stem: &str, expected_bytes: &[u8]) -> PathBuf {
    let first = dir.join(format!("{stem}.v4.bak.json"));
    if !first.exists() || is_file_byte_identical(&first, expected_bytes) {
        return first;
    }
    for idx in 1..10_000u32 {
        let next = dir.join(format!("{stem}.v4.bak-{idx}.json"));
        if !next.exists() || is_file_byte_identical(&next, expected_bytes) {
            return next;
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!("{stem}.v4.bak-{nanos}.json"))
}

fn unique_temp_path(dir: &Path, temp_prefix: &str) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!("{temp_prefix}.{pid}.{seq}.{nanos:x}.tmp"))
}

fn is_file_byte_identical(target: &Path, expected: &[u8]) -> bool {
    let Ok(meta) = fs::metadata(target) else {
        return false;
    };
    if !meta.is_file() || meta.len() != expected.len() as u64 {
        return false;
    }
    let Ok(mut file) = File::open(target) else {
        return false;
    };
    let mut buf = [0u8; 8192];
    let mut offset = 0usize;
    loop {
        match file.read(&mut buf) {
            Ok(0) => return offset == expected.len(),
            Ok(n) => {
                let end = match offset.checked_add(n) {
                    Some(e) if e <= expected.len() => e,
                    _ => return false,
                };
                if buf[..n] != expected[offset..end] {
                    return false;
                }
                offset = end;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

fn write_and_flush_durable(temp_path: &Path, bytes: &[u8]) -> Result<(), AtomicWriteError> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_WRITE_THROUGH.0)
        .open(temp_path)
        .map_err(|source| AtomicWriteError::Io {
            path: temp_path.to_path_buf(),
            source,
        })?;

    file.write_all(bytes)
        .map_err(|source| AtomicWriteError::Io {
            path: temp_path.to_path_buf(),
            source,
        })?;
    file.flush().map_err(|source| AtomicWriteError::Io {
        path: temp_path.to_path_buf(),
        source,
    })?;

    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: `file` is an open, valid writable Win32 file handle for the duration of this call.
    unsafe { FlushFileBuffers(handle) }.map_err(|source| AtomicWriteError::Win32Replace {
        path: temp_path.to_path_buf(),
        source,
    })?;

    Ok(())
}

fn replace_with_retries(temp_path: &Path, target_path: &Path) -> Result<(), AtomicWriteError> {
    let temp_w = HSTRING::from(temp_path.as_os_str());
    let target_w = HSTRING::from(target_path.as_os_str());

    for attempt in 1..=MAX_REPLACE_ATTEMPTS {
        let result = if target_path.exists() {
            // SAFETY: Both `HSTRING` arguments are valid null-terminated UTF-16 paths and the
            // temp file handle has already been closed.
            unsafe {
                ReplaceFileW(
                    &target_w,
                    &temp_w,
                    None,
                    REPLACEFILE_IGNORE_MERGE_ERRORS,
                    None,
                    None,
                )
            }
            .or_else(|err| {
                let code = err.code().0 as u32 & 0xFFFF;
                if code == ERROR_FILE_NOT_FOUND.0
                    || code == ERROR_UNABLE_TO_MOVE_REPLACEMENT.0
                    || code == ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.0
                {
                    // SAFETY: Both paths are valid null-terminated UTF-16 strings; temp exists and
                    // write-through replacement is requested.
                    unsafe {
                        MoveFileExW(
                            &temp_w,
                            &target_w,
                            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                        )
                    }
                } else {
                    Err(err)
                }
            })
        } else {
            // SAFETY: Both paths are valid null-terminated UTF-16 strings; target does not yet
            // exist or will be replaced atomically with write-through semantics.
            unsafe {
                MoveFileExW(
                    &temp_w,
                    &target_w,
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            }
        };

        match result {
            Ok(()) => return Ok(()),
            Err(source) => {
                if attempt == MAX_REPLACE_ATTEMPTS {
                    return Err(AtomicWriteError::Win32Replace {
                        path: target_path.to_path_buf(),
                        source,
                    });
                }
                thread::sleep(Duration::from_millis(RETRY_BASE_MS * u64::from(attempt)));
            }
        }
    }

    unreachable!("loop always returns on success or final attempt")
}

/// Thread-free coalesced dirty-save tracker designed to be driven by the shared scheduler.
///
/// Mirrors C# `ConfigurationService`'s default 200 ms debounce and 2 s maximum delay.
#[derive(Debug, Clone)]
pub struct CoalescedSaver {
    debounce: Duration,
    max_delay: Duration,
    pending: bool,
    first_dirty_at: Option<Instant>,
    last_dirty_at: Option<Instant>,
}

impl Default for CoalescedSaver {
    fn default() -> Self {
        Self::new(Duration::from_millis(200), Duration::from_secs(2))
    }
}

impl CoalescedSaver {
    pub fn new(debounce: Duration, max_delay: Duration) -> Self {
        Self {
            debounce,
            max_delay: max_delay.max(debounce),
            pending: false,
            first_dirty_at: None,
            last_dirty_at: None,
        }
    }

    /// Marks state dirty at `now`, keeping `first_dirty_at` fixed to bound starvation.
    pub fn mark_dirty(&mut self, now: Instant) {
        if !self.pending {
            self.pending = true;
            self.first_dirty_at = Some(now);
        }
        self.last_dirty_at = Some(now);
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// Returns the earliest deadline by which the pending save must flush.
    pub fn next_deadline(&self) -> Option<Instant> {
        if !self.pending {
            return None;
        }
        let debounce_deadline = self.last_dirty_at?.checked_add(self.debounce);
        let max_deadline = self.first_dirty_at?.checked_add(self.max_delay);
        match (debounce_deadline, max_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Returns `true` when either the debounce window or max delay has elapsed at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.next_deadline().is_some_and(|deadline| now >= deadline)
    }

    /// Clears pending dirty state after a durable flush completes.
    pub fn mark_flushed(&mut self) {
        self.pending = false;
        self.first_dirty_at = None;
        self.last_dirty_at = None;
    }
}
