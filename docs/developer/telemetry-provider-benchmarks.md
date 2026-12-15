# Telemetry provider benchmarks

## Scope

Targeted partial run on the PHN16S-71, Core Ultra 9 275HX (24 logical processors), using the production providers at `8ff958f` from a temporary Release harness. The harness ran unelevated and did not open the kernel driver, initialize NVIDIA clients, start an ETW session, or launch PreySense. An elevated session coordinated with Cursor remains necessary for the hardware part of the requested benchmark.

## Measured Windows providers

Wall times are milliseconds. Cold is the first invocation in a new process and includes first-use/JIT costs. Warm results exclude three warmup calls. Allocations are managed bytes on the calling thread. Cycles are calling-thread `QueryThreadCycleTime` deltas and include harness overhead. They are not CPU milliseconds or a measure of system-wide work.

| Production provider | Calls with data / samples | Cold | Median | Mean | P95 | P99 | Max | Bytes/call | Thread cycles/call |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Aggregate CPU utilization | 101/101 | 4.455 | 0.1422 | 0.1715 | 0.3835 | 0.4789 | 1.2201 | 0 | 195,711 |
| Battery power | 501/501 | 10.217 | 0.0929 | 0.1215 | 0.2790 | 0.5776 | 0.7188 | 120 | 156,399 |
| Primary display adapter | 501/501 | 3.201 | 0.2169 | 4.7902 | 0.3354 | 0.4855 | 1,020.7689 | 440 | 614,012 |

- **CPU:** `CpuUsageMonitor.GetSnapshot(aggregateOnly: true)` issues one `GetSystemTimes` call. The 250 ms spacing mixes fresh calculations and cached results because the provider uses a 500 ms delta minimum. The first call established a baseline and returned no utilization. [Source](../../PreySense.Core/Services/CpuUsageMonitor.cs)
- **Battery:** `BatteryPowerReader.Read` at 20 ms spacing. The steady path calls `GetSystemPowerStatus` and queries cached battery handles for status. The first read can enumerate devices, open handles and query identity. Native calls were inferred from source, and were not traced per invocation. [Source](../../PreySense.Core/Battery/BatteryPowerTelemetry.cs)
- **Display:** `DisplayManager.GetPrimaryDisplayGpuName` at 20 ms spacing, with one `EnumDisplayDevices` call per adapter visited through the primary result. One approximately 1.02 s observation is retained in mean and maximum. Its cause and reproducibility are unknown. It does not establish a recurring telemetry cost. [Source](../../PreySense.Core/Display/DisplayManager.cs)

The largest median in this subset was the on-demand display enumeration, followed by aggregate CPU utilization and battery. The earlier CPU affinity-only pass was 0.3629 ms median and 2.0692 ms P95, with 24 pin/restore scopes and zero MSR reads. The older WMI and EC figures come from different runs and cannot be added to these samples to estimate a complete cycle. [Prior provider evaluation](telemetry-source-evaluation.md) · [Measurement history](performance-history.md)

## Outstanding measurements

| Requested measurements | Remaining evidence |
| --- | --- |
| CPU package temperature MSR, package power, VID, throttle reasons, PL1/PL2, and both complete clock passes | Coordinated elevated read-only session. Active-only uses 48 MSR reads across 24 scopes. Active plus effective uses 72 reads across 24 scopes. Time the shipping calls with valid second-sample deltas and report initialization separately. |
| NVAPI P-state and active clients, temperature, utilization, clocks, voltage, power, VRAM, PerfCap, enforced limit, NVML initialization and shutdown | An already-awake GPU and a coordinated session. Compare paired NVAPI memory-domain and NVML memory clock readings at idle and load. Separate vendor calls from passive sleep-state observation. |
| Optimized EC thermal snapshot | Coordinated access to the shipping driver and EC. Earlier direct EC RPM timing does not measure this snapshot. |
| ETW processing and flushing | A repeatable workload with known present rates plus authorization to start the ETW session. |
| Complete telemetry cycles | No Dashboard-only, Software fan-only, FPS-only, CPU-clock-heavy, GPU-heavy, or all-metrics cycle was timed. These require the actual production collectors in the applicable hardware and application states. |

These measurements do not establish the dominant cost of the complete telemetry cycle. No provider changes were made.

### Display adapter cache investigation

The adapter name is demand-driven, but every requested snapshot enumerates the primary adapter. The application already has a lifetime-managed `SystemEvents.DisplaySettingsChanged` subscription and explicit MUX and resume paths. A cache could reuse those invalidation points. Windows describes the managed event in terms of display-setting changes, so dock/undock and adapter topology coverage need verification. Windows also exposes `WM_DEVICECHANGE` for hardware configuration changes. Any cache should discard a result fetched across an invalidation and retry unavailable results. [Display settings event](https://learn.microsoft.com/en-us/dotnet/api/microsoft.win32.systemevents.displaysettingschanged?view=windowsdesktop-10.0) · [Device-change notifications](https://learn.microsoft.com/en-us/windows/win32/devio/wm-devicechange)

The observed outlier does not identify a recurring cost or justify serving stale adapter identity. Caching was deferred pending reproduction and notification verification across MUX, resume, and external display transitions.
