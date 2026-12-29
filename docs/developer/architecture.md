# PreySense Architecture Overview

PreySense is a native Rust + Win32 + Direct2D/DirectWrite workspace at the repository root (`Cargo.toml`, 12 crates under `crates/`). It produces a single portable `PreySense.exe` with zero .NET/WPF runtime dependency. C# `v3.4.8.5` lives in Git history (`f6ddc88be338c9af3998cd7cb30c0b65926d4cbd`).

---

## 1. Workspace Crates

| Crate | Role |
| --- | --- |
| **`preysense-defs`** | Build-time hardware constants generated from `resources/HardwareDefinitions.json`, `APP_VERSION`/`APP_FILE_VERSION`, schema versions (`5` / legacy `4`), embedded `PreySenseDriver.sys`, and USB keyboard layouts. |
| **`preysense-contracts`** | Domain types, 3-state capability contracts, command/event protocol, telemetry snapshots, and backend traits. |
| **`preysense-platform`** | Win32/COM/WMI/HID/power/SHA-256 wrappers and shared synchronization gates (`HardwareOperationGate`). |
| **`preysense-config`** | Atomic sparse `preysense.json` (`SchemaVersion = 5`), strict v4 import/rollback export, DPAPI credentials, theme storage, and bounded `preysense.log`. |
| **`preysense-i18n`** | Compile-time localization tables generated from `locales/Strings*.resx` across all 7 locales (zero runtime XML parsing). |
| **`preysense-driver`** | Signed driver IOCTL ABI, SCM ownership, MSR/PROCHOT, MCHBAR, ERAM/ERM4/EUBC, PECI, and Intel EPO override service. |
| **`preysense-gpu`** | NVIDIA NVML/NVAPI/NVPCF/RawRM, passive D3 power gating, and Advanced Optimus (DDS) mux control. |
| **`preysense-core`** | `HardwareRuntime`, serialized `HardwareCoordinator`, unified fan orchestration (`fans/`), CPU/battery/display services, game tracking, demand-driven telemetry, diagnostics, and updater. |
| **`preysense-lighting`** | Transport-agnostic 128-cell RGB engine, effects, WASAPI loopback spectrum, DXGI screen mirror, lazy key hook, and OEM HID/WMI/pipe transports. |
| **`preysense-overlay`** | Click-through native Direct2D performance overlay, ETW/DXGI Present FPS monitor, Classic grid, and 12 Studio layouts × 8 palettes. |
| **`preysense-ui`** | Retained Win32 + Direct2D/DirectWrite toolkit (`ThemeTokens`, `MotionEngine`, shared controls, tooltips, `WindowHost`). |
| **`preysense-app`** | Only binary (`PreySense.exe`): composition root (`src/app_host.rs`), tray/hotkeys, lazy `WindowHostManager` for 23 windows (`src/views/`, `src/views_hw/`), and CLI flags (`--simulate`, `--selftest`, `--tune`, `--dump-state`). |

Dependency flow: `defs → contracts → platform → {driver, gpu, ui}` and `platform → config → {lighting, overlay}`, converging in `core → app`; `i18n` is standalone and consumed by `app`.

---

## 2. Core Architectural Patterns

### 2.1 Capability-Driven 3-State Model

Hardware features separate static support, runtime accessibility, and write qualification via `RuntimeCapabilityState` (`preysense-contracts`):

- **`Unavailable`:** Hardware or firmware interface is absent or permanently unsupported.
- **`TemporarilyInaccessible`:** Supported hardware is currently unreachable (e.g., dGPU asleep in D3, driver not ready, AC/inlet precondition unmet).
- **`Available`:** Supported and accessible; writes additionally require verified ownership/readback qualification.

### 2.2 Unified Fan Architecture (`crates/preysense-core/src/fans/`)

- **Declarative profiles & adapters:** Verified `(Model, BoardProduct, BiosVersion, EcVersion)` identities select the exact table layout, slot mapping, and capability ceilings (`FanHardwareCapabilities::for_factory_table`).
- **Shared coordinator (`FanControlCoordinator`):** Serializes writes, tracks table ownership, verifies coherent readback, and restores factory state on exit/resume. Distinct protocols (native tables vs. direct EFN vs. Software curves) stay isolated behind thin adapters.
- **Safety invariants:** Zero speculative EC writes, coupled CPU/GPU shared thermal stages, 0 RPM requests permitted, and protected terminal fields on PHN16S-71 EC 1.08 Stage 11.

### 2.3 Shared Core / Probe Definitions

`resources/HardwareDefinitions.json` is the canonical source of truth for PCI IDs, MCHBAR masks, ERAM/XRAM offsets, WMI constants, and SMBIOS/HID IDs:

- `crates/preysense-defs/build.rs` generates Rust constants at compile time.
- `tools/hardware-research/probe-definitions.json` mirrors it for standalone Python/PowerShell Probe scripts.
- `python -m unittest discover -s tools/hardware-research -p "test_*.py"` enforces parity.

### 2.4 Demand-Driven Telemetry & Passive dGPU Gating

`TelemetryDemand` aggregates active consumers (`MAIN_WINDOW`, `OVERLAY`, `FAN_CONTROLLER`, `FAN_WINDOW`, `METRICS_WINDOW`, `BATTERY_WINDOW`) so sensors sample only when needed. Runtime GPU checks stay passive (checking D0 power state before invoking NVAPI/NVML); startup performs a single gated capability probe on non-disabled NVIDIA adapters and keeps background polling sleep-friendly.

### 2.5 Configuration, Logging & UI Threading

- **Config:** Single atomic `preysense.json` beside `PreySense.exe` (`SchemaVersion = 5`, strict v4 import/export, DPAPI credentials, coalesced background writes).
- **Logging:** Single bounded `preysense.log` (20 MB cap, trimmed to ~10 MB; `%LOCALAPPDATA%\PreySense` fallback). No polling spam, secrets, serials, or personal paths.
- **UI responsiveness:** All blocking hardware, driver, WMI, OS (`schtasks.exe`), file, and network work executes off the UI thread (`runtime.transaction(...)` / background workers). Controls use optimistic updates with revision guards and rollback on failure so stale completions never overwrite newer input.
