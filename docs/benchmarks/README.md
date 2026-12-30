# PreySense v4.0.3.5 benchmarks

[Overview](efficiency-overview.svg) · [Memory detail](memory-footprint.svg) · [CPU, writes, threads and handles](cpu-utilization.svg)

| Metric | [Tray idle](v4.0.3.5-tray.json) | [Dashboard open](v4.0.3.5-dashboard.json) |
| --- | ---: | ---: |
| Private memory | 2.65 MiB | 21.25 MiB |
| Working set | 14.46 MiB | 36.98 MiB |
| Process CPU | 0% | 0.0813% |
| Threads | 6.8 | 16.92 |
| Handles | 198 | 290 |
| Observed writes | 0 B/s | 0 B/s |
| Samples | 15 | 12 |
| Elapsed sampling time | 28.37 s | 21.61 s |

## How to read the numbers

Both runs used the same Windows x64 Release build of v4.0.3.5 with `--simulate=phn16s-71`. The executable measured 8,928,768 bytes (8.52 MiB). The JSON records the local benchmark build's SHA-256. The published binary has a different hash. To verify a download, use the checksum on the [release page](https://github.com/hammadzaigham/PreySense/releases/tag/v4.0.3.5).

After a three-second warmup, the [measurement script](../../scripts/Measure-PreySensePerf.ps1) requested 15 seconds in the tray and 12 seconds with the Dashboard open. Each iteration includes a one-second wait plus system queries, so the actual intervals were longer. The table reports averages. The overview rounds the Dashboard CPU and thread figures.

PowerShell divides memory by 1,048,576, so the JSON fields named `privateMB` and `workingSetMB` are in MiB. CPU is the change in process CPU time divided by elapsed time and logical processor count. Writes use the Windows process I/O write counter, which can include non-disk I/O.

Zero readings reflect the sampling window and precision. These runs measure application overhead in simulation. The host GPU was already in D0 throughout both runs. The results cannot establish physical GPU power savings or battery life.

## Recreate the graphics

From the repository root, run the following command to regenerate all three SVGs from the archived JSON.

```powershell
powershell.exe -ExecutionPolicy Bypass -File .\scripts\New-BenchmarkCharts.ps1
```

To measure another local build, run the following in PowerShell with PreySense closed. Use a disposable folder for the executable and configuration. Keep the archived data intact.

```powershell
$dir = New-Item -ItemType Directory -Force .artifacts\dev\benchmark
$exe = Copy-Item .\target\release\PreySense.exe -Destination $dir.FullName -PassThru
$env:SEE_MASK_NOZONECHECKS = "1"
Unblock-File -Path $exe.FullName
$tray = Join-Path $dir.FullName 'tray.json'
$dashboard = Join-Path $dir.FullName 'dashboard.json'
.\scripts\Measure-PreySensePerf.ps1 -ExecutablePath $exe.FullName -Arguments '--minimized --simulate=phn16s-71' -WarmupSeconds 3 -SampleSeconds 15 -OutputJsonPath $tray -StopProcessWhenDone
.\scripts\Measure-PreySensePerf.ps1 -ExecutablePath $exe.FullName -Arguments '--simulate=phn16s-71' -WarmupSeconds 3 -SampleSeconds 12 -OutputJsonPath $dashboard -StopProcessWhenDone
.\scripts\New-BenchmarkCharts.ps1 -TrayJsonPath $tray -DashboardJsonPath $dashboard -OutputDirectory $dir.FullName
```
