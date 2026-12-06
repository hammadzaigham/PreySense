# Issue #111 Triage: Battery Power, GPU Mode, EC VGAF, and Refresh Rate Reporting

**Status:** Open (triaged on `ws-d/issue-111-triage` off `2a21809`)  
**Conclusion:** **No PreySense telemetry or labeling defect confirmed.** No hardware, GPU routing, MUX, refresh-rate enumeration, or NVIDIA/DDS/PCF lifetime code was modified.

## 1. Component-by-Component Verification

| Area | Source / Symbols | Observed Behavior & Accuracy |
| --- | --- | --- |
| **Battery Power & Current** | `PreySense.Core/Battery/BatteryPowerTelemetry.cs` (`BatteryPowerReader.Read`, `BatteryPowerInterpreter.InterpretRate`, `FormatSignedWatts`), `PreySense.Frontend/Views/BatteryWindow.xaml.cs` (`Render`) | Reads Windows `IOCTL_BATTERY_QUERY_STATUS` (`RateMilliwatts`) and `GetSystemPowerStatus` (`IsAcConnected`, `BatteryPercent`). Reports battery charge/discharge rate (or `0.0 W` / `0.00 A` `Idle` on AC Barrel when the battery is not charging/discharging), **not** total wall/AC adapter power. On battery, `iGPU Only` is not guaranteed to yield lower total system power than `dGPU Only` across all workloads and background states. |
| **GPU Mode (`iGPU Only`)** | `PreySense.Core/Hardware/DeviceHelper.cs` (`ReadNvidiaDisplayDisabled`), `PreySense.Frontend/ViewModels/MainViewModel.Gpu.cs` (`IsGpuIgpuOnlyActive`) | Uses `CM_Get_DevNode_Status` on `VEN_10DE` (`problem == 22`, `CM_PROB_DISABLED`). Accurately reports `iGPU Only` when Windows has disabled the NVIDIA display devnode. |
| **Display-Driving GPU** | `PreySense.Core/Display/InternalDisplay.cs` (`GetInternalDisplayGpuName`), `PreySense.Core/Display/DisplayTargets.cs` (`ReadDisplayTargets`) | Uses passive `QueryDisplayConfig` (CCD) + `EnumDisplayDevices` (`DeviceString`) to identify the adapter driving the internal panel without opening NVAPI/NVML. |
| **NVIDIA D0/D3 vs. EC `VGAF`** | `PreySense.Core/Hardware/DeviceHelper.cs` (`GetDisplayDevicePowerState`), `PreySense.Core/Hardware/EcDiagnosticsReader.cs` (`ReadSnapshot`, `VgafDgpuActive`), `PreySense.Core/Diagnostics/HardwareDiagnosticsService.cs` (`BuildGpuDisplaySection`) | `DeviceHelper.GetDisplayDevicePowerState("VEN_10DE")` reads Windows `CM_POWER_DATA` (`D0`–`D3`) for GPU power-state gating and `GpuPowerRangeStatus`. Separately, `EcDiagnosticsReader` reads ERAM `+0x28` bit `0x01` (`EC VGAF`). As documented in `EcThermalTelemetrySelection.cs`, `VGAF` is an EC firmware flag and is not identical to Windows `CM_POWER_DATA` `D0`/`D3` or `CM_PROB_DISABLED` (especially on AC, where `VGAF` can remain `1` even while `iGPU Only` is active). |
| **Refresh Rate (`240 Hz` vs. `100 Hz`)** | `PreySense.Core/Display/DisplayManager.cs` (`GetCurrentRefreshRate`, `GetSupportedRefreshRates`), `PreySense.Core/Display/DisplayTargets.cs` (`TryReadSourceMode`) | Reads `EnumDisplaySettings(..., ENUM_CURRENT_SETTINGS)` (`DEVMODE.dmDisplayFrequency`) and enumerates compatible desktop modes. Accurately reports the panel's `240 Hz` desktop mode; `100 Hz` observed elsewhere is a VRR / Windows reporting artifact while the panel remains at `240 Hz`. |

## 2. Diagnostic Snapshot Consistency (#111)

The attached diagnostic snapshot (`AC Barrel`, `0.00 A` battery, `iGPU Only`, `240 Hz`, `EC VGAF Awake(1)`) is internally consistent with accurate reporting:
- `0.00 A` is expected on `AC Barrel` when the battery is idle/full (PreySense measures battery current/power, not AC inlet draw).
- `iGPU Only` reflects the disabled NVIDIA Windows devnode (`CM_PROB_DISABLED`), whereas `EC VGAF Awake(1)` reflects the raw EC register flag on AC.
- `240 Hz` reflects the active `DEVMODE` desktop refresh rate.

## 3. Recommended GitHub Response for #111

> Thanks for the detailed report and diagnostic snapshot. Everything in the snapshot is consistent with how Windows and the EC report these values:
>
> 1. **Battery `0.00 A` on AC:** PreySense reports net battery charge/discharge current and wattage from Windows battery telemetry (`IOCTL_BATTERY_QUERY_STATUS`) and EC battery registers—not total AC wall power. When plugged into the AC barrel adapter with the battery idle/full, `0.00 A` / `0.0 W` is expected.
> 2. **`iGPU Only` vs. power draw & `EC VGAF Awake(1)`:** `iGPU Only` reflects that Windows has disabled the NVIDIA display adapter (`CM_PROB_DISABLED`), while `EC VGAF` is a raw EC firmware flag that does not directly mirror Windows `D0`/`D3` or devnode disablement (particularly on AC). Also note that on battery, `iGPU Only` is not guaranteed to draw less total system power than `dGPU Only` when the dGPU is already able to enter `D3` under Optimus, depending on workload and SoC/display power states.
> 3. **`240 Hz` vs. `100 Hz`:** PreySense reads the active Windows `DEVMODE` desktop refresh rate (`240 Hz`). A `100 Hz` figure shown under VRR/Dynamic Refresh Rate is a Windows VRR reporting artifact—the panel itself remains running at `240 Hz`.
>
> If you observe unexpected battery drain **on battery** (with AC unplugged) while the dGPU is confirmed awake in `D0` with no active GPU applications, please attach a diagnostic capture taken on battery so we can inspect the `D0`/`D3` state and active process list.
