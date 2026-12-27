//! Win32, COM/WMI infrastructure, HID, SetupAPI, passive `CM_POWER_DATA`,
//! DPI/monitor helpers, and audited native wrappers.
//!
//! Centralizes the vetted `windows` crate feature set so sibling crates consume
//! `preysense_platform::windows` and `preysense_platform::windows_core` without
//! duplicating feature lists or mutating `Cargo.lock`.

pub use windows;
pub use windows_core;

pub mod com;
pub mod hid;
pub mod power;
pub mod win32;
pub mod wmi;
