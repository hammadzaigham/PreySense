# Upcoming

## Published

- **v3.3.0** is published on GitHub.

## Next releases

| Version | Focus |
| --- | --- |
| **v3.3.5** | UI/UX refinement and reliability: taller fan graphs, global Custom Control Method (Software/Firmware; remove Slider), power-mode availability (battery Eco/Quiet/Balanced; AC all five), artwork section simplification, workflow polish. Codex-led. Only mature, verified EC improvements. |
| **v3.4.0** | Further EC integration: reduce hot WMI telemetry, ACTP charger-current diagnostics, verified platform-power research, broader firmware-family support from community probes. |

## Cursor ownership (post-v3.3.0)

- **Landed for v3.3.5 complement:** Direct EC CTMP/RPM via `EcThermalTelemetrySelection` (WMI fan fallback only for missing channels; GTMP overlay when NVIDIA absent); complete fan-control authority contract; power-mode policy Battery=`Eco/Quiet/Balanced`, AC=all five including Eco; Hardware Diagnostics shows charger `0x05DE` register with non-electrical labeling.
- **Antigravity owns WPF** for remaining fan-graph / localization polish; capability contract in `artifacts/antigravity-fan-authority-contract.md`.
- **Continue research (still v3.3.5 / pre-v3.4.0):** long-path PECI index at `XRAM[0x0757]` (short-path `0x0763` confirmed as client address); host MSR `0x65C` unproven; ACTP wall-meter deferred; USB-C PD USB-C-only live capture (barrel session captured); firmware-family expansion. See `docs/ec-native-igpu-and-power-research.md` §5 and `artifacts/ec-research/`.

**ACTP caveat:** live `0x05DE` matches firmware table values, but naive `raw×19.5V` watt conversion is **not** proven electrical input power until charger sense scaling is verified.
