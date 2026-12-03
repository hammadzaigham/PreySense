# Software CPU thermal demand

Software Custom fan control smooths the shared Intel package temperature before
evaluating the user's curve. Displayed package temperature, Auto, and Firmware
modes are unchanged. Per-core `0x19C` sampling remains diagnostics-only.

## Algorithm (production)

`SoftwareCpuTempFilter` applies a power-aware asymmetric EMA:

| Condition | Rise τ | Notes |
| --- | --- | --- |
| Package power ≤ 18 W | 5.5 s | Quiet |
| Package power ≥ 35 W | 1.75 s | Loaded |
| 18–35 W | linear lerp | Between quiet and loaded |
| Falling edge | 4.5 s | Longer hold for stable demand |
| No RAPL sample | 5.5 s quiet / 3.0 s if ≥ 85 °C | No unconditional 85 °C snap |
| Near TCC accelerate band | 0.75 s | Verified limit − 12 °C (capped by immediate ceiling) |
| Immediate raw / active thermal | raw package °C | Default ≥ 95 °C, or verified limit − 5 °C if lower; live thermal/PROCHOT/critical status |

The 18 W and 35 W breakpoints are **local PHN16S-71 research constants** from
live package-power distributions during idle / browse-sim / ST / MT /
gaming-proxy / cooldown captures under `.artifacts/dev/thermal-demand/`. They
are not claimed optima for every supported Acer processor and are not PL1/PL2
configuration values.

Smoothing never imposes RPM floors, mandatory cooling presets, or overrides of
user-selected curve targets. Hardware-enforced EC/CPU thermal protection is
unchanged. Active thermal status and TCC-aware thresholds only accelerate or
bypass smoothing so the curve receives package temperature promptly.

## Sleeping dGPU

Confirmed non-D0 NVIDIA display power (`DeviceHelper.GetDisplayDevicePowerState`)
excludes GPU temperature from Software demand (CPU-only shared position). A null
power state is never treated as asleep; missing GPU temperature while D0/unknown
keeps CPU→GPU fallback.

## Missing CPU temperature

Software keeps the last valid package reading for a 3 s grace window (aligned
with telemetry thermal staleness). After grace, Software relinquishes ownership
and restores factory Auto. Normal Software control resumes only when valid
package temperature returns and ownership can be re-established.

## Replay scoring (research harness)

`SoftwareCpuThermalDemandResearchTests` scores candidates on recorded traces:

\[
\mathrm{score} = 2 \sum_{\text{light}} \max(0, \Delta\mathrm{ctrl}) + \sum_{\text{heavy},\ P \ge 35\,\mathrm{W}} \max(0, T_{\mathrm{raw}} - T_{\mathrm{ctrl}})
\]

- Light workloads (`idle`, `browse-sim`, `cooldown`): penalize upward controller
  movement during small raw rises (spike chase).
- Heavy workloads (`single-thread`, `multi-thread`, `gaming-proxy`) at
  ≥ 35 W: penalize lag behind raw package temperature.
- Lower score wins. Production asymmetric filter beat legacy `EMA3 + raw≥85`
  snap on the PHN16S-71 capture set.

## Physical validation (PHN16S-71)

Live multi-workload capture on Predator PHN16S-71 (BIOS V1.28),
`.artifacts/dev/thermal-demand/software-cpu-demand-20261203-231943.csv`
(229 samples; package 48–97 °C; RAPL ≈ 8–158 W):

| Candidate | Score |
| --- | ---: |
| legacy `EMA3 + raw≥85` (v3.3.4.3 Software smoothing) | 269 |
| adaptive power (symmetric research) | 225 |
| asymmetric adaptive (research) | 198 |
| **production** (power-aware asymmetric + TCC/active bypass) | **170** |

Winner: production. Lower is better under the replay formula above. This compares
smoothing candidates on the same live package/power/RPM trace; it does not change
user curve targets. Sleeping-dGPU exclusion and the 3 s CPU-temp grace → Auto
restore are covered by automated regression tests; hardware-enforced EC/CPU
thermal protection remains outside Software smoothing.

## References

See `docs/engineering-references.md` (Software CPU thermal-demand smoothing).
