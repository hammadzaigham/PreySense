# Fan complete-control authority — Core → Antigravity contract (v3.3.5)

**Owner:** Cursor (Core). **UI:** Antigravity. Do not change graph behavior until this contract is wired.

## API

```csharp
FanControlAuthority authority = FanControlAuthority.Resolve(identity, factoryTable);
// or: caps?.ToAuthority() ?? FanControlAuthority.None
```

| Field | Meaning for UI |
| --- | --- |
| `HasCompleteControl` | Factory curve is **reference only**. Editable range is `SelectableMin*..SelectableMax*`. |
| `RestrictToFactoryEnvelope` | `!HasCompleteControl`. Keep headroom / factory-floor semantics. |
| `SelectableMinCpuRpm` / `Gpu` | `0` when zero-RPM verified; else documented continuous min. |
| `SelectableMaxCpuRpm` / `Gpu` | Verified Max RPM (Stage 11). |
| `MinContinuous*` | Informational stable-tracking guidance — **not** a clamp when zero-RPM is supported. |

`FanHardwareCapabilities.HasCompleteCustomControlAuthority` is the same predicate:
`AbsoluteRpmSupported && BelowFactorySupported && (FirmwareTableSupported || HybridAbsoluteSoftwareSupported)`.

Today only **PHN16S-71 EC 1.08** returns complete control.

## How the UI should decide

1. Resolve identity via existing fan reference / EC version path.
2. Call `FanControlAuthority.Resolve` (or read diagnostics `HasCompleteCustomControlAuthority`).
3. If `HasCompleteControl`:
   - Set graph `RestrictBelowFactory = false`.
   - Allow Target RPM `SelectableMin..SelectableMax` (incl. below factory and above factory stage targets, up to Max).
   - Draw factory curve as dashed reference only.
4. If not: keep factory-envelope / headroom restrictions.

## Backend guarantees (already in Core)

- Absolute Software evaluation (`absoluteOfMaxRpm: true`) uses 0..Max; no factory floor.
- Firmware `CompileUnifiedCurve` / `TryCompile` use absolute % of Max; Stage 11 immutable.
- Unverified hardware keeps factory-headroom evaluation when `absoluteOfMaxRpm: false`.

## Physical limits still enforced

Max RPM, temperature encoding (≈30–105 / disabled sentinel), EC table size, Stage 11 max-speed slot, monotonic rising-stage RPM for FanTempCtrl.
