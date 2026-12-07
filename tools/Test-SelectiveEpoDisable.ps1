<#
.SYNOPSIS
    Consolidated elevated A/B validation for Intel EPO DriverData overrides.

.DESCRIPTION
    Compares three configurations on Balanced power scheme:
      (A) Original OEM EPO (no DriverData overrides)
      (B) Modified epo.config (FrequencyCap* and EnergyPerfPreference* stripped via intel_dtt_override.py --mode strip-epo-proc)
      (C) Selectively disabled EPO (EPO GUID removed from dtt.config via intel_dtt_override.py --mode disable-epo)

    Measures frequency/EPP persistence, Windows Power Mode overlay behavior,
    core parking settings, idle & loaded CPU frequency/performance counters,
    and Intel DTT/IPF service & policy state, then restores exact original state
    in finally.

    Requires an elevated (Administrator) PowerShell session to write to
    C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration and restart
    dptftcs / ipfsvc.
#>

[CmdletBinding()]
param(
    [switch]$StripOsMap,
    [switch]$IncludeDisableEpoFallback,
    [string]$ReportPath
)

$ErrorActionPreference = "Stop"

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Write-Error "This script must be run from an elevated Administrator PowerShell session (DriverData and Intel services require Admin)."
    exit 1
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
$OverrideScript = Join-Path $PSScriptRoot "intel_dtt_override.py"
$DriverDataDir = "C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration"
$Timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$ArtifactDir = Join-Path $RepoRoot ".artifacts\dev"
if (-not (Test-Path $ArtifactDir)) {
    New-Item -ItemType Directory -Path $ArtifactDir -Force | Out-Null
}
if (-not $ReportPath) {
    $ReportPath = Join-Path $ArtifactDir "epo-ab-validation-$Timestamp.json"
}

$BackupDir = Join-Path $ArtifactDir "epo-ab-backup-$Timestamp"
New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null

# P/Invoke for Windows Power Mode overlay
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class NativePowerOverlay {
    [DllImport("powrprof.dll", EntryPoint = "PowerGetEffectiveOverlayPolicy")]
    public static extern uint PowerGetEffectiveOverlayPolicy(out Guid EffectiveOverlayPolicy);

    [DllImport("powrprof.dll", EntryPoint = "PowerSetActiveOverlayScheme")]
    public static extern uint PowerSetActiveOverlayScheme(Guid OverlaySchemeGuid);
}
"@

$OverlayBalanced = [Guid]"00000000-0000-0000-0000-000000000000"
$OverlayBestEfficiency = [Guid]"961cc777-2547-4f9d-8174-7d86181b8a7a"
$OverlayBestPerformance = [Guid]"ded574b5-45a0-4f42-8737-46345c09c238"

$SubProcessor = "54533251-82be-4824-96c1-47b60b740d00"
$ProcFreqMax = "75b0ae3f-bce0-45a7-8c89-c9611c25e100"
$ProcFreqMax1 = "75b0ae3f-bce0-45a7-8c89-c9611c25e101"
$PerfEpp = "36687f9e-e3a5-4dbf-b1dc-15eb381c6863"
$PerfEpp1 = "36687f9e-e3a5-4dbf-b1dc-15eb381c6864"
$CpMinCores = "0cc5b647-c1df-4637-891a-dec35c318583"
$CpMinCores1 = "0cc5b647-c1df-4637-891a-dec35c318584"
$CpMaxCores = "ea062031-0e34-4ff1-9b6d-eb1059334028"
$CpMaxCores1 = "ea062031-0e34-4ff1-9b6d-eb1059334029"

function Get-PowerSettingAcValue([string]$SettingGuid) {
    $output = & powercfg /qh SCHEME_CURRENT $SubProcessor $SettingGuid 2>&1 | Out-String
    if ($output -match "Current AC Power Setting Index:\s*0x([0-9a-fA-F]+)") {
        return [Convert]::ToInt32($Matches[1], 16)
    }
    return $null
}

function Set-PowerSettingAcValue([string]$SettingGuid, [int]$Value) {
    & powercfg /setacvalueindex SCHEME_CURRENT $SubProcessor $SettingGuid $Value | Out-Null
    & powercfg /setactive SCHEME_CURRENT | Out-Null
}

function Get-ProcessorSnapshot {
    $effOverlay = [Guid]::Empty
    [void][NativePowerOverlay]::PowerGetEffectiveOverlayPolicy([ref]$effOverlay)
    return [ordered]@{
        OverlayGuid   = $effOverlay.ToString()
        PROCFREQMAX   = Get-PowerSettingAcValue $ProcFreqMax
        PROCFREQMAX1  = Get-PowerSettingAcValue $ProcFreqMax1
        PERFEPP       = Get-PowerSettingAcValue $PerfEpp
        PERFEPP1      = Get-PowerSettingAcValue $PerfEpp1
        CPMINCORES    = Get-PowerSettingAcValue $CpMinCores
        CPMINCORES1   = Get-PowerSettingAcValue $CpMinCores1
        CPMAXCORES    = Get-PowerSettingAcValue $CpMaxCores
        CPMAXCORES1   = Get-PowerSettingAcValue $CpMaxCores1
    }
}

function Restart-IntelDttServices {
    $services = @("dptftcs", "ipfsvc")
    foreach ($svc in $services) {
        $s = Get-Service -Name $svc -ErrorAction SilentlyContinue
        if ($s -and $s.Status -eq "Running") {
            Stop-Service -Name $svc -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Seconds 2
    foreach ($svc in @("ipfsvc", "dptftcs")) {
        $s = Get-Service -Name $svc -ErrorAction SilentlyContinue
        if ($s) {
            Start-Service -Name $svc -ErrorAction SilentlyContinue
            $s.WaitForStatus("Running", [TimeSpan]::FromSeconds(15))
        }
    }
    Start-Sleep -Seconds 3
}

function Sample-IdleAndLoadedMetrics {
    # 4s idle sample
    $idleSamples = (Get-Counter -Counter @(
        "\Processor Information(_Total)\% Processor Performance",
        "\Processor Information(_Total)\Processor Frequency",
        "\Processor Information(_Total)\% Processor Utility"
    ) -SampleInterval 1 -MaxSamples 4 -ErrorAction SilentlyContinue).CounterSamples

    $idlePerf = ($idleSamples | Where-Object { $_.Path -like "*% Processor Performance" } | Measure-Object -Property CookedValue -Average).Average
    $idleFreq = ($idleSamples | Where-Object { $_.Path -like "*Processor Frequency" } | Measure-Object -Property CookedValue -Average).Average

    # 3s lightweight single-thread CPU burst
    $job = Start-Job -ScriptBlock {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $x = 1.0001
        while ($sw.Elapsed.TotalSeconds -lt 3.5) {
            for ($i = 0; $i -lt 50000; $i++) { $x = [Math]::Sqrt($x * 1.000001 + 1.0) }
        }
    }
    Start-Sleep -Milliseconds 500
    $loadSamples = (Get-Counter -Counter @(
        "\Processor Information(_Total)\% Processor Performance",
        "\Processor Information(_Total)\Processor Frequency"
    ) -SampleInterval 1 -MaxSamples 3 -ErrorAction SilentlyContinue).CounterSamples
    Wait-Job $job | Out-Null
    Remove-Job $job -Force | Out-Null

    $loadPerf = ($loadSamples | Where-Object { $_.Path -like "*% Processor Performance" } | Measure-Object -Property CookedValue -Average).Average
    $loadFreq = ($loadSamples | Where-Object { $_.Path -like "*Processor Frequency" } | Measure-Object -Property CookedValue -Average).Average

    return [ordered]@{
        IdleAvgPerfPct  = if ($idlePerf) { [Math]::Round($idlePerf, 1) } else { $null }
        IdleAvgFreqMHz  = if ($idleFreq) { [Math]::Round($idleFreq, 1) } else { $null }
        LoadAvgPerfPct  = if ($loadPerf) { [Math]::Round($loadPerf, 1) } else { $null }
        LoadAvgFreqMHz  = if ($loadFreq) { [Math]::Round($loadFreq, 1) } else { $null }
    }
}

function Invoke-PhaseValidation([string]$PhaseName) {
    Write-Host "`n=== Phase: $PhaseName ===" -ForegroundColor Cyan

    # 1. Start on Balanced overlay
    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBalanced)
    Start-Sleep -Seconds 2
    $baseline = Get-ProcessorSnapshot

    # 2. Apply PreySense-style processor policy test values (3500 MHz cap, EPP 10)
    Set-PowerSettingAcValue $ProcFreqMax 3500
    Set-PowerSettingAcValue $ProcFreqMax1 3500
    Set-PowerSettingAcValue $PerfEpp 10
    Set-PowerSettingAcValue $PerfEpp1 10
    Start-Sleep -Seconds 5
    $afterWriteWait = Get-ProcessorSnapshot

    # 3. Trigger Windows Power Mode overlay change (Best Power Efficiency -> Best Performance -> Balanced)
    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBestEfficiency)
    Start-Sleep -Seconds 3
    $afterEfficiencyOverlay = Get-ProcessorSnapshot

    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBestPerformance)
    Start-Sleep -Seconds 3
    $afterPerfOverlay = Get-ProcessorSnapshot

    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBalanced)
    Start-Sleep -Seconds 3
    $afterBalancedReturn = Get-ProcessorSnapshot

    # 4. Sample idle & loaded counters
    $perfMetrics = Sample-IdleAndLoadedMetrics

    $svcStatus = @{}
    foreach ($svc in @("ipfsvc", "dptftcs")) {
        $s = Get-Service -Name $svc -ErrorAction SilentlyContinue
        $svcStatus[$svc] = if ($s) { $s.Status.ToString() } else { "NotFound" }
    }

    $persistedAfterWait = (
        $afterWriteWait.PROCFREQMAX -eq 3500 -and
        $afterWriteWait.PROCFREQMAX1 -eq 3500 -and
        $afterWriteWait.PERFEPP -eq 10 -and
        $afterWriteWait.PERFEPP1 -eq 10
    )
    $persistedAfterOverlay = (
        $afterBalancedReturn.PROCFREQMAX -eq 3500 -and
        $afterBalancedReturn.PROCFREQMAX1 -eq 3500 -and
        $afterBalancedReturn.PERFEPP -eq 10 -and
        $afterBalancedReturn.PERFEPP1 -eq 10
    )

    return [ordered]@{
        Phase                    = $PhaseName
        Services                 = $svcStatus
        PersistedAfter5sWait     = $persistedAfterWait
        PersistedAcrossOverlays  = $persistedAfterOverlay
        Baseline                 = $baseline
        AfterWriteWait           = $afterWriteWait
        AfterEfficiencyOverlay   = $afterEfficiencyOverlay
        AfterPerfOverlay         = $afterPerfOverlay
        AfterBalancedReturn      = $afterBalancedReturn
        PerformanceCounters      = $perfMetrics
    }
}

# Save original state
$origSchemeOutput = & powercfg /getactivescheme
$origOverlay = [Guid]::Empty
[void][NativePowerOverlay]::PowerGetEffectiveOverlayPolicy([ref]$origOverlay)
$origSnapshot = Get-ProcessorSnapshot

$hadExistingEpo = Test-Path (Join-Path $DriverDataDir "epo.config")
$hadExistingDtt = Test-Path (Join-Path $DriverDataDir "dtt.config")
if ($hadExistingEpo) {
    Copy-Item (Join-Path $DriverDataDir "epo.config") (Join-Path $BackupDir "epo.config") -Force
}
if ($hadExistingDtt) {
    Copy-Item (Join-Path $DriverDataDir "dtt.config") (Join-Path $BackupDir "dtt.config") -Force
}

$results = [ordered]@{
    Timestamp      = $Timestamp
    OriginalScheme = $origSchemeOutput
    OriginalState  = $origSnapshot
    Phases         = @()
}

try {
    # Phase A: Original OEM EPO
    & python $OverrideScript --mode restore | Out-Host
    Restart-IntelDttServices
    $results.Phases += (Invoke-PhaseValidation "A_OriginalOemEpo")

    # Phase B: Modified epo.config
    $stripArgs = @($OverrideScript, "--mode", "strip-epo-proc")
    if ($StripOsMap) { $stripArgs += "--strip-os-map" }
    & python @stripArgs | Out-Host
    Restart-IntelDttServices
    $results.Phases += (Invoke-PhaseValidation "B_ModifiedEpoConfig")

    # Phase C: Optional fallback — selectively disabled EPO via dtt.config
    if ($IncludeDisableEpoFallback) {
        & python $OverrideScript --mode restore | Out-Host
        & python $OverrideScript --mode disable-epo | Out-Host
        Restart-IntelDttServices
        $results.Phases += (Invoke-PhaseValidation "C_DisabledEpoDttConfig")
    }

    $results | ConvertTo-Json -Depth 6 | Set-Content -Path $ReportPath -Encoding UTF8
    Write-Host "`n=== A/B Summary ===" -ForegroundColor Green
    $results.Phases | ForEach-Object {
        [PSCustomObject]@{
            Phase                  = $_.Phase
            Persisted5s            = $_.PersistedAfter5sWait
            PersistedAcrossOverlay = $_.PersistedAcrossOverlays
            AfterWrite_Freq        = "$($_.AfterWriteWait.PROCFREQMAX)/$($_.AfterWriteWait.PROCFREQMAX1)"
            AfterWrite_EPP         = "$($_.AfterWriteWait.PERFEPP)/$($_.AfterWriteWait.PERFEPP1)"
            AfterOverlay_Freq      = "$($_.AfterBalancedReturn.PROCFREQMAX)/$($_.AfterBalancedReturn.PROCFREQMAX1)"
            AfterOverlay_EPP       = "$($_.AfterBalancedReturn.PERFEPP)/$($_.AfterBalancedReturn.PERFEPP1)"
            CPMinCores             = "$($_.Baseline.CPMINCORES)/$($_.Baseline.CPMINCORES1)"
            IdleFreqMHz            = $_.PerformanceCounters.IdleAvgFreqMHz
            LoadFreqMHz            = $_.PerformanceCounters.LoadAvgFreqMHz
        }
    } | Format-Table -AutoSize
    Write-Host "Report saved to: $ReportPath"
}
finally {
    Write-Host "`nRestoring original DriverData, Intel services, and power settings..." -ForegroundColor Yellow
    & python $OverrideScript --mode restore | Out-Host
    if ($hadExistingEpo) {
        Copy-Item (Join-Path $BackupDir "epo.config") (Join-Path $DriverDataDir "epo.config") -Force
    }
    if ($hadExistingDtt) {
        Copy-Item (Join-Path $BackupDir "dtt.config") (Join-Path $DriverDataDir "dtt.config") -Force
    }
    Restart-IntelDttServices

    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($origOverlay)
    if ($null -ne $origSnapshot.PROCFREQMAX)  { Set-PowerSettingAcValue $ProcFreqMax  $origSnapshot.PROCFREQMAX }
    if ($null -ne $origSnapshot.PROCFREQMAX1) { Set-PowerSettingAcValue $ProcFreqMax1 $origSnapshot.PROCFREQMAX1 }
    if ($null -ne $origSnapshot.PERFEPP)      { Set-PowerSettingAcValue $PerfEpp      $origSnapshot.PERFEPP }
    if ($null -ne $origSnapshot.PERFEPP1)     { Set-PowerSettingAcValue $PerfEpp1     $origSnapshot.PERFEPP1 }
    Write-Host "Restoration complete."
}
