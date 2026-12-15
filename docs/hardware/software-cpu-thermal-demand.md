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
22:16). Raptor Lake uses the Tiger Lake `0x3F` offset group; Meteor/Arrow/Lunar/
Panther Lake use the `0x7F` / `0xFF` masks. The global Tuning control applies a
verified offset only on known programmable, unlocked CPUs. BIOS lock and MSR
`0xCE` programmability affect writes. A locked firmware offset is still subtracted in telemetry.
Activation outside 50–125 °C is rejected. Readback below 70 °C also requires a
known offset width before it can affect fan demand.

On PHN16S-71 with TjMax 105°C and TCC activation 97°C, the immediate threshold
is `min(95, 97 − 5) = 92°C`.

When the model mask reports no TCC offset field, activation equals TjMax and the
immediate ceiling remains `min(95, TjMax − 5)`. Demand-driven package telemetry
refreshes the offset at most every two seconds to pick up external changes.
Verified application writes update the shared cache immediately. Mode changes and
resume refresh the cached target. [Thermal-limit tuning](driver_tuning.md#global-cpu-thermal-limit)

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
| Active GPU missing temperature | 5 s grace (recheck passive power D1–D3 only), then Auto if unresolved |

Passive `CM_POWER_DATA` value `0` (PowerDeviceUnspecified) is treated as unknown,
never as confirmed sleep. Only states `2..4` (D1–D3) map to asleep.

## Missing CPU temperature

Software keeps the last valid package reading for a 3 s grace window without
**reducing** cooling demand (EMA fall frozen; demand floor on standard and ZGRJ
paths); healthy GPU telemetry may still raise demand. After grace, Software
restores factory Auto only when table/Auto handoff is confirmed; failed handoffs
retry on a 4 s backoff while remaining `WriteFailed`. Reclaim requires **three
consecutive** fresh samples with valid CPU **and** non-`ActiveSensorFailed` GPU
policy (checked before grace conversion) so a persistent GPU fault cannot flap
Auto ↔ Software. EMA and follower state reset from fresh telemetry.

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

Closed-loop evidence is recorded under `.artifacts/dev/thermal-demand/` and must
stay distinct from the 170 vs 269 replay scores.

**Covered on PHN16S-71 (2026-12-03 session):** synthetic multi-thread load under
firmware Auto with tach correlation; production vs v3.3.4.3-style demand on the
same live samples — heavy-load temp lag **30 vs 68**, controller churn matched,
CPU tach churn 0, steady package ~62 °C / ~39 W, internal thermal/critical 0 ms.
Quiet-desktop tach observation during that capture showed no mild Auto tach
churn under the production demand path.

**Software-owned A/B:** use `SoftwareOwnedAbHardwareTests` (opt-in
`PREYSENSE_RUN_HARDWARE_TESTS=1`) for Custom ownership with production EC writes
versus in-process legacy EMA3+85 on the same live samples. Published v3.3.4.3
portable identity (SHA-256
`0d791e50b5f5c64aea995279da71e59d015592d3fc9f8e3e81c26aee434f20d7`) remains the
dual-binary baseline when a separate UI session is warranted. Auto-correlated
heavy-load lag (30 vs 68) is not a substitute for Software ownership.

The PHN16S-71 ownership run completed with one passing hardware test. Production
quiet demand churn was 1 versus 2 and heavy-load demand lag was 164 versus 246.
The production path issued one EC target write with zero failures. The metric
comparison used an in-process legacy filter and the same live temperature samples.

## References

See `docs/engineering-references.md` (Software CPU thermal-demand smoothing).
