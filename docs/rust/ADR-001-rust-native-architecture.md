# ADR-001: PreySense Native Rust Architecture

- **Status:** Accepted (finalized)
- **Baseline:** PreySense **v3.4.8.5** at `f6ddc88be338c9af3998cd7cb30c0b65926d4cbd`
- **Branch:** `rewrite/rust`
- **License:** GPL-3.0-or-later (preserving all third-party copyright notices, including RaptorSense lighting engine attribution)

## Context

PreySense v3.4.8.5 is a 103k-LOC C# / .NET 10 / WPF / WinForms hardware and gaming utility (~86–135 MB private RAM, 30–35 threads, ~792–805 handles, live PID 10884 observed at 103.6 MB private / 106.6 MB WS). We are committing to a permanent, full-parity native Rust successor targeting `x86_64-pc-windows-msvc` while keeping the existing C# solution completely intact as the behavioral oracle, reference implementation, and rollback option.

## Decision

### 1. Locked Technology Stack
- **Language & target:** Rust (`1.100.0-x86_64-pc-windows-msvc`, pinned via `rust-toolchain.toml`).
- **Native Windows APIs:** `windows-rs` (`windows` crate), raw Win32 windowing, COM/WMI (`IWbemServices`), SetupAPI, HID, IMM32/TSF, UI Automation (`IUIAutomation` providers), WIC image decoding, WinHTTP for HTTPS (zero OpenSSL/rustls/reqwest), ETW DXGI/DxgKrnl, WASAPI loopback, DXGI Desktop Duplication.
- **UI Toolkit:** Custom, focused retained-mode toolkit (`preysense-ui`) backed by Direct2D 1.1 and DirectWrite, DWM corners/shadows/Glass (`DWMWA_SYSTEMBACKDROP_TYPE` with readable fallbacks), and DirectComposition only where justified.
- **Persistence:** `serde` + `serde_json` (`preserve_order`) for sparse, strongly typed `preysense.json` **SchemaVersion 5** (plus complete **SchemaVersion 4** importer, untouched v4 backup on migration, and compatible v4 export path for rollback to C#); lazy `lighting.json` (created only when user saves lighting library content); Windows DPAPI (`CurrentUser`); bounded `preysense.log` (20 MB cap → ~10 MB trim, no rotations). No SQLite, database engine, or mandatory binary config.
- **Runtime:** Event-driven OS message loops, dedicated blocking/COM workers, and bounded `std::sync::mpsc::sync_channel` queues. No general-purpose async runtime, no IPC/HTTP/gRPC/WebSockets, no mandatory background Windows service.
- **Explicitly excluded:** GPUI, Slint, Iced, egui, Tauri, Electron, WebView2, WPF, WinForms, Qt, and any replacement kernel driver.

### 2. Acyclic 12-Crate Workspace
```text
preysense-defs
preysense-i18n
preysense-contracts  -> preysense-defs
preysense-platform   -> preysense-defs, preysense-contracts
preysense-config     -> preysense-defs, preysense-contracts, preysense-platform
preysense-driver     -> preysense-defs, preysense-contracts, preysense-platform
preysense-gpu        -> preysense-defs, preysense-contracts, preysense-platform
preysense-lighting   -> preysense-defs, preysense-contracts, preysense-platform, preysense-config
preysense-overlay    -> preysense-defs, preysense-contracts, preysense-platform, preysense-config
preysense-ui         -> preysense-defs, preysense-contracts, preysense-platform, preysense-i18n
preysense-core       -> preysense-defs, preysense-contracts, preysense-platform, preysense-config, preysense-driver, preysense-gpu, preysense-lighting
preysense-app        -> all crates above
```

`preysense-contracts` must never depend on UI, GPU, driver, or hardware implementation crates. `preysense-core` is decomposed into independent modules (`fans`, `cpu`, `telemetry`, `games`, `display`, `battery`, `diagnostics`, `updater`, `orchestrator`, `mock`).

### 3. Internal Command/Event Protocol
- Commands express high-level intent (never unrestricted EC/MSR/MMIO writes from UI) and carry a monotonic `RequestId` plus optional expected `StateGeneration`.
- Outcomes explicitly distinguish `Applied`, `NoOp`, `Unsupported`, `TemporarilyUnavailable`, `Rejected`, `Failed`, and `PartialFailure`, carrying verified readback where applicable.
- Runtime state separates `requested`, `pending`, and `confirmed` hardware values.
- Telemetry uses `TelemetryDemand` subscription flags (released on window close/hide), preserves per-sample `timestamp_ns`, `freshness`, and explicit `None` / unavailable readings (formatted as em dash, never fabricated zero).
- Queues are bounded; superseded commands are dropped safely; telemetry snapshots are coalesced.

### 4. Rendering, Tray & GPU Sleep Rules
- Zero continuous render loop when no visual state changes.
- Tray-only mode creates **no** dashboard renderer, graphics device, texture cache, font atlas, hidden feature view, or animation timer (only a hidden Win32 message window for system events).
- Software-capable Direct2D rendering is the safe baseline. Accelerated rendering must positively identify and qualify an integrated adapter (never relying on `DXGI_GPU_PREFERENCE_MINIMUM_POWER` alone, never silently falling back to a discrete GPU).
- Overlay and Dashboard maintain independent rendering devices/lifetimes.
- Screen Mirror, WASAPI, ETW, artwork decoding, controller polling, and Effect Gallery previews are strictly demand-driven.

### 5. Safety, Cleanup & Panic Policy
- Reuse `PreySense.Core/Resources/PreySenseDriver.sys` byte-for-byte.
- Preserve three-state `RuntimeCapabilityState` (`Unavailable`, `TemporarilyInaccessible`, `Available`) separate from `is_write_qualified`.
- All hardware writers enforce verified ownership, applied readback, safe ordering, partial-write recovery, and explicit transactional shutdown + factory restoration backed by RAII (never relying solely on `Drop`).
- Keep default unwinding panic strategy (`panic = "unwind"` — **do not** enable `panic = "abort"`). Guard all Win32/COM/driver/ETW/hook FFI callback boundaries with `std::panic::catch_unwind`.
- Live hardware-write tests are opt-in only (`#[ignore]` + `PREYSENSE_RUN_HARDWARE_TESTS=1`) and must never execute concurrently with the C# `PreySense.exe`.

### 6. Baseline Measurement Snapshot (Phase 0)
- `dist/production-v3.4.8.5/PreySense.exe`: **8,193,116 bytes**, FileVersion `3.4.8.5`, SHA-256 `D441CA65F6FD3CD83BDD2C1D531197A9BBCB5798ABD658EE4C49FC59888D450B` (framework-dependent .NET 10).
- Live running instance observed during Phase 0 (PID `10884`, `D:\Applications\PreySense\PreySense.exe`, left untouched): **103.59 MB private / 106.60 MB working set**.
- Historical elevated v3.3.5 benchmark reference (`docs/developer/performance.md`): tray-idle 86.08 MB private / 151.56 MB WS / 35 threads / 805 handles / 100% D3; Dashboard 90.23 MB private / 178.56 MB WS; post-churn 112–135 MB private / 222–247 MB WS.
- Targets: 15–25 MB tray private (6–10 MB stretch), 25–40 MB Dashboard private, < 10 resident threads (3–6 stretch), 0 unintended dGPU wakes, 90+ window churn cycles leak-free.

### 7. Swarm Ownership & Git Policy
- `rewrite/rust` is the integration branch owned by the coordinator (`antigravity` / `hammad.a.zaigham@gmail.com`).
- Root `Cargo.toml`, `Cargo.lock`, `preysense-defs`, `preysense-contracts`, `ADR-001`, and `parity-ledger.md` are coordinator-owned.
- Delegates run in isolated Git worktrees with separate `CARGO_TARGET_DIR` paths and commit only to their assigned task branches. No pushing, merging into `main`, tagging, publishing, resetting, or discarding work without explicit authorization.

## Addendum: Final Engineering Directives (Architecture Frozen)

Architecture is now **frozen** (no reopening language, GUI stack, storage format, or runtime decisions):

1. **Transactional Hardware Operations:** Central transaction coordinator builds an operation plan, validates capabilities/identity/ownership/preconditions, captures recovery baseline, applies in qualified order (skipping redundant writes), verifies readback, and commits — or runs firmware-specific recovery / reports `PartialFailure` (never pretending irreversible operations are atomic).
2. **Comprehensive Hardware Simulator:** Expand `preysense-core::mock` into scenarios for `PHN16S-71`, `PH16-73`, unsupported laptop, sleeping NVIDIA dGPU, missing driver, battery power, partially unavailable hardware, failed EC writes, sleep/resume, and GPU mode switching — used by automated and UI tests without physical hardware.
3. **Explicit Subsystem Lifecycle & Lazy Startup:** Every subsystem transitions formally through `Uninitialized → Starting → Active → Suspended → Stopped`. Config + tray/essential handlers start immediately; hardware policies as needed; Dashboard renderer, Games artwork, Lighting editor, WASAPI audio, Screen Mirror, ETW FPS, controller polling, and Diagnostics initialize strictly on demand and release resources when stopped/suspended.
4. **Centralized Demand-Driven Scheduler:** Consolidate recurring work; eliminate duplicate polling and timer wakeups; never boost global Windows timer resolution (`timeBeginPeriod`) unless an active measured workload requires it.
5. **Strict Resource Ownership:** Every native handle, COM object, event registration, hook, device connection, graphics object, and worker thread has an explicit owner and deterministic cleanup path.
6. **Incremental UI Rendering:** Dirty-state/dirty-region invalidation; never rebuild full widget trees, remeasure unchanged text, recreate brushes, or refresh unaffected controls per telemetry tick.
7. **Security Hardening:** Safe DLL search paths (`LOAD_LIBRARY_SEARCH_SYSTEM32` / absolute system paths), SHA-256 verification of extracted `PreySenseDriver.sys` before SCM registration, minimal `unsafe`, preserved device access restrictions, and **ordinary game launches must drop unnecessary administrator privileges** (de-elevated shell/token launch where applicable).
8. **Total-System Performance Regression Gates:** Measure beyond `PreySense.exe` CPU — include `WmiPrvSE.exe` CPU, thread/timer wakeups, context switches, disk writes, DWM overhead, GPU power-state transitions, battery discharge (W), in-game frametimes/1% lows, private RAM, working set, graphics allocations, and 90+ window churn cycles.
9. **Crash Diagnostics & Honest Recovery:** Archive release PDB symbols separately from the stripped distributed binary; test failure recovery, malformed config, interrupted writes, and orderly shutdown. Do **not** claim hardware restoration is guaranteed after forced termination.
10. **Post-Parity Compiler Benchmarking:** After parity, benchmark Thin vs Fat LTO, `codegen-units`, `opt-level = 3` vs `"s"`, static CRT, and PGO (no UPX, no CPU-specific `target-cpu=native`, no custom allocator unless benchmarks justify it).
11. **Focused UI Toolkit:** Build only what PreySense actually needs — never a general-purpose framework.
12. **Future-Proof Profiles:** Separate hardware identity, supported capabilities, firmware mappings, verified protocol implementations, runtime accessibility, write qualification, and restoration rules; never infer compatibility from EC chip ID alone.

## Addendum: Data Model & Subsystem Modernization (SchemaVersion 5)

Motivated by inspection of real `preysense.json` (**28,625 B** formatted, **17,994 B** compact, 864 fields, 99 nulls; Fans 8,775 B / 48.8% + Tuning 3,986 B / 22.2%; lossless packed fan-table experiment = **13,039 B**, **−54.4%**) and `lighting.json` (**63 B**):

1. **Sparse `SchemaVersion = 5` JSON** (supersedes permanent v4 serialization; keeps full JSON readability):
   - Omit settings identical to centralized v5 defaults.
   - Preserve semantic distinctions via `PolicyOverride<T>` (`Inherit` / absent, explicit `null`, explicit `0` such as 0 RPM / 0%, `Disabled`, `Value`).
   - Compact repeated Software fan curves (`CompactFanCurveTable`) and native firmware stage records (`CompactNativeStageTable`) into lossless, self-describing tables.
   - Separate logical sections: User Preferences, `Profiles`, `Calibration` (verified factory baselines with full provenance — never dropped to shrink JSON), `Session`, `Games`, `Lighting`, `Overlay`, `Hotkeys`. Live telemetry/runtime state stays strictly in RAM.
   - Full `SchemaVersion 4` importer (creating untouched backup before any migration) and compatible v4 export path for returning to the C# app.
   - `lighting.json` is created lazily only when user saves library content.
2. **Unified Profile & Hardware Policy Resolver (`preysense-core::policy`):**
   - Single authoritative resolver computing `ResolvedHardwarePolicy` in strict precedence: `FactoryBaseline` → `PerformanceMode` → `PowerSource` → `GameProfile` → `SessionOverride`.
   - Views never compute effective hardware policy or restoration logic independently.
   - Separates `desired`, `resolved`, `pending`, `confirmed`, and `capability`.
3. **Shared Demand-Driven Scheduler (`preysense-core::scheduler`):**
   - Prefer Windows notifications/hardware events over polling; share telemetry snapshots; stop sampling zero-demand sensors; coalesce config writes; bounded queues & caches; lazy init; no thread-per-feature/sensor/window.
