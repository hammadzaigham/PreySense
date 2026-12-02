# Upcoming

## Published

- **v3.3.0** is published on GitHub.

## Next releases

| Version | Focus |
| --- | --- |
| **v3.3.1** | UI/UX refinement and reliability: taller fan graphs with Software 0 RPM anchor, global Custom Control Method (Software/Firmware; remove Slider), consolidated Mode lighting palette, overlay metric cleanup, clearer iGPU Only dialog, power-mode availability (battery Eco/Quiet/Balanced; AC all five), artwork/launcher polish, and read-only USB-C power inlet/contract telemetry + barrel ACTP gating. |
| **v3.4.0** | Further EC integration: reduce hot WMI telemetry, ACTP charger-current / wall-meter diagnostics, verified platform-power research, broader firmware-family support from community probes. |

## Cursor ownership (post-v3.3.0)

- **Landed for v3.3.1 complement:** Direct EC CTMP/RPM via `EcThermalTelemetrySelection` (WMI fan fallback only for missing channels; GTMP overlay when NVIDIA absent); complete fan-control authority contract; power-mode policy Battery=`Eco/Quiet/Balanced`, AC=all five including Eco; Hardware Diagnostics charger `0x05DE` non-electrical labeling; **read-only USB-C power inlet/contract** (`EcPowerInletTelemetry`, ACTP blocked while USB-C active).
- **Antigravity owns WPF** for remaining fan-graph / localization polish and USB-C UI wiring; contracts in `artifacts/antigravity-fan-authority-contract.md` and `artifacts/antigravity-usbc-power-contract.md`.
- **Continue research (pre-v3.4.0):** long-path `XRAM[0x0757]` descriptor routing (`0x01`→MSR `0x65C`); host MSR `0x65C` still does not follow EC staging; ACTP wall-meter deferred; USB-C Port0 / dual-attach live sessions; remaining hot WMI is fan-RPM fallback only; firmware-family expansion. See `docs/usbc-pd-v340-architecture.md` §9–§11 and `artifacts/ec-research/2026-12-01-usbc-vs-barrel-comparison.md`.

**ACTP caveat:** live `0x05DE` matches firmware table values, but naive `raw×19.5V` watt conversion is **not** proven electrical input power until charger sense scaling is verified.
