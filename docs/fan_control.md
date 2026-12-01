# Custom fans

The Fans button opens the fan editor. Eco, Quiet, Balanced, Performance and Turbo each save Auto, Max or Custom independently. Auto selects firmware policy; Max selects Acer's hardware Max mode. Custom evaluates a software temperature curve and sends percentage cooling requests through Acer WMI. New profiles default to Auto. Switching to Auto or Max preserves saved Custom points.

Percentages are requests, not raw PWM, a percentage of measured maximum RPM, or an absolute RPM target. Firmware determines the result. On the verified PHN16S-71 ZBJ-KQ EC 1.08 image, Custom adds a percentage of the remaining RPM headroom above the current factory stage target. A 0% request therefore does not promise stopped fans. This decoded behavior is specific to that image; other models and firmware require verification. Firmware can retain its own thermal policy in Custom.

The profile dropdown only selects a profile to edit and never changes the hardware mode. Reset saves zero boost defaults while preserving Auto/Max/Custom selection; Save persists drafts. Both refresh fan commands only for an already active profile. Inactive profiles only update configuration. The editor has no Apply button. Custom waits three seconds for a mode change to settle, then uses the shared one-second temperature producer. The editor displays the last successfully sent request separately from measured RPM, with no software-stage/status label. These are not EC ownership or enforcement readbacks. Opening the editor requests shared temperature/RPM telemetry while visible; it does not start a second hardware polling loop.

## Software curve behavior

A curve has at most 12 runtime stages. Each stage stores separate CPU/GPU exit temperatures and percentage requests. With Synchronize Fan Requests enabled, either sensor can advance the shared stage, both sensors must clear the previous stage's exit temperatures to retreat, and both fans receive the higher request. With synchronization disabled, each fan follows its own temperature stages; an unavailable GPU sensor falls back to CPU temperature. Rising thresholds increase the request immediately on the next temperature sample. Cooling lowers a stage only after the relevant temperature is at least 3°C below the threshold that entered it. Synchronized cooling requires both sensors to clear their thresholds by 3°C. There is no time-based fan delay. These software transitions do not reproduce factory fall thresholds or firmware filtering.

127 is the disabled-transition sentinel. A stage with both exit temperatures set to 127 is terminal: its request still applies, but no hotter software stage is reached. JSON stores reachable stages including the terminal plateau; loading expands them to twelve slots with disabled tail transitions. No EC stage array is uploaded.

The graph and editor display **Target RPM** on hardware with a verified factory reference (currently `Predator PHN16S-71` `ZBJ-KQ` EC `1.08` only; unknown EC versions or unrelated laptops fall back to **Boost %** `0–100%`). New and reset Custom curves use piecewise linear interpolation (`InterpolationMode = 1`) between user-defined points while keeping the factory reference stepped, and migrated custom curves from earlier schemas preserve discrete stepped evaluation (`InterpolationMode = 0`). At runtime, the continuous evaluator preserves stage-0 lead-in below the first point, sends `0%` boost across zero-boost segments (so a reset curve always requests `0%`), applies 3°C cooling hysteresis (`effectiveTemp`) while using `actualTemp` for the current stepped factory baseline, clamps interpolated RPM to at least the stepped factory reference at every temperature, and converts Target RPM to EC boost percentage via `100 × (RequestedRPM - FactoryRPM) / (MaximumRPM - FactoryRPM)` (clamped `0–100%`, `0%` when no headroom remains). On hardware without a verified reference, piecewise linear interpolation evaluates boost percentages directly.

**Measure Fan RPM** switches fans to hardware `Max`, samples stabilized CPU and GPU RPM independently via existing telemetry, restores the previous fan policy reliably, and saves `Fans.Calibration` with model/BIOS/EC provenance. On `PHN16S-71` EC `1.08`, measured maximums also distinguish Variant 0 (`6800 / 6400` RPM) from Variant 1 (`4850 / 4900` RPM). **CoolBoost** (`APGeAction` function `7`, verified via `GetFunction(0x0007)` returning kind `1`) is shown in Fan Settings only on supported hardware.

Missing CPU temperature preserves the previous request and skips an update. Mode-change events and saving the active profile reload the policy; evaluation does not query the firmware operating mode each second. A rejected fan write pauses automatic writes until the active profile is saved again or the mode changes. Exiting returns software-controlled fans to firmware Auto. There is no separate emergency software override.

Unchanged requests are suppressed indefinitely. Fan behavior is sent on entry to a different cached mode, and only changed fan requests are written. There is no periodic keepalive or automatic ownership recovery. A successful WMI response is not proof the firmware retained the request. Another controller or firmware transition can change behavior without changing the app's cached last request.

## Factory reference

Factory reference data stays internal for estimates; it is not displayed in the editor. Firmware Auto runs the real coupled policy.

## Telemetry and latency

Custom requests temperatures while running, independently of window visibility. RPM is requested only by visible consumers or explicit measurement. Sleeping/unknown-power-state NVIDIA adapters are skipped before GPU-client construction. The one-second producer prevents overlapping polls and runs hardware work away from the UI thread.

Version 1.4.0 resent identical Custom requests after its five-second suppression window, re-entering Custom and writing both fans. Current suppression reduces calls. It does not establish an audio-latency fix: WMI can invoke firmware SMI handlers even from a background worker. A comparable Auto/Custom workload and interrupt/scheduling trace are needed to diagnose an affected machine.

## Storage

Per-mode settings remain under `Fans.{Quiet|Eco|Balanced|Performance|Turbo}` in `preysense.json` (`SchemaVersion = 4`). `ControlMode` is Auto (`0`), Max (`1`), or Custom (`2`); `ManualCpuBoostPercent` / `ManualGpuBoostPercent` and per-stage `CpuTempC`, `GpuTempC`, `CpuBoostPercent`, `GpuBoostPercent` store boost percentages directly. `Fans.UseSlider` is the single authoritative slider/curve toggle; `Fans.CoolBoostEnabled` and `Fans.Calibration` (measured max RPMs with model/BIOS/EC provenance) are optional. Legacy SchemaVersion 1, 2, and 3 `DutyPercent` / `CpuDutyPercent` / `GpuDutyPercent` fields migrate one-for-one to `BoostPercent` on load.

Fan synchronization persistence, tuning saves and metrics settings run on serialized background workers or awaited worker tasks; UI values are captured before scheduling. Shutdown drains pending fan edits.
