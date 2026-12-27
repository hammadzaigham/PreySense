//! PreySense native Windows composition root, tray host, lifecycle coordinator,
//! and all 23 window/dialog surfaces (`MainWindow` + 22 `Views/`).

fn main() {
    // Phase 2 wires the tray-only Win32 message loop (zero graphics devices initialized),
    // single-instance guard, hooks, HID watchers, coordinator thread, and Dashboard.
    let _version = preysense_defs::BASELINE_VERSION;
}
