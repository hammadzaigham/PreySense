# PreySense Fan Control & Hardware Restrictions Audit

This document audits all fan control, CPU/GPU power tuning, adapter power limit, diagnostics, power-mode, and per-game profile restrictions across `PreySense.Core` and `PreySense.Frontend`.

---

## 1. Three-Tier Restriction Model

Every limit or guard in PreySense belongs to one of three distinct tiers:

1. **Hardware Capability (Physical / Electrical / OS Kernel)**
   - Physical fan motor limits (`MaxCpuRpm`, `MaxGpuRpm`, `MinContinuousCpuRpm`, `MinContinuousGpuRpm`, `ZeroRpmSupported`), silicon/VRM/GPU driver power bounds (`GpuPowerCap` `MinimumWatts`..`MaximumWatts`, Intel RAPL `UNITS` / register bitfields), and OS kernel power policy enums (`PERFBOOSTMODE` `0..6`).
   - **Rule**: Never bypassed; exposed accurately so users can utilize the full verified hardware envelope.

2. **Firmware Constraints (EC XRAM / WMI / ACPI BIOS)**
   - Embedded Controller (EC) state-machine invariants:
     - 12-record EC XRAM fan table (`0x0800..0x0883`, 11 bytes/record): Stage 0 lead-in, Stages 1..10 user-editable, Stage 11 immutable max-speed thermal protection.
     - 1-byte unsigned temperature encoding (`0..126 °C`, `127` / `0x7F` = disabled trip sentinel), 16-bit RPM targets, 8-bit 1 Hz transition counter (`1..255`, `0xFF` = immediate), and non-decreasing rising stage RPM expectations in `FanTempCtrl`.
     - WMI power-mode bitmask (`GetGamingMiscSetting(0x000A)`) and AC-only gating for Performance (`0x04`) and Turbo (`0x05`) on battery.
     - Discrete EC ACTP adapter wattage codes (`AdapterPowerLimitService`).
   - **Rule**: Retained with technical justification where required by EC/BIOS safety or protocol encoding.

3. **Software Preferences (Core Constants & Frontend UX)**
   - Artificial UI/Core ceilings, snapping intervals, monotonic-drag helpers, or safety caps not dictated by hardware/firmware (e.g., `WpfFanCurveControl` `40..100 °C` X-axis, `UiMaxDecreaseDelaySeconds = 5` vs Core `30s`, `MaxControlPointsPerFan = 10` in Software curves, `SnapToFiveWatts` 5 W GPU slider stepping, `TauSliderSteps` 12-notch discretization, `PL2 >= PL1` UI coupling, `MaxPowerLimitWatts = 300`).
   - **Rule**: Removed in Frontend when `FanControlAuthority.HasCompleteControl` applies, or flagged for Core/UX review where Core constants or shared UI controls impose software-only limits.

---

## 2. Complete Restrictions Inventory

### 2.1 Fan Control (Core & Frontend)

| Restriction | Location | Current Limit | Classification | Status |
| --- | --- | --- | --- | --- |
| **Factory-curve RPM floor (`RestrictBelowFactory`)** | `PreySense.Core/Mode/FanControlAuthority.cs`<br>`PreySense.Frontend/Controls/WpfFanCurveControl.cs` (`L18-22, 144-156, 528-543`)<br>`PreySense.Frontend/Views/FanCurveWindow.xaml.cs` (`L331`) | When `RestrictBelowFactory = true`, points cannot go below `FactoryRpmAtTemperature(tempC)` and shaded region is blocked. Disabled (`false`) when `HasCompleteControl` is true (`VerifiedFanAuthority`). | Firmware (legacy WMI headroom mode) / Software (UI gate) | **Removed in Frontend** for verified hardware (`HasCompleteControl`); retained only as fallback for unverified/legacy headroom backends. |
| **Firmware Native EC minimum RPM floor** | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` (`L137-144`) | `NativeMinimumTargets` uses `SelectableMinRpm` (`0` if `ZeroRpmSupported`, else `MinContinuous*Rpm`) when `BelowFactorySupported == true`; otherwise falls back to factory stage RPM. | Hardware / Firmware | **Removed in Frontend** for verified hardware; **Retained with Technical Justification** for unverified EC images. |
| **Min/Max RPM bounds (`ZeroRpmSupported`, `MinContinuous*Rpm`, `Max*Rpm`)** | `PreySense.Core/Mode/FanHardwareCapabilities.cs` (`L19-23, 84-92`)<br>`PreySense.Core/Mode/NativeEcFanTableController.cs` (`L188-189`) | PHN16S-71 EC 1.08: `ZeroRpmSupported = true` (floor `0 RPM`, min continuous `1980/1330 RPM`), `MaxCpuRpm = 6800`, `MaxGpuRpm = 6400`. Native EC encoder rejects `< 0` or `> maxCpu/maxGpu`. | Hardware | **Retained with Technical Justification** (physical motor capability and 16-bit EC target bounds). |
| **Software graph temperature axis (`MinCelsius..MaxCelsius`)** | `PreySense.Frontend/Controls/WpfFanCurveControl.cs` (`L116-148`) | Default viewport is `30..110 °C` (`MinCelsius = 30`, `MaxCelsius = 110`), dynamically expanding (`PlotMinCelsius..PlotMaxCelsius`) for valid points within `1..126 °C`; numerical input (`TemperatureBounds`) supports `1..126 °C`. | Software (viewport) / Firmware (`1..126 °C`) | **Refined in Frontend**: Default `30..110 °C` graph viewport auto-expands, and numerical input supports `1..126 °C`. |
| **Firmware graph temperature axis** | `PreySense.Frontend/Controls/NativeFanStageGraph.cs` (`L12-13, 38-45`) | Base `30..110 °C`, dynamically expands `_lowTemperature` / `_highTemperature` in 10°C increments to fit any point `< 127 °C`. | Software (dynamic) / Firmware (`0..126 °C`) | **Refined in Frontend** (default `30..110 °C`, dynamic scaling accommodates custom temperatures beyond `30..110 °C`). |
| **Core curve temperature range** | `PreySense.Core/Mode/FanCurveProfile.cs` (`L62-63, 282`)<br>`PreySense.Core/Mode/FanStage.cs` (`L6, 91-95`) | `1..126 °C` (`127` / `0x7F` reserved as `DisabledTripCelsius`). | Firmware | **Retained with Technical Justification** (EC XRAM 1-byte trip/sentinel encoding). |
| **Firmware stage count limit** | `PreySense.Core/Mode/FanCurveProfile.cs` (`L51`)<br>`PreySense.Core/Mode/NativeEcFanTableController.cs` (`L18-21, 174`)<br>`PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` (`L10, 55`) | `StageCount = 12`: Stage 0 lead-in + max 10 user-editable stages + immutable Stage 11 max-speed protection. | Firmware | **Retained with Technical Justification** (fixed 132-byte EC XRAM table layout and Stage 11 thermal safety). |
| **Software curve point-count limit (`MaxControlPointsPerFan`)** | `PreySense.Core/Mode/FanCurveProfile.cs`<br>`PreySense.Frontend/Controls/WpfFanCurveControl.cs`<br>`PreySense.Frontend/Views/FanCurveWindow.xaml.cs` | Core: Software `MaxSoftwareControlPointsPerFan = 126` (unique °C); Firmware `MaxFirmwareUserStages = 10`. Frontend still references the firmware alias for Software graphs until Antigravity adopts the contract. | Software / Firmware | **Removed in Core** for Software; Firmware 10 retained. See `artifacts/antigravity-restriction-removal-contract.md`. |
| **Forced monotonic curves (Software drag/edit)** | `PreySense.Frontend/Controls/WpfFanCurveControl.cs` (`L515-543`) | `SetBoundedValue` forces `values[i-1] <= values[i] <= values[i+1]`, mutating neighbors when `RestrictBelowFactory = true`. Bypassed when `!RestrictBelowFactory` (only clamps `[MinYValue, MaxYValue]`). | Software | **Removed in Frontend** when `HasCompleteControl` (`!RestrictBelowFactory`); retained only for legacy headroom mode. |
| **Forced monotonic curves (Firmware `TryCompile` vs `TryEncodeNativeStages`)** | `PreySense.Core/Mode/NativeEcFanTableController.cs` (`L42-46, 139-141, 181-202`) | `CanRepresentNatively` / `TryCompile` require monotonic non-decreasing RPMs; `TryEncodeNativeStages` (used by Firmware UI) allows arbitrary per-stage `CpuTargetRpm`/`GpuTargetRpm` within `0..MaxRpm`. | Firmware (`FanTempCtrl` rising expectation) / Software (`TryCompile`) | **Retained with Technical Justification** in `TryCompile` fallback; **Removed** in `TryEncodeNativeStages` direct stage editor. |
| **Graph Y-axis ceiling (`MaximumRpm`)** | `PreySense.Frontend/Controls/NativeFanStageGraph.cs` (`L46-49`)<br>`PreySense.Frontend/Views/FanCurveWindow.xaml.cs` (`L351-356`) | Both Software (`WpfFanCurveControl`) and Firmware (`NativeFanStageGraph`) dynamically expand `MaximumRpm = Math.Max(baseMax, customMax, factoryMax)` so custom values above factory max are not clipped. | Software | **Removed in Frontend** (axes scale dynamically). |
| **Numerical RPM input ceiling (`NativeCpuTargetRow` / `NativeEcStageEditorWindow`)** | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` (`L77-78`)<br>`PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml.cs` (`L82-85`) | `Maximum` is set to `capabilities?.Max*Rpm ?? factory.Max*Rpm`; `NativeEcStageEditorWindow` clamps `Value` to `0..maxCpu/maxGpu`. | Hardware | **Retained with Technical Justification** (bounded to physical max RPM; note `FanCurveWindow.Firmware.cs` should preserve any loaded custom RPM > Max if present). |
| **Curve interpolation modes** | `PreySense.Core/Mode/FanCurveProfile.cs`<br>`PreySense.Core/Configuration/ConfigurationMigrations.cs`<br>`PreySense.Frontend/Views/FanCurveWindow.xaml` | Software curves always use `Linear` interpolation (legacy `Stepped` Software configs migrate to `Linear` preserving points); Firmware EC state machine is strictly `Stepped`. Interpolation selector removed from Fan Settings. | Firmware (EC) / Software (Host) | **Simplified**: Software = Linear only; Firmware = Stepped only. |
| **Temperature hysteresis (`HysteresisCelsius` / `NativeHysteresisCelsius`)** | `PreySense.Core/Mode/FanCurveProfile.cs`<br>`PreySense.Frontend/Views/FanCurveWindow.xaml` | UI slider standardized to `0–5 °C` (`UiMaxHysteresisCelsius = 5`, default `3 °C`). Existing saved values `> 5 °C` are preserved until the slider is moved. | Software | **Standardized in Frontend** (`0–5 °C` UI slider; legacy saved values preserved). |
| **Fan-speed decrease delay (`DecreaseDelaySeconds`)** | `PreySense.Core/Mode/FanCurveProfile.cs` (`L68-70`)<br>`PreySense.Frontend/Views/FanCurveWindow.xaml` (`L230`) | UI slider standardized to `0–5 s` (`UiMaxDecreaseDelaySeconds = 5`, default `Off`). Existing saved values `> 5 s` (Core `0–30 s`) are preserved until the slider is moved. | Software | **Standardized in Frontend** (`0–5 s` UI slider; legacy saved values preserved). |
| **Firmware stage transition counter (`TransitionCounter`)** | `PreySense.Core/Mode/FanCurveProfile.cs`<br>`PreySense.Core/Mode/NativeEcFanTableController.cs`<br>`PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml.cs` | EC `1..255` (`0xFF` immediate). `TryCompile` now uses the full EC range; editor already exposed `1..255`. | Firmware | **Retained** EC `1..255`; **Removed in Core** artificial `TryCompile` `1..30` cap. |
| **Firmware stage temperature ordering (`SetNativeTrigger`)** | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` (`L105-124`) | Strictly increasing between adjacent stages (`prevRise + 1 .. min(126, nextRise - 1)`), and shifts `FallC` by the same delta clamped to `0..next`. | Firmware | **Retained with Technical Justification** (prevents stage inversion/dead stages in EC `FanTempCtrl`). |
| **CPU/GPU linked editing (`NativeTargetsAfterDelta`)** | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` (`L126-135`) | Preserves relative CPU-GPU RPM offset; clamps shared delta to `[max(minCpu-cpu, minGpu-gpu), min(maxCpu-cpu, maxGpu-gpu)]` so neither fan exceeds hardware limits. | Hardware / Software UX | **Retained with Technical Justification** (prevents silent clipping of one fan while preserving offset). |

---

### 2.2 GPU & CPU Tuning, Adapter Power, Diagnostics, Power Modes, and Per-Game Profiles

| Restriction | Location | Current Limit | Classification | Status |
| --- | --- | --- | --- | --- |
| **GPU Power Cap hardware range** | `PreySense.Core/Gpu/GpuPowerCap.cs` (`L79-82, 101`) | `MinimumWatts = max(5, ceil(driverMin))`, `MaximumWatts = min(999, floor(driverMax))`. | Hardware (driver range) / Software (`5..999` safety bounds) | **Retained with Technical Justification** (enforces NVIDIA/NVAPI/PCF driver-reported limits). |
| **GPU Power Cap 5 W slider / 1 W numeric input** | `PreySense.Frontend/Controls/SettingSliderRow.xaml.cs`<br>`PreySense.Frontend/Views/ModeSettingsWindow.xaml.cs`<br>`PreySense.Frontend/Views/GameConfigWindow.xaml.cs`<br>`PreySense.Frontend/Views/QuickGamingWindow.xaml.cs` | Slider interaction snaps to 5 W increments (`SliderSnapStep = 5`); inline numeric input, persistence, and application use 1 W integer precision (`GpuPowerCap.ClampRequestedWatts`) within driver bounds. | Software | **Refined in Frontend**: 5 W slider convenience + 1 W numeric precision. |
| **GPU Power Cap battery & Eco mode lockout** | `PreySense.Frontend/ViewModels/MainViewModel.GpuPowerCap.cs` (`L50-52, 70-71`) | Disabled when `_currentPowerSource == PowerSourceKind.Battery` or `mode == 0x06` (Eco). | Firmware / Platform Power Policy | **Retained with Technical Justification** (battery/Eco power-budget protection). |
| **CPU PL1 / PL2 wattage bounds (`5..300 W`)** | `PreySense.Core/Driver/CpuPowerLimitConfiguration.cs` (`L116`)<br>`PreySense.Frontend/ViewModels/MainViewModel.ModeTuning.cs` (`L118-125`)<br>`PreySense.Frontend/Views/ModeSettingsWindow.xaml` (`L111-123`)<br>`PreySense.Frontend/Views/GameConfigWindow.xaml` (`L277-280`)<br>`PreySense.Frontend/Views/QuickGamingWindow.xaml` (`L179-182`) | Core `MaxPowerLimitWatts = 300`; Frontend clamps PL1/PL2 to `5..300 W` (`CpuPowerLimitController` allows `> 0..300 W`). | Software (safety ceiling) | **Retained with Technical Justification** (thermal/VRM safety ceiling in Core & UI). |
| **CPU `PL2 >= PL1` coupling** | `PreySense.Frontend/Views/ModeSettingsWindow.xaml.cs`<br>`PreySense.Frontend/Views/GameConfigWindow.xaml.cs` | Practical UI policy retains `PL2 >= PL1` in normal mode and game-profile editors. | Software | **Retained in Frontend** as practical product policy. |
| **CPU Tau time-window discretization** | `PreySense.Core/Driver/CpuPowerLimitConfiguration.cs` (`L8-40, 61-84`)<br>`PreySense.Frontend/Views/ModeSettingsWindow.xaml` (`L137`)<br>`PreySense.Frontend/Views/GameConfigWindow.xaml` (`L287`) | Core `EncodeTauSeconds` encodes `1..65535 s` (+ `0x01` shortest, `0x7F` infinite) via Intel RAPL `2^Y*(1+F/4)/1024`. UI slider snaps to 12 discrete steps: `[0, 1, 2, 4, 8, 16, 32, 56, 64, 128, 256, 449(∞)]`. | Software (UI slider steps) / Hardware (RAPL 7-bit `Y/F` encoding) | **Retained with Technical Justification** (UX clarity on a log-like RAPL scale; Core `EncodeTauSeconds` remains continuous). |
| **CPU Boost Mode (`PERFBOOSTMODE`)** | `PreySense.Core/Mode/PowerLimitController.cs` (`L46-50`)<br>`PreySense.Core/Mode/WindowsCpuBoostPolicy.cs` (`L27-30`)<br>`PreySense.Frontend/ViewModels/MainViewModel.ModeTuning.cs` (`L42`) | Clamped to `0..6` (Windows `PERFBOOSTMODE` indices). | Hardware / OS Kernel | **Retained with Technical Justification** (matches Windows `powrprof.dll` `PERFBOOSTMODE` enum). |
| **Adapter Power Limit (`ACTP`) presets** | `PreySense.Core/Hardware/AdapterPowerLimitService.cs` (`L52-104`)<br>`PreySense.Frontend/Views/TuningSettingsWindow.xaml` (`L32-44`) | Discrete EC `ACTP` register codes (e.g., PHN16S-71: `180W` `0x07`, `230W` `0x08`, `330W` `0x09` experimental). | Firmware | **Retained with Technical Justification** (EC firmware only recognizes specific `ACTP` lookup table codes). |
| **Power-mode availability (AC vs Battery & Firmware mask)** | `PreySense.Core/Mode/ProfileManager.cs` (`L20-62`)<br>`PreySense.Frontend/ViewModels/MainViewModel.PowerModes.cs` (`L58-102`) | Only firmware-supported modes from WMI `0x000A` bitmask are shown; Performance (`0x04`) and Turbo (`0x05`) are unavailable on Battery. | Firmware | **Retained with Technical Justification** (EC/BIOS blocks high-wattage Performance/Turbo modes on battery). |
| **Hardware Diagnostics fan calibration threshold** | `PreySense.Frontend/Views/DiagnosticsWindow.xaml.cs` (`L463-467`) | Calibration panel shown when `abs(measuredMax - factoryMax) > FanReferenceResolver.VariantInferenceToleranceRpm`. | Software | **Retained with Technical Justification** (diagnostic UI heuristic for cooling-variant detection). |
| **Per-Game Profile session & mode gates** | `PreySense.Core/Games/GameSessionCoordinator.cs` (`L166-169`)<br>`PreySense.Frontend/ViewModels/MainViewModel.GameTuning.cs` (`L26`)<br>`PreySense.Frontend/Views/GameConfigWindow.xaml.cs` (`L180-185`)<br>`PreySense.Frontend/Views/QuickGamingWindow.xaml.cs` (`L498-518`) | Single active exclusive game session; rejects unavailable power modes (e.g., Turbo on battery); inherits same PL1/PL2 (`5..300 W`), Tau (`0..11` steps), Boost (`0..6`), and GPU Power Cap (`5 W` snap) bounds as global Mode Settings. | Firmware (mode/battery) / Software (single-session & UI bounds) | **Retained with Technical Justification** for single-session integrity and battery mode gates; **Flagged** for 5 W GPU snap / `PL2 >= PL1` parity with Mode Settings. |

---

## 3. Summary of Actionable Findings

1. **Removed in Frontend (Verified Hardware Autonomy)**:
   - Factory-curve RPM floor (`RestrictBelowFactory = false`) and neighbor-mutating monotonic drag clamping are disabled in `WpfFanCurveControl` when `FanControlAuthority.HasCompleteControl` is true.
   - `NativeMinimumTargets` in `FanCurveWindow.Firmware.cs` uses `SelectableMinRpm` (`0` when `ZeroRpmSupported`) instead of factory stage floors.
   - Both Software and Firmware graphs dynamically scale `MaximumRpm` above factory max, and `NativeFanStageGraph` dynamically expands temperature axes beyond `30..100 °C`.

2. **Product policy in Core (2026-12-01, supersedes broad soft-cap removal)**:
   - Normal Software limits: 10 points, Linear only, hysteresis/delay UI `0–5` (`MaxSoftware*` / `UiMax*`).
   - Absolute ceilings (`MaxHysteresisCelsius = 126`, `MaxDecreaseDelaySeconds = 30`) preserve legacy saved values until edited.
   - Firmware: 10 user stages, Stepped native table, transition `1..255`.
   - PL2 ≥ PL1 restored as application configuration policy; GPU watts remain 1 W.
   - Contract: `artifacts/antigravity-restriction-removal-contract.md`.

3. **Frontend Alignment (Completed)**:
   - Software & Firmware curves retain the unified 10-point / 10-stage UI model; Software uses Linear interpolation only (interpolation selector removed), Firmware uses Stepped only.
   - Software Hysteresis (`0–5 °C`, default `3 °C`) and Decrease Delay (`0–5 s`, default `Off`) sliders preserve any saved values above `5` until explicitly adjusted.
   - Software & Firmware graph viewports default to `30–110 °C` and auto-expand for valid points within `1..126 °C`.
   - GPU Power sliders retain 5 W slider increments while supporting 1 W integer numerical input, persistence, and application; `PL2 >= PL1` coupling is retained in UI.
   - Drop any remaining `SnapToFiveWatts`; keep `LimitPl2` / PL2≥PL1 aligned with Core policy.
