# Antigravity contract — fan/power configuration limits (v3.3.5)

Date: 2026-12-01 (supersedes earlier “remove all soft caps” draft)  
Owner: Cursor (Core constants) ↔ Antigravity (WPF)

Keep **normal application configuration limits** separate from **absolute / firmware encoding ceilings**.

## Shared constants (`FanCurveProfile`)

| Constant | Value | Role |
| --- | --- | --- |
| `MaxSoftwareControlPointsPerFan` | `10` | Software Custom editable points |
| `MaxFirmwareUserStages` | `10` | Firmware Native EC user stages 1..10 |
| `MaxControlPointsPerFan` | `10` | Shared alias (Software = Firmware count) |
| `SoftwareInterpolationMode` | `Linear` | Software Custom only |
| `MaxSoftwareHysteresisCelsius` / `UiMaxHysteresisCelsius` | `5` | Normal Software hysteresis UI |
| `MaxSoftwareDecreaseDelaySeconds` / `UiMaxDecreaseDelaySeconds` | `5` | Normal Software delay UI |
| `MaxHysteresisCelsius` | `126` | Absolute encoding ceiling only |
| `MaxDecreaseDelaySeconds` | `30` | Absolute persist ceiling for legacy values |
| `MaxNativeTransitionCounter` | `0xFF` | Full Firmware transition counter |

## Frontend rules

1. **Software graph / add-point** → `MaxSoftwareControlPointsPerFan` (10).
2. **Firmware stage editor** → `MaxFirmwareUserStages` (10) + immutable Stage 11.
3. **Software interpolation** → Linear only (hide/disable Stepped for Software).
4. **Firmware** → native Stepped stage machine (no Software Linear overlay).
5. **Hysteresis / decrease-delay sliders** → `0..UiMax*` (5). Do **not** rewrite saved values `> 5` until the user edits the control.
6. **GPU power** → `GpuPowerCap.ClampRequestedWatts` (1 W). Do not reintroduce `SnapToFiveWatts`.
7. **CPU PL1/PL2** → normal policy `PL2 >= PL1` via `CpuPowerLimitConfiguration.ClampPl2ForConfiguration` / existing `LimitPl2`.

## Retained low-level capabilities (do not strip)

- Complete fan-control authority / absolute RPM `0..Max` on verified hardware.
- Firmware Stage 11 immutable; Native transition `1..255`.
- Absolute hyst/delay ceilings for load of legacy configs.
- ACTP discrete codes, battery mode mask, `PERFBOOSTMODE` 0..6, `MaxPowerLimitWatts = 300`.
