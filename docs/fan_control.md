# Custom fans

The Fans button opens the fan editor. Eco, Quiet, Balanced, Performance and Turbo each save Auto, Max or Custom independently. Auto selects firmware policy; Max selects Acer's hardware Max mode. Custom supports two backends on verified hardware: **Software** (hybrid absolute RPM via Direct EC Boost with WMI fallback) and **Firmware** (upload a 132-byte fan table and let firmware Auto run autonomously; persisted as `CustomMethod = NativeEc`). New profiles default to Auto. Switching to Auto or Max preserves saved Custom points.

PreySense exposes verified hardware capabilities rather than mandating the factory cooling curve. The factory curve is a dashed reference on absolute-RPM hardware. Users may configure the full verified range, including below-factory and zero-RPM where supported. Stage 11 max-speed protection remains reserved; PreySense does not invent an additional minimum cooling curve.

**Frontend contract:** resolve `FanControlAuthority` (`FanControlAuthority.Resolve` / `FanHardwareCapabilities.ToAuthority`). When `HasCompleteControl` is true, set graph envelope restrictions off and treat factory ladders as references only. When false, retain factory-headroom clamps. Details: `artifacts/antigravity-fan-authority-contract.md`.

## Software Custom

Software percentages are requests, not raw PWM. On verified `PHN16S-71` EC `1.08` with Direct EC Boost and firmware-table support, Software Custom curve mode applies a hybrid absolute baseline (stages 0–10 at 0 RPM with factory thresholds/filters retained, Stage 11 max preserved) once, then maps independent CPU/GPU curve percentages across the full `0..Max` RPM range through Direct EC Boost (`0x0549`/`0x054A`). That enables below-factory and zero-RPM curve targets. The zeroed hybrid baseline is an implementation detail only — user-facing Software defaults and Reset restore the Acer factory EC temperature thresholds and RPM targets for the selected power profile and verified cooling variant (absolute `%` of Max). Legacy saved ladders that still store `BoostPercent = 0` at exact factory temperatures migrate to those absolute factory percents; any custom non-zero boost or non-factory temperatures are preserved. Live research measured Direct EC writes at ~0.03 ms versus WMI ~33 ms (~1,100×). Slider mode and unsupported hardware continue to use factory-headroom boost semantics (0% follows the factory floor via WMI/Direct EC).

Documented continuous minima (~1980 CPU / ~1330 GPU RPM) describe observed stable tracking; they do not restrict selectable targets when zero-RPM is supported. Sub-minimum non-zero requests may undershoot. High RPM near Max may not fully reach under idle thermal/power conditions.

## Firmware Custom

On verified `Predator PHN16S-71` EC `1.08`, Firmware mode compiles one unified absolute cooling curve into stages 0–10 of the live XRAM table at `0x0800`, preserves Stage 11 max-speed protection, restores FANM Auto, and stops the software fan loop. Separate CPU/GPU rising and falling thresholds are retained internally (GPU typically triggers earlier). The compact editor exposes Temperature, absolute Target RPM (CPU editable with linked GPU readout), Temperature Hysteresis (default `3°C`), and Transition Delay (`Off–5s`); Advanced Stage Editor covers per-stage thresholds, RPM, immediate transition, and delay. Temperature filtering follows Acer factory behavior internally (enabled on newly created normal cooling stages; original filter flags retained for unused slots and the immutable max-speed stage) and is not exposed in the UI. Factory restoration runs when leaving Firmware ownership (Auto/Max/Software, mode change, sleep/resume restore paths, or exit).

The profile dropdown only selects a profile to edit and never changes the hardware mode. Reset saves defaults while preserving Auto/Max/Custom selection; Save persists drafts. Both refresh fan commands only for an already active profile. Inactive profiles only update configuration. The editor has no Apply button. Custom waits three seconds for a mode change to settle, then uses the shared one-second temperature producer. The editor displays the last successfully sent request separately from measured RPM. Opening the editor requests shared temperature/RPM telemetry while visible; it does not start a second hardware polling loop.

## Software curve behavior

Software Custom uses up to 10 editable points with **Linear** interpolation only. Firmware Native EC remains Stage 0 lead-in + up to 10 user stages + immutable Stage 11 (intrinsically Stepped). Rising thresholds increase the request immediately on the next temperature sample. Cooling uses hysteresis (normal UI `0–5°C`, default `3°C`; legacy saved values above 5 remain until edited) and decrease delay (normal UI `0–5s`, absolute persist ceiling `30s`, default Off).

On hybrid-capable absolute hardware, Target RPM maps as absolute `%` of Max (`0..Max`) without clamping to the factory floor. On headroom-only hardware, Target RPM remains factory-floor + boost headroom. Unsupported hardware falls back to Boost % `0–100%`.

**Measure Fan RPM** switches fans to hardware `Max`, samples stabilized CPU and GPU RPM independently via existing telemetry, restores the previous fan policy reliably, and saves `Fans.Calibration` with model/BIOS/EC provenance. On `PHN16S-71` EC `1.08`, measured maximums also distinguish Variant 0 (`6800 / 6400` RPM) from Variant 1 (`4850 / 4900` RPM). **CoolBoost** is shown in Fan Settings only on supported hardware.

Missing CPU temperature preserves the previous request and skips an update. A rejected fan write pauses automatic writes until the active profile is saved again or the mode changes. Exiting restores factory tables when PreySense owned the live XRAM table and returns fans to firmware Auto.

## Defaults and Reset

`FanCurveProfile.CreateDefault(mode, factoryTable)` initializes Software `CpuPoints` / `GpuPoints` and Firmware `UnifiedNativePoints` / `NativeStages` from the matching Acer factory EC ladder (profile mode + cooling variant). Reset in the fan editor calls that path while preserving Auto/Max/Custom and Software/Firmware method selection. Editors remain freely editable from `0` RPM to each fan's verified maximum on supported absolute-RPM hardware.

## Factory reference

Software and Firmware editors display a dashed factory reference curve on verified absolute-RPM hardware. It remains visible beside the editable curve so factory targets stay comparable while editing. Immutable bundled factory tables stay separate from any modified live XRAM table and from the internal hybrid zero-RPM baseline.

## Verified capabilities (`PHN16S-71` EC `1.08`)

| Capability | CPU | GPU |
| --- | ---: | ---: |
| Maximum reference RPM | 6800 | 6400 |
| Minimum continuous RPM (observed) | ~1980 | ~1330 |
| Zero-RPM operation | Supported | Supported |
| Below-factory control | Verified | Verified |
| Absolute RPM control | Verified in tested range | Verified in tested range |

See `FanHardwareCapabilities` and `docs/ec-native-igpu-and-power-research.md` for latency, zero-RPM timing, and hybrid measurements. PSYS / ACTP / cross-model EC research remains open.

## Storage

Per-mode settings remain under `Fans.{Quiet|Eco|Balanced|Performance|Turbo}` in `preysense.json` (`SchemaVersion = 4`). `CustomMethod` is Software (`0`) or NativeEc (`1`, user-facing **Firmware**). Native/Firmware fields (`UnifiedNativePoints`, `NativeStages`, …) and Software `CpuPoints` / `GpuPoints` persist as before.
