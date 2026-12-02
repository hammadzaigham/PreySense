# Codex handoff — verified fan capabilities (PHN16S-71 EC 1.08)

Use these limits for Software and Firmware graph editors. Do not clamp selectable RPM to the factory curve when absolute control is available. Factory dashes stay visible as reference-only overlays in both editors.

| Capability | CPU | GPU |
| --- | ---: | ---: |
| Max reference RPM | 6800 | 6400 |
| Min continuous (observed) | ~1980 | ~1330 |
| Selectable min (zero-RPM verified) | 0 | 0 |
| Zero-RPM | Supported | Supported |
| Below-factory | Verified | Verified |

Defaults / Reset: Software `CpuPoints`/`GpuPoints` and Firmware `UnifiedNativePoints`/`NativeStages` initialize from the Acer factory EC ladder for the active power profile + verified cooling variant (absolute `%` of Max). Preserve saved custom curves; migrate only legacy all-zero factory-shaped ladders. The hybrid Software zero-RPM EC baseline is internal only — never the user-facing default.

Source of truth in code: `PreySense.Mode.FanHardwareCapabilities.Phn16s71Ec108` via `TryGetVerified(identity)` / `MainViewModel.GetVerifiedFanHardwareCapabilities()`; defaults via `FanCurveProfile.CreateDefault(mode, factoryTable)`.

User-facing Custom method label is **Firmware** (persisted enum still `NativeEc`). Leave artwork / Games ownership to Codex.

v3.3.0 must stay unpublished until final verification.
