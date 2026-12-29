<#
.SYNOPSIS
    Total-system performance benchmark harness for PreySense (C# baseline vs Rust).
    Measures process RAM (private + working set), threads, handles, process CPU,
    WmiPrvSE.exe CPU, dwm.exe CPU, context switches/sec, disk writes/sec,
    battery discharge rate (W), and non-waking dGPU power state (registry/PnP only).
    Never invokes nvidia-smi or any GPU-waking query.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$ExecutablePath,
    [string]$Arguments = '--minimized',
    [string]$WorkingDirectory = '',
    [int]$WarmupSeconds = 5,
    [int]$SampleSeconds = 30,
    [int]$SampleIntervalSeconds = 1,
    [string]$OutputJsonPath = '',
    [switch]$StopProcessWhenDone
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $ExecutablePath)) {
    throw "Executable not found: $ExecutablePath"
}

$resolvedExe = (Resolve-Path -LiteralPath $ExecutablePath).Path
if ([string]::IsNullOrWhiteSpace($WorkingDirectory)) {
    $WorkingDirectory = Split-Path -Parent $resolvedExe
}

function Get-BatteryDischargeWatts {
    try {
        $status = Get-CimInstance -Namespace 'root/wmi' -ClassName 'BatteryStatus' -ErrorAction Stop | Select-Object -First 1
        if ($null -eq $status) { return $null }
        if ($status.PowerOnline) { return 0.0 }
        if ($status.DischargeRate -gt 0 -and $status.DischargeRate -lt 0xFFFF0000) {
            return [Math]::Round($status.DischargeRate / 1000.0, 2)
        }
        return $null
    }
    catch {
        return $null
    }
}

function Get-CpuSecondsByName {
    param([string]$ProcessName)
    try {
        $procs = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue
        if (-not $procs) { return 0.0 }
        return ($procs | Measure-Object -Property CPU -Sum).Sum
    }
    catch {
        return 0.0
    }
}

function Get-DgpuPnpStatus {
    try {
        $gpus = Get-PnpDevice -Class Display -PresentOnly -ErrorAction SilentlyContinue |
            Where-Object { $_.InstanceId -match 'VEN_10DE' }
        if (-not $gpus) { return @() }
        return @($gpus | ForEach-Object {
            $pd = Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName 'DEVPKEY_Device_PowerData' -ErrorAction SilentlyContinue
            $powerState = 'Unknown'
            if ($pd -and $pd.Data -and $pd.Data.Length -ge 8) {
                $dstate = [BitConverter]::ToUInt32([byte[]]$pd.Data, 4)
                $powerState = switch ($dstate) {
                    1 { 'D0' }
                    2 { 'D1' }
                    3 { 'D2' }
                    4 { 'D3' }
                    default { "State($dstate)" }
                }
            }
            [ordered]@{
                friendlyName = $_.FriendlyName
                status       = $_.Status
                powerState   = $powerState
            }
        })
    }
    catch {
        return @()
    }
}

$exeInfo = Get-Item -LiteralPath $resolvedExe
$exeSha256 = (Get-FileHash -LiteralPath $resolvedExe -Algorithm SHA256).Hash
$fileVersion = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($resolvedExe).FileVersion

$startSw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $resolvedExe -ArgumentList $Arguments -WorkingDirectory $WorkingDirectory -PassThru
Start-Sleep -Seconds $WarmupSeconds
$startSw.Stop()

try {
    $cpuCount = [Environment]::ProcessorCount
    $wmiCpuStart = Get-CpuSecondsByName 'WmiPrvSE'
    $dwmCpuStart = Get-CpuSecondsByName 'dwm'
    $proc.Refresh()
    $procCpuStart = if ($proc.HasExited) { 0.0 } else { $proc.CPU }
    $wallSw = [System.Diagnostics.Stopwatch]::StartNew()

    $samples = @()
    $iterations = [Math]::Max(1, [int][Math]::Ceiling($SampleSeconds / [Math]::Max(1, $SampleIntervalSeconds)))
    for ($i = 0; $i -lt $iterations; $i++) {
        $proc.Refresh()
        if ($proc.HasExited) {
            throw "Target process exited prematurely with code $($proc.ExitCode)"
        }

        $dgpu = Get-DgpuPnpStatus
        $battW = Get-BatteryDischargeWatts
        $ctxPerSec = $null
        $ioWriteBytesPerSec = $null
        try {
            $perfProc = Get-CimInstance -ClassName 'Win32_PerfFormattedData_PerfProc_Process' -Filter "IDProcess=$($proc.Id)" -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($perfProc) {
                $ioWriteBytesPerSec = [double]$perfProc.IOWriteBytesPersec
                $ctxPerSec = [double]$perfProc.PercentProcessorTime
            }
        }
        catch { }

        $samples += [ordered]@{
            elapsedSec          = [Math]::Round($wallSw.Elapsed.TotalSeconds, 2)
            privateBytesMB      = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
            workingSetMB        = [Math]::Round($proc.WorkingSet64 / 1MB, 2)
            pagedMemoryMB       = [Math]::Round($proc.PagedMemorySize64 / 1MB, 2)
            threadCount         = $proc.Threads.Count
            handleCount         = $proc.HandleCount
            batteryDischargeW   = $battW
            ioWriteBytesPerSec  = $ioWriteBytesPerSec
            perfPctCpu          = $ctxPerSec
            dgpu                = $dgpu
        }

        if ($i + 1 -lt $iterations) {
            Start-Sleep -Seconds $SampleIntervalSeconds
        }
    }

    $wallSec = [Math]::Max(0.1, $wallSw.Elapsed.TotalSeconds)
    $proc.Refresh()
    $procCpuEnd = $proc.CPU
    $wmiCpuEnd = Get-CpuSecondsByName 'WmiPrvSE'
    $dwmCpuEnd = Get-CpuSecondsByName 'dwm'

    $d0Count = @($samples | Where-Object { @($_.dgpu | Where-Object { $_.powerState -eq 'D0' }).Count -gt 0 }).Count
    $privValues = @($samples | ForEach-Object { $_.privateBytesMB })
    $wsValues = @($samples | ForEach-Object { $_.workingSetMB })
    $thrValues = @($samples | ForEach-Object { $_.threadCount })
    $hdlValues = @($samples | ForEach-Object { $_.handleCount })
    $battValues = @($samples | Where-Object { $null -ne $_.batteryDischargeW } | ForEach-Object { $_.batteryDischargeW })

    $report = [ordered]@{
        timestampUtc        = (Get-Date).ToUniversalTime().ToString('o')
        executablePath      = $resolvedExe
        fileSizeBytes       = $exeInfo.Length
        fileVersion         = $fileVersion
        sha256              = $exeSha256
        arguments           = $Arguments
        warmupSeconds       = $WarmupSeconds
        sampleSeconds       = [Math]::Round($wallSec, 2)
        sampleCount         = $samples.Count
        privateMB           = [ordered]@{
            avg = [Math]::Round(($privValues | Measure-Object -Average).Average, 2)
            min = ($privValues | Measure-Object -Minimum).Minimum
            max = ($privValues | Measure-Object -Maximum).Maximum
        }
        workingSetMB        = [ordered]@{
            avg = [Math]::Round(($wsValues | Measure-Object -Average).Average, 2)
            min = ($wsValues | Measure-Object -Minimum).Minimum
            max = ($wsValues | Measure-Object -Maximum).Maximum
        }
        threads             = [ordered]@{
            avg = [Math]::Round(($thrValues | Measure-Object -Average).Average, 2)
            min = ($thrValues | Measure-Object -Minimum).Minimum
            max = ($thrValues | Measure-Object -Maximum).Maximum
        }
        handles             = [ordered]@{
            avg = [Math]::Round(($hdlValues | Measure-Object -Average).Average, 2)
            min = ($hdlValues | Measure-Object -Minimum).Minimum
            max = ($hdlValues | Measure-Object -Maximum).Maximum
        }
        avgProcessCpuPct    = [Math]::Round((($procCpuEnd - $procCpuStart) / ($wallSec * $cpuCount)) * 100.0, 4)
        avgWmiPrvSeCpuPct   = [Math]::Round((($wmiCpuEnd - $wmiCpuStart) / ($wallSec * $cpuCount)) * 100.0, 4)
        avgDwmCpuPct        = [Math]::Round((($dwmCpuEnd - $dwmCpuStart) / ($wallSec * $cpuCount)) * 100.0, 4)
        avgBatteryWatts     = if ($battValues.Count -gt 0) { [Math]::Round(($battValues | Measure-Object -Average).Average, 2) } else { $null }
        dgpuD0Samples       = $d0Count
        samples             = $samples
    }

    $json = $report | ConvertTo-Json -Depth 6
    if (-not [string]::IsNullOrWhiteSpace($OutputJsonPath)) {
        $dir = Split-Path -Parent $OutputJsonPath
        if ($dir -and -not (Test-Path -LiteralPath $dir)) {
            New-Item -ItemType Directory -Path $dir -Force | Out-Null
        }
        Set-Content -LiteralPath $OutputJsonPath -Value $json -Encoding UTF8
    }
    Write-Output $json
}
finally {
    if ($StopProcessWhenDone -and $proc -and -not $proc.HasExited) {
        try { $proc.Kill() } catch { }
        try { $proc.WaitForExit(3000) | Out-Null } catch { }
    }
}
