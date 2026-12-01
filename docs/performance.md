# PreySense performance measurement

Concise, reproducible methodology and the latest verified elevated results.
Historical debugging narratives and raw JSON outputs are archived outside the repository under `D:\Development\PreySense-Archives\performance\`.

## Measurement harness

| Script | Purpose |
| --- | --- |
| [`test_tools/Measure-PreySensePerf.ps1`](../test_tools/Measure-PreySensePerf.ps1) | Idle/load CPU, per-process GPU, private memory, working set, threads, handles, GDI/USER across UI scenarios |
| [`test_tools/Measure-PreySenseMemoryStability.ps1`](../test_tools/Measure-PreySenseMemoryStability.ps1) | Multi-batch open/close churn plateau for leak detection |

Both scripts stage an isolated copy of the executable under `%TEMP%` with a clean `preysense.json`. They do not modify `dist\preysense.json` or the repository root settings file.

## Recommended procedure

1. Build or publish a Release candidate (for example `publish\optimized\PreySense.exe` or `dist\PreySense.exe`).
2. Run elevated on an interactive desktop session.
3. Prefer measuring a staged copy; leave user configuration untouched.
4. Allow at least 10 s startup settle (past the 5 s deferred update check) and capture 60 one-second samples per scenario.
5. Report both **total system CPU %** (`deltaCpu / (wallSeconds * logicalProcessors) * 100`) and **single logical core %** (`deltaCpu / wallSeconds * 100`).
6. Query per-process GPU with `\GPU Engine(*pid_<PID>_*)\Utilization Percentage` only.
7. Include a window open/close churn pass (`Settings`, `Tuning`, `Lighting`, `Games`, `Fans`) and confirm idle CPU returns near zero after demand drops.

## Latest verified results (2026-12-01)

**Host:** Windows elevated session, 24 logical processors (`git rev-parse HEAD`: `79a537a8683327af5bdae7e93810c2aed0b144b6`)  
**Primary binary under test:** `publish\optimized\PreySense.exe` (`3,620,887` bytes)  
**SHA256:** `0CFAA70AEA9FD0423C750D52C5F553C61DFBA767E2FF9E525206C9E837985A47`  
**Suite:** `dotnet test PreySense.slnx -c Release` → **949 passed, 1 skipped** (`Hardware_ReadMsrAndMmio_MatchesPhysicalState`), **0 failed** (950 total)

### Scenario samples (`Measure-PreySensePerf.ps1`, 60 s/scenario, 10 s settle)

| Scenario | CPU total avg / peak (%) | CPU 1-core avg / peak (%) | GPU avg / peak (%) | Private MB avg / peak | Threads avg / max | Handles avg / max | GDI / USER | Overlay |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Tray-only (`--minimized`) | 0.00 / 0.06 | 0.03 / 1.54 | n/a* | 91.10 / 93.82 | 23.8 / 31 | 692.6 / 708 | 39 / 32 | Off |
| Dashboard visible | 0.05 / 0.32 | 1.29 / 7.68 | 0.00 / 0.00 | 99.70 / 106.06 | 27.3 / 30 | 846.5 / 883 | 79 / 74 | Off |
| Settings open | 0.02 / 0.10 | 0.61 / 2.30 | 0.00 / 0.00 | 105.72 / 120.27 | 27.3 / 30 | 867.9 / 873 | 89 / 82 | Off |
| Dashboard + Settings + Lighting + Games | 0.02 / 0.10 | 0.51 / 2.30 | 0.00 / 0.00 | 122.73 / 124.23 | 26.8 / 30 | 879.2 / 885 | 111 / 94 | Off |
| Post-30× churn (`30/30 ok`, windows closed) | 0.03 / 0.19 | 0.74 / 4.64 | 0.00 / 0.00 | 146.43 / 151.87 | 26.0 / 29 | 868.5 / 880 | 83 / 78 | Off |
| Overlay on (tray, FPS+CPU+GPU) | 0.04 / 0.22 | 0.89 / 5.38 | 0.00 / 0.00 | 101.17 / 108.93 | 25.7 / 32 | 705.7 / 725 | 44 / 38 | On |

\* Tray-only had no WPF surface yet, so Windows exposed no per-process GPU engine counters.

### Repeated UIA latencies (`publish\optimized\PreySense.exe`, 5× persistent session)

| Operation | Median | Worst-case | Samples (ms) |
| --- | ---: | ---: | --- |
| Warm Dashboard open | **3.6 ms** | **101.1 ms** | `101.1, 3.6, 2.7, 4.5, 1.8` |
| Settings open | **2060.7 ms** | **2113.4 ms** | `2113.4, 2059.2, 2061.7, 2060.7, 2054.2` |
| QuickGamingWindow (`Predator Key + G`) | Blocked | Blocked | Requires physical OEM hardware chord |

### Earlier memory stability plateau (prior binary)

Measured on earlier `publish\optimized\PreySense.exe` (**SHA256:** `B678C1066D5364CCD94F8A3D324ADA8A66484A526FFFC4C17592099E47EE8DD8`, prior to final correctness regression fixes), 3 batches × 30 open/close cycles (90 total), no forced `GC.Collect`:

| Stage | Cycles ok / fail | Private MB avg / max | Handles avg / max | GDI / USER max |
| --- | ---: | ---: | ---: | ---: |
| Baseline tray-only | — | 94.17 / 94.21 | 714.2 / 716 | 39 / 34 |
| After batch 1 | 30 / 0 | 137.92 / 139.35 | 892.8 / 894 | 83 / 81 |
| After batch 2 | 30 / 0 | 141.67 / 146.58 | 886.0 / 886 | 83 / 78 |
| After batch 3 | 30 / 0 | 123.96 / 123.96 | 883.0 / 883 | 83 / 78 |

## Limitations & interpretation notes

- **dGPU sleep preservation:** During host testing the discrete GPU remained in `D0` (`dGpuPowerState=1`) due to the active desktop session, so actual dGPU sleep preservation (`D3`) remains unverified on hardware.
- **In-game overlay overhead:** Tray-overlay measurements (`0.89%` of 1 logical core / `0.04%` total system) do not establish actual in-game FPS or frametime overhead during live gameplay.
- **Tray-only idle:** Near-0% CPU (`0.00%` total system / `0.03%` 1-core) confirms demand-gated telemetry when no UI or overlay metrics are active.
- **Native resource cleanup:** Post-churn GDI/USER (`83/78` vs `111/94` with 4 windows open) and handle counts (`868.5` avg) confirm secondary windows release native resources on close.
