<#
.SYNOPSIS
    3-batch x 30-cycle memory stability & plateau test for PreySense against publish/release/PreySense.exe.
#>
[CmdletBinding()]
param(
    [string]$ExePath = "d:\Development\PreySense\publish\release\PreySense.exe",
    [string]$OutputJsonPath = "$PSScriptRoot\..\..\.artifacts\dev\benchmarks\memory_stability_results.json",
    [int]$Batches = 3,
    [int]$CyclesPerBatch = 30,
    [int]$SettleSeconds = 5,
    [int]$SamplesPerBatch = 10
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"

$resolvedExe = (Resolve-Path $ExePath).Path
$exeSha256 = (Get-FileHash -Path $resolvedExe -Algorithm SHA256).Hash
$gitHead = (& git -C (Resolve-Path "$PSScriptRoot\..\..") rev-parse HEAD).Trim()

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

$stagingDir = Join-Path $env:TEMP "PreySenseMemStability_$([Guid]::NewGuid().ToString('N').Substring(0,8))"
New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null
$stagedExe = Join-Path $stagingDir "PreySense.exe"
$stagedConfig = Join-Path $stagingDir "preysense.json"
Copy-Item -Path $resolvedExe -Destination $stagedExe -Force

@{
    SchemaVersion = 4
    General = @{ Theme = "Dark"; AutoCheckUpdates = $false; HardwareTuningEnabled = $false }
    Overlay = @{ Enabled = $false; ShowFps = $true; ShowCpuMetrics = $true; ShowGpuMetrics = $true }
} | ConvertTo-Json -Depth 6 | Set-Content -Path $stagedConfig -Encoding UTF8

$uiAutoScript = Join-Path $PSScriptRoot "UiAutomation.ps1"

function Stop-AnyPreySense {
    $procs = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
    if ($procs.Count -gt 0) {
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 800
    }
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

function Sample-ProcessResources {
    param([string]$Label, [int]$TargetPid, [int]$OkCount = 0, [int]$FailCount = 0)
    Start-Sleep -Seconds $SettleSeconds
    $proc = Get-Process -Id $TargetPid -ErrorAction Stop
    $priv = New-Object System.Collections.Generic.List[double]
    $ws = New-Object System.Collections.Generic.List[double]
    $thr = New-Object System.Collections.Generic.List[int]
    $hdl = New-Object System.Collections.Generic.List[int]
    $gdi = New-Object System.Collections.Generic.List[int]
    $usr = New-Object System.Collections.Generic.List[int]

    for ($i = 0; $i -lt $SamplesPerBatch; $i++) {
        Start-Sleep -Milliseconds 1000
        $proc.Refresh()
        $priv.Add([Math]::Round($proc.PrivateMemorySize64 / 1MB, 2))
        $ws.Add([Math]::Round($proc.WorkingSet64 / 1MB, 2))
        $thr.Add($proc.Threads.Count)
        $hdl.Add($proc.HandleCount)
        $gdi.Add([int][PreySense.TestTools.GuiResourceHelper]::GetGuiResources($proc.Handle, 0))
        $usr.Add([int][PreySense.TestTools.GuiResourceHelper]::GetGuiResources($proc.Handle, 1))
    }

    $res = [ordered]@{
        Stage = $Label
        CyclesOk = $OkCount
        CyclesFail = $FailCount
        PrivateMemoryAvgMB = [Math]::Round(($priv | Measure-Object -Average).Average, 2)
        PrivateMemoryMaxMB = [Math]::Round(($priv | Measure-Object -Maximum).Maximum, 2)
        WorkingSetAvgMB = [Math]::Round(($ws | Measure-Object -Average).Average, 2)
        WorkingSetMaxMB = [Math]::Round(($ws | Measure-Object -Maximum).Maximum, 2)
        ThreadsAvg = [Math]::Round(($thr | Measure-Object -Average).Average, 1)
        ThreadsMax = ($thr | Measure-Object -Maximum).Maximum
        HandlesAvg = [Math]::Round(($hdl | Measure-Object -Average).Average, 1)
        HandlesMax = ($hdl | Measure-Object -Maximum).Maximum
        GdiObjectsMax = ($gdi | Measure-Object -Maximum).Maximum
        UserObjectsMax = ($usr | Measure-Object -Maximum).Maximum
    }
    Write-Host ("  -> {0}: Priv={1} MB (max {2}) | WS={3} MB (max {4}) | Hdl={5} | Thr={6} | GDI={7} | USER={8}" -f `
        $Label, $res.PrivateMemoryAvgMB, $res.PrivateMemoryMaxMB, $res.WorkingSetAvgMB, $res.WorkingSetMaxMB, `
        $res.HandlesMax, $res.ThreadsMax, $res.GdiObjectsMax, $res.UserObjectsMax) -ForegroundColor Cyan
    return [PSCustomObject]$res
}

$measurements = New-Object System.Collections.Generic.List[object]
$cycleTargets = @('Settings', 'Tuning', 'Lighting', 'Games', 'Fans')

try {
    Stop-AnyPreySense
    Write-Host "[*] Launching isolated publish/release/PreySense.exe --minimized..." -ForegroundColor Green
    $appPid = [PreySense.TestTools.WindowHelper]::LaunchOnInteractiveDesktop($stagedExe, "--minimized")
    $appProc = Get-Process -Id $appPid -ErrorAction Stop
    Start-Sleep -Seconds 5

    $measurements.Add((Sample-ProcessResources -Label "Baseline (Tray-only)" -TargetPid $appPid))

    for ($b = 1; $b -le $Batches; $b++) {
        Write-Host "[*] Batch $b/${Batches}: Running $CyclesPerBatch open/close cycles..." -ForegroundColor Yellow
        $ok = 0
        $fail = 0
        for ($i = 0; $i -lt $CyclesPerBatch; $i++) {
            $win = $cycleTargets[$i % $cycleTargets.Count]
            try {
                Invoke-ShowDashboard
                Start-Sleep -Milliseconds 180
                & $uiAutoScript -ProcessId $appPid -OpenWindow $win | Out-Null
                Start-Sleep -Milliseconds 120
                & $uiAutoScript -ProcessId $appPid -CloseWindow $win | Out-Null
                Start-Sleep -Milliseconds 120
                $ok++
            } catch {
                $fail++
                Write-Warning "Batch $b cycle $($i + 1) ($win): $_"
            }
        }
        try { & $uiAutoScript -ProcessId $appPid -CloseWindow Dashboard | Out-Null } catch { }
        $measurements.Add((Sample-ProcessResources -Label "Post-Batch $b ($CyclesPerBatch cycles)" -TargetPid $appPid -OkCount $ok -FailCount $fail))
    }

    Stop-AnyPreySense

    $output = [ordered]@{
        TimestampUtc = [DateTime]::UtcNow.ToString("o")
        Executable = $resolvedExe
        Sha256 = $exeSha256
        GitHead = $gitHead
        Batches = $Batches
        CyclesPerBatch = $CyclesPerBatch
        Measurements = $measurements
    }
    $outputParent = Split-Path -Parent ([IO.Path]::GetFullPath($OutputJsonPath))
    New-Item -ItemType Directory -Path $outputParent -Force | Out-Null
    $output | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputJsonPath -Encoding UTF8
    Write-Host "[OK] Saved memory stability results to $OutputJsonPath" -ForegroundColor Green
}
finally {
    Stop-AnyPreySense
    if (Test-Path $stagingDir) {
        Remove-Item -Path $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
