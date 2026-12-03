# Elevated Hardware Telemetry Provider Benchmarks — PHN16S-71

Companion report to `docs/telemetry-provider-benchmarks.md` (`807bb37`, unelevated Windows providers). All measurements below were collected on an elevated Administrator session with exclusive hardware access (stable `PreySense.exe` stopped) using the current production implementations in Release build (`net10.0-windows`).

## Test System & Methodology

- **Machine**: Acer Predator `PHN16S-71` (Intel Core Ultra 9 275HX, 24 logical processors, ITE `IT5570` `ZBJ-KQ EC 1.08`, NVIDIA RTX 5070 Ti Laptop GPU, `MCHBAR = 0xFEDC0000`).
- **GPU power discipline**: Verified `DeviceHelper.GetDisplayDevicePowerState("VEN_10DE") == 1` (`D0` already awake) before running any NVAPI/NVML queries. Read-only queries only.
- **Metrics recorded**:
  - **Cold**: First uncached invocation wall-clock latency (ms).
  - **Median / Mean / P95 / P99 / Max**: Steady-state wall-clock latency (ms) after warmup via `Stopwatch.GetTimestamp()`.
  - **Bytes/call**: Managed heap allocations per call via `GC.GetAllocatedBytesForCurrentThread()`.
  - **Cycles/call**: Thread CPU cycles per call via `QueryThreadCycleTime`.
  - **CPU ms/call**: Kernel + user thread CPU time per call via `GetThreadTimes` (note: Windows `GetThreadTimes` has ~15.6 ms timer quantum granularity, so sub-millisecond calls show `0.0000` when total sample CPU time falls below one quantum; `Cycles/call` provides exact sub-microsecond CPU cost).

---

## 1. Individual CPU MSR / MMIO Providers, Complete Clock Passes & Optimized EC Thermal Snapshot

- **Cold `new CpuTelemetryReader(backend)` initialization**: **`0.0290 ms`** (`29 µs`).

| Provider | Valid | Cold (ms) | Median (ms) | Mean (ms) | P95 (ms) | P99 (ms) | Max (ms) | Bytes/call | Cycles/call | CPU ms/call | Driver Calls |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| CPU Package Temp (`MSR 0x1B1`) | 200/200 | 0.2104 | 0.0008 | 0.0009 | 0.0010 | 0.0011 | 0.0031 | 0 | 4,159 | 0.0000 | 1 `RDMSR` (cached TjMax) |
| CPU Package Power (`MSR 0x611`, 5 ms spacing) | 50/200\* | 0.3251 | 0.0099 | 0.0121 | 0.0267 | 0.0537 | 0.1185 | 0 | 59,866 | 0.0000 | 1 `RDMSR` (cached unit) |
| CPU Core Voltage VID (`MSR 0x198`) | 200/200 | 0.7142 | 0.0010 | 0.0010 | 0.0012 | 0.0017 | 0.0024 | 0 | 3,118 | 0.0000 | 1 `RDMSR` |
| CPU Throttle Reasons (`MSR 0x1B1`) | 200/200 | 0.1742 | 0.0008 | 0.0008 | 0.0009 | 0.0012 | 0.0018 | 0 | 2,533 | 0.0000 | 1 `RDMSR` |
| CPU MSR Power Limits (`MSR 0x610`) | 200/200 | 0.2617 | 0.0019 | 0.0019 | 0.0021 | 0.0022 | 0.0091 | 0 | 6,052 | 0.0000 | 2 `RDMSR` (`0x610` + `0x606`) |
| CPU MMIO Power Limits (`MCHBAR+0x59A0`) | 200/200 | 0.3980 | 0.0019 | 0.0019 | 0.0020 | 0.0031 | 0.0089 | 0 | 5,986 | 0.0000 | 2 `PHYS_READ32` + 1 `RDMSR` |
| **CPU Active Clocks (24 cores, 48 reads)** | 37/50\* | 1.8480 | 2.4132 | 3.5616 | 8.7195 | 13.7193 | 13.7193 | 0 | 1,812,332 | 0.3125 | 48 `RDMSR` / 24 affinity scopes |
| **CPU Active + Effective Clocks (24 cores, 72 reads)** | 29/50\* | 4.0005 | 2.4830 | 3.2962 | 6.9590 | 11.1124 | 11.1124 | 0 | 2,126,628 | 1.2500 | 72 `RDMSR` / 24 affinity scopes |
| **Optimized EC Thermal Snapshot (ERAM)** | 200/200 | 5.1296 | 0.1367 | 0.1396 | 0.1576 | 0.2066 | 0.2216 | 0 | 425,286 | 0.0781 | Cold: 20 `PHYS_READ`; Warm: 12 `PHYS_READ` (cached ERM4) |

\* Notes:
- `ReadPackagePowerWatts()` intentionally enforces a minimum RAPL delta window (`~20 ms`), so 5 ms-spaced back-to-back calls return a fresh value every ~4th call (`50/200`); steady-state driver latency is `~9.9 µs` median.
- `SampleTopologyClocks` runs 24 affinity switches across 24 logical processors (`48` or `72` `RDMSR` IOCTLs) with **0 bytes** managed allocation. Wall-clock median is `~2.41–2.48 ms` (dominated by Windows scheduler affinity migrations), while actual thread CPU time is only `~0.31–1.25 ms` (`1.81–2.13M` cycles). Partial valid counts at 40 ms spacing reflect `CpuTelemetryReader`'s minimum elapsed delta guard when idle cores are parked in C-states; at normal 1 Hz production cadence, valid rate is `100%` (confirmed in Section 4: `30/30`).
- **Optimized EC Thermal Snapshot**: Cold call (`5.13 ms`) includes one-time `ERM4` `"Predator"` signature discovery & caching; warm steady-state is **`0.1367 ms` (`137 µs`) median / `0.1576 ms` P95** with **0 bytes** managed allocation.

---

## 2. Passive GPU Power State & Individual NVIDIA NVAPI / NVML Queries

Passive check prior to testing: `DeviceHelper.GetDisplayDevicePowerState("VEN_10DE") == 1` (`D0`, already awake).

| Provider | Valid | Cold (ms) | Median (ms) | Mean (ms) | P95 (ms) | P99 (ms) | Max (ms) | Bytes/call | Cycles/call | CPU ms/call | Native Calls |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Passive dGPU Power State (`VEN_10DE`) | 200/200 | 0.0303 | 0.0001 | 0.0001 | 0.0001 | 0.0009 | 0.0016 | 0 | 309 | 0.0000 | `SetupDi` / `CM_Get_DevNode_Property` (cached devnode) |
| NVAPI P-State (`PerformanceStatesInfo`) | 100/100 | 12.6658 | 0.3443 | 0.4365 | 0.5671 | 5.9296 | 5.9296 | 69,546 | 1,255,437 | 0.4688 | 1 NVAPI call (managed wrapper structs) |
| NVAPI Active Clients (`GetActiveApplications`) | 100/100 | 5.5798 | 0.5570 | 0.5707 | 0.6504 | 0.9538 | 0.9538 | 11,880 | 1,733,683 | 0.4688 | 1 NVAPI call + `Process[]` |
| NVAPI Temperature (`GetThermalSettings`) | 100/100 | 1.1380 | 0.0217 | 0.0252 | 0.0255 | 0.1857 | 0.1857 | 3,016 | 76,821 | 0.0000 | 1 NVAPI call |
| NVAPI Utilization (`GetUsages`) | 100/100 | 2.4612 | 0.6608 | 0.8131 | 1.2943 | 13.1809 | 13.1809 | 2,640 | 2,463,182 | 0.7812 | 1 NVAPI call |
| NVAPI Clocks (`GetAllClockFrequencies V2`) | 100/100 | 2.8811 | 0.4720 | 0.5771 | 1.2297 | 2.0677 | 2.0677 | 3,392 | 1,707,356 | 0.3125 | 1 NVAPI call |
| NVAPI Voltage (`GetCurrentVoltage`) | 100/100 | 2.3511 | 0.3687 | 0.5084 | 0.8892 | 6.8181 | 6.8181 | 7,416 | 1,339,155 | 0.6250 | 1 NVAPI call |
| NVAPI Hotspot + Memory Temp (`NvapiThermal`) | 100/100 | 3.4870 | 0.5169 | 0.5857 | 1.1379 | 2.5978 | 2.5978 | 0 | 1,740,134 | 0.6250 | 1–2 private NVAPI P/Invoke calls |
| **NVML Init + First Query** (isolated, 10 cycles) | 10/10 | 29.0714 | 14.2618 | 14.0611 | 14.5661 | 14.5661 | 14.5661 | 104 | ~10.4M | 0.0000 | `nvmlInit_v2` + `GetHandle` + `GetPower` |
| **NVML Shutdown** (isolated, 10 cycles) | 10/10 | 1.8021 | 1.2341 | 1.2348 | 1.5200 | 1.5200 | 1.5200 | 0 | — | 0.0000 | `nvmlShutdown` |
| NVML Power (`GetGpuPower`) | 100/100 | 0.1378 | 0.0001 | 0.0001 | 0.0001 | 0.0002 | 0.0002 | 0 | 406 | 0.0000 | 1 NVML P/Invoke (driver shared telemetry) |
| NVML VRAM (`GetMemoryInfo`) | 100/100 | 0.5018 | 0.0006 | 0.0006 | 0.0008 | 0.0011 | 0.0011 | 0 | 1,997 | 0.0000 | 1 NVML P/Invoke |
| NVML Memory Clock (`GetGpuMemoryClock`) | 100/100 | 0.9519 | 0.0001 | 0.0001 | 0.0001 | 0.0002 | 0.0002 | 0 | 396 | 0.0000 | 1 NVML P/Invoke |
| NVML Throttle/PerfCap (`GetThrottleReasons`) | 100/100 | 0.2924 | 0.0019 | 0.0020 | 0.0021 | 0.0092 | 0.0092 | 0 | 6,298 | 0.0000 | 1 NVML P/Invoke |
| NVML Enforced Power Limit (`GetGpuPowerLimitWatts`) | 100/100 | 0.1496 | 0.0001 | 0.0001 | 0.0002 | 0.0003 | 0.0003 | 0 | 412 | 0.0000 | 1 NVML P/Invoke |

### Key Takeaways (NVIDIA)
- **NVML steady-state reads are 3–4 orders of magnitude faster and zero-allocation** (`0.1–1.9 µs`, `0 B` managed) compared to `NvAPIWrapper` calls (`0.34–0.66 ms`, `2.6–69.5 KB` managed allocations per call — with `PerformanceStatesInfo` allocating **`69.5 KB/call`**).
- **NVML init/shutdown overhead is significant** (`~29 ms` cold / `~14.3 ms` warm init, `~1.23 ms` shutdown), confirming why PreySense keeps NVML initialized while the dGPU is actively used and only shuts it down when the dGPU enters idle P-state without user clients or `D3`.

---

## 3. Paired NVAPI vs NVML Memory-Clock Equivalence

Release integration retained the existing providers. The production P-state gate already calls the lightweight `GetCurrentPerformanceState`, so the benchmark's `PerformanceStatesInfo` allocation does not apply to that gate. The clock comparison below covers idle only. No new GPU- or display-cache lifetime assumptions were introduced.

| State | Observed P-State | NVAPI `MemoryClock` (MHz) | NVML `GetGpuMemoryClock()` (MHz) | Exact Matches | Max Abs Diff |
| --- | --- | ---: | ---: | ---: | ---: |
| Idle (dGPU awake, no 3D load) | `P5` | `810` | `810` | **20/20** | **`0 MHz`** |

*Note*: Load-state (`P0`) paired comparison was not artificially triggered in this read-only run to avoid perturbing system thermals/state; idle (`P5`) shows exact `1:1` equivalence (`810 MHz == 810 MHz`, `0 MHz` divergence).

---

## 4. Complete Production Telemetry Cycles (`TelemetryCollector.Read` via `ProductionHardwareService`)

| Cycle Profile | Valid | Cold (ms) | Median (ms) | Mean (ms) | P95 (ms) | P99 (ms) | Max (ms) | Bytes/call | Cycles/call | CPU ms/call | Active Sources |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Software Fan-Only (`fanOnly=true`) | 50/50 | 2.1395 | 0.2093 | 0.2300 | 0.3854 | 0.8590 | 0.8590 | 4,272 | 687,784 | 0.6250 | EC thermal snapshot + passive GPU fallback |
| Dashboard-Only | 30/30 | 1.4881 | 1.2515 | 1.8112 | 7.0303 | 13.7201 | 13.7201 | 7,337 | 4,108,933 | 1.0417 | EC + CPU usage + RAM + DisplayAdapter + GPU state/temp/usage |
| CPU-Clock-Heavy (72-read + MSRs) | 30/30 | 4.3368 | 2.3972 | 3.0458 | 5.6545 | 7.5637 | 7.5637 | 0 | 2,315,828 | 0.5208 | 72-read clocks + temp/power/VID/throttle/PL |
| GPU-Heavy (All GPU metrics, dGPU awake) | 30/30 | 12.0628 | 2.4152 | 2.9572 | 6.8009 | 13.6449 | 13.6449 | 17,688 | 8,209,500 | 3.6458 | Full NVAPI + NVML batch |
| **All-Metrics (Complete Overlay + Dashboard)** | 30/30 | 16.9327 | 7.3125 | 8.2849 | 14.7780 | 17.8239 | 17.8239 | 18,566 | 12,223,181 | 5.2083 | All CPU + EC + RAM + Battery + GPU |

### Cycle Budget Analysis (at 1 Hz polling)
- **Software Fan-Only**: **`0.21 ms` median** (~0.02% wall-clock duty at 1 Hz).
- **Dashboard-Only**: **`1.25 ms` median** (~0.13% wall-clock duty at 1 Hz).
- **All-Metrics (worst case, dGPU awake)**: **`7.31 ms` median / `14.78 ms` P95** (`~5.2 ms` CPU time = ~0.02% of 24-thread capacity at 1 Hz; `~18.6 KB/s` managed allocations, nearly all from `NvAPIWrapper`).

---

## 5. ETW FPS Monitor (`EtwFpsMonitor`) Lifecycle & Present Processing

- **Live ETW Session Lifecycle** (`FpsMonitorSession`, real-time DXGI + DxgKrnl providers):
  - **Cold `Start` → `onReady`**: **`4.6028 ms`**
  - **`Stop` + worker thread join**: **`2.1134 ms`**

| Operation | Valid | Cold (ms) | Median (ms) | Mean (ms) | P95 (ms) | P99 (ms) | Max (ms) | Bytes/call | Cycles/call | CPU ms/call | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| ETW `FlushPendingFrames()` (live session) | 50/50 | 0.2432 | 0.0055 | 0.0067 | 0.0135 | 0.0272 | 0.0272 | 58 | 21,510 | 0.0000 | `ControlTrace(EVENT_TRACE_CONTROL_FLUSH)` |
| ETW Processing — **60 FPS** (60 presents + `SampleFps`) | 100/100 | 0.3171 | 0.0034 | 0.0036 | 0.0048 | 0.0049 | 0.0049 | 0 | 11,201 | 0.0000 | Synthetic 1 s cadence (`RecordPresentTimestamp` + `SampleFps`) |
| ETW Processing — **144 FPS** (144 presents + `SampleFps`) | 100/100 | 0.0039 | 0.0045 | 0.0044 | 0.0047 | 0.0047 | 0.0047 | 0 | 13,480 | 0.0000 | Synthetic 1 s cadence (`RecordPresentTimestamp` + `SampleFps`) |
| ETW Processing — **240 FPS** (240 presents + `SampleFps`) | 100/100 | 0.0058 | 0.0057 | 0.0057 | 0.0059 | 0.0060 | 0.0060 | 0 | 17,520 | 0.0000 | Synthetic 1 s cadence (`RecordPresentTimestamp` + `SampleFps`) |

*Conclusion*: ETW present ring-buffer ingestion and FPS sampling are completely allocation-free (`0 B`) and take **`3.4–5.7 µs` per second of frames** even at **240 FPS**, plus **`5.5 µs`** for the once-per-second `ControlTrace` flush.
