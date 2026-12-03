# Software CPU thermal demand

Software Custom fan control smooths the shared Intel package temperature before
evaluating the user's curve. Displayed package temperature, Auto, and Firmware
modes are unchanged. Per-core `0x19C` sampling remains diagnostics-only.

## Two-zone algorithm (production)

`SoftwareCpuTempFilter` uses a **two-zone** design (no intermediate acceleration band):

| Zone | Condition | Behavior |
| --- | --- | --- |
| Normal | Below immediate threshold, no internal thermal/critical status | Power-aware asymmetric EMA |
| Immediate | Raw ≥ `min(95°C, effectiveLimit − 5°C)`, or MSR `0x1B1` bit 0 / bit 4 | Track upward raw immediately; fall with 4.5 s EMA (no snap-down) |

### Normal-zone EMA

| Condition | Rise τ | Notes |
| --- | --- | --- |
| Package power ≤ 18 W | 5.5 s | Quiet |
| Package power ≥ 35 W | 1.75 s | Loaded |
| 18–35 W | linear lerp | Between quiet and loaded |
| Falling edge | 4.5 s | Longer hold for stable demand |
| Missing/invalid RAPL | **3.0 s** | Always conservative when power is unavailable |

The 18 W and 35 W RAPL breakpoints are **universal application defaults** for the
shared Software algorithm, **calibrated on PHN16S-71** live captures under
`.artifacts/dev/thermal-demand/`. They are not physically validated optima for
every Intel processor and are not PL1/PL2 configuration values. There are no
per-SKU thermal-limit tables and no PL1 normalization.

### Effective thermal limit (≠ TjMax)

`EffectiveThermalLimitC` is the read-only TCC **activation** temperature
(`TjMax − TCC_OFFSET`) from MSR `0x1A2` via `CpuProchotReadback`. Field widths
follow model-specific masks from Linux `intel_tcc.c` / Intel SDM (TCC offset and
package digital-readout masks are **not** assumed to be universal bits 29:24 /
22:16). PROCHOT tuning writes are not offered; BIOS-locked registers remain
readable. On PHN16S-71 with TjMax 105°C and TCC activation 97°C, the immediate
threshold is `min(95, 97 − 5) = 92°C`.

When the model mask reports no TCC offset field, activation equals TjMax and the
immediate ceiling remains `min(95, TjMax − 5)`. The temperature-target MSR is
refreshed each FanController telemetry cycle and invalidated on tuning apply,
OEM power-mode changes, AC/DC transitions, and resume.

### Smoothing-bypass status mask

Only live **internal** package thermal status (bit 0) and **critical** (bit 4)
bypass rising smoothing. External PROCHOT (bit 2), power-limit bits, and sticky
historical flags remain in diagnostic throttle reporting only.

Smoothing never imposes RPM floors, mandatory cooling presets, or overrides of
user-selected curve targets. Hardware-enforced EC/CPU thermal protection is
unchanged.

## Sleeping / idle dGPU

| State | Demand |
| --- | --- |
| Confirmed non-D0 | CPU-only shared position |
| Idle D0 sensor suppression (`NvidiaGpuControl`, no user client) | CPU-only (not a sensor failure) |
| Missing GPU °C while D0/unknown | Conservative CPU→GPU fallback |
| Active GPU missing temperature | 5 s grace (recheck passive power), then Auto if unresolved |

## Missing CPU temperature

Software keeps the last valid package reading for a 3 s grace window without
**reducing** cooling demand; healthy GPU telemetry may still raise demand. After
grace, Software restores factory Auto only when table/Auto handoff is confirmed.
Reclaim requires **three consecutive** fresh valid control samples; EMA and
follower state reset from fresh telemetry.

## Trace replay scoring (not closed-loop)

`SoftwareCpuThermalDemandResearchTests` scores filter candidates on recorded
package/power traces:

\[
\mathrm{score} = 2 \sum_{\text{light}} \max(0, \Delta\mathrm{ctrl}) + \sum_{\text{heavy},\ P \ge 35\,\mathrm{W}} \max(0, T_{\mathrm{raw}} - T_{\mathrm{ctrl}})
\]

Lower score wins. Example PHN16S-71 capture
`software-cpu-demand-20261203-231943.csv`: legacy EMA3+85 **269** vs production
**170**. That result measures **smoothing trace replay only** — it is not
closed-loop tachometer validation.

## Closed-loop physical validation

Closed-loop A/B compares Software ownership under identical curves / power limits
/ cooling-pad settings and comparable start temperatures, recording tachometer
RPM churn, fan ramp events, steady-state package temperature, package power,
sustained performance, and thermal-throttling duration. Synthetic loads are used;
per-core research and unsafe temperature forcing are out of scope.

See `.artifacts/dev/thermal-demand/physical-closed-loop-*.md` for session
results. Keep closed-loop reports distinct from the 170 vs 269 replay scores.

## References

See `docs/engineering-references.md` (Software CPU thermal-demand smoothing).
