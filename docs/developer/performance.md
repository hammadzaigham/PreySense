# PreySense performance measurement

Concise, reproducible methodology and the latest verified elevated results.
Historical debugging narratives and raw JSON outputs are archived outside the repository under `D:\Development\PreySense-Archives\performance\`.

## Measurement harness

| Script | Purpose |
| --- | --- |
| [`test_tools/Measure-PreySensePerf.ps1`](../../test_tools/Measure-PreySensePerf.ps1) | Idle/load CPU, per-process GPU, private memory, working set, threads, handles, GDI/USER across UI scenarios |
| [`test_tools/Measure-PreySenseMemoryStability.ps1`](../../test_tools/Measure-PreySenseMemoryStability.ps1) | Multi-batch open/close churn plateau for leak detection |

Both scripts stage an isolated copy of the executable under `%TEMP%` with a clean `preysense.json`. They do not modify `dist\preysense.json` or the repository root settings file.

## Recommended procedure

1. Build or publish a Release candidate (for example `publish\optimized\PreySense.exe` or `dist\PreySense.exe`).
2. Run elevated on an interactive desktop session.
3. Prefer measuring a staged copy; leave user configuration untouched.
4. Allow at least 10 s startup settle (past the 5 s deferred update check) and capture 60 one-second samples per scenario.
5. Report both **total system CPU %** (`deltaCpu / (wallSeconds * logicalProcessors) * 100`) and **single logical core %** (`deltaCpu / wallSeconds * 100`).
6. Query per-process GPU with `\GPU Engine(*pid_<PID>_*)\Utilization Percentage` only.
7. Include a window open/close churn pass (`Settings`, `Tuning`, `Lighting`, `Games`, `Fans`) and confirm idle CPU returns near zero after demand drops.

## Latest verified results (2026-12-03)

**Host:** Windows 11 elevated session, 24 logical processors (`codex/v3.3.5-integration`, `candidate2` / final v3.3.5 source)  
**Suite:** `dotnet test PreySense.slnx -c Release --blame-hang-timeout 15s` → **1,502 passed, 28 skipped** (opt-in hardware tests), **0 failed** (1,530 total)

### Matched tray-idle comparison (`Compare-MatchedTrayIdle.ps1`, 12 s settle + 30 s sample)

| Build | CPU total avg (%) | Private MB avg / peak | Threads avg | Handles avg |
| --- | ---: | ---: | ---: | ---: |
| `v3.3.4.3` (`0D791E50...`) | 0.000 | 93.78 / 96.71 | 32.7 | 867.6 |
| `v3.3.5-baseline-75c95b5` (`145533B6...`) | 0.000 | 95.55 / 96.89 | 32.0 | 867.4 |
| **`v3.3.5` optimized (`C1191C05...`)** | **0.000** | **86.37 / 87.42** | **30.5** | **792.5** |

### Scenario samples (`Measure-PreySensePerf.ps1`, 30 s/scenario, 10 s settle)

| Scenario | CPU total avg / peak (%) | CPU 1-core avg / peak (%) | Private MB avg | Working Set MB avg | Threads max | Handles max | Overlay |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Tray-only (`--minimized`) | 0.01 / 0.06 | 0.15 / 1.54 | 86.08 | 151.56 | 35 | 805 | Off |
| Dashboard visible | 0.08 / 0.45 | 2.05 / 10.73 | 90.23 | 178.56 | 31 | 860 | Off |
| Settings open | 0.03 / 0.13 | 0.62 / 3.08 | 97.95 | 193.46 | 32 | 844 | Off |
| Dashboard + Settings + Lighting + Games | 0.01 / 0.13 | 0.26 / 3.08 | 107.01 | — | — | — | Off |
| Post-30× churn (`30/30 ok`, windows closed) | 0.01 / 0.19 | 0.15 / 4.61 | 112.04 | 222.44 | 24 | 819 | Off |

### Overlay tray profiles (15 s/profile, `--minimized`)

| Profile | CPU total (%) | CPU 1-core (%) | Private MB avg / peak | Threads max | Handles max |
| --- | ---: | ---: | ---: | ---: | ---: |
| Minimal (FPS only) | 0.03 | 0.82 | 88.19 / 88.93 | 38 | 830 |
| Typical (FPS + CPU + GPU) | 0.03 | 0.82 | 89.98 / 91.96 | 37 | 829 |
| Max (8 slots + graphs) | 0.06 | 1.33 | 86.47 / 88.49 | 37 | 823 |

### Memory stability plateau (`Measure-PreySenseMemoryStability.ps1`, 3 × 30 = 90 cycles, no forced `GC.Collect`)

| Stage | Cycles ok / fail | Private MB avg / max | Working Set MB avg | Threads max | Handles max | GDI / USER max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline tray-only | — | 87.61 / 87.61 | 152.98 | 35 | 804 | 18 / 24 |
| After batch 1 | 30 / 0 | 124.61 / 124.62 | 234.10 | 29 | 864 | 33 / 42 |
| After batch 2 | 30 / 0 | 135.06 / 135.06 | 247.68 | 28 | 854 | 33 / 41 |
| After batch 3 | 30 / 0 | 124.31 / 125.12 | 238.11 | 24 | 837 | 33 / 41 |

### Discrete GPU `D3` sleep attribution (`Observe-GpuPowerState.ps1`, passive `CM_POWER_DATA`, 250 ms interval)

| Scenario | D0 / D3 samples | Transitions | Notes |
| --- | ---: | ---: | --- |
| No PreySense running (10 s) | 0 / 41 | 0 | Clean `D3` host baseline |
| Baseline `75c95b5` fresh-config tray (20 s) | 16 / 57 | 8 | Recurring `nvml.dll` / `nvcpl.dll` wakes |
| Baseline `75c95b5` warm-config tray (20 s) | 5 / 70 | 2 | Startup `Win32_VideoController` WMI wake (`t=601 ms`) + `nvcpl.dll` |
| **`v3.3.5` optimized fresh-config tray (20 s)** | **9 / 69** | **2** | Single intentional first-run calibration wake (`nvml.dll` at `t=1146 ms` → `D3` at `t=3560 ms`); `nvcpl.dll` not loaded |
| **`v3.3.5` optimized warm-config tray (20 s)** | **0 / 77** | **0** | **100% `D3`**, zero NVIDIA DLLs loaded |
| **`v3.3.5` optimized Dashboard visible (15 s)** | **0 / 59** | **0** | **100% `D3`** with live passive telemetry |
| **`v3.3.5` optimized Overlay enabled in tray (15 s)** | **0 / 59** | **0** | **100% `D3`** |

## Limitations & interpretation notes

- **Battery-only discharge rate:** Host validation was performed on AC power (`BatteryStatus=2`, 79% charge); battery-only discharge wattage and runtime deltas were not measured.
- **In-game overlay overhead:** Tray-overlay measurements (`0.03%–0.06%` total system CPU / `0.82%–1.33%` 1-core) do not establish live in-game FPS, 1% lows, or frametime distributions during an active 3D game session without an automated 3D benchmark workload.
- **Native resource cleanup:** Post-churn GDI/USER (`33/41` after 90 cycles vs `83/78` previously) and handle counts (`837` max) confirm secondary windows release native resources and bindings on close.
