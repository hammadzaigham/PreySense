# Upcoming

## Published

- **v3.3.0** is published on GitHub.

## Next releases

| Version | Focus |
| --- | --- |
| **v3.3.5** | UI/UX refinement and reliability: taller fan graphs, global Custom Control Method (Software/Firmware; remove Slider), power-mode availability (battery Eco/Quiet/Balanced; AC all five), artwork section simplification, workflow polish. Codex-led. Only mature, verified EC improvements. |
| **v3.4.0** | Further EC integration: reduce hot WMI telemetry, ACTP charger-current diagnostics, verified platform-power research, broader firmware-family support from community probes. |

## Cursor ownership (post-v3.3.0)

- **Landed for v3.3.5 complement:** Direct EC CTMP/RPM coherent snapshots with WMI fallback; power-mode policy Battery=`Eco/Quiet/Balanced`, AC=all five including Eco; Hardware Diagnostics shows charger `0x05DE` register with non-electrical labeling.
- **Codex coordination still required:** fan Custom Control Method global redesign (remove Slider; Software/Firmware global); UI tiles/tooltips for new mode availability; artwork simplification; taller fan graphs.
- **Continue research (v3.4.0 / Cursor hardware):** PSYS PCS-index decode + host enforcement proof; ACTP wall-meter procedure (`artifacts/ec-research/2026-12-01-actp-wall-meter-procedure.md`); USB-C PD architecture (`0x0B16` / `0x0A0C` / `B1:DC*`); firmware-family expansion. See `docs/ec-native-igpu-and-power-research.md` §5.

**ACTP caveat:** live `0x05DE` matches firmware table values, but naive `raw×19.5V` watt conversion is **not** proven electrical input power until charger sense scaling is verified.
