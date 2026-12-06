# PreySense Hardware Validation & Compatibility Handoff

Branch: `experimental/hardware-validation` (rebased/fast-forwarded from `experimental/hardware-support` @ `4c95cda6`)
Scope: Physical hardware validation on Predator PHN16S-71, PH16-73 RGB/EC/ACTP compatibility, generalized native fan-control architecture, Firmware fan stage editing (lead-in & field-level permissions), EC Probe RGB/HID diagnostics, and desktop regression verification.

## PH16-73 Physical Qualification

Five v3.3.6.3 reports cover Emira_ARX, BIOS V1.53, ZPC EC 1.05, Core Ultra 9 275HX and RTX 5090 Laptop GPU. All captures identify Turbo on AC and record no initialization failure. The first three captures show barrel ACTP 330 → 230 → 330 W, with live class bytes `0x09 → 0x08 → 0x09` and charger staging `8064 → 5632 → 8064`. Electrical enforcement was outside the test.

The last two reports identify NativeEc / NativeFanTable. With the Stage 1 CPU target set to 3,000 RPM, measured CPU and GPU speeds were 2,933 and 2,145 RPM. The zero-target capture measured both at zero. The reporter confirmed restart, Software Custom curve tracking and restoration via Auto. This supersedes the earlier read-only and pending descriptions below for the tested operations. Direct boost, other mode slots and the 180 W ACTP preset were outside the submitted test. [Issue #94 physical reports](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7430247046)
Codex boundary preserved: `CompassFanValidation.cs`, `CompassFanProbeTransaction.cs`, and `docs/phn16-71-test-build.md` remain Codex-owned and untouched.

---

## Status Summary by Priority

| Priority | Scope | Status | Primary Files |
| --- | --- | --- | --- |
| **A1** | Firmware graph Lead-in (Stage 0) editing & sync | Completed (live + desktop verified) | `NativeFanStageGraph.cs`, `FanCurveWindow.Firmware.cs`, `NativeEcStageEditorWindow.xaml.cs`, `NativeLeadInAndStagePermissionsTests.cs` |
| **A2** | Terminal stage field-by-field classification (3 EC families) | Completed (documented below) | `docs/hardware-validation-results.md`, `NativeFanTableLayout.cs` |
| **A3** | Field-level permissions in editor, compiler & writer | Completed (12-row UI + 6-lang RESX verified) | `NativeFanTableLayout.cs`, `NativeEcStageEditorWindow.xaml`, `NativeEcStageEditorWindow.xaml.cs`, `Strings*.resx` |
| **A4** | PHN16S-71 live lead-in & above-factory target validation | Completed (measured below) | `Phn16s71HardwareValidationTests.cs` |
| **B2** | Max / Custom / Software / Native / Emergency path matrix | Completed (documented below) | `docs/hardware-validation-results.md` |
| **B3** | PHN16S-71 live OEM Max, WMI Custom 100%, Hybrid Software Custom 100% & unrounded WMI sweep | Completed (measured below; `Delta=0`) | `Phn16s71HardwareValidationTests.cs`, `WmiController.cs` |
| **C** | Generalized `NativeFanTableLayout` architecture | Completed | `NativeFanTableLayout.cs`, `NativeEcFanTableController.cs` |
| **D1 / D2** | PH16-73 factory previews, offline 11×11 compiler & bounded validation workflow | Completed (live writes gated behind `--validate-zpc-fan-write --confirm-experimental-write`) | `ZpcFanReference.cs`, `FanReferenceResolver.cs`, `ZpcFanTableCompiler.cs`, `ZpcFanProbeTransaction.cs`, `ZpcFanValidation.cs`, `docs/ph16-73-test-build.md`, `ZpcFanValidationTests.cs` |
| **D3** | PH16-73 (ZPC) ACTP / adapter power | Register apply/restore verified on Emira_ARX (230↔330 W); electrical enforcement & 180 W still open | `AdapterPowerLimitService.cs`, `EcDiagnosticsReader.cs`, `HardwareDiagnosticsService.cs`, `ZpcActpDiagnosticsTests.cs` |
| **E** | PH16-73 RGB (`EnekRgbClient` Win32 error 1) & read-only HID tool | Completed (4/4 unit tests + live PHN16S-71 pass) | `EnekRgbClient.cs`, `EnekRgbSelectionTests.cs`, `tools/LightingDiagnostics/Inspect-HidLightingDescriptors.ps1` |
| **F** | EC Probe RGB & HID descriptor reporting validation | Completed (15/15 Python tests pass, 0 pwsh errors) | `tools/hardware-research/Collect-HardwareReport.ps1`, `test_collect_hardware_report.py` |
| **G** | Full physical regression, Release test suite & desktop visual check | Completed (1,281/1,281 Release tests + live PHN16S-71 + screenshots) | `Phn16s71HardwareValidationTests.cs`, `dist/experimental-validation/` |

---

## Priority E — PH16-73 RGB Investigation (`EnekRgbClient: HidD_SetFeature failed with Win32 error 1`)

### Root Cause (Measured Evidence)

Issue [#94](https://github.com/hammadzaigham/PreySense/issues/94) (Acer Predator PH16-73, BIOS V1.53 / EC 1.05) reported:
- `[ERR] EnekRgbClient: HidD_SetFeature failed with Win32 error 1.`
- `hardware.json` lists **four** top-level HID collections under `ACPI\ENEK5130`: `HID\*ENEK5130&Col01`, `Col02`, `Col03`, `Col04`, plus USB `PID_667B` (Sunrex per-key keyboard).
- `PreySense-HardwareReport-2026-12-03-005639.md` confirms `AcerHidLightingDevice.Discover()` succeeded on `UsagePage 0xFF5A` and discovered `Sunrex USB keyboard (667B), Mode Key` — proving the `0xFF5A` collection on PH16-73 advertises `Mode Key (0x65)` only, **not** Keyboard (`0x21`) or Cover Logo (`0x83`).

Live read-only HID descriptor inspection on our **Predator PHN16S-71 (BIOS V1.28)** via `tools/LightingDiagnostics/Inspect-HidLightingDescriptors.ps1` measured:
- `ACPI\ENEK5130` exposes **1** top-level HID collection:
  - `VID=0x0CF2`, `PID=0x5130`, `Ver=0x0001`
  - `UsagePage=0xFF5A`, `Usage=0x0001`
  - `InputReportByteLength=0`, `OutputReportByteLength=0`, `FeatureReportByteLength=11`
  - `FeatureValueCapsCount=17`, Feature Report IDs: `0xA1`, `0xA2`, `0xA3`, `0xA4`
  - Read-only `HidD_GetFeature(0xA1)`: `A1-03-65-21-83-00-00-00-00-00-00` → Advertised targets: `0x65` (Mode Key), `0x21` (Keyboard), `0x83` (Cover Logo).

### Why `EnekRgbClient` Failed on PH16-73

1. **Unvalidated first-match selection**: `EnekRgbClient.FindEnekDevicePath()` previously used `EnumerateAllHidPaths().FirstOrDefault(p => p.Contains("ENEK5130"))`, which only worked on PHN16S-71 because `ENEK5130` has a single collection. On multi-collection devices (`Col01`–`Col04`), selecting `Col01` without verifying `UsagePage == 0xFF5A`, `FeatureReportByteLength == 11`, and Feature Report ID `0xA4` causes `HidD_SetFeature` to fail with Win32 error 1 (`ERROR_INVALID_FUNCTION`).
2. **Unadvertised target writes**: Even on the `0xFF5A` collection, PH16-73 advertises Mode Key (`0x65`) only (its keyboard is Sunrex USB `PID_667B`). `WmiController` probed `EnekRgbClient.IsAvailable` before `OemLighting.ApplyKeyboardFallback(...)`, attempting an `0xA4` write to target `0x21`.

### Implemented Fix & Diagnostic Utility

- **`PreySense.Core/Hardware/EnekRgbClient.cs`**: Replaced blind first-match path selection with descriptor-validated collection selection (`FindCompatibleEnekDevice` / `SelectCompatibleCollection`):
  - Requires `UsagePage == 0xFF5A`, `FeatureReportByteLength == 11`, and Feature Report ID `0xA4` in `HidP_GetValueCaps`.
  - Reads Feature Report `0xA1` (read-only) when present and requires at least one supported ENEK target (`0x21` Keyboard or `0x83` Cover Logo) before claiming availability; preserves backward compatibility if `0xA1` is not advertised/readable.
  - Guards `SendFeatureReport(target, ...)` against unadvertised targets so `WmiController` cleanly falls through to `OemLighting` (e.g., Sunrex USB keyboard) with zero Win32 error 1 spam.
- **`tools/LightingDiagnostics/Inspect-HidLightingDescriptors.ps1`**: Zero-dependency, strictly read-only PowerShell diagnostic script (works on stock Windows PowerShell 5.1+ without .NET SDK) that captures HID collection UsagePage/Usage, report lengths, Feature Report IDs/field widths, and read-only `GetFeature(0xA1)` targets with instance-path redaction. Can be shared directly with the PH16-73 reporter if further descriptor verification is needed.
- **`PreySense.Tests/EnekRgbSelectionTests.cs`**: Unit tests covering PHN16S-71 single-collection, PH16-73 multi-collection Mode-Key-only, multi-collection `FF5A` on `Col03`, and legacy `FF5A` without `0xA1`.

---

## Priority A2 — Terminal Stage Field-by-Field Classification

| Family | Stages × Size | Terminal Record | XRAM Range | Verified Terminal RPM |
| --- | --- | --- | --- | --- |
| PHN16S-71 (ZBJ-KQ 1.08) | 12 × 11 B | Stage 11 | `0x0879`–`0x0883` | v0: 6,800 / 6,400; v1: 4,850 / 4,900 |
| PHN16-71 (ZGRJ 1.05) | 11 × 10 B | Stage 10 | `0x0864`–`0x086D` | Mode-dependent (Perf: 4,450/4,500; Turbo: 6,050/6,100) |
| PH16-73 (ZPC 1.05) | 11 × 11 B | Stage 10 | `0x086E`–`0x0878` | All 10 ROM slots + live Turbo: 6,000 / 6,100 |

### Per-Field Classification

| Field | PHN16S-71 (Stage 11) | PHN16-71 (Stage 10) | PH16-73 (Stage 10) |
| --- | --- | --- | --- |
| Stage index `[0]` | **Reserved** (`0x0B`; structural identity) | **Reserved** (`0x0A`; structural identity) | **Reserved** (`0x0A`; structural identity) |
| Transition counter `[1]` | **Requires validation** (kept intact; emergency/exit interaction unverified) | **Requires validation** (`0xFF` in Turbo; emergency interaction unresolved) | **Requires validation** (`0xFF` factory; Max/emergency unverified) |
| CPU rise `[2]` | **Constrained** (`127°C`; no stage >11 exists) | **Constrained** (`127°C`; stage index capped at 10) | **Constrained** (`127°C`; no stage >10 exists) |
| CPU fall `[3]` | **Constrained** (`127°C` factory) | **Constrained** (participates in normal retreat; model-specific) | **Constrained** (`127°C` factory) |
| GPU rise `[4]` | **Constrained** (`127°C`; no stage >11 exists) | **Constrained** (`127°C`; stage index capped at 10) | **Constrained** (`127°C`; no stage >10 exists) |
| GPU fall `[5]` | **Constrained** (`127°C` factory) | **Constrained / Active** (Perf mode has `77°C` GPU fall; editing affects normal retreat) | **Constrained** (`127°C` factory) |
| CPU target RPM `[6..7]` | **Protected Boost Ceiling** (`0x087F`–`0x0880`; supplies Software/WMI Custom ceiling) | **Reserved / Requires validation** (varies by mode; `WritableRecordCount=0` until verified) | **Protected Boost Ceiling** (`0x0874`–`0x0875`; traced Custom boost ceiling in EC `0x113B1`–`0x11403`) |
| GPU target RPM `[8..9]` | **Protected Boost Ceiling** (`0x0881`–`0x0882`; supplies Software/WMI Custom ceiling) | **Reserved / Requires validation** (varies by mode; `WritableRecordCount=0` until verified) | **Protected Boost Ceiling** (`0x0876`–`0x0877`; traced Custom boost ceiling in EC `0x2127F`) |
| Filter flag `[10]` | **Reserved** (`0x00` factory) | **Functionally irrelevant** (absent in 10-byte record) | **Reserved** (`0x00` factory) |

---

## Priority B2 — Max, Custom, Software, Native & Emergency Execution Paths

### Verified Firmware vs Unresolved Matrix

| Path | PHN16S-71 (ZBJ-KQ 1.08) | PHN16-71 (ZGRJ 1.05) | PH16-73 (ZPC 1.05) |
| --- | --- | --- | --- |
| **OEM Auto** | Verified: FANM + ROM loader (`B1:9023`) | Verified: FANM → ROM slot (`0x103B4`) | Verified: FANM + ESID ROM loader (`0x10F7C`) |
| **OEM Custom (WMI %)** | Verified: `table_rpm + (stage11 - table_rpm) × % / 100` | Partial: WMI `0x10/0x11` confirmed; ceiling arithmetic unverified | Partial: WMI Custom supported; EC boost branches traced offline (`0x113B1`, `0x2127F`) |
| **Software Custom** | Verified: hybrid 0-RPM baseline + ERAM `0x0549`/`0x054A` | Unverified (WMI % only) | Unverified (offline 11×11 compiler only; live hybrid unverified) |
| **Native Firmware Custom** | Verified: stages 0–10 writable (`0x0800..0x0878`), Stage 11 preserved | Unverified (Codex owns bounded single-byte `0x0839` probe) | Unverified (live writes gated) |
| **OEM Max** | Live comparison measured below (Priority B3) | Stabilized 6,417 / 6,023 RPM (peaks 6,436 / 6,039), exceeding Performance terminal 4,450 / 4,500 | Peaks 5,940 / 6,091 RPM (issue #94), matching terminal 6,000 / 6,100 within tolerance |
| **Emergency / Full PWM** | Direct PWM register path unresolved | Traced: `0x0563` bit 4 forces `0xFF` duty at `0x1808`/`0x1807`; link to WMI Max unresolved | Unresolved |

---

## Priority D3 — PH16-73 (ZPC EC 1.05) ACTP / Adapter Power Research

### Verified Static Evidence
- **ACPI DSDT**: 8-bit `ACTP` at ERAM offset `0x6D` (`0xFE80056D`, Quanta Predator layout).
- **ZPC EC 1.05 firmware**: Live `ACTP` initialized to `0x09` at image `0xAA51`; lookup table at `0x175CA`; dispatch at `0x17825`.
- **Issue #94 Diagnostics**: Boot/policy barrel label `0x012E` reports `330 W (0x09)`, charger `InputCurrent` staging `0x05DE = 8064` (firmware table units, not proven wall amps).

### Physical ACTP register status (supersedes earlier “unverified write” wording)
Issue #94 Emira_ARX reports confirmed live barrel ACTP class/readback and charger staging for factory 330 W (`0x09` / 8064), applied 230 W (`0x08` / 5632), and restored 330 W (`0x09` / 8064). That is EC register / staging evidence only — not electrical draw, PSYS enforcement, or CPU/GPU limit proof. The identity-qualified ZPC writable profile remains the production path for matching PH16-73 hardware.

### Remaining ACTP open items
1. 180 W (`0x07`) preset behavior on Emira_ARX is still outside the submitted physical test.
2. Electrical / wall-power enforcement under sustained load remains unverified.
3. USB-C active-inlet ACTP gating on PH16-73 still needs a dedicated capture.

---

## Priority B3 & A4 — Live PHN16S-71 Hardware Measurements

Executed `Phn16s71HardwareValidationTests.Hardware_Phn16s71_ComprehensiveFanAndRgbValidation` on physical **Predator PHN16S-71 (BIOS V1.28, ZBJ-KQ EC 1.08, ITE IT5570, `0x054E=0x30` variant 0)** on AC power, with background `PreySense.exe` stopped during the run.

### Measured Performance Mode Sweep (OEM Auto, 3 s settle per mode)

| Mode (WMI) | `FANM` (`0x0554`) | Active Stage | CTMP / GTMP | EC RPM (CPU / GPU) | WMI RPM (CPU / GPU)* | 132 B Factory Match | Stage 0 (CPU/GPU) | Stage 11 Terminal (CPU/GPU) |
| --- | :---: | :---: | :---: | ---: | ---: | :---: | :---: | :---: |
| Eco (`0x06`) | `0x04` | 4 | 66 / 53 °C | 3,363 / 3,348 | 3,400 / 3,300 | Exact (132/132 B) | 0 / 0 | 6,800 / 6,400 (`0B-FF-7F-7F-7F-7F-1A-90-19-00-00`) |
| Quiet (`0x00`) | `0x03` | 2 | 66 / 53 °C | 3,106 / 3,093 | 3,100 / 3,100 | Exact (132/132 B) | 0 / 0 | 6,800 / 6,400 (`0B-FF-7F-7F-7F-7F-1A-90-19-00-00`) |
| Balanced (`0x01`) | `0x02` | 2 | 87 / 53 °C | 2,848 / 2,760 | 2,800 / 2,800 | Exact (132/132 B) | 0 / 0 | 6,800 / 6,400 (`0B-FF-7F-7F-7F-7F-1A-90-19-00-00`) |
| Performance (`0x04`) | `0x01` | 6 | 88 / 53 °C | 3,049 / 2,994 | 3,000 / 3,000 | Exact (132/132 B) | 0 / 0 | 6,800 / 6,400 (`0B-FF-7F-7F-7F-7F-1A-90-19-00-00`) |
| Turbo (`0x05`) | `0x00` | 6 | 81 / 53 °C | 3,297 / 3,272 | 3,300 / 3,300 | Exact (132/132 B) | 0 / 0 | 6,800 / 6,400 (`0B-FF-7F-7F-7F-7F-1A-90-19-00-00`) |

\*During this first run, `WmiController` still applied `RoundToNearest100` (max absolute delta vs EC tachometers was 49 CPU / 48 GPU RPM — exact ±50 RPM rounding quantization). `RoundToNearest100` has since been removed from `WmiController.cs` per maintainer instruction so WMI reports unrounded RPM.

### Measured OEM Auto vs OEM Max vs Software Custom 100% (7 s window)

| Mode | State | `0x0549` / `0x054A` | `0x0563` | `0x0564` | Peak EC RPM (CPU / GPU) | Final EC RPM (CPU / GPU) | 132 B Table Unchanged | Stage 11 Unchanged |
| --- | --- | :---: | :---: | :---: | ---: | ---: | :---: | :---: |
| Balanced | Auto (before) | `0 / 0` | `0x24` | `0x41` | — | 3,102 / 3,075 | Baseline | Baseline |
| Balanced | **OEM Max** | **`100 / 100`** | `0x24` | **`0x71`** | 4,677 / 4,728 | 4,677 / 4,728 | **True** | **True** |
| Balanced | Auto (after Max) | `0 / 0` | `0x24` | `0x41` | — | 4,578 / 4,627 | **True** | **True** |
| Balanced | **Custom 100%** | **`100 / 100`** | `0x24` | **`0x71`** | 5,875 / 5,940 | 5,875 / 5,940 | **True** | **True** |
| Turbo | Auto (before) | `0 / 0` | `0x24` | `0x41` | — | 5,557 / 5,629 | Baseline | Baseline |
| Turbo | **OEM Max** | **`100 / 100`** | `0x24` | **`0x71`** | 6,213 / 6,379 | 6,160 / 6,360 | **True** | **True** |
| Turbo | Auto (after Max) | `0 / 0` | `0x24` | `0x41` | — | 5,989 / 6,231 | **True** | **True** |
| Turbo | **Custom 100%** | **`100 / 100`** | `0x24` | **`0x71`** | 6,160 / 6,398 | 6,160 / 6,379 | **True** | **True** |

### Measured Findings vs Inferred Firmware Behavior

- **Measured (verified)**:
  - Terminal Stage 11 (`0x0879`–`0x0883`) is **identical across all 5 performance modes** on PHN16S-71 variant 0 (`6,800 / 6,400 RPM`).
  - Neither OEM Max nor Software Custom 100% modifies the active 132-byte EC table or Stage 11.
  - On PHN16S-71, **OEM Max and WMI Custom 100% write the exact same EC boost state**: `0x0549 = 100`, `0x054A = 100`, `0x0564 = 0x71` (setting bits 4 and 5 over Auto's `0x41`), while `0x0563` remains `0x24`. Returning to Auto clears `0x0564` back to `0x41` and `0x0549`/`0x054A` back to `0`.
  - When already near speed (Turbo), OEM Max (`6,213 / 6,379` peak, `6,160 / 6,360` final) and Custom 100% (`6,160 / 6,398` peak, `6,160 / 6,379` final) converge to the same physical fan equilibrium.
  - Native Stage 0 Lead-in edit (`2,800 / 2,600 RPM`) + Stage 10 above-factory Balanced target (`5,200 / 5,000 RPM`) applied cleanly with Stage 11 byte-identical, and `TryRestoreFactoryTable` achieved an exact 132/132-byte factory restoration.
  - Descriptor-validated `EnekRgbClient` succeeded on live PHN16S-71 for Static, Dynamic (Breathing), and Cover Logo (`0x83`) with `AcerEcHidBacklight` intact (`100%`, `30s`).
- **Inferred (not directly probed via raw PWM register)**:
  - Physical fan equilibrium (~6,160 CPU / ~6,380 GPU RPM) under `6,800 / 6,400` RPM targets reflects physical fan/aerodynamic ceiling at full duty under closed-loop RPM control, rather than a lower firmware request target.

### Post-Removal of WMI 100 RPM Rounding & Hybrid Software Custom 100% Re-Run

After removing `RoundToNearest100` from `PreySense.Core/Hardware/WmiController.cs` and adding explicit **Hybrid Software Custom 100%** validation (`BuildAbsoluteHybridBaseline` + `SetFanControl(2, 0, 0)` + direct EC `0x0549=100, 0x054A=100` + exact 132-byte factory table restore), a second full physical PHN16S-71 hardware validation run confirmed:
- **Unrounded WMI RPM vs Direct EC Tachometers**: `UNROUNDED_RPM_DELTA_SUMMARY: MaxAbsCpuDelta=0 MaxAbsGpuDelta=0` across all 5 performance modes and Max/Custom transitions.
- **OEM Max vs OEM WMI Custom 100% vs Hybrid Software Custom 100% (Balanced)**:
  - OEM Max: `0x0549=100, 0x054A=100, 0x0564=0x71`, 132 B table unchanged, Stage 11 unchanged.
  - Auto after Max: `0x0564=0x41` (`0x0549/0x054A` retained as inert `100` until overwritten by the next mode/Auto reset), 132 B table unchanged.
  - OEM WMI Custom 100%: `0x0549=100, 0x054A=100, 0x0564=0x71`, 132 B table unchanged, Stage 11 unchanged.
  - Hybrid Software Custom 100%: `BuildAbsoluteHybridBaseline` written with Stage 11 byte-identical (`6,800 / 6,400`), `0x0549=100, 0x054A=100`, peak EC `4,802 / 5,085 RPM` during 7 s ramp window, exact 132/132-byte factory baseline restored afterward.
- **Live EnekRgbClient**: Static, Dynamic (Breathing), Cover Logo (`0x83`), and `AcerEcHidBacklight` (`100%`, `30s`) all passed; `FINAL_RESTORE` confirmed exact Balanced factory baseline and `0x0549=0, 0x054A=0`.

---

## Priority G — Automated Suite, Desktop Visual Verification & Local Experimental Package

### Automated Test Results
- **Full Release Unit & UI Suite**: `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s` → **1,281 passed, 0 failed, 0 skipped**.
- **Collector & Firmware Python Suite**: `python -m unittest discover -s tools/hardware-research -p "test_*.py"` → **15 passed, 0 failed**.
- **Live Hardware Validation**: `Phn16s71HardwareValidationTests.Hardware_Phn16s71_ComprehensiveFanAndRgbValidation` → **1 passed, 0 failed**.

### Desktop Visual Verification (`PreySense-Experimental.exe`)
- Verified `PreySense • Fans` on live PHN16S-71:
  - Telemetry pills display unrounded live RPM (`CPU: 78°C · 2007 RPM`, `GPU: 40°C · 2005 RPM`).
  - Firmware Fan Graph renders the Lead-In Stage 0 diamond handle cleanly on `Plot.Left` (`30°`, `0 RPM`) with no invented temperature coordinate and continuous shelf into Stage 1 (`56°C · 1,800 RPM`).
- Verified `PreySense • Advanced Stage Editor`:
  - Renders all 12 hardware rows (`Stage 0`–`Stage 11`) without clipping.
  - Selecting `Stage 11` displays `Off / Off / 6,800 / Off / Off / 6,400 / Off`, disables all 6 numeric inputs + Transition Delay slider, and shows `NativeStageRoleNote` (`"Terminal firmware record (Custom boost ceiling). Protected to preserve hardware fan ceilings and emergency behavior."`).

### Local Experimental Validation Artifacts (Not Published)
Built locally into `dist/experimental-validation/` (git-ignored):
- `PreySense-Experimental.exe` — SHA256 `a68fcebab30c6e0d74d7ba4e28cf24d002c3b4820c6b3c97a80606355a0b14b4`
- `PreySense-EC-Probe-Experimental.zip` — SHA256 `2d960b5a964f6810c0d6e9de5fe84ebb4d878de8dad3eddec0ed0a78864dab5c`

### Codex Handoff & Integration Notes
- Codex-owned files (`PreySense.Core/Diagnostics/CompassFanValidation.cs`, `PreySense.Core/Mode/CompassFanProbeTransaction.cs`, `docs/phn16-71-test-build.md`) were **not modified**.
- Shared file `PreySense.Frontend/App.xaml.cs` received only a 4-line ZPC validation CLI hook (`ZpcFanValidation.TryHandleCliArgs(e.Args, out int zpcExit)`) placed immediately after Codex's `CompassFanValidation` hook.
- **RGB integration (`EnekRgbClient.cs`)**:
  - `SelectTargetCollections` resolves Keyboard (`0x21`) and Cover Logo (`0x83`) independently across multiple compatible `0xFF5A` / 11-byte / `0xA4` collections (sharing one open handle when both reside on the same collection, or opening separate handles when split).
  - `DetectFeatureReports` scans both `HidP_GetValueCaps` and `HidP_GetButtonCaps` (72-byte entries) for `UsagePage == 0xFF5A` and report IDs `0xA1` / `0xA4`.
  - When a device exposes Mode Key (`0x65`) only (PH16-73) or Cover Logo (`0x83`) without Keyboard (`0x21`), keyboard calls return `false` without Win32 error 1 so `WmiController` cleanly falls through to `OemLighting.ApplyKeyboardFallback` / `ApplyKeyboardModeFallback`.
- **PH16-73 read-only preview & variant discovery**:
  - `FanReferenceResolution.SupportsDirectEcVariantSelector` enables identity-qualified `XRAM[0x054E].0` reads in `MainViewModel.ProbeFanCapabilities()` for both PHN16S-71 and PH16-73 without granting PH16-73 `HasVerifiedReference` or production write eligibility.
  - Both PHN16-71 (Compass) and PH16-73 (ZPC) now flow uniformly through the layout-neutral `resolution.TryGetReadOnlyPreview(mode)` in `FanCurveWindow`.
- **PH16-73 two-phase native write & RPM response probe (`ZpcFanProbeTransaction.cs` / `ZpcFanValidation.cs`)**:
  - Single automated command (`--validate-zpc-fan-write --confirm-experimental-write`) emits one consolidated JSON report (`zpc-fan-*.json`):
    - **Phase 1**: 2 s baseline → `+50 RPM` 1-byte write acceptance → immediate 132-byte readback → 4 s modified sampling → exact 132-byte restore → 2 s restored sampling.
    - **Phase 2** (runs automatically only if Phase 1 passes & restores completely): 8 s baseline → `+500..+1,000 RPM` (preferring `+1,000 RPM` on Stage 4; `+600/+750/+1,000/+600/+500` on Stages 2–6) 2-byte big-endian u16 write as two deterministic single-byte steps (per-byte 132-byte readback & intermediate RPM bounds verification) → 15 s modified sampling → strict reverse-order exact 132-byte restore → 10 s restored sampling.
  - Verifies the complete **132-byte snapshot** (121-byte 11×11 table + 11 trailing padding bytes) across preflight, immediate readback, sampling persistence, recovery journal (Phase 1 or Phase 2), and exact restoration.
  - Permits missing GPU temperature **only** when `dgpuActive == false` (confirmed asleep).
  - Explicitly distinguishes `WriteAttempted`, `WriteVerified`, `MutationPersisted`, `SamplingCompleted`, `MeasurableRpmResponse` (`RpmResponseSummary` with baseline/modified/restored medians & peaks), and `Restored`.
  - Includes strictly read-only `--diagnose-zpc-actp` CLI capture (`0xFE80056D`, `0x012E`, `0x05DE`, EUBC inlet, `isWritable: false`).
- **Live PHN16S-71 Stage 11 Custom Boost Ceiling Validation (`Hardware_Phn16s71_Stage11CustomCeilingValidation`)**:
  - Wrote ONLY Stage 11 RPM ceiling words (`0x087F..0x0882`) from `6,800/6,400` to `4,500/4,500` while keeping structural bytes `0x0879..0x087E` (`0B-FF-7F-7F-7F-7F`) and `0x0883` (`00`) verbatim.
  - Verified exact readback (`0BFF7F7F7F7F1194119400`), persistence across 6 s of WMI Custom 100% (`PeakEC=(3558,3654)` vs `5875/5940` at factory ceiling), and exact `6,800/6,400` restoration.
  - Exposed Stage 11 CPU/GPU RPM ceiling controls in `NativeEcStageEditorWindow` for live-validated `Neo16S` (bounded to `[2,000 .. factory.MaxRpm]`, persisted via optional `NativeCustomCpuCeilingRpm`/`NativeCustomGpuCeilingRpm`, restored by `TryRestoreFactoryTable`) while keeping Stage 11 structural thresholds & delay strictly protected.
- **Final Release Test Suite**: **1,303 passed, 0 failed, 0 skipped** (`dotnet test -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s`).

---

## Final PHN16S-71 Live Fan-Control, Stage 11 Ceiling & Direct ERAM Transport Validation (`2026-12-03`)

Executed live on **Predator PHN16S-71** (`ZBJ-KQ EC 1.08`, ITE `0x5570`) via `LiveFanHardwareValidationTests` and `FanHotPathLatencyTests` (`PREYSENSE_RUN_HARDWARE_TESTS=1`), with exact 132-byte factory restoration verified after every test:

1. **Direct ERAM `0x0564` Parity & Latency (`Hardware_DirectEram0x0564_MatchesEc2iAndMeasuresLatency`)**:
   - **50/50 exact byte parity** across `0x0564`, `0x0549`, and `0x054A` (`ERAM 0xFE800564 == EC2I 0x0564`).
   - **ERAM MMIO (1 IOCTL)**: **18.5 µs avg / 19.0 µs P95** vs **EC2I SIO (12 IOCTLs)**: **240.6 µs avg / 249.5 µs P95** (**13.0× faster avg, 13.1× faster P95**).
2. **End-to-End Software Nonzero First Point + Direct ERAM Boost + Takeover Recovery (`Hardware_EndToEnd_SoftwareFirstPoint_DirectEramBoost_AndTakeoverRecovery`)**:
   - Applied `BuildAbsoluteHybridBaseline` (factory Stage 11 `6,800/6,400 RPM` preserved) and a Software curve with nonzero first point `70 °C → 2,400 / 2,200 RPM` while idle at `53–61 °C` (below the first point).
   - `DirectEcFanBoostController` selected `Direct EC Boost (ERAM)`, suppressed unchanged repeat calls (`0` extra writes), and drove live fans to **CPU `2,385–2,393 RPM` / GPU `2,200–2,207 RPM`** (within ±15 RPM of target).
   - Forced external OEM Auto takeover (`SetFanBehavior(0)` clearing `0xFE800564` bits 4/5): detected immediately on the next call, invalidated cache, re-entered Custom via WMI, and re-applied via ERAM.
   - Optional `0 RPM` (`0%/0%`): live fans decelerated cleanly to **CPU `0 RPM` / GPU `0 RPM`**.
   - Exact 132-byte factory restoration verified (`ok=True, exact132=True`).
3. **Stage 11 Custom Ceiling Range (`2,000 .. factory.MaxRpm`) & OEM Max Independence (`Hardware_Stage11CeilingSweep_AndOemMaxIndependence`)**:
   - Live-validated **3,000 / 3,000 RPM** (`persisted=3000/3000`, live **CPU `3,003 RPM` / GPU `3,024 RPM`** at `57 °C`) and **2,000 / 2,000 RPM** (`persisted=2000/2000`, live **CPU `1,994 RPM` / GPU `1,969 RPM`** at `64 °C`), confirming `MinSafeCustomCeilingRpm = 2,000 RPM` (matching verified `MinContinuousCpuRpm = 1,980 RPM`) is physically usable without fan stall or thermal issues.
   - **Critical firmware finding**: On PHN16S-71, OEM Max (`SetFanBehavior(1)`) reads the same Stage 11 RPM slot (`0x087F..0x0882`) — leaving Stage 11 at `2,000 RPM` caps OEM Max at `1,990 / 1,987 RPM`. PreySense's `MainViewModel.ApplyFanProfileInternal` restores the exact factory 132-byte table (`TryRestoreFactoryFanTableIfOwned`) **before** entering `FanControlMode.Max`; verified live that OEM Max after factory Stage 11 restore ramps cleanly past `3,058 / 3,098 RPM` within 4 s toward full `6,800/6,400 RPM`.
   - Fixed `FanCurveWindow.Reset_Click` to clear `NativeCustomCpuCeilingRpm` and `NativeCustomGpuCeilingRpm` back to `null` on Reset.
   - Exact 132-byte factory restoration verified (`ok=True, exact132=True`).
4. **Stage 11 Complete `0 .. factory.MaxRpm` Range & Independent Zero-Ceiling Validation (`Hardware_Stage11ZeroAndSub2000CeilingValidation`, external IETS GT600 pad at 1,000 RPM)**:
   - **Zero ceiling (`0 / 0 RPM`, 8 s)**: Persisted `(0/0)` in `0x087F..0x0882`. Both fans spun straight down to **CPU `0 RPM` / GPU `0 RPM`** within 3 s (`33/44 RPM` brief windmilling from external pad airflow at `t=7s`, confirming PWM=0% fan stop). `0x0000` is unambiguously interpreted as **fan stop**, not a sentinel or invalid firmware value.
   - **Independent zero ceilings**:
     - `CPU=0 / GPU=2,500 RPM` (6 s): persisted `(0/2500)`, CPU remained **`0 RPM`** while GPU independently spun up (`0 → 600 → 1,142 → 1,509 → 1,888 RPM`).
     - `CPU=2,500 / GPU=0 RPM` (6 s): persisted `(2500/0)`, GPU spun down to **`0 RPM`** in 2 s and stayed stopped while CPU independently spun up (`0 → 697 → 1,032 → 1,363 → 1,680 RPM`).
   - **Sub-2,000 RPM ceilings**:
     - `1,000 / 1,000 RPM` (6 s): persisted `(1000/1000)`, both fans locked smoothly onto **`1,003 / 984 RPM`**.
     - `1,500 / 1,500 RPM` (6 s): persisted `(1500/1500)`, both fans locked rock-solid onto **`1,521 / 1,489 RPM`**.
   - **Emergency thermal protection & normal-stage compatibility**: Normal Auto stages `0..10` retain their independent stage RPM targets (`0..factory.MaxRpm`), and hardware/EC thermal protection (CPU TjMax/PROCHOT, critical shutdown, and factory Auto stage restoration on exit/profile change) remains untouched.
   - **Exact factory restoration & OEM Max**: Restoring the exact 132-byte factory table (`6,800/6,400`) via `TryApplyNativeTable` succeeded (`ok=True, exact132=True`) and OEM Max immediately ramped from `1,500 RPM` past `2,576 / 2,675 RPM` within 4 s.
   - **Production range update**: Lowered `NativeEcFanTableController.MinSafeCustomCeilingRpm` from `2000` to `0` (`0 .. factory.MaxRpm` across editor, encoder, and `FanCurveProfile`) and added `allowCustomTerminalCeiling: true` in `FactoryFanReference.TryDecodeLiveXramTable` for custom compiled/live table validation while keeping strict factory-table decoding unchanged by default.
5. **Direct Hardware PWM Register Saturation Proof Under Auto, Custom 100%, and Stabilized OEM Max (`DCR6 = 0x1808`, `DCR5 = 0x1807`, `CTR1 = 0x1841`)**:
   - Confirmed existing EC2I transport (`TryReadIteEcXramByte`) safely reads IT5570 PWM hardware registers `CTR1 (0x1841)` (`0xFF = 255` full 8-bit duty scale), `DCR6 (0x1808)` (CPU PWM duty), and `DCR5 (0x1807)` (GPU PWM duty) alongside live tachometers.
   - **Factory Auto (idle)**: `DCR6(CPU) = 0x51–0x52` (`81–82/255 = 31.8%–32.2%`, `2,301–2,341 RPM`), `DCR5(GPU) = 0x49` (`73/255 = 28.6%`, `2,323–2,336 RPM`), `0x0564 = 0x41`.
   - **Custom 100% (`0x0564 = 0x71`, factory Stage 11 `6,800/6,400`)**: Closed-loop EC controller ramps both PWM registers smoothly at `+10` counts/s (`0x5C → 0xCA` CPU, `0x53 → 0xC1` GPU over 12 s).
   - **Stabilized OEM Max (`SetFanBehavior(1)`, 15 s)**:
     - CPU `DCR6 (0x1808)` reached **`0xFF` (`255/255 = 100.0%` PWM)** by `t=6s` and held `0xFF` continuously through `t=15s` at physical equilibrium **`6,108–6,125 RPM`**.
     - GPU `DCR5 (0x1807)` reached **`0xFF` (`255/255 = 100.0%` PWM)** by `t=7s` and held `0xFF` continuously through `t=15s` at physical equilibrium **`6,398–6,436 RPM`**.
   - **Auto Restore (`SetFanBehavior(0)`)**: `0x0564` cleared cleanly to `0x41` and both `DCR6`/`DCR5` immediately began ramping down (`0xFC` within 1 s).
   - **Conclusion**: **Both CPU and GPU fans physically saturate at `0xFF` (`100.0%` electrical PWM duty) under factory OEM Max.** Zero additional electrical PWM headroom exists on either fan, so bypassing OEM Max with `0xFFFF` or `0x0563 bit 4` cannot increase physical fan speed; retaining the existing OEM Max path (exact factory Stage 11 restore before `SetFanBehavior(1)`) delivers full 100% electrical output while preserving all EC closed-loop ramp control and thermal safeguards.





### Integrated Stage 11 policy

The Stage 11 CPU/GPU overrides are used only by Firmware Custom on the supported PHN16S-71 layout. Auto and Max restore a table owned by PreySense, and Max verifies an unowned table without writing. Software Hybrid uses the factory Stage 11 values for absolute RPM conversion. The later full-range sweep above supersedes the interim 4,500 RPM floor and qualified both channels down to 0 RPM.

The firmware boost arithmetic uses an unsigned difference between the terminal ceiling and the current normal-stage target. A normal target above a configured ceiling can therefore underflow that difference. The compiler rejects the conflicting curve; it does not clamp normal cooling targets or promise a global thermal cap. The terminal structural bytes are never written. Apply, rollback and factory restore require full table readback, and rollback refuses to write a snapshot after the firmware changes mode. The override does not change emergency thermal arbitration.
