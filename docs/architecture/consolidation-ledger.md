# PreySense Architecture Consolidation & Hardware Support Ledger

- **Branch:** `architecture/fan-control-consolidation`
- **Base commit:** `e43f5b5` (`main`, Probe v1.3.1)
- **Published baseline:** PreySense `v3.3.6.7`, Probe `v1.3.1`, Graphite UI (`e207bb2`)
- **Worktree:** `D:/Development/PreySense-wt-fan-consolidation` (leaves `review/actp-diagnostics-and-wave-rowwave` and `main` untouched)
- **Primary implementation owner:** Antigravity (centralized ownership; hardware research and independent review run in parallel without editing shared fan files)

## 1. Test Baseline (`e43f5b5`, Release)

- `PreySense.Tests/PreySense.Tests.csproj`: 1,343 `[TestMethod]`/`[DataTestMethod]` attributes across 183 `.cs` files (46 `[TestCategory("UI")]`, 29 `[TestCategory("Hardware")]` opt-in, 72 `[DoNotParallelize]`).
- `tools/hardware-research/`: 18 `test_*` functions across 6 Python files.
- Live `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --blame-hang-timeout 15s` baseline on `e43f5b5`: **Passed: 1,639, Failed: 0, Skipped: 29 (Hardware opt-in), Total: 1,668** (1 m 3 s).

## 2. Hardware Qualification Status

| Family / Model | EC / Firmware | Fan Control Status | Write / Restoration Gate | Notes |
|---|---|---|---|---|
| **Neo16S** (`PHN16S-71`) | `ZBJ-KQ` EC 1.08 | Production verified (`12x11` coupled + Direct EC Boost) | `ProductionVerifiedWritable` / `VerifiedXramAndModeRestore` | Consolidate into `Neo16SAdapter` |
| **Macan** (`PHN16-73`) | `Macan_ARX` EC 1.08 | Physically verified (`12x11` coupled + Direct EC Boost + `0x054E` groups) | Verified writable / 132-byte restore | Consolidate into `MacanAdapter` |
| **Compass** (`PHN16-71`) | `ZGRJ` EC 1.05 | Production verified (`11x10` + `ZgrjSoftwareFanController`) | `ProductionVerifiedWritable` / `VerifiedXramAndModeRestore` | Consolidate into `CompassAdapter` |
| **ZPC / Emira** (`PH16-73`) | `ZPC` EC 1.05 | Turbo (`FANM=0`, `11x11`) verified writable; Software Custom & Auto restore verified | `FactoryQualifiedRpmTargets`; non-Turbo slots & Direct EC Boost remain gated; `NativeRestorationCapability.Unverified` | Consolidate into `ZpcAdapter`; preserve non-Turbo & restoration gates |
| **Discovery** (`PH16-71`) | `ZGRB-E` EC 1.06 | Offline `12x10` decoded (`DiscoveryFirmwareFanController`) | **Gated** (`NativeRestorationCapability.Unverified`, requires live XRAM/WMI mode-to-`FANM` + physical restoration capture) | Consolidate into `DiscoveryAdapter`; **preserve all write/restoration gates** |
| **Panther Lake** (`PHN16S-I51`) | `FPACE_PTB` EC 1.02 | Unverified / No EC payload extracted | **Gated** (no speculative writes) | Separate #104 task: guard `1536.2 / 4096.2 W` ERAM readings |

## 3. Phase B — Fan Architecture Consolidation Sequence

1. [x] **Step 1 — Branch, `AGENTS.md` policy alignment, and task ledger** (`1c58efd`, `architecture/fan-control-consolidation` off `e43f5b5`)
2. [x] **Step 2 — Extract fan hardware profiles**: Centralized `FanHardwareProfile` / `FanHardwareProfileRegistry` (`dbde3e5`), eliminated duplicate `Matches*` dispatchers across Core & `ProductionHardwareService`, added `FanHardwareProfileRegistryTests`.
3. [x] **Step 3 — Build shared fan coordinator**: Added `IFanHardwareAdapter` & `FanControlCoordinator` (`e62a8f3`) unifying snapshot, ownership, write verification, rollback, resume proof, and shutdown restoration, with `FanControlCoordinatorTests`.
4. [x] **Step 4 — Migrate hardware adapters**: Added `Neo16SMacanFanAdapter`, `CompassFanAdapter`, `ZpcFanAdapter`, and `DiscoveryFanAdapter` (`bd294e5`), removing inline XRAM loops from `ProductionHardwareService` while preserving all family encodings and unverified gates, with `FanHardwareAdaptersTests`.
5. [x] **Step 5 — Simplify ViewModel & remove WMI fan fallback**: Routed `MainViewModel.TryEncodeFirmwareProfile` & `SupportsFirmwareFanCurve` through adapters/capabilities and removed obsolete `SetWmiFanBoost` / `WmiBoostEditor` / `SupportsFanBoostSliders` / `SupportsZpcWmiCurve` (`e630d89`), preserving Schema 4 config fields and unrelated WMI.
6. [x] **Step 6 — Remove redundant policies**: Enforced universal 0-RPM and coupled CPU/GPU fan policy, removing redundant `ZeroRpmSupported` / `SupportsNativeZeroRpm` / `SupportsSoftwareZeroRpm` / `QualifiedNonZero*` and research-only latency/floor fields from `FanHardwareCapabilities`, `FanControlAuthority`, and `FanControlDiagnostics` (`4bfe356`).
7. [x] **Step 7 — Validate every family**: Cross-family parameterized tests (`FanHardwareProfileRegistryTests`, `FanControlCoordinatorTests`, `FanHardwareAdaptersTests`) + full Release suite & Probe Python tests.

## 4. Integrated Separate Tasks (Cherry-Picked onto `architecture/fan-control-consolidation`)

| Task | Priority | Status | Commit / Notes |
|---|---|---|---|
| **#104 Panther Lake invalid ERAM power readings** (`1536.2 / 4096.2 W`) | High | **Implemented** | `31bbe41` (`EramPowerReadingStatus`, `5.0..500.0 W` bounds, raw bytes preserved in diagnostics; hardware writes still gated) |
| **#108 Passive dGPU regression investigation** (`e66e997` startup probe vs `v3.3.5.3`) | High | **Investigated + Tests Added** | `8619f0e` (confirmed `e66e997` is one-shot startup probe, recurring paths passively gated; added `NvidiaGpuControl` seam + passive-dGPU mock tests; lifetimes untouched) |
| **Tests & Docs consolidation + Production footprint** | Medium | **Implemented** | `a08c383`, `0d5f8c2`, `2a21809` (`BatteryControlTests`, Schema 4 alignment, ERAM parity test, `[DoNotParallelize]` audit, `docs/architecture/production-footprint.md`; `FanWindowTelemetryTests` retains `[DoNotParallelize]` for `TelemetryCoordinator.ActiveDemand`) |
| **Phase C — Capability-state consolidation** (`Available` / `Unavailable` / `TemporarilyInaccessible`) | Medium | **Implemented** | `8bb63611` (`RuntimeCapabilityState`, `RuntimeCapabilityDescriptor`, retryable probes, 9 tests) |
| **Phase D — Core / Probe shared hardware definitions** | Medium | **Implemented** | `673d9609` (`HardwareDefinitions.json`, MSBuild codegen `GeneratedHardwareDefinitions.g.cs`, standalone `probe-definitions.json`, cross-language parity tests) |
| **Phase G — Cross-subsystem simplification** (ERAM, ACTP, Lighting descriptors, Hotkeys) | Medium | **Implemented** | `886a7cd6` (`AcerEramRegion.TryResolveVerified`, `AdapterPowerLimitSliderHelper`, `LightingEditorKind`, `HotkeyCodeTable` + `HotkeyCoordinator`) |
| **#111 Battery power, GPU mode, and 240/100 Hz reporting triage** | High | **Triaged (No HW defect)** | `02f23a70` (`docs/hardware/issue-111-triage.md`; #111 kept open pending battery evidence) |
| **Native Acer Battery Calibration (`BatteryWindow` + Core)** | Medium | **Implemented (PredatorSense 5.2.109 Verified)** | `GetBatteryHealthControlStatus` (`uFunctionQuery=1`, `uFunctionList & 0x02` qualification, `uFunctionStatus[0..1]`) + `SetBatteryHealthControl(1, 2, 1/0, [0..0])` Start/Cancel + `BatteryWindow` Maintenance UI |
| **Workstreams E & F — Test consolidation & Docs** | Medium | **Implemented** | `deaa04fd` (`[DoNotParallelize]` audit at 69 files; `upcoming.md`, `driver_tuning.md`, `diagnostic-distribution.md` updated) |
| **#94 (`PH16-73`) & #106 (`PH16-71`) hardware validation** | Ongoing | Waiting physical evidence | Keep unverified writes gated |
