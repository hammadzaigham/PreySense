# USB-C power inlet — Core → Antigravity contract (v3.3.1)

Dashboard labels a detected barrel inlet “AC Adapter” and shows watts only for a valid negotiated USB-C contract. Firmware barrel rating and ACTP remain diagnostic values.

**Owner:** Cursor (Core / ViewModel hooks). **UI visuals:** Antigravity. Read-only USB-C telemetry + barrel ACTP gating. No PD writes. No new WPF controls required for Core safety.

## Goals

1. Show **Battery / Barrel adapter / USB-C PD / Unknown** as additive inlet detail.
2. Keep existing `PowerSourceKind` (AC vs Battery) for mode availability and GPU/power policy.
3. Never present ACTP barrel presets as the USB-C negotiated contract.
4. Never write PD/UCSI or auto-derive CPU/GPU limits from negotiated watts.

## Core types

```csharp
public enum PowerInletKind : byte { Unknown, Battery, UsbCPd, Barrel }

public readonly record struct UsbCPdContractTelemetry(
    int? ActivePort,
    double? VoltageVolts,
    double? CurrentAmps,
    int? NegotiatedWatts,   // negotiated contract ceiling — NOT instantaneous draw
    bool IsValid,
    string? InvalidReason = null);

public readonly record struct EcPowerInletTelemetry(
    bool Supported,         // false on unsupported EC layouts
    PowerInletKind Inlet,
    byte? RawSourceCode,    // 0x0B4D
    byte? RawSourceMirror,  // 0x0B4A
    bool SourceMirrorMatches,
    byte? DecisionTraceCode,
    bool Port0Attached,
    bool Port1Attached,
    UsbCPdContractTelemetry Contract,
    string? Detail = null);

public readonly record struct BarrelAdapterPresetApplicability(
    bool CanApply,
    PowerInletKind Inlet,
    string Reason);
```

### Policy mapping (do not replace)

```csharp
EcPowerInletTelemetrySelection.ToAcBatteryKind(inlet)
// Battery → PowerSourceKind.Battery
// Barrel / UsbCPd → PowerSourceKind.Ac
// Unknown → PowerSourceKind.Unknown
```

Continue using `IHardwareService.GetPowerSource()` / Acer power-source events for mode and session policy. Inlet detail is additive.

## ViewModel surface (already wired; no XAML required for safety)

| Property / method | Behavior |
| --- | --- |
| `CanChangeAdapterPowerLimit` | Capability **and** current ACTP applicability (Predator remains writable on USB-C/battery/barrel) |
| `IsBarrelAdapterPresetWritable` | Mirror of `GetBarrelPresetApplicability().CanApply` |
| `ActivePowerInletKind` | Last sampled `PowerInletKind` from applicability |
| `BarrelAdapterPresetStatus` | Human-readable reason (blocked / allowed / unavailable) |
| `ApplyPersistedAdapterPowerLimit()` | Uses `TryReconcileConfiguredBarrelPreset`; **never** clears `Tuning.AdapterPowerLimitWatts` on USB-C block |
| `RefreshAdapterPowerLimitAsync()` | Refreshes applicability; if USB-C→barrel becomes writable, reconciles persisted preference |

Existing Tuning/Mode sliders already bind `CanChangeAdapterPowerLimit` — they disable on USB-C without view edits.

## How the UI should read inlet / contract

| Surface | Source |
| --- | --- |
| Hardware Diagnostics report | `BatteryAcDiagnosticsSection.ActivePowerInlet`, `UsbCContractSummary`, `BarrelAdapterPresetWritable`, `BarrelAdapterPresetStatus`, `EcRequestedPl1/Pl2Watts` |
| Live inlet (optional Dashboard) | `EcDiagnosticsReader.TryReadPowerInletTelemetry(memory, model, out telemetry)` — returns `false` when gated off |
| Barrel slider enablement | Prefer ViewModel `CanChangeAdapterPowerLimit` / `IsBarrelAdapterPresetWritable` |

`Supported == false` or `TryRead… == false` → hide USB-C-specific UI; fall back to AC/battery only (Windows/WMI path unchanged). **No new polling loops** — sample on existing refresh / diagnostics / power-source events only.

### Display rules

- Show contract V / I / W **only** when `Contract.IsValid`.
- On invalid / mirror mismatch / disconnect / torn renegotiation: Core nulls V/I/W — show unavailable; do **not** keep the previous wattage on screen.
- Label negotiated watts as **contract**, never as live consumption.
- Keep ACTP readback labeled as the adapter preset even while USB-C is active (`ACTP` may still read `0x08` / 230 W). Do not confuse the ACTP preset with negotiated PD watts; when writes are deferred, the slider should reflect the **configured** preference.

## Barrel ACTP behavior (required)

1. Persist `Tuning.AdapterPowerLimitWatts` as today (user barrel preference).
2. When USB-C is active on verified EC:
   - `ApplyPreset` / `TryReconcileConfiguredBarrelPreset` refuse writes in Core.
   - `CanChangeAdapterPowerLimit` is false.
   - Do **not** clear or rewrite the saved barrel preference.
   - Do **not** map `NegotiatedWatts` into the ACTP slider.
3. **USB-C → barrel without Windows AC edge:** both inlets are AC, so Acer AC/battery events may not fire. Call existing `RefreshAdapterPowerLimitAsync` (Tuning/Mode open) or `ApplyPersistedAdapterPowerLimit` when inlet becomes barrel-writable; ViewModel refresh already reconciles on that transition.
4. Battery → AC (including first plug of USB-C or barrel) still uses the existing `ApplyPersistedAdapterPowerLimit` on AC reconnect; Core blocks if the active inlet is USB-C.

## Diagnostics distinctions (copy guidance)

| Concept | Field / note |
| --- | --- |
| Active power inlet | `ActivePowerInlet` (Battery / Barrel / USB-C Port N) |
| USB-C negotiated contract | `UsbCContractSummary` (V/I/W contract) |
| Configured barrel preset | `ConfiguredAdapterLimitWatts` + ACTP raw/class |
| EC-requested CPU PL | `EcRequestedPl1Watts` / `EcRequestedPl2Watts` |
| Host MSR power limits | `HostMsr65cPl*` — readback only, not proof of EC enforcement |
| GPU reported limit | existing `GpuDisplay` section |
| Battery supplementation | hybrid throttle + battery current sign |

## Explicit non-goals

- No PD / UCSI / `0x0B4D` writes.
- No automatic CPU/GPU power overrides from negotiated wattage.
- No assumption that every Acer laptop shares the Predator EUBC layout — gate on `Supported` / verified Predator ERAM.
- No new background services or WMI polling for USB-C.

## Live-verified (PHN16S-71) vs mocked

| Scenario | Status |
| --- | --- |
| Barrel `0x0B4D=3` | Live verified |
| USB-C Port1 `0x0B4D=2`, 20 V / 5 A / 100 W | Live verified |
| Predator ACTP writable on USB-C/battery/barrel; staging checks barrel-only | Fixture-covered (`AdapterPowerLimitTests`) |
| Battery ↔ USB-C / Barrel ↔ USB-C transitions | Mocked unit tests |
| Contract renegotiation / torn TCP≠V×I | Mocked (fields cleared) |
| USB-C Port0 | Mocked (physical Port0 session pending) |
| Unsupported EC | Mocked (gated `Supported=false`; ACTP path unchanged) |

## Localization

Prefer semantic keys for new strings (all six languages). Suggested concepts: active inlet, USB-C contract, adapter preset status. Keep diagnostics technical abbreviations (`ACTP`, `MSR`, `PL1`) in English where existing diagnostics do.
