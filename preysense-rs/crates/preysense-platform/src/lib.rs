//! Win32, COM/WMI infrastructure, HID, SetupAPI, passive `CM_POWER_DATA`,
//! DPI/monitor helpers, and audited native wrappers.
//!
//! Centralizes the vetted `windows` crate feature set so sibling crates consume
//! `preysense_platform::windows` and `preysense_platform::windows_core` without
//! duplicating feature lists or mutating `Cargo.lock`.

pub use windows;
pub use windows_core;

pub mod com;
pub mod frame_timer;
pub mod hid;
pub mod overlapped;
pub mod power;
pub mod sha256;
pub mod win32;
pub mod wmi;

/// Hardware calls must never queue behind another thread stuck inside a vendor API.
/// A panic releases exclusivity and the caller revalidates state before reuse.
pub fn try_lock_unpoisoned<T: ?Sized>(
    mutex: &std::sync::Mutex<T>,
) -> Option<std::sync::MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}
