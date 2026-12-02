# Antigravity contract — Core restriction removal (v3.3.5)

Date: 2026-12-01  
Owner: Cursor (Core) → Antigravity (WPF)

## Software curve point count

| Constant | Value | Use |
| --- | --- | --- |
| `FanCurveProfile.MaxFirmwareUserStages` | `10` | Firmware / Native EC / `UnifiedNativePoints` |
| `FanCurveProfile.MaxSoftwareControlPointsPerFan` | `126` | Software `CpuPoints` / `GpuPoints` |
| `FanCurveProfile.MaxControlPointsPerFan` | `10` | **Alias of firmware only** — do not use for Software graphs |

**Frontend must** switch Software add-point / graph capacity from `MaxControlPointsPerFan` to `MaxSoftwareControlPointsPerFan` (`WpfFanCurveControl`, `FanCurveWindow.xaml.cs`). Keep Firmware `NativePointCapacity` on `MaxFirmwareUserStages`.

## Hysteresis

`FanCurveProfile.MaxHysteresisCelsius` is now `126` (temperature-span ceiling). Software and Native hysteresis sliders may expose the full Core range; do not hardcode `10` in XAML.

## Decrease delay

Core remains `0..30` s. `UiMaxDecreaseDelaySeconds = 5` is UX-only — raise the Software delay slider to Core max or stop rewriting saved values `> 5` when the slider is touched.

## GPU power cap

- Core `GpuPowerCap.Apply(int watts)` and `GpuPowerCap.ClampRequestedWatts` use **1 W** steps inside the driver range.
- **Remove** `MainViewModel.SnapToFiveWatts` from Mode Settings, Game Config, and Quick Gaming. Replace with `GpuPowerCap.ClampRequestedWatts` (or plain `Math.Clamp` to min/max).
- Do not silently round user requests to multiples of 5.

## CPU PL1 / PL2

- Core persistence no longer requires `PL2 >= PL1`.
- Use `CpuPowerLimitConfiguration.ClampPl1Watts` / `ClampPl2Watts` independently.
- Replace `MainViewModel.LimitPl2(pl1, pl2)` coupling with independent clamps; optional UX guidance is fine, forced mutation is not.

## Retained (do not bypass)

- Firmware 12-stage EC table / Stage 11 immutable / Software vs Firmware method split.
- Physical fan Max RPM / ZeroRpm / MinContinuous.
- Temperature encoding `1..126` / `127` disabled.
- ACTP discrete codes, power-mode battery mask, Windows `PERFBOOSTMODE` `0..6`.
- `MaxPowerLimitWatts = 300` Core envelope (VRM/safety software ceiling — not RAPL bit-width).
