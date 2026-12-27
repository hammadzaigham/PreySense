# Custom fans

Open **Fans** to configure cooling. Eco, Quiet, Balanced, Performance, and Turbo each save their own **Auto**, **Max**, or **Custom** setting. **Auto** lets your laptop manage the fans normally, and **Max** turns on Acer's full-speed mode. On supported laptops, **Custom** offers two modes: **Software** (follows your curve in real time, either full-range or above the factory curve depending on the laptop) and **Firmware** (saves your curve straight into the laptop's built-in fan table; saved as `CustomMethod = NativeEc`). New profiles start on **Auto**. Switching to **Auto** or **Max** keeps your saved **Custom** points.

On full-range Software curves, you can set points down to 0 RPM while the factory curve shows as a dashed reference. On above-factory Software curves, the factory curve acts as the minimum speed. Your laptop always keeps its final high-temperature safety stage.

Laptops without a verified RPM curve can use separate CPU and GPU boost sliders when available. Saving or switching to that profile applies those fixed values once, using direct EC writes when supported or Acer WMI fan-speed commands on unknown models. **Custom curves never fall back to WMI fan-speed commands.** WMI is only used to switch between Auto, Max, or Custom mode.

**Frontend contract:** resolve `FanControlAuthority` (`FanControlAuthority.Resolve` / `FanHardwareCapabilities.ToAuthority`). When `HasCompleteControl` is true, set graph envelope restrictions off and treat factory ladders as references only. When false, retain factory-headroom clamps. Details: `artifacts/antigravity-fan-authority-contract.md`.

## Software Custom

Software graphs display RPM. The controller converts those targets to the requests supported by the EC. On verified `PHN16S-71` EC `1.08` with Direct EC Boost and firmware-table support, Software Custom curve mode applies a hybrid absolute baseline (stages 0–10 at 0 RPM with factory thresholds/filters retained, Stage 11 max preserved) once, then maps independent CPU/GPU curve percentages across the full `0..Max` RPM range through Direct EC Boost (`0x0549`/`0x054A`). That enables below-factory and zero-RPM curve targets. The zeroed hybrid baseline is an implementation detail only — user-facing Software defaults and Reset restore the Acer factory EC temperature thresholds and RPM targets for the selected power profile and verified cooling variant (absolute `%` of Max). Legacy saved ladders that still store `BoostPercent = 0` at exact factory temperatures migrate to those absolute factory percents; any custom non-zero boost or non-factory temperatures are preserved. The [PH16-72, PHN16-72 and PT314-51s firmware references](equivalence-evidence.md#factory-boost-and-fan-speed-units) support above-factory Software curves. The graph connects RPM targets with straight segments and clips them to the rising factory steps. Zero boost follows Auto. On the Compal models the graph estimates boosted RPM from firmware duty maps. Live telemetry shows measured RPM. The EC selects boost in 10% steps. Changing a target only changes the selected fan. Both fans share thermal progression, hysteresis and the delay before cooling decreases.

Documented continuous minima (~1980 CPU / ~1330 GPU RPM) describe observed stable tracking; they do not restrict selectable `0..Max` targets. Sub-minimum non-zero requests may undershoot. High RPM near Max may not fully reach under idle thermal/power conditions.

## Firmware Custom

On verified `PHN16S-71` EC `1.08`, **Firmware** mode writes one shared cooling curve into stages 0–10 of the live fan table at `0x0800`, keeps Stage 11 max-speed protection intact, switches the laptop back to Auto, and stops the software loop. Separate CPU and GPU rise/fall temperatures are kept internally (the GPU usually steps up earlier). The main editor lets you change Temperature, target RPM (CPU editable with linked GPU readout), Temperature Hysteresis (default `3°C`), and Transition Delay (`Off–5s`). The **Advanced Stage Editor** shows every stage's thresholds, RPM, immediate step-up, and delay. Temperature filtering follows Acer's defaults internally and isn't shown in the UI. When you leave Firmware mode (Auto, Max, Software, mode change, sleep/resume restore, or exit), PreySense restores the original factory table.

Changing the profile dropdown only changes which profile you're editing — it never changes your laptop's active mode. **Reset** restores defaults while keeping your Auto/Max/Custom choice; **Save** stores your changes. Both update the hardware only if that profile is currently active. There is no Apply button. After a mode change, Custom waits three seconds to settle and then reads temperatures every second from the shared sensor loop. The editor shows your last sent request separately from the measured RPM, and closing it stops its extra display requests.

## Software curve behavior

Software Custom accepts distinct temperature points with **Linear** interpolation only. Firmware Native EC remains Stage 0 lead-in + up to 10 user stages + immutable Stage 11 (intrinsically Stepped). Rising thresholds increase the request immediately on the next temperature sample. Cooling uses hysteresis (normal UI `0–5°C`, default `3°C`; legacy saved values above 5 remain until edited) and decrease delay (normal UI `0–5s`, absolute persist ceiling `30s`, default Off).

On hybrid-capable absolute hardware, Target RPM maps as absolute `%` of Max (`0..Max`) without clamping to the factory floor. On headroom-only hardware, Target RPM remains factory-floor + boost headroom.

**CoolBoost** is shown in Fan Settings only on supported hardware.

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
