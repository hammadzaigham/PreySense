# Fan schema coordination — Cursor → Antigravity (v3.3.5)

Cursor owns hardware/backend. Antigravity owns UI/workflows. **Do not redesign UI here.**

## Current backend facts (inspect before changing)

| Concern | Current state |
| --- | --- |
| Global method | `Fans.CustomMethod` → `CustomFanControlMethod` (`Software=0`, `NativeEc=1`). Slider enum value already absent. |
| Max editable points | `FanCurveProfile.MaxControlPointsPerFan = 10` (already). |
| Per-mode curves | `Fans.Quiet/Eco/Balanced/Performance/Turbo` (`ModeFanCurveConfig`). |
| Slider legacy | `ConfigurationMigrations` already **removes** `Fans.UseSlider` and per-mode `UseSlider`. |
| Point overflow | Migrations call `SelectDeterministicIndices` when arrays exceed max points. |
| Firmware stages | Native stage arrays + unified firmware points live under mode fan configs; Stage 11 max remains immutable in hardware path. |

## Antigravity UI goals (from owner brief)

- Global Software/Firmware selection (remove Slider).
- Shared maximum of 10 user-editable points.
- Per-performance-mode fan curves.
- Unified Firmware stage editing.

## Shared-change checklist (reconcile before merge)

1. **Migrations** — Confirm Antigravity does not reintroduce `UseSlider`; keep deterministic point trimming.
2. **Naming** — UI “Firmware” should map to existing `NativeEc` (or agree a single rename + migration together).
3. **Persistence** — One global `CustomMethod` on `Fans` (already); avoid per-mode method drift.
4. **Profile preservation** — Custom Software points and Native stages must round-trip; no silent factory overwrite.
5. **Runtime switch** — Entering Firmware uses existing native-table / Direct EC boost paths; leaving restores prior Software/WMI behavior via existing mode apply. Coordinate any new restore flags with `ProductionHardwareService` / fan controllers.
6. **Schema docs** — Update `docs/configuration_json.md` + `preysense.schema.json` in the **same** change set as UI copy that removes Slider.

## Integration hazard (2026-12-01)

Antigravity mid-edit left `FanCurveWindow` XAML/code-behind inconsistent (`UseSlider` / `ManualDutySlider` / `CustomMethodTabs` / `InterpolationCombo` / `NativeTransitionDelaySlider` missing or mismatched). **Frontend Release build currently fails**, so full `PreySense.Tests` cannot run until that UI lands. Cursor **did not** rewrite the fan editor; Core + diagnostics still build. Reconcile before merging hardware + UI branches.

## Cursor will not

- Independently redesign Fan Editor visuals or control chrome beyond compile unblocks.
- Land conflicting `CustomMethod` enum renames without Antigravity ack.
- Push/tag/publish.

## Suggested handshake

Antigravity posts the intended JSON shape + migration order; Cursor reviews backend apply/restore paths and adds regression tests for method switching + 10-point clamp.
