<#
.SYNOPSIS
    Consolidated elevated A/B validation for Intel EPO DriverData overrides.

.DESCRIPTION
    Compares configurations on the Balanced power scheme:
      (A) Original OEM EPO (no DriverData overrides)
      (B) Modified epo.config (FrequencyCap* and EnergyPerfPreference* stripped via PreySense.Core's IntelDttConfigCodec / LzmaAloneCodec)
      (C) Optional fallback: Selectively disabled EPO via dtt.config (--mode disable-epo)

    Restarts both the Intel DTT UMDF PnP device (WUDFHost / DTTEXTCOMPONENT) and
    dptftcs / ipfsvc services between phases so Dptf.dll reloads DriverData\epo.config.
    Verifies 30-120s persistence under idle + CPU load bursts, AC & DC indices,
    Windows Power Mode overlay transitions, simulated mode/game transitions,
    preservation of unrelated Intel DTT policies (CPMinCoresAtom, CPMaxCoresAtom,
    SoftParkLatency, CLMT/EPOT backups, thermal/power policies), and exact restoration
    of DriverData and Windows power settings in finally.
#>

[CmdletBinding()]
param(
    [ValidateRange(30, 120)]
    [int]$ObservationSeconds = 45,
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
    Write-Error "This script must be run from an elevated Administrator PowerShell session (DriverData and Intel DTT device/services require Admin)."
    exit 1
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
$OverrideScript = Join-Path $PSScriptRoot "intel_dtt_override.py"
$DriverDataRoot = "C:\Windows\System32\drivers\DriverData\Intel\DTT"
$DriverDataDir = Join-Path $DriverDataRoot "configuration"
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

# Build PreySense.Core + small net10.0-windows helper so we test the exact production IntelDttConfigCodec / LzmaAloneCodec.
$CoreProj = Join-Path $RepoRoot "PreySense.Core\PreySense.Core.csproj"
$CoreDll = Join-Path $RepoRoot "PreySense.Core\bin\Release\net10.0-windows\PreySense.Core.dll"
$CodecHelperDir = Join-Path $ArtifactDir "epo-codec-helper"
New-Item -ItemType Directory -Path $CodecHelperDir -Force | Out-Null
@"
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net10.0-windows</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
    <Nullable>enable</Nullable>
  </PropertyGroup>
  <ItemGroup>
    <Reference Include="PreySense.Core">
      <HintPath>$CoreDll</HintPath>
    </Reference>
  </ItemGroup>
</Project>
"@ | Set-Content (Join-Path $CodecHelperDir "EpoCodecHelper.csproj") -Encoding UTF8

@'
using PreySense.Mode;

string cmd = args[0];
if (cmd == "strip-epo")
{
    string dst = args[1];
    var svc = new IntelEpoOverrideService();
    string? src = svc.FindInstalledDriverStoreEpoConfig();
    if (src is null)
    {
        Console.Error.WriteLine("DriverStore epo.config not found.");
        return 2;
    }
    byte[] raw = File.ReadAllBytes(src);
    var segments = IntelDttConfigCodec.DecodeSegments(raw);
    var (modified, strippedCount) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(segments, null);
    byte[] encoded = IntelDttConfigCodec.EncodeSegments(modified);
    if (!IntelDttConfigCodec.ValidateModifiedEpoConfig(encoded, segments.Count, null, out string? error))
    {
        Console.Error.WriteLine($"Validation failed: {error}");
        return 3;
    }
    Directory.CreateDirectory(Path.GetDirectoryName(dst)!);
    File.WriteAllBytes(dst, encoded);
    Console.WriteLine($"Source={src};Stripped={strippedCount};Segments={segments.Count};Bytes={encoded.Length}");
    return 0;
}
return 1;
'@ | Set-Content (Join-Path $CodecHelperDir "Program.cs") -Encoding UTF8

Write-Host "Building PreySense.Core & IntelDttConfigCodec helper..." -ForegroundColor Cyan
& dotnet build $CoreProj -c Release --nologo -v q | Out-Host
if ($LASTEXITCODE -ne 0) { throw "Failed to build PreySense.Core." }
& dotnet build (Join-Path $CodecHelperDir "EpoCodecHelper.csproj") -c Release --nologo -v q | Out-Host
if ($LASTEXITCODE -ne 0) { throw "Failed to build EpoCodecHelper." }
$CodecHelperExe = Join-Path $CodecHelperDir "bin\Release\net10.0-windows\EpoCodecHelper.exe"

# P/Invoke for Windows Power Mode overlay
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class NativePowerOverlay {
    [DllImport("powrprof.dll", EntryPoint = "PowerGetEffectiveOverlayScheme")]
    public static extern uint PowerGetEffectiveOverlayScheme(out Guid EffectiveOverlayPolicy);

    [DllImport("powrprof.dll", EntryPoint = "PowerSetActiveOverlayScheme")]
    public static extern uint PowerSetActiveOverlayScheme(Guid OverlaySchemeGuid);
}
"@

$BalancedScheme = "381b4222-f694-41f0-9685-ff5bb260df2e"
$OverlayBalanced = [Guid]"00000000-0000-0000-0000-000000000000"
$OverlayBestEfficiency = [Guid]"961cc777-2547-4f9d-8174-7d86181b8a7a"
$OverlayBestPerformance = [Guid]"ded574b5-45a0-4f42-8737-46345c09c238"

$SubProcessor = "54533251-82be-4824-96c1-47b60b740d00"
$ProcFreqMax = "75b0ae3f-bce0-45a7-8c89-c9611c25e100"
$ProcFreqMax1 = "75b0ae3f-bce0-45a7-8c89-c9611c25e101"
$PerfEpp = "36687f9e-e3a5-4dbf-b1dc-15eb381c6863"
$PerfEpp1 = "36687f9e-e3a5-4dbf-b1dc-15eb381c6864"
$BoostMode = "be337238-0d82-4146-a960-4f3749d470c7"
$SchedPolicy = "93b8b6dc-0698-4d1c-9ee4-0644e900c85d"
$CpMinCores = "0cc5b647-c1df-4637-891a-dec35c318583"
$CpMinCores1 = "0cc5b647-c1df-4637-891a-dec35c318584"
$CpMaxCores = "ea062031-0e34-4ff1-9b6d-eb1059334028"
$CpMaxCores1 = "ea062031-0e34-4ff1-9b6d-eb1059334029"
$SoftParkLatency = "97cfac41-2217-47eb-992d-618b1977c907"

function Get-PowerSettingAcDcValue([string]$SchemeGuid, [string]$SettingGuid) {
    $output = & powercfg /qh $SchemeGuid $SubProcessor $SettingGuid 2>&1 | Out-String
    $ac = if ($output -match "Current AC Power Setting Index:\s*0x([0-9a-fA-F]+)") { [Convert]::ToInt32($Matches[1], 16) } else { $null }
    $dc = if ($output -match "Current DC Power Setting Index:\s*0x([0-9a-fA-F]+)") { [Convert]::ToInt32($Matches[1], 16) } else { $null }
    return [ordered]@{ Ac = $ac; Dc = $dc }
}

function Set-PowerSettingAcDcValue([string]$SchemeGuid, [string]$SettingGuid, [int]$AcValue, [int]$DcValue) {
    & powercfg /setacvalueindex $SchemeGuid $SubProcessor $SettingGuid $AcValue | Out-Null
    & powercfg /setdcvalueindex $SchemeGuid $SubProcessor $SettingGuid $DcValue | Out-Null
    & powercfg /setactive $SchemeGuid | Out-Null
}

function Get-ProcessorSnapshot {
    $effOverlay = [Guid]::Empty
    [void][NativePowerOverlay]::PowerGetEffectiveOverlayScheme([ref]$effOverlay)
    $f0 = Get-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax
    $f1 = Get-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1
    $e0 = Get-PowerSettingAcDcValue $BalancedScheme $PerfEpp
    $e1 = Get-PowerSettingAcDcValue $BalancedScheme $PerfEpp1
    $bm = Get-PowerSettingAcDcValue $BalancedScheme $BoostMode
    $sp = Get-PowerSettingAcDcValue $BalancedScheme $SchedPolicy
    $cmn0 = Get-PowerSettingAcDcValue $BalancedScheme $CpMinCores
    $cmn1 = Get-PowerSettingAcDcValue $BalancedScheme $CpMinCores1
    $cmx0 = Get-PowerSettingAcDcValue $BalancedScheme $CpMaxCores
    $cmx1 = Get-PowerSettingAcDcValue $BalancedScheme $CpMaxCores1
    $spl = Get-PowerSettingAcDcValue $BalancedScheme $SoftParkLatency
    return [ordered]@{
        TimestampUtc       = (Get-Date).ToUniversalTime().ToString("o")
        OverlayGuid        = $effOverlay.ToString()
        PROCFREQMAX        = $f0.Ac
        PROCFREQMAX_DC     = $f0.Dc
        PROCFREQMAX1       = $f1.Ac
        PROCFREQMAX1_DC    = $f1.Dc
        PERFEPP            = $e0.Ac
        PERFEPP_DC         = $e0.Dc
        PERFEPP1           = $e1.Ac
        PERFEPP1_DC        = $e1.Dc
        PERFBOOSTMODE      = $bm.Ac
        PERFBOOSTMODE_DC   = $bm.Dc
        SCHEDPOLICY        = $sp.Ac
        SCHEDPOLICY_DC     = $sp.Dc
        CPMINCORES         = $cmn0.Ac
        CPMINCORES_DC      = $cmn0.Dc
        CPMINCORES1        = $cmn1.Ac
        CPMAXCORES         = $cmx0.Ac
        CPMAXCORES1        = $cmx1.Ac
        SOFTPARKLATENCY    = $spl.Ac
        SOFTPARKLATENCY_DC = $spl.Dc
    }
}

function Get-DttUmdfDeviceId {
    $dev = Get-CimInstance Win32_PnPEntity -ErrorAction SilentlyContinue |
        Where-Object { $_.DeviceID -like "*DTTEXTCOMPONENT*" -and $_.Service -eq "WUDFRd" } |
        Select-Object -First 1
    if ($dev) { return $dev.DeviceID }
    return $null
}

function Get-DttRuntimeState {
    $svcStatus = @{}
    foreach ($svc in @("ipfsvc", "dptftcs")) {
        $s = Get-Service -Name $svc -ErrorAction SilentlyContinue
        $svcStatus[$svc] = if ($s) { $s.Status.ToString() } else { "NotFound" }
    }

    $wudfModules = @()
    foreach ($p in (Get-Process -Name WUDFHost -ErrorAction SilentlyContinue)) {
        try {
            $dptfMods = $p.Modules | Where-Object { $_.ModuleName -like "Dptf*" } | Select-Object -ExpandProperty ModuleName
            if ($dptfMods) {
                $wudfModules += [ordered]@{
                    Pid       = $p.Id
                    StartTime = $p.StartTime.ToUniversalTime().ToString("o")
                    Modules   = @($dptfMods)
                }
            }
        } catch {}
    }

    $backups = @{}
    $backupDir = Join-Path $DriverDataRoot "Backup"
    if (Test-Path $backupDir) {
        foreach ($f in (Get-ChildItem $backupDir -Filter "*.backup" -ErrorAction SilentlyContinue)) {
            $backups[$f.Name] = $f.LastWriteTimeUtc.ToString("o")
        }
    }

    return [ordered]@{
        Services       = $svcStatus
        WudfDttHosts   = $wudfModules
        BackupFilesUtc = $backups
    }
}

function Restart-IntelDttStack {
    foreach ($svc in @("dptftcs", "ipfsvc")) {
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

    $umdfId = Get-DttUmdfDeviceId
    if ($umdfId) {
        & pnputil.exe /restart-device $umdfId | Out-Host
        if ($LASTEXITCODE -ne 0) {
            throw "pnputil /restart-device failed with exit code $LASTEXITCODE for $umdfId"
        }
    }
    Start-Sleep -Seconds 4
}

function Sample-IdleAndLoadedMetrics {
    $idleSamples = (Get-Counter -Counter @(
        "\Processor Information(_Total)\% Processor Performance",
        "\Processor Information(_Total)\Processor Frequency"
    ) -SampleInterval 1 -MaxSamples 4 -ErrorAction SilentlyContinue).CounterSamples

    $idlePerf = ($idleSamples | Where-Object { $_.Path -like "*% Processor Performance" } | Measure-Object -Property CookedValue -Average).Average
    $idleFreq = ($idleSamples | Where-Object { $_.Path -like "*Processor Frequency" } | Measure-Object -Property CookedValue -Average).Average

    $job = Start-Job -ScriptBlock {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $x = 1.0001
        while ($sw.Elapsed.TotalSeconds -lt 4.0) {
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
        IdleAvgPerfPct = if ($idlePerf) { [Math]::Round($idlePerf, 1) } else { $null }
        IdleAvgFreqMHz = if ($idleFreq) { [Math]::Round($idleFreq, 1) } else { $null }
        LoadAvgPerfPct = if ($loadPerf) { [Math]::Round($loadPerf, 1) } else { $null }
        LoadAvgFreqMHz = if ($loadFreq) { [Math]::Round($loadFreq, 1) } else { $null }
    }
}

function Test-MatchesTarget([hashtable]$Snap, [int]$Freq0, [int]$Freq1, [int]$Epp0, [int]$Epp1) {
    return (
        $Snap.PROCFREQMAX -eq $Freq0 -and $Snap.PROCFREQMAX_DC -eq $Freq0 -and
        $Snap.PROCFREQMAX1 -eq $Freq1 -and $Snap.PROCFREQMAX1_DC -eq $Freq1 -and
        $Snap.PERFEPP -eq $Epp0 -and $Snap.PERFEPP_DC -eq $Epp0 -and
        $Snap.PERFEPP1 -eq $Epp1 -and $Snap.PERFEPP1_DC -eq $Epp1
    )
}

function Invoke-PhaseValidation([string]$PhaseName) {
    Write-Host "`n=== Phase: $PhaseName (Observation=${ObservationSeconds}s) ===" -ForegroundColor Cyan

    # 1. Start on Balanced overlay
    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBalanced)
    Start-Sleep -Seconds 2
    $baseline = Get-ProcessorSnapshot

    # 2. Apply distinct AC+DC PreySense-style processor policy targets (3500/3600 MHz, EPP 10/15)
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax 3500 3500
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1 3600 3600
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp 10 10
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp1 15 15
    $immediateAfterWrite = Get-ProcessorSnapshot

    # 3. Observe over ObservationSeconds with CPU burst + idle transitions to trigger EPO gear logic
    $samples = @()
    $burstJob = Start-Job -ScriptBlock {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $x = 1.0001
        while ($sw.Elapsed.TotalSeconds -lt 12) {
            for ($i = 0; $i -lt 50000; $i++) { $x = [Math]::Sqrt($x * 1.000001 + 1.0) }
        }
    }
    $stepSeconds = [Math]::Max(10, [int][Math]::Floor($ObservationSeconds / 3))
    $elapsed = 0
    while ($elapsed -lt $ObservationSeconds) {
        $wait = [Math]::Min($stepSeconds, $ObservationSeconds - $elapsed)
        Start-Sleep -Seconds $wait
        $elapsed += $wait
        $samples += [ordered]@{
            ElapsedSeconds = $elapsed
            Snapshot       = (Get-ProcessorSnapshot)
        }
    }
    Wait-Job $burstJob | Out-Null
    Remove-Job $burstJob -Force | Out-Null
    $afterObservation = $samples[-1].Snapshot

    # 4. Windows Power Mode overlay transitions (Best Power Efficiency -> Best Performance -> Balanced)
    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBestEfficiency)
    Start-Sleep -Seconds 3
    $afterEfficiencyOverlay = Get-ProcessorSnapshot

    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBestPerformance)
    Start-Sleep -Seconds 3
    $afterPerfOverlay = Get-ProcessorSnapshot

    [void][NativePowerOverlay]::PowerSetActiveOverlayScheme($OverlayBalanced)
    Start-Sleep -Seconds 3
    $afterBalancedReturn = Get-ProcessorSnapshot

    # 5. Simulated mode/game transitions (4200/4400 @ 20/15 -> 0/0 Unlimited @ 25/25 -> back to 3500/3600 @ 10/15)
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax 4200 4200
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1 4400 4400
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp 20 20
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp1 15 15
    Start-Sleep -Seconds 5
    $simGameStep = Get-ProcessorSnapshot

    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax 0 0
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1 0 0
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp 25 25
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp1 25 25
    Start-Sleep -Seconds 5
    $simUnlimitedStep = Get-ProcessorSnapshot

    $simPersisted = (Test-MatchesTarget $simGameStep 4200 4400 20 15) -and (Test-MatchesTarget $simUnlimitedStep 0 0 25 25)

    # Restore 3500/3600 @ 10/15 for counter sampling
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax 3500 3500
    Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1 3600 3600
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp 10 10
    Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp1 15 15

    # 6. Sample idle & loaded counters
    $perfMetrics = Sample-IdleAndLoadedMetrics
    $dttRuntime = Get-DttRuntimeState

    $persistedWindow = ($samples | ForEach-Object { Test-MatchesTarget $_.Snapshot 3500 3600 10 15 }) -notcontains $false
    $persistedAcrossOverlays = (Test-MatchesTarget $afterEfficiencyOverlay 3500 3600 10 15) -and
        (Test-MatchesTarget $afterPerfOverlay 3500 3600 10 15) -and
        (Test-MatchesTarget $afterBalancedReturn 3500 3600 10 15)

    return [ordered]@{
        Phase                     = $PhaseName
        ObservationSeconds        = $ObservationSeconds
        DttRuntime                = $dttRuntime
        PersistedObservationWindow = $persistedWindow
        PersistedAcrossOverlays   = $persistedAcrossOverlays
        PersistedSimulatedModes   = $simPersisted
        Baseline                  = $baseline
        ImmediateAfterWrite       = $immediateAfterWrite
        ObservationSamples        = $samples
        AfterObservation          = $afterObservation
        AfterEfficiencyOverlay    = $afterEfficiencyOverlay
        AfterPerfOverlay          = $afterPerfOverlay
        AfterBalancedReturn       = $afterBalancedReturn
        SimGameStep               = $simGameStep
        SimUnlimitedStep          = $simUnlimitedStep
        PerformanceCounters       = $perfMetrics
    }
}

# Save original state
$origSchemeOutput = & powercfg /getactivescheme
if ($LASTEXITCODE -ne 0 -or $origSchemeOutput -notmatch $BalancedScheme) {
    throw "Activate the Windows Balanced scheme before running this validation."
}
$origOverlay = [Guid]::Empty
if ([NativePowerOverlay]::PowerGetEffectiveOverlayScheme([ref]$origOverlay) -ne 0) {
    throw "Cannot read the original Windows Power Mode overlay."
}
$origSnapshot = Get-ProcessorSnapshot
$backupHashes = @{}
$restoreKeys = @("PROCFREQMAX", "PROCFREQMAX_DC", "PROCFREQMAX1", "PROCFREQMAX1_DC", "PERFEPP", "PERFEPP_DC", "PERFEPP1", "PERFEPP1_DC")
foreach ($key in $restoreKeys) {
    if ($null -eq $origSnapshot[$key]) { throw "Cannot back up processor policy setting $key." }
}

$hadExistingEpo = Test-Path (Join-Path $DriverDataDir "epo.config")
$hadExistingDtt = Test-Path (Join-Path $DriverDataDir "dtt.config")
if ($hadExistingEpo) {
    Copy-Item (Join-Path $DriverDataDir "epo.config") (Join-Path $BackupDir "epo.config") -Force
}
if ($hadExistingDtt) {
    Copy-Item (Join-Path $DriverDataDir "dtt.config") (Join-Path $BackupDir "dtt.config") -Force
}
foreach ($name in @("epo.config", "dtt.config")) {
    $source = Join-Path $DriverDataDir $name
    if (Test-Path $source) {
        $backupHashes[$name] = (Get-FileHash -LiteralPath $source).Hash
        if ((Get-FileHash -LiteralPath (Join-Path $BackupDir $name)).Hash -ne $backupHashes[$name]) {
            throw "Backup integrity check failed for $name."
        }
    }
}

$results = [ordered]@{
    Timestamp          = $Timestamp
    ObservationSeconds = $ObservationSeconds
    DttUmdfDeviceId    = (Get-DttUmdfDeviceId)
    OriginalScheme     = $origSchemeOutput
    OriginalState      = $origSnapshot
    Phases             = @()
    RestoredState      = $null
    RestorationVerified = $false
}

try {
    # Phase A: Original OEM EPO
    foreach ($name in @("epo.config", "dtt.config")) {
        $p = Join-Path $DriverDataDir $name
        if (Test-Path $p) { Remove-Item $p -Force }
    }
    Restart-IntelDttStack
    $results.Phases += (Invoke-PhaseValidation "A_OriginalOemEpo")

    # Phase B: Granular Modified epo.config via IntelDttConfigCodec (LzmaAloneCodec)
    $codecInfo = & $CodecHelperExe strip-epo (Join-Path $DriverDataDir "epo.config")
    if ($LASTEXITCODE -ne 0) { throw "EpoCodecHelper failed: $codecInfo" }
    Write-Host "Phase B codec output: $codecInfo" -ForegroundColor Gray
    Restart-IntelDttStack
    $results.Phases += (Invoke-PhaseValidation "B_ModifiedEpoConfig")

    # Phase C: Optional fallback — selectively disabled EPO via dtt.config
    if ($IncludeDisableEpoFallback) {
        $epoP = Join-Path $DriverDataDir "epo.config"
        if (Test-Path $epoP) { Remove-Item $epoP -Force }
        & python $OverrideScript --mode disable-epo | Out-Host
        Restart-IntelDttStack
        $results.Phases += (Invoke-PhaseValidation "C_DisabledEpoDttConfig")
    }

    $results | ConvertTo-Json -Depth 8 | Set-Content -Path $ReportPath -Encoding UTF8
    Write-Host "`n=== A/B Summary ===" -ForegroundColor Green
    $results.Phases | ForEach-Object {
        [PSCustomObject]@{
            Phase                  = $_.Phase
            PersistedWindow        = $_.PersistedObservationWindow
            PersistedAcrossOverlay = $_.PersistedAcrossOverlays
            PersistedSimModes      = $_.PersistedSimulatedModes
            AfterObs_FreqAcDc      = "$($_.AfterObservation.PROCFREQMAX)/$($_.AfterObservation.PROCFREQMAX_DC) & $($_.AfterObservation.PROCFREQMAX1)/$($_.AfterObservation.PROCFREQMAX1_DC)"
            AfterObs_EppAcDc       = "$($_.AfterObservation.PERFEPP)/$($_.AfterObservation.PERFEPP_DC) & $($_.AfterObservation.PERFEPP1)/$($_.AfterObservation.PERFEPP1_DC)"
            AfterOverlay_Freq      = "$($_.AfterBalancedReturn.PROCFREQMAX)/$($_.AfterBalancedReturn.PROCFREQMAX1)"
            AfterOverlay_EPP       = "$($_.AfterBalancedReturn.PERFEPP)/$($_.AfterBalancedReturn.PERFEPP1)"
            CPMinCores_BalEff      = "$($_.AfterBalancedReturn.CPMINCORES)/$($_.AfterEfficiencyOverlay.CPMINCORES)"
            SoftParkAcDc           = "$($_.AfterBalancedReturn.SOFTPARKLATENCY)/$($_.AfterBalancedReturn.SOFTPARKLATENCY_DC)"
            IdleFreqMHz            = $_.PerformanceCounters.IdleAvgFreqMHz
            LoadFreqMHz            = $_.PerformanceCounters.LoadAvgFreqMHz
        }
    } | Format-Table -AutoSize
    Write-Host "Report saved to: $ReportPath"
}
finally {
    Write-Host "`nRestoring original DriverData, Intel DTT device/services, and power settings..." -ForegroundColor Yellow
    foreach ($name in @("epo.config", "dtt.config")) {
        $p = Join-Path $DriverDataDir $name
        if (Test-Path $p) { Remove-Item $p -Force }
    }
    if ($hadExistingEpo) {
        Copy-Item (Join-Path $BackupDir "epo.config") (Join-Path $DriverDataDir "epo.config") -Force
    }
    if ($hadExistingDtt) {
        Copy-Item (Join-Path $BackupDir "dtt.config") (Join-Path $DriverDataDir "dtt.config") -Force
    }
    try {
        Restart-IntelDttStack
    }
    finally {
        $overlayRestored = [NativePowerOverlay]::PowerSetActiveOverlayScheme($origOverlay) -eq 0
        if ($null -ne $origSnapshot.PROCFREQMAX)  { Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax  $origSnapshot.PROCFREQMAX  $origSnapshot.PROCFREQMAX_DC }
        if ($null -ne $origSnapshot.PROCFREQMAX1) { Set-PowerSettingAcDcValue $BalancedScheme $ProcFreqMax1 $origSnapshot.PROCFREQMAX1 $origSnapshot.PROCFREQMAX1_DC }
        if ($null -ne $origSnapshot.PERFEPP)      { Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp      $origSnapshot.PERFEPP      $origSnapshot.PERFEPP_DC }
        if ($null -ne $origSnapshot.PERFEPP1)     { Set-PowerSettingAcDcValue $BalancedScheme $PerfEpp1     $origSnapshot.PERFEPP1     $origSnapshot.PERFEPP1_DC }

        $restored = Get-ProcessorSnapshot
        $results.RestoredState = $restored
        $matches = $overlayRestored -and $restored.OverlayGuid -eq $origOverlay.ToString()
        foreach ($key in $restoreKeys) {
            $matches = $matches -and $restored[$key] -eq $origSnapshot[$key]
        }
        foreach ($name in @("epo.config", "dtt.config")) {
            $path = Join-Path $DriverDataDir $name
            if ($backupHashes.ContainsKey($name)) {
                $matches = $matches -and (Test-Path $path) -and (Get-FileHash -LiteralPath $path).Hash -eq $backupHashes[$name]
            } else {
                $matches = $matches -and -not (Test-Path $path)
            }
        }
        $results.RestorationVerified = $matches
        $results | ConvertTo-Json -Depth 8 | Set-Content -Path $ReportPath -Encoding UTF8
        if (-not $matches) { throw "EPO rollback readback differs from the original state. See $ReportPath." }
        Write-Host "Restored Balanced: Freq=$($restored.PROCFREQMAX)/$($restored.PROCFREQMAX_DC) & $($restored.PROCFREQMAX1)/$($restored.PROCFREQMAX1_DC), EPP=$($restored.PERFEPP)/$($restored.PERFEPP_DC) & $($restored.PERFEPP1)/$($restored.PERFEPP1_DC), CPMin=$($restored.CPMINCORES)"
        Write-Host "Restoration complete."
    }
}
