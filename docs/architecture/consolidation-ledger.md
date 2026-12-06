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

1. [x] **Step 1 — Branch, `AGENTS.md` policy alignment, and task ledger** (`architecture/fan-control-consolidation` off `e43f5b5`)
2. [ ] **Step 2 — Extract fan hardware profiles**: Centralize `FanHardwareProfile` / `FanHardwareProfileRegistry` keyed by `FanReferenceIdentity`; eliminate duplicate `Matches*` dispatchers; move research-only fields out of production capability policy.
3. [ ] **Step 3 — Build shared fan coordinator**: Introduce `FanControlCoordinator` + `IFanHardwareAdapter` unifying snapshot, ownership, write verification, rollback, resume proof, and factory restoration.
4. [ ] **Step 4 — Migrate hardware adapters**: Wrap Neo16S, Macan, Compass, ZPC, and Discovery in thin adapters preserving hardware-specific encodings, write ordering, and unverified gates.
5. [ ] **Step 5 — Simplify ViewModel & remove WMI fan fallback**: Thin `MainViewModel.Fans.cs` to project coordinator state; remove `SetWmiFanBoost` / `WmiBoostEditor` after verifying all consumers (preserving unrelated WMI and Schema 4 config compatibility).
6. [ ] **Step 6 — Remove redundant policies**: Universal 0-RPM support (remove artificial minimums and redundant 0-RPM capability flags) and coupled CPU/GPU fan operation.
7. [ ] **Step 7 — Validate every family**: Cross-family coordinator tests (factory restoration, partial failures, shutdown, mode switching, config persistence) + full Release suite.

## 4. Separate Tracked Tasks (Do Not Mix Into Phase B)

| Task | Priority | Status | Owner / Notes |
|---|---|---|---|
| **#104 Panther Lake invalid ERAM power readings** (`1536.2 / 4096.2 W`) | High | Investigating | Bounds check + `Invalid` vs `Unavailable`, preserve raw bytes |
| **#108 Passive dGPU regression investigation** (`e66e997` startup probe vs `v3.3.5.3`) | High | Investigating | Establish whether startup probe wakes dGPU; no lifetime changes without evidence |
| **Phase C — Capability-state consolidation** (`Available` / `Unavailable` / `TemporarilyInaccessible`) | Medium | Queued (after Phase B) | Separate runtime availability, HW support, and write qualification |
| **Phase D — Core / Probe shared hardware definitions** | Medium | Queued (after Phase B) | Build-time generation, zero Probe runtime dependency |
| **Phase G — Lighting capability descriptors** | Medium | Queued (after Phase B) | Remove `Leds.Count` / `Name.Contains("logo")` VM heuristics |
| **Phase G — Hotkey coordinator & shared code table** | Medium | Queued (after Phase B) | Unify `KeyboardHook`, `HidModeKeyWatcher`, `TurboKeyWatcher` |
| **Phase G — Adapter power-limit UI duplication** | Low | Queued (after Phase B) | Deduplicate `TuningSettingsWindow` / `ModeSettingsWindow` ACTP slider |
| **#94 (`PH16-73`) & #106 (`PH16-71`) hardware validation** | Ongoing | Waiting physical evidence | Keep unverified writes gated |
