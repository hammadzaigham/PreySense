# PreySense Architecture Overview

PreySense uses a strict layered architecture (`PreySense.slnx`) that separates hardware access, lighting rendering, GPU power management, native overlay drawing, and the WPF user interface.

---

## 1. Solution Projects

| Project | Target | Responsibilities |
| --- | --- | --- |
| **`PreySense.Core`** | `net10.0-windows` | Hardware backends (`WmiController`, `PreySenseDriverBackend`, `EcDiagnosticsReader`, `AdapterPowerLimitService`, CPU/thermal controllers), capability contracts, fan orchestration & adapters (`PreySense.Mode`), configuration (`ConfigurationService`, SchemaVersion 4), games & session coordination, shared telemetry, and diagnostics (`HardwareDiagnosticsService`). |
| **`PreySense.Lighting`** | `net10.0-windows` | Transport-agnostic RGB lighting engine (`UnifiedLightingEngine`, `ILightingTransportSink`), effects, WASAPI loopback audio spectrum, lazy key-press hook, physical layouts, and animation/profile stores. Zero dependencies on `PreySense.Core` or `PreySense.Frontend`. |
| **`PreySense.GpuPower`** | `net10.0-windows` | NVIDIA NVAPI/NVPCF Bank 5 GPU power-limit discovery, sleep-safe qualification, and runtime enforcement. |
| **`PreySense.Overlay`** | `net10.0-windows` | Native WinForms/GDI+ always-on-top performance overlay and ETW/DXGI FPS monitor. |
| **`PreySense.Frontend`** | `net10.0-windows` (WPF) | Views, `MainViewModel`, shared controls (`DESIGN.md`), tray/hotkey integration, `ProductionHardwareService` (`IHardwareService`), and RESX localization. |
| **`PreySense.Tests`** | `net10.0-windows` | MSTest unit, regression, UI (`[TestCategory("UI")]`), and opt-in physical hardware (`[TestCategory("Hardware")]`) suites. |

---

## 2. Core Architectural Patterns

### 2.1 Capability-Driven 3-State Model (`RuntimeCapabilityState`)

Hardware features separate static support, runtime accessibility, and write qualification using `RuntimeCapabilityDescriptor` (`PreySense.Core/Services/RuntimeCapabilityState.cs`):

- **`Unavailable`:** Hardware or firmware interface is absent or permanently unsupported (`CanRetryProbe == false`).
- **`TemporarilyInaccessible`:** Hardware is supported, but cannot be accessed right now (e.g., dGPU asleep in D3, driver not ready, AC/inlet precondition unmet, or detection in progress; `CanRetryProbe == true`).
- **`Available`:** Hardware is supported and accessible; writes additionally require `IsWriteQualified == true` (`CanWrite`).

### 2.2 Unified Fan Architecture (`PreySense.Core/Mode/`)

- **Declarative Profiles (`FanHardwareProfileRegistry`):** Maps verified `(Model, BoardProduct, BiosVersion, EcVersion)` identities to `NativeFanTableLayout`, `FanHardwareCapabilities`, `QuantaFanSlotMapping`, and factory table references, alongside `GatedProfiles` for Compal/ENE ROM-only models (`PHN16-72`, `PT314-51s`).
- **Shared Binary & Snapshot Helpers (`QuantaFanLayoutSupport.cs`):** Centralizes Quanta ITE IT5570 register constants, WMI-to-`FANM` slot mappings (`Standard` vs `BalancedFirst`), packed 10/11-byte table codec (`NativeFanTableBinaryCodec`), and coherent double-read + before/after selector verification (`QuantaEcSnapshotReader`).
- **Shared Coordinator & Thin Adapters (`FanControlCoordinator` + `IFanHardwareAdapter`):** `FanControlCoordinator` owns serialized locking, table ownership tracking, resume ownership proof, and shutdown restoration; adapters (`Neo16SMacanFanAdapter`, `CompassFanAdapter`, `ZpcFanAdapter`, `DiscoveryFanAdapter`) own only family-specific register writes and verification.
- **Direct EC Boost (`DirectEcFanBoostController`):** Routes low-latency ERAM boost writes (`0x0549`/`0x054A` + optional `0x0AF0..0x0AF2` cached staging) with ownership verification (`0x0564` mask `0x30`) and automatic WMI fallback.

### 2.3 Shared Core / Probe Definitions

`PreySense.Core/Resources/HardwareDefinitions.json` is the canonical source of truth for PCI IDs, MCHBAR masks, ERAM/XRAM offsets, WMI constants, and SMBIOS/HID lighting IDs:

- `tools/Generate-HardwareDefinitions.ps1` generates `PreySense.Core/Hardware/GeneratedHardwareDefinitions.g.cs`.
- `tools/hardware-research/probe-definitions.json` mirrors `HardwareDefinitions.json` for standalone Python/PowerShell Probe scripts without introducing a runtime dependency from Probe onto PreySense.
- Parity is enforced by both `SharedHardwareDefinitionsParityTests` (C#) and `test_shared_definitions_parity.py` (Python).

### 2.4 Demand-Driven Telemetry & Passive dGPU Gating

`TelemetryCoordinator` aggregates active consumer flags (`TelemetryDemand`: `MainWindow`, `Overlay`, `FanController`, `FanWindow`, `MetricsWindow`, `BatteryWindow`) and samples only the sensors requested by active consumers via `TelemetryCollector.Read(...)`. GPU queries check Windows `CM_POWER_DATA` / `DEVPKEY_Device_PowerData` passively before invoking NVAPI/NVML so asleep dGPUs are never woken unnecessarily.

### 2.5 Configuration & Logging

- **Configuration (`ConfigurationService`):** Single atomic JSON store (`preysense.json`) beside `PreySense.exe`, anchored on `SchemaVersion = 4` (`v3.3.3` baseline) with DPAPI-sealed credentials (`SteamGridDbApiKeyProtected`) and coalesced background persistence.
- **Logging (`AppLogger`):** Single bounded `preysense.log` (20 MB cap, trimmed to ~10 MB on background writer) beside the executable (`%LOCALAPPDATA%\PreySense` fallback if read-only). Continuous telemetry ticks and raw user secrets are never logged.
