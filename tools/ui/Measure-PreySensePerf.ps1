<#
.SYNOPSIS
    Repeatable elevated runtime performance, resource consumption, and memory retention benchmark for PreySense.
.DESCRIPTION
    Stages an isolated copy of PreySense.exe in a temporary directory with a clean preysense.json
    (never touching dist\preysense.json), launches it on the interactive desktop, and samples CPU
    (both total-system % and single-logical-processor %), per-process GPU %, Private Memory,
    Working Set, Thread count, Handle count, and GDI/USER objects across scenarios for >= 60s each.
#>
[CmdletBinding()]
param(
    [string]$ExePath = "$PSScriptRoot\..\..\dist\PreySense.exe",
    [string]$OutputJsonPath = "$PSScriptRoot\..\..\.artifacts\dev\benchmarks\perf_results.json",
    [int]$SettleSeconds = 10,
    [int]$SampleDurationSeconds = 60,
    [int]$SampleIntervalMs = 1000,
    [int]$ChurnOpenCloseCount = 30
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"

$resolvedExe = (Resolve-Path $ExePath).Path
if (-not (Test-Path $resolvedExe)) {
    throw "PreySense.exe not found at $resolvedExe"
}

if (-not ([System.Management.Automation.PSTypeName]'PreySense.TestTools.GuiResourceHelper').Type) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

namespace PreySense.TestTools
{
    public static class GuiResourceHelper
    {
        [DllImport("user32.dll")]
        public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
    }
}
"@
}

$stagingDir = Join-Path $env:TEMP "PreySensePerfValidation_$([Guid]::NewGuid().ToString('N').Substring(0,8))"
New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null
$stagedExe = Join-Path $stagingDir "PreySense.exe"
$stagedConfig = Join-Path $stagingDir "preysense.json"
Copy-Item -Path $resolvedExe -Destination $stagedExe -Force

$uiAutoScript = Join-Path $PSScriptRoot "UiAutomation.ps1"
$logicalCpus = [Environment]::ProcessorCount

function Write-CleanConfig {
    param([bool]$OverlayEnabled = $false)
    $cfg = @{
        SchemaVersion = 4
        General = @{
            Theme = "Dark"
            AutoCheckUpdates = $false
            HardwareTuningEnabled = $false
        }
        Overlay = @{
            Enabled = $OverlayEnabled
            ShowFps = $true
            ShowCpuMetrics = $true
            ShowGpuMetrics = $true
        }
    }
    $cfg | ConvertTo-Json -Depth 6 | Set-Content -Path $stagedConfig -Encoding UTF8
}

function Stop-AnyPreySense {
    $procs = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
    if ($procs.Count -gt 0) {
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        for ($i = 0; $i -lt 25; $i++) {
            if (@(Get-Process -Name PreySense -ErrorAction SilentlyContinue).Count -eq 0) { break }
            Start-Sleep -Milliseconds 200
        }
        Start-Sleep -Milliseconds 400
    }
}

function Get-PerProcessGpuPercent {
    param([int]$TargetPid)
    try {
        $counters = Get-Counter "\GPU Engine(*pid_${TargetPid}_*)\Utilization Percentage" -ErrorAction SilentlyContinue
        if ($counters -and $counters.CounterSamples) {
            $sum = ($counters.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum
            return [Math]::Round([double]$sum, 2)
        }
    } catch {
        return $null
    }
    return $null
}

function Invoke-ShowDashboard {
    $ev = $null
    try {
        $ev = [System.Threading.EventWaitHandle]::OpenExisting('PreySense_Show_App_Event')
        $ev.Set() | Out-Null
    } finally {
        if ($ev) { $ev.Dispose() }
    }
}

function Get-VisibleWindowTitles {
    param([int]$TargetPid)
    try {
        $json = & $uiAutoScript -ProcessId $TargetPid -ListWindows 2>$null
        if ($json) {
            $wins = $json | ConvertFrom-Json
            return @($wins | ForEach-Object { $_.title })
        }
    } catch { }
    return @()
}

function Measure-Scenario {
    param(
        [string]$Name,
        [int]$TargetPid,
        [string]$OverlayState,
        [int]$Settle = $SettleSeconds,
        [string]$Notes = ""
    )

    if ($Settle -gt 0) {
        Write-Host "[*] Settling for ${Settle}s before '$Name'..." -ForegroundColor Gray
        Start-Sleep -Seconds $Settle
    }

    $proc = Get-Process -Id $TargetPid -ErrorAction Stop
    $proc.Refresh()
    $prevCpu = $proc.TotalProcessorTime.TotalSeconds
    $prevWall = [System.Diagnostics.Stopwatch]::StartNew()

    $cpuTotalSamples = New-Object System.Collections.Generic.List[double]
    $cpuSingleCoreSamples = New-Object System.Collections.Generic.List[double]
    $gpuSamples = New-Object System.Collections.Generic.List[double]
    $privMemSamples = New-Object System.Collections.Generic.List[double]
    $wsSamples = New-Object System.Collections.Generic.List[double]
    $threadSamples = New-Object System.Collections.Generic.List[int]
    $handleSamples = New-Object System.Collections.Generic.List[int]
    $gdiSamples = New-Object System.Collections.Generic.List[int]
    $userSamples = New-Object System.Collections.Generic.List[int]

    $sampleCount = [Math]::Max(2, [int][Math]::Ceiling(($SampleDurationSeconds * 1000.0) / $SampleIntervalMs))
    $measureSw = [System.Diagnostics.Stopwatch]::StartNew()

    for ($i = 0; $i -lt $sampleCount; $i++) {
        Start-Sleep -Milliseconds $SampleIntervalMs
        $proc.Refresh()
        $wallElapsed = $prevWall.Elapsed.TotalSeconds
        $prevWall.Restart()
        $currCpu = $proc.TotalProcessorTime.TotalSeconds
        $deltaCpu = $currCpu - $prevCpu
        $prevCpu = $currCpu

        $cpuTotalPct = if ($wallElapsed -gt 0) { [Math]::Round(($deltaCpu / ($wallElapsed * $logicalCpus)) * 100.0, 2) } else { 0.0 }
        $cpuSinglePct = if ($wallElapsed -gt 0) { [Math]::Round(($deltaCpu / $wallElapsed) * 100.0, 2) } else { 0.0 }
        $cpuTotalSamples.Add($cpuTotalPct)
        $cpuSingleCoreSamples.Add($cpuSinglePct)

        $gpuPct = Get-PerProcessGpuPercent -TargetPid $TargetPid
        if ($null -ne $gpuPct) { $gpuSamples.Add($gpuPct) }

        $privMemSamples.Add([Math]::Round($proc.PrivateMemorySize64 / 1MB, 2))
        $wsSamples.Add([Math]::Round($proc.WorkingSet64 / 1MB, 2))
        $threadSamples.Add($proc.Threads.Count)
        $handleSamples.Add($proc.HandleCount)
        $gdiSamples.Add([int][PreySense.TestTools.GuiResourceHelper]::GetGuiResources($proc.Handle, 0))
        $userSamples.Add([int][PreySense.TestTools.GuiResourceHelper]::GetGuiResources($proc.Handle, 1))
    }
    $measureSw.Stop()

    $visibleWindows = @(Get-VisibleWindowTitles -TargetPid $TargetPid)
    $gpuAvailable = $gpuSamples.Count -gt 0
    $gpuAvg = if ($gpuAvailable) { [Math]::Round(($gpuSamples | Measure-Object -Average).Average, 2) } else { $null }
    $gpuPeak = if ($gpuAvailable) { [Math]::Round(($gpuSamples | Measure-Object -Maximum).Maximum, 2) } else { $null }

    $result = [ordered]@{
        Scenario = $Name
        DurationSeconds = [Math]::Round($measureSw.Elapsed.TotalSeconds, 2)
        Samples = $sampleCount
        AvgCpuTotalSystemPercent = [Math]::Round(($cpuTotalSamples | Measure-Object -Average).Average, 2)
        PeakCpuTotalSystemPercent = [Math]::Round(($cpuTotalSamples | Measure-Object -Maximum).Maximum, 2)
        AvgCpuSingleCorePercent = [Math]::Round(($cpuSingleCoreSamples | Measure-Object -Average).Average, 2)
        PeakCpuSingleCorePercent = [Math]::Round(($cpuSingleCoreSamples | Measure-Object -Maximum).Maximum, 2)
        GpuCounterAvailable = $gpuAvailable
        AvgGpuPercent = $gpuAvg
        PeakGpuPercent = $gpuPeak
        PrivateMemoryMB = [Math]::Round(($privMemSamples | Measure-Object -Average).Average, 2)
        PeakPrivateMemoryMB = [Math]::Round(($privMemSamples | Measure-Object -Maximum).Maximum, 2)
        WorkingSetMB = [Math]::Round(($wsSamples | Measure-Object -Average).Average, 2)
        PeakWorkingSetMB = [Math]::Round(($wsSamples | Measure-Object -Maximum).Maximum, 2)
        ThreadCountAvg = [Math]::Round(($threadSamples | Measure-Object -Average).Average, 1)
        ThreadCountMax = ($threadSamples | Measure-Object -Maximum).Maximum
        HandleCountAvg = [Math]::Round(($handleSamples | Measure-Object -Average).Average, 1)
        HandleCountMax = ($handleSamples | Measure-Object -Maximum).Maximum
        GdiObjects = ($gdiSamples | Measure-Object -Maximum).Maximum
        UserObjects = ($userSamples | Measure-Object -Maximum).Maximum
        OverlayState = $OverlayState
        VisibleWindows = $visibleWindows
        Notes = $Notes
    }

    Write-Host ("  -> {0} ({1}s): CPU sys avg={2}% peak={3}% (1-core avg={4}% peak={5}%) | Priv={6} MB | WS={7} MB | Thr={8} | Hdl={9} | GPU={10}" -f `
        $Name, $result.DurationSeconds, $result.AvgCpuTotalSystemPercent, $result.PeakCpuTotalSystemPercent, `
        $result.AvgCpuSingleCorePercent, $result.PeakCpuSingleCorePercent, `
        $result.PrivateMemoryMB, $result.WorkingSetMB, $result.ThreadCountMax, $result.HandleCountMax, `
        $(if ($gpuAvailable) { "$gpuAvg%/$gpuPeak%" } else { "Unavailable" })) -ForegroundColor Cyan

    return [PSCustomObject]$result
}

$results = New-Object System.Collections.Generic.List[object]

try {
    Stop-AnyPreySense
    Write-CleanConfig -OverlayEnabled:$false

    Write-Host "[*] Launching staged PreySense.exe --minimized (Tray-only)..." -ForegroundColor Green
    $appPid = [PreySense.TestTools.WindowHelper]::LaunchOnInteractiveDesktop($stagedExe, "--minimized")
    $appProc = Get-Process -Id $appPid -ErrorAction Stop

    # 1. Tray-only (60s after startup settle)
    $results.Add((Measure-Scenario -Name "Tray-only" -TargetPid $appPid -OverlayState "Disabled" -Settle $SettleSeconds -Notes "Cold start with --minimized"))

    # 2. Dashboard visible (60s)
    Invoke-ShowDashboard
    Start-Sleep -Milliseconds 800
    $results.Add((Measure-Scenario -Name "Dashboard visible" -TargetPid $appPid -OverlayState "Disabled" -Settle 3))

    # 3. Secondary window visible (Settings, 60s)
    try {
        Invoke-ShowDashboard
        Start-Sleep -Milliseconds 500
        & $uiAutoScript -ProcessId $appPid -OpenWindow Settings | Out-Null
        $results.Add((Measure-Scenario -Name "Secondary window visible (Settings)" -TargetPid $appPid -OverlayState "Disabled" -Settle 3))
    } finally {
        try { & $uiAutoScript -ProcessId $appPid -CloseWindow Settings | Out-Null } catch { }
        Start-Sleep -Milliseconds 400
    }

    # 4. Multiple feature windows open simultaneously (Settings + Lighting + Games, 60s)
    $multiOpened = @('Settings', 'Lighting', 'Games')
    try {
        foreach ($w in $multiOpened) {
            Invoke-ShowDashboard
            Start-Sleep -Milliseconds 300
            & $uiAutoScript -ProcessId $appPid -OpenWindow $w | Out-Null
            Start-Sleep -Milliseconds 250
        }
        $results.Add((Measure-Scenario -Name "Multiple feature windows open" -TargetPid $appPid -OverlayState "Disabled" -Settle 3 -Notes "Dashboard + Settings + Lighting + Games"))
    } finally {
        foreach ($w in $multiOpened) {
            try { & $uiAutoScript -ProcessId $appPid -CloseWindow $w | Out-Null } catch { }
            Start-Sleep -Milliseconds 200
        }
    }

    # 5. Repeated window open/close cycles (>= 30 times)
    $cycleTargets = @('Settings', 'Tuning', 'Lighting', 'Games', 'Fans')
    Write-Host "[*] Running $ChurnOpenCloseCount open/close cycles across $($cycleTargets -join ', ')..." -ForegroundColor Yellow
    $churnOk = 0
    $churnFail = 0
    for ($i = 0; $i -lt $ChurnOpenCloseCount; $i++) {
        $win = $cycleTargets[$i % $cycleTargets.Count]
        try {
            Invoke-ShowDashboard
            Start-Sleep -Milliseconds 200
            & $uiAutoScript -ProcessId $appPid -OpenWindow $win | Out-Null
            Start-Sleep -Milliseconds 150
            & $uiAutoScript -ProcessId $appPid -CloseWindow $win | Out-Null
            Start-Sleep -Milliseconds 150
            $churnOk++
        } catch {
            $churnFail++
            Write-Warning "Cycle $($i + 1) ($win) warning: $_"
        }
    }

    # 6. All windows closed again (60s)
    try { & $uiAutoScript -ProcessId $appPid -CloseWindow Dashboard | Out-Null } catch { }
    $results.Add((Measure-Scenario -Name "All windows closed again (post-${ChurnOpenCloseCount}x churn)" -TargetPid $appPid -OverlayState "Disabled" -Settle 5 -Notes "Churn ok=$churnOk fail=$churnFail"))

    # 7. Native Overlay enabled (60s)
    Stop-AnyPreySense
    Write-CleanConfig -OverlayEnabled:$true
    Write-Host "[*] Launching staged PreySense.exe --minimized with Native Overlay enabled..." -ForegroundColor Green
    $overlayPid = [PreySense.TestTools.WindowHelper]::LaunchOnInteractiveDesktop($stagedExe, "--minimized")
    $overlayProc = Get-Process -Id $overlayPid -ErrorAction Stop
    $results.Add((Measure-Scenario -Name "Native Overlay enabled (tray)" -TargetPid $overlayPid -OverlayState "Enabled" -Settle $SettleSeconds -Notes "Overlay.Enabled=true, FPS+CPU+GPU metrics"))

    Stop-AnyPreySense

    $report = [ordered]@{
        TimestampUtc = [DateTime]::UtcNow.ToString("o")
        Executable = $resolvedExe
        LogicalProcessors = $logicalCpus
        SettleSeconds = $SettleSeconds
        SampleDurationSeconds = $SampleDurationSeconds
        SampleIntervalMs = $SampleIntervalMs
        ChurnOpenCloseCount = $ChurnOpenCloseCount
        Scenarios = $results
    }
    $outputParent = Split-Path -Parent ([IO.Path]::GetFullPath($OutputJsonPath))
    New-Item -ItemType Directory -Path $outputParent -Force | Out-Null
    $report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputJsonPath -Encoding UTF8
    Write-Host "[OK] Saved performance results to $OutputJsonPath" -ForegroundColor Green
}
finally {
    Stop-AnyPreySense
    if (Test-Path $stagingDir) {
        Remove-Item -Path $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
