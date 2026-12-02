# Codex handoff — verified fan capabilities (PHN16S-71 EC 1.08)

Use these limits for Software and Firmware graph editors. Do not clamp selectable RPM to the factory curve when absolute control is available. Factory dashes are reference-only.

| Capability | CPU | GPU |
| --- | ---: | ---: |
| Max reference RPM | 6800 | 6400 |
| Min continuous (observed) | ~1980 | ~1330 |
| Selectable min (zero-RPM verified) | 0 | 0 |
| Zero-RPM | Supported | Supported |
| Below-factory | Verified | Verified |

Source of truth in code: `PreySense.Mode.FanHardwareCapabilities.Phn16s71Ec108` via `TryGetVerified(identity)` / `MainViewModel.GetVerifiedFanHardwareCapabilities()`.

User-facing Custom method label is **Firmware** (persisted enum still `NativeEc`). Leave artwork / Games ownership to Codex.

v3.3.0 must stay unpublished until final verification.
