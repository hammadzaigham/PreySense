<#
.SYNOPSIS
    Standalone PreySense hardware research collector.

.DESCRIPTION
    Collects system identity, CPU/GPU/chipset/PCI IDs, ACPI tables, Acer WMI
    classes and safe read-only capabilities, EC discovery, fan capabilities
    (with optional -MeasureFans opt-in), CPU/GPU power & MUX capabilities,
    display EDID & refresh rates, keyboard lighting, battery controls, and
    PreySenseDriver status.

    Outputs a timestamped PreySense-HardwareReport-<timestamp>/ directory and
    one ZIP archive for manual sharing. Requires Administrator privileges.

.PARAMETER OutputRoot
    Parent directory where the timestamped report directory and ZIP archive
    will be created. Defaults to the current working directory.

.PARAMETER MeasureFans
    Opt-in switch. Set both fans to OEM Auto before running. The test saves
    the operating mode and available CoolBoost state, temporarily sets fans
    to Max, and samples CPU/GPU fan RPMs until stabilized or timeout. It
    attempts to restore Auto, the saved operating mode, and CoolBoost.
    Never runs by default.

.PARAMETER ValidateCompassBoost
    PHN16-71 BIOS V1.20 / EC 1.05 only. Separately opt in to a short,
    conservative OEM WMI Custom percentage test with readback and Auto restoration.

.PARAMETER FanSampleTimeoutSeconds
    Maximum seconds to sample fan RPMs when -MeasureFans is specified.
    Defaults to 20 seconds.

#>
[CmdletBinding()]
param(
    [Parameter()]
    [string]$OutputRoot = (Get-Location).Path,

    [Parameter()]
    [switch]$MeasureFans,
    [Parameter()]
    [switch]$ValidateCompassBoost,

    [switch]$AcquireOfficialFirmware,

    [switch]$IncludeComparisonFirmware,
    [switch]$IncludeUnrecognizedFirmware,

    [Parameter()]
    [ValidateRange(5, 60)]
    [int]$FanSampleTimeoutSeconds = 20,

    [Parameter(DontShow)]
    [switch]$ElevationRequested
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Continue'
if ($MeasureFans -and $ValidateCompassBoost) { throw 'Run the Max and Compass boost validations separately.' }

#region Redaction & Logging Helpers

$script:SensitiveLiterals = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
foreach ($candidate in @($env:USERNAME, $env:COMPUTERNAME, $env:USERDOMAIN)) {
    if (-not [string]::IsNullOrWhiteSpace($candidate) -and $candidate.Length -ge 2) {
        [void]$script:SensitiveLiterals.Add($candidate)
    }
}

function Add-SensitiveLiteral {
    param([string]$Value)
    if (-not [string]::IsNullOrWhiteSpace($Value) -and $Value.Trim().Length -ge 4) {
        $trimmed = $Value.Trim()
        if ($trimmed -notin @('Default string', 'To be filled by O.E.M.', 'None', 'N/A', '00000000-0000-0000-0000-000000000000')) {
            [void]$script:SensitiveLiterals.Add($trimmed)
        }
    }
}

function Protect-RedactedText {
    param([AllowNull()][string]$Text)
    if ([string]::IsNullOrEmpty($Text)) {
        return $Text
    }

    $result = $Text

    # Redact Windows user profile paths (plain and JSON-escaped, e.g. C:\Users\alice\... -> C:\Users\<REDACTED>\...)
    $result = [regex]::Replace($result, '(?i)([A-Z]:\\{1,2}Users\\{1,2})([^\\/:*?"<>|\r\n]+)', '$1<REDACTED>')
    $result = [regex]::Replace($result, '(?i)([A-Z]:/Users/)([^/:*?"<>|\r\n]+)', '$1<REDACTED>')

    # Redact raw Windows device interface instance segments (e.g. \\?\hid#enek5130&col03#5&...#{guid})
    $result = [regex]::Replace($result, '(?i)((?:\\\\|\\\\\\\\)\?\\{1,2}[A-Za-z0-9_]+#[^#\r\n]+#)([^#\r\n]+)(#)', '$1<INSTANCE_REDACTED>$3')

    # Redact 3-segment PnP device instance IDs (preserving 2-segment HardwareIDs and registry paths)
    $result = [regex]::Replace($result, '(?i)(?<![\\A-Za-z0-9_])((?:HID|USB|ACPI|PCI|DISPLAY|SWD|HDAUDIO|BTH|BTHENUM)\\{1,2}[^\\"\s\r\n]+\\{1,2})([^\\"\s\r\n,;)\]]+)', '$1<INSTANCE_REDACTED>')

    # Redact UNC hostnames (JSON-escaped and plain, without matching JSON-escaped local paths)
    $result = [regex]::Replace($result, '(?<=^|[\s"''(\[=])\\\\\\\\([A-Za-z0-9._-]+)\\\\', '\\\\<REDACTED_HOST>\\')
    $result = [regex]::Replace($result, '(?<=^|[\s"''(\[=])\\\\([A-Za-z0-9._-]+)\\(?!\\)', '\\<REDACTED_HOST>\')

    # Redact IPv4 addresses (excluding version-like 0.0.0.0 / 127.0.0.1 is still safe to redact)
    $result = [regex]::Replace($result, '\b(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)\b', '<REDACTED_IP>')

    # Redact MAC addresses without matching 6-byte slices inside longer hex dumps (e.g. ERM4/XRAM dumps)
    $result = [regex]::Replace($result, '(?<![0-9A-Fa-f][:-])\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b(?![:-][0-9A-Fa-f])', '<REDACTED_MAC>')

    # Redact UUIDs
    $result = [regex]::Replace($result, '\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\b', '<REDACTED_UUID>')

    # Redact collected sensitive literals (username, computername, discovered serials)
    foreach ($lit in $script:SensitiveLiterals) {
        if ($lit.Length -ge 3) {
            $escaped = [regex]::Escape($lit)
            $result = [regex]::Replace($result, "(?i)(?<![A-Za-z0-9_])$escaped(?![A-Za-z0-9_])", '<REDACTED>')
        }
    }

    return $result
}

function Format-NvidiaSmiRow {
    param([string]$Row)

    # Five hexadecimal byte groups can look like an IPv4 address to the redactor.
    $columns = $Row.Trim() -split ',\s*', 3
    if ($columns.Count -eq 3 -and $columns[1] -match '^(?:[0-9A-Fa-f]{2}\.){4}[0-9A-Fa-f]{2}$') {
        $columns[1] = $columns[1].Replace('.', '-')
        return $columns -join ', '
    }
    return $Row.Trim()
}

function Write-CollectorLog {
    param(
        [string]$Level,
        [string]$Message
    )
    $ts = Get-Date -Format 'yyyy-MM-dd HH:mm:ss.fff'
    $safeMsg = Protect-RedactedText -Text $Message
    $line = "[$ts] [$Level] $safeMsg"
    $script:LogEntries.Add($line)
}

function Write-SafeJson {
    param(
        [Parameter(Mandatory)][object]$Data,
        [Parameter(Mandatory)][string]$Path,
        [int]$Depth = 12
    )
    $json = $Data | ConvertTo-Json -Depth $Depth
    $safeJson = Protect-RedactedText -Text $json
    [System.IO.File]::WriteAllText($Path, $safeJson, [System.Text.UTF8Encoding]::new($false))
}

function New-ProbeResult {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][ValidateSet('supported', 'unsupported', 'unavailable', 'unverified', 'failed')][string]$Status,
        [string]$Detail = '',
        [string]$Source = '',
        [object]$Data = $null,
        [string]$Error = $null
    )
    $obj = [ordered]@{
        name   = $Name
        status = $Status
        detail = $Detail
        source = $Source
    }
    if ($null -ne $Data) {
        $obj['data'] = $Data
    }
    if (-not [string]::IsNullOrWhiteSpace($Error)) {
        $obj['error'] = $Error
    }
    return [PSCustomObject]$obj
}

function Test-IsAdministrator {
    try {
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        $principal = [Security.Principal.WindowsPrincipal]::new($identity)
        return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    }
    catch {
        return $false
    }
}

$OutputRoot = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputRoot)
if (-not (Test-IsAdministrator)) {
    if ($ElevationRequested) {
        throw 'Hardware collection requires an elevated Administrator session.'
    }

    $hostExe = if ($PSVersionTable.PSEdition -eq 'Core') { 'pwsh.exe' } else { 'powershell.exe' }
    # Preserve trailing backslashes before the closing native argument quote.
    $outputArgument = $OutputRoot -replace '(\\+)$', '$1$1'
    $arguments = "-NoProfile -File `"$PSCommandPath`" -OutputRoot `"$outputArgument`" -ElevationRequested"
    if ($MeasureFans) {
        $arguments += " -MeasureFans -FanSampleTimeoutSeconds $FanSampleTimeoutSeconds"
    }
    if ($ValidateCompassBoost) { $arguments += ' -ValidateCompassBoost' }
    if ($AcquireOfficialFirmware) { $arguments += " -AcquireOfficialFirmware" }
    if ($IncludeComparisonFirmware) { $arguments += " -IncludeComparisonFirmware" }
    if ($IncludeUnrecognizedFirmware) { $arguments += " -IncludeUnrecognizedFirmware" }
    try {
        $child = Start-Process -FilePath (Join-Path $PSHOME $hostExe) -ArgumentList $arguments -Verb RunAs -Wait -PassThru -ErrorAction Stop
    }
    catch {
        throw "Administrator elevation failed. Approve the Windows UAC prompt or open PowerShell as Administrator and retry. $($_.Exception.Message)"
    }
    if ($child.ExitCode -ne 0) {
        throw "The elevated hardware collector failed (exit code $($child.ExitCode)). Run from an Administrator PowerShell window to see its error output."
    }
    Write-Host "Hardware collection complete. Find the report ZIP in $OutputRoot."
    return
}

$ScriptVersion = '1.3.2'
$Timestamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
$ReportName = "PreySense-HardwareReport-$Timestamp"

if (-not (Test-Path -LiteralPath $OutputRoot)) {
    New-Item -ItemType Directory -Path $OutputRoot -ErrorAction Stop | Out-Null
}
$ResolvedOutputRoot = (Resolve-Path -LiteralPath $OutputRoot).Path
$ReportDir = Join-Path $ResolvedOutputRoot $ReportName
$ZipPath = "$ReportDir.zip"

$AcpiDir = Join-Path $ReportDir 'acpi'
$FirmwareDir = Join-Path $ReportDir 'firmware'
$LogsDir = Join-Path $ReportDir 'logs'

foreach ($dir in @($ReportDir, $AcpiDir, $FirmwareDir, $LogsDir)) {
    New-Item -ItemType Directory -Path $dir -ErrorAction Stop | Out-Null
}

$LogPath = Join-Path $LogsDir 'collector.log'
$script:LogEntries = [System.Collections.Generic.List[string]]::new()

function Get-SafeCim {
    param(
        [Parameter(Mandatory)][string]$ClassName,
        [string]$Namespace = 'root\cimv2',
        [string]$Filter = $null,
        [string[]]$Property = '*'
    )
    $params = @{
        ClassName   = $ClassName
        Property    = $Property
        Namespace   = $Namespace
        ErrorAction = 'Stop'
    }
    if (-not [string]::IsNullOrWhiteSpace($Filter)) {
        $params['Filter'] = $Filter
    }
    return @(Get-CimInstance @params)
}

function ConvertFrom-AcerFanTable {
    param([byte[]]$table132, $SystemInfo, [uint16]$chipId)
    if ($null -eq $table132 -or $table132.Length -ne 132) { return }
    $isCompass = $SystemInfo.computerSystem.model -match '^(Predator\s+)?PHN16-71$' -and
        $SystemInfo.bios.smbiosBiosVersion -match '^V?1\.20$' -and $SystemInfo.ecVersion -match '^1\.(05|5)$' -and $chipId -eq 0x5570
    $isEmira = $SystemInfo.computerSystem.model -match '^(Predator\s+)?PH16-73$' -and
        $SystemInfo.bios.smbiosBiosVersion -match '^V?1\.53$' -and $SystemInfo.ecVersion -match '^1\.(05|5)$' -and $chipId -eq 0x5570
    # Decode the shared ZGRB-E layout for the qualified model/board pair.
    # Preserve the existing PH16-71 read-only fallback for missing board metadata.
    $isDiscovery = $SystemInfo.ecVersion -match '^1\.(06|6)$' -and $chipId -eq 0x5570 -and
        (($SystemInfo.computerSystem.model -match '^(Predator\s+)?PH16-71$' -and
          ($null -eq $SystemInfo.baseBoard -or [string]::IsNullOrWhiteSpace([string]$SystemInfo.baseBoard.product) -or
           [string]$SystemInfo.baseBoard.product -eq 'Discovery_RTX')) -or
         ($SystemInfo.computerSystem.model -match '^(Predator\s+)?PH18-71$' -and
          [string]$SystemInfo.baseBoard.product -eq 'EQS_RTX'))
    $recordSize = if ($isCompass -or $isDiscovery) { 10 } else { 11 }
    $stageCount = if ($isCompass -or $isEmira) { 11 } else { 12 }
    $stages = New-Object System.Collections.Generic.List[object]
    $recordBytes = $recordSize * $stageCount
    $validStages = $recordBytes -eq 132 -or $isDiscovery -or @($table132[$recordBytes..131] | Where-Object { $_ -ne 0 }).Count -eq 0
    for ($i = 0; $validStages -and $i -lt $stageCount; $i++) {
        $p = $i * $recordSize
        if ($table132[$p] -ne $i) { $validStages = $false; break }
        $cpuRpm = ([int]$table132[$p + 6] * 256) + [int]$table132[$p + 7]
        $gpuRpm = ([int]$table132[$p + 8] * 256) + [int]$table132[$p + 9]
        $stages.Add([ordered]@{
            index        = $i
            cpuRiseC     = [int]$table132[$p + 2]
            cpuFallC     = [int]$table132[$p + 3]
            gpuRiseC     = [int]$table132[$p + 4]
            gpuFallC     = [int]$table132[$p + 5]
            cpuTargetRpm = $cpuRpm
            gpuTargetRpm = $gpuRpm
        })
    }
    if ($validStages) {
        return [ordered]@{
            recordSizeBytes = $recordSize
            terminalCpuTargetRpm = $stages[$stageCount - 1].cpuTargetRpm
            terminalGpuTargetRpm = $stages[$stageCount - 1].gpuTargetRpm
            maxCpuRpm = if ($stageCount -eq 12) { $stages[11].cpuTargetRpm } else { $null }
            maxGpuRpm = if ($stageCount -eq 12) { $stages[11].gpuTargetRpm } else { $null }
            stages    = $stages.ToArray()
        }
    }
}

function Read-AcerGamingSensor {
    param([byte]$SensorId, [object]$Unavailable = $null)

    $inputValue = 0x01 -bor ([uint64]$SensorId -shl 8)
    $probe = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingSysInfo' -InputValue $inputValue
    if (-not $probe.ok) { return $Unavailable }

    return [int](($probe.outputU64 -shr 8) -band 0xFFFF)
}

function Invoke-CompassBoostValidation {
    param($Identity, $Gaming)

    $result = [ordered]@{ status = 'skipped'; detail = $null; startingMode = $null; before = $null; after = $null;
        writes = @(); readback = $null; samples = @(); restoration = $null }
    if ($Identity.computerSystem.model -notmatch '^(Predator\s+)?PHN16-71$' -or
        $Identity.bios.smbiosBiosVersion -notmatch '^V?1\.20$' -or $Identity.ecVersion -notmatch '^1\.(05|5)$') {
        $result.detail = 'Requires PHN16-71 BIOS V1.20 / EC 1.05.'
        return $result
    }
    if (Get-Process -Name 'PreySense*', 'PredatorSense*', 'NitroSense*' -ErrorAction SilentlyContinue) {
        $result.detail = 'Exit other fan controllers before running this test.'
        return $result
    }
    foreach ($method in 'SetGamingFanBehavior', 'GetGamingFanBehavior', 'SetGamingFanSpeed', 'GetGamingFanSpeed') {
        if ($Gaming.methods -notcontains $method) {
            $result.detail = "Required Acer WMI method is missing: $method."
            return $result
        }
    }
    function Test-CompassAcPower {
        @(Get-CimInstance -Namespace 'root\wmi' -ClassName 'BatteryStatus' -ErrorAction SilentlyContinue |
            Where-Object { $_.PowerOnline }).Count -gt 0
    }
    if (-not (Test-CompassAcPower)) {
        $result.detail = 'AC power could not be confirmed.'
        return $result
    }

    function Read-CompassFanState {
        $cpu = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingFanBehavior' -InputValue 1
        $gpu = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingFanBehavior' -InputValue 8
        $mode = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x0B
        [ordered]@{
            cpuBehavior = $(if ($cpu.ok) { ($cpu.outputU64 -shr 8) -band 3 })
            gpuBehavior = $(if ($gpu.ok) { ($gpu.outputU64 -shr 14) -band 3 })
            mode = $(if ($mode.ok) { ($mode.outputU64 -shr 8) -band 0xFF })
        }
    }
    function Read-CompassFanSample {
        [ordered]@{
            cpuRpm = Read-AcerGamingSensor -SensorId 0x02
            gpuRpm = Read-AcerGamingSensor -SensorId 0x06
            cpuC = Read-AcerGamingSensor -SensorId 0x01
            gpuC = Read-AcerGamingSensor -SensorId 0x0A
        }
    }
    function Test-CompassFanSample($sample) {
        $sample.cpuC -gt 0 -and $sample.cpuC -lt 75 -and $sample.gpuC -gt 0 -and $sample.gpuC -lt 75 -and
            $null -ne $sample.cpuRpm -and $sample.cpuRpm -le 10000 -and
            $null -ne $sample.gpuRpm -and $sample.gpuRpm -le 10000
    }
    $result.before = Read-CompassFanState
    $result.startingMode = $result.before.mode
    $baseline = Read-CompassFanSample
    $result.samples += [ordered]@{ phase = 'auto'; values = $baseline }
    if ($result.before.cpuBehavior -ne 1 -or $result.before.gpuBehavior -ne 1 -or
        $result.startingMode -notin 0, 1, 4, 5, 6 -or -not (Test-CompassFanSample $baseline)) {
        $result.detail = 'Both fans must read back Auto, with a known performance mode and valid cool telemetry.'
        return $result
    }

    try {
        foreach ($command in @(
            @{ method = 'SetGamingFanBehavior'; value = 0xC30009 },
            @{ method = 'SetGamingFanSpeed'; value = 0x0A01 },
            @{ method = 'SetGamingFanSpeed'; value = 0x0A04 })) {
            $response = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName $command.method -InputValue $command.value
            $result.writes += $response
            if (-not $response.ok) { throw "$($command.method) failed; see the recorded WMI result." }
        }
        $result.readback = [ordered]@{
            state = Read-CompassFanState
            cpu = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingFanSpeed' -InputValue 1
            gpu = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingFanSpeed' -InputValue 4
        }
        if ($result.readback.state.cpuBehavior -ne 3 -or $result.readback.state.gpuBehavior -ne 3 -or
            $result.readback.state.mode -ne $result.startingMode -or
            -not $result.readback.cpu.ok -or (($result.readback.cpu.outputU64 -shr 8) -band 0xFF) -ne 10 -or
            -not $result.readback.gpu.ok -or (($result.readback.gpu.outputU64 -shr 8) -band 0xFF) -ne 10) {
            throw 'Custom behavior or requested percentages did not verify.'
        }
        for ($i = 0; $i -lt 5; $i++) {
            $sample = Read-CompassFanSample
            $result.samples += [ordered]@{ phase = 'custom'; values = $sample }
            $state = Read-CompassFanState
            if (-not (Test-CompassFanSample $sample) -or -not (Test-CompassAcPower) -or $state.mode -ne $result.startingMode -or
                $state.cpuBehavior -ne 3 -or $state.gpuBehavior -ne 3 -or
                ($baseline.cpuRpm -gt 500 -and $sample.cpuRpm -lt $baseline.cpuRpm - 500) -or
                ($baseline.gpuRpm -gt 500 -and $sample.gpuRpm -lt $baseline.gpuRpm - 500)) {
                throw 'Telemetry, temperatures, RPM, AC power, or fan ownership left the test envelope.'
            }
            if ($i -lt 4) { Start-Sleep -Seconds 1 }
        }
        $result.status = 'sampled'
        $result.detail = '10% OEM Custom request verified. Compare tachometer samples with the Auto baseline.'
    }
    catch {
        $result.status = 'failed'
        $result.detail = $_.Exception.Message
    }
    finally {
        $result.restoration = [ordered]@{ attempts = @(); verified = $false }
        for ($attempt = 0; $attempt -lt 2; $attempt++) {
            $restore = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'SetGamingFanBehavior' -InputValue 0x410009
            $result.restoration.attempts += $restore
            $result.after = Read-CompassFanState
            if ($result.after.cpuBehavior -eq 1 -and $result.after.gpuBehavior -eq 1) {
                $result.restoration.verified = $result.after.mode -eq $result.startingMode
                break
            }
        }
        if (-not $result.restoration.verified) {
            $result.status = 'restore_failed'
            Write-Warning 'Auto restoration was not verified. Use the OEM utility to select Auto and check both fans.'
        }
    }
    return $result
}

function Invoke-AcerWmiMethod {
    param(
        [Parameter(Mandatory)][string]$ClassName,
        [Parameter(Mandatory)][string]$MethodName,
        [Parameter(Mandatory)][uint64]$InputValue
    )
    $result = [ordered]@{
        ok         = $false
        class      = $ClassName
        method     = $MethodName
        inputHex   = ('0x{0:X}' -f $InputValue)
        outputHex  = $null
        outputU64  = $null
        statusByte = $null
        error      = $null
    }

    try {
        $mc = $null
        $searcher = $null
        $instance = $null
        $inParams = $null
        $outParams = $null
        try {
            $mc = [System.Management.ManagementClass]::new("root\wmi:$ClassName")
            $searcher = [System.Management.ManagementObjectSearcher]::new('root\wmi', "SELECT * FROM $ClassName")
            $instances = $searcher.Get()
            foreach ($item in $instances) {
                $instance = $item
                break
            }
            if ($null -eq $instance) {
                $result.error = "No WMI instances found for $ClassName"
                return [PSCustomObject]$result
            }

            $inParams = $mc.GetMethodParameters($MethodName)
            if ($null -ne $inParams -and $null -ne $inParams.Properties) {
                $inPropName = $null
                $inPropType = $null
                foreach ($p in $inParams.Properties) {
                    if (-not $p.Name.StartsWith('__')) {
                        $inPropName = $p.Name
                        $inPropType = $p.Type
                        break
                    }
                }
                if (-not $inPropName) {
                    $result.error = "Could not discover input parameter for $ClassName.$MethodName"
                    return [PSCustomObject]$result
                }

                switch ($inPropType) {
                    'UInt32' { $inParams[$inPropName] = [uint32]($InputValue -band 0xFFFFFFFF) }
                    'UInt16' { $inParams[$inPropName] = [uint16]($InputValue -band 0xFFFF) }
                    'SInt32' { $inParams[$inPropName] = [int32]$InputValue }
                    'SInt64' { $inParams[$inPropName] = [int64]$InputValue }
                    default  { $inParams[$inPropName] = [uint64]$InputValue }
                }
            }

            $outParams = $instance.InvokeMethod($MethodName, $inParams, $null)
            if ($null -eq $outParams -or $null -eq $outParams.Properties) {
                $result.error = "WMI method $ClassName.$MethodName returned null output"
                return [PSCustomObject]$result
            }

            $outPropName = $null
            foreach ($p in $outParams.Properties) {
                if ($p.Name -ne 'ReturnValue' -and -not $p.Name.StartsWith('__')) {
                    $outPropName = $p.Name
                    break
                }
            }
            if (-not $outPropName) {
                $outPropName = 'ReturnValue'
            }

            $rawVal = [uint64]$outParams[$outPropName]
            $statusByte = [byte]($rawVal -band 0xFF)
            $result.outputU64 = $rawVal
            $result.outputHex = ('0x{0:X}' -f $rawVal)
            $result.statusByte = $statusByte
            $result.ok = ($statusByte -eq 0)
        }
        finally {
            if ($null -ne $outParams) { $outParams.Dispose() }
            if ($null -ne $inParams) { $inParams.Dispose() }
            if ($null -ne $instance) { $instance.Dispose() }
            if ($null -ne $searcher) { $searcher.Dispose() }
            if ($null -ne $mc) { $mc.Dispose() }
        }
    }
    catch {
        $result.error = $_.Exception.Message
    }

    return [PSCustomObject]$result
}

function Parse-PciIds {
    param([string[]]$HardwareIds)
    $ven = $null
    $dev = $null
    $subsys = $null
    $rev = $null
    foreach ($id in @($HardwareIds)) {
        if ([string]::IsNullOrWhiteSpace($id)) { continue }
        if ($id -match 'VEN_([0-9A-Fa-f]{4})') { $ven = $Matches[1].ToUpperInvariant() }
        if ($id -match 'DEV_([0-9A-Fa-f]{4})') { $dev = $Matches[1].ToUpperInvariant() }
        if ($id -match 'SUBSYS_([0-9A-Fa-f]{8})') { $subsys = $Matches[1].ToUpperInvariant() }
        if ($id -match 'REV_([0-9A-Fa-f]{2})') { $rev = $Matches[1].ToUpperInvariant() }
        if ($ven -and $dev) { break }
    }
    return [ordered]@{
        vendorId    = $ven
        deviceId    = $dev
        subsystemId = $subsys
        revision    = $rev
    }
}

#endregion

Write-CollectorLog -Level 'INFO' -Message "Starting PreySense hardware research collector v$ScriptVersion (MeasureFans=$($MeasureFans.IsPresent), IsAdmin=$(Test-IsAdministrator))"

$IsAdmin = $true
$Capabilities = [System.Collections.Generic.List[object]]::new()

#region 1. System Identity

Write-CollectorLog -Level 'INFO' -Message 'Collecting system identity...'
$SystemInfo = [ordered]@{
    collectorVersion = $ScriptVersion
    collectedAtUtc   = (Get-Date).ToUniversalTime().ToString('o')
    isAdministrator  = $IsAdmin
    os               = $null
    computerSystem   = $null
    product          = $null
    baseBoard        = $null
    bios             = $null
    ecVersion        = $null
}

try {
    $os = Get-SafeCim -ClassName 'Win32_OperatingSystem' | Select-Object -First 1
    if ($os) {
        $SystemInfo.os = [ordered]@{
            caption      = $os.Caption
            version      = $os.Version
            buildNumber  = $os.BuildNumber
            architecture = $os.OSArchitecture
        }
    }

    $cs = Get-SafeCim -ClassName 'Win32_ComputerSystem' -Property Manufacturer, Model, SystemFamily, TotalPhysicalMemory | Select-Object -First 1
    if ($cs) {
        $SystemInfo.computerSystem = [ordered]@{
            manufacturer    = $cs.Manufacturer
            model           = $cs.Model
            systemFamily    = $cs.SystemFamily
            totalPhysicalMemoryBytes = $cs.TotalPhysicalMemory
        }
    }

    $csp = Get-SafeCim -ClassName 'Win32_ComputerSystemProduct' -Property Vendor, Name, Version, IdentifyingNumber, UUID | Select-Object -First 1
    if ($csp) {
        Add-SensitiveLiteral -Value $csp.IdentifyingNumber
        Add-SensitiveLiteral -Value $csp.UUID
        $SystemInfo.product = [ordered]@{
            vendor            = $csp.Vendor
            name              = $csp.Name
            version           = $csp.Version
            identifyingNumber = '<REDACTED>'
            uuid              = '<REDACTED_UUID>'
        }
    }

    $bb = Get-SafeCim -ClassName 'Win32_BaseBoard' | Select-Object -First 1
    if ($bb) {
        Add-SensitiveLiteral -Value $bb.SerialNumber
        $SystemInfo.baseBoard = [ordered]@{
            manufacturer = $bb.Manufacturer
            product      = $bb.Product
            version      = $bb.Version
            serialNumber = '<REDACTED>'
        }
    }

    $bios = Get-SafeCim -ClassName 'Win32_BIOS' | Select-Object -First 1
    if ($bios) {
        Add-SensitiveLiteral -Value $bios.SerialNumber
        $ecVer = $null
        if ($null -ne $bios.EmbeddedControllerMajorVersion -and
            $null -ne $bios.EmbeddedControllerMinorVersion -and
            [int]$bios.EmbeddedControllerMajorVersion -ne 255 -and
            [int]$bios.EmbeddedControllerMinorVersion -ne 255) {
            $ecVer = ('{0}.{1:D2}' -f [int]$bios.EmbeddedControllerMajorVersion, [int]$bios.EmbeddedControllerMinorVersion)
        }
        $SystemInfo.ecVersion = $ecVer
        $SystemInfo.bios = [ordered]@{
            manufacturer                     = $bios.Manufacturer
            smbiosBiosVersion                = $bios.SMBIOSBIOSVersion
            biosVersion                      = @($bios.BIOSVersion)
            releaseDate                      = if ($bios.ReleaseDate) { $bios.ReleaseDate.ToString('yyyy-MM-dd') } else { $null }
            smbiosMajorVersion               = $bios.SMBIOSMajorVersion
            smbiosMinorVersion               = $bios.SMBIOSMinorVersion
            embeddedControllerMajorVersion   = $bios.EmbeddedControllerMajorVersion
            embeddedControllerMinorVersion   = $bios.EmbeddedControllerMinorVersion
            serialNumber                     = '<REDACTED>'
        }
    }

    $Capabilities.Add((New-ProbeResult -Name 'SystemIdentity' -Status 'supported' -Detail "$($SystemInfo.computerSystem.model) | BIOS $($SystemInfo.bios.smbiosBiosVersion) | EC $($SystemInfo.ecVersion)" -Source 'Win32_ComputerSystem, Win32_ComputerSystemProduct, Win32_BaseBoard, Win32_BIOS'))
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "System identity collection failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'SystemIdentity' -Status 'failed' -Detail 'Failed to query Win32 system classes' -Source 'CIM/WMI' -Error $_.Exception.Message))
}

#endregion

#region 2. PCI / Chipset / EC Discovery

Write-CollectorLog -Level 'INFO' -Message 'Collecting PCI devices and EC interface discovery...'
$PciDevices = [System.Collections.Generic.List[object]]::new()
$EcDiscovery = [ordered]@{
    status            = 'unverified'
    ecBiosVersion     = $SystemInfo.ecVersion
    acpiEcDevices     = @()
    hidEcInterfaces   = @()
    dsdtEcMarkers     = @()
}

try {
    $pnpPci = @(Get-SafeCim -ClassName 'Win32_PnPEntity' -Filter "PNPDeviceID LIKE 'PCI\\%'")
    foreach ($dev in $pnpPci) {
        $ids = Parse-PciIds -HardwareIds $dev.HardwareID
        $PciDevices.Add([ordered]@{
            name         = $dev.Name
            pnpClass     = $dev.PNPClass
            manufacturer = $dev.Manufacturer
            service      = $dev.Service
            status       = $dev.Status
            vendorId     = $ids.vendorId
            deviceId     = $ids.deviceId
            subsystemId  = $ids.subsystemId
            revision     = $ids.revision
            hardwareId   = @($dev.HardwareID | Select-Object -First 3)
        })
    }
    Write-CollectorLog -Level 'INFO' -Message "Enumerated $($PciDevices.Count) PCI PnP devices."
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "PCI enumeration failed: $($_.Exception.Message)"
}

try {
    $ecPnp = @(Get-SafeCim -ClassName 'Win32_PnPEntity' -Filter "PNPDeviceID LIKE '%PNP0C09%' OR PNPDeviceID LIKE '%ITE%' OR PNPDeviceID LIKE '%ENE%' OR PNPDeviceID LIKE '%1025174B%'")
    $EcDiscovery.acpiEcDevices = @($ecPnp | ForEach-Object {
        [ordered]@{
            name        = $_.Name
            pnpClass    = $_.PNPClass
            service     = $_.Service
            status      = $_.Status
            hardwareId  = @($_.HardwareID)
        }
    })

    $hidEc = @(Get-SafeCim -ClassName 'Win32_PnPEntity' -Filter "PNPDeviceID LIKE 'HID\\%VID_048D%' OR PNPDeviceID LIKE 'HID\\%1025174B%' OR PNPDeviceID LIKE 'HID\\%VID_04F2%' OR PNPDeviceID LIKE 'HID\\%VID_0D62%' OR PNPDeviceID LIKE 'HID\\%VID_05AF%' OR PNPDeviceID LIKE 'HID\\%ENEK%'")
    $EcDiscovery.hidEcInterfaces = @($hidEc | ForEach-Object {
        [ordered]@{
            name       = $_.Name
            service    = $_.Service
            status     = $_.Status
            hardwareId = @($_.HardwareID | Select-Object -First 4)
        }
    })

    if ($EcDiscovery.acpiEcDevices.Count -gt 0 -or $EcDiscovery.hidEcInterfaces.Count -gt 0) {
        $EcDiscovery.status = 'supported'
        $Capabilities.Add((New-ProbeResult -Name 'EmbeddedControllerDiscovery' -Status 'supported' -Detail "ACPI EC devices: $($EcDiscovery.acpiEcDevices.Count), HID EC/RGB interfaces: $($EcDiscovery.hidEcInterfaces.Count)" -Source 'Win32_PnPEntity (PNP0C09, HID)'))
    }
    else {
        $EcDiscovery.status = 'unavailable'
        $Capabilities.Add((New-ProbeResult -Name 'EmbeddedControllerDiscovery' -Status 'unavailable' -Detail 'No PNP0C09 or known EC HID interfaces matched' -Source 'Win32_PnPEntity'))
    }
}
catch {
    $EcDiscovery.status = 'failed'
    Write-CollectorLog -Level 'ERROR' -Message "EC discovery failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'EmbeddedControllerDiscovery' -Status 'failed' -Detail 'EC PnP query failed' -Source 'Win32_PnPEntity' -Error $_.Exception.Message))
}

#endregion

#region 3. ACPI Tables (HKLM\HARDWARE\ACPI)

Write-CollectorLog -Level 'INFO' -Message 'Collecting ACPI tables from HKLM\HARDWARE\ACPI...'
$AcpiIndex = [System.Collections.Generic.List[object]]::new()
$SensitiveAcpiTables = @('MSDM', 'SLIC')

try {
    $acpiRoot = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('HARDWARE\ACPI')
    if ($null -eq $acpiRoot) {
        $Capabilities.Add((New-ProbeResult -Name 'AcpiTables' -Status 'unavailable' -Detail 'HKLM\HARDWARE\ACPI not accessible' -Source 'Registry'))
    }
    else {
        $tableTypes = $acpiRoot.GetSubKeyNames()
        $exportedCount = 0
        foreach ($tableType in $tableTypes) {
            if ($SensitiveAcpiTables -contains $tableType.ToUpperInvariant()) {
                $AcpiIndex.Add([ordered]@{
                    tableType = $tableType
                    status    = 'skipped_sensitive'
                    reason    = 'Excluded to avoid leaking Windows product keys or OEM activation tables'
                })
                continue
            }

            $typeKey = $acpiRoot.OpenSubKey($tableType)
            if ($null -eq $typeKey) { continue }

            $stack = [System.Collections.Generic.Stack[object]]::new()
            $stack.Push($typeKey)

            while ($stack.Count -gt 0) {
                $k = $stack.Pop()

                foreach ($valName in $k.GetValueNames()) {
                    $val = $k.GetValue($valName, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                    if ($val -is [byte[]] -and $val.Length -ge 36) {
                        $sig = [System.Text.Encoding]::ASCII.GetString($val, 0, 4)
                        $oemId = ([System.Text.Encoding]::ASCII.GetString($val, 10, 6)).Trim([char]0, ' ')
                        $oemTableId = ([System.Text.Encoding]::ASCII.GetString($val, 16, 8)).Trim([char]0, ' ')
                        $revision = $val[8]
                        $length = [BitConverter]::ToUInt32($val, 4)

                        # Check the embedded signature as well as the registry key.
                        if ($sig -in $SensitiveAcpiTables) { continue }
                        if ($sig -notmatch '^[A-Z0-9_]{4}$' -or $length -ne $val.Length) { continue }

                        $safeFileName = "${sig}_$exportedCount.bin"
                        [System.IO.File]::WriteAllBytes((Join-Path $AcpiDir $safeFileName), $val)
                        $exportedCount++

                        $AcpiIndex.Add([ordered]@{
                            tableType  = $tableType
                            signature  = $sig
                            length     = $length
                            revision   = $revision
                            oemId      = $oemId
                            oemTableId = $oemTableId
                            file       = "acpi/$safeFileName"
                        })

                        if ($sig -eq 'DSDT') {
                            $ascii = [System.Text.Encoding]::ASCII.GetString($val)
                            $markers = [System.Collections.Generic.List[string]]::new()
                            foreach ($m in @('PNP0C09', 'WMID', 'AMW0', 'APGE', 'EC0_', 'H_EC', 'ITE', 'ENE', 'NVPCF', 'GPS_')) {
                                if ($ascii.Contains($m)) { $markers.Add($m) }
                            }
                            $EcDiscovery.dsdtEcMarkers = @($markers)
                        }
                    }
                }

                foreach ($subName in $k.GetSubKeyNames()) {
                    $subKey = $k.OpenSubKey($subName)
                    if ($null -ne $subKey) {
                        $stack.Push($subKey)
                    }
                }
                if ($k -ne $typeKey) {
                    $k.Dispose()
                }
            }
            $typeKey.Dispose()
        }
        $acpiRoot.Dispose()

        Write-SafeJson -Data $AcpiIndex -Path (Join-Path $AcpiDir 'acpi-index.json')
        $acpiStatus = if ($exportedCount -gt 0) { 'supported' } else { 'unavailable' }
        $Capabilities.Add((New-ProbeResult -Name 'AcpiTables' -Status $acpiStatus -Detail "Exported $exportedCount ACPI binaries (MSDM/SLIC excluded)" -Source 'HKLM\HARDWARE\ACPI'))
        Write-CollectorLog -Level 'INFO' -Message "Exported $exportedCount ACPI tables."
    }
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "ACPI collection failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'AcpiTables' -Status 'failed' -Detail 'ACPI registry export failed' -Source 'HKLM\HARDWARE\ACPI' -Error $_.Exception.Message))
}

#endregion

#region 4. Acer WMI Discovery & Safe Read-Only Queries

Write-CollectorLog -Level 'INFO' -Message 'Discovering Acer WMI classes and running safe read-only queries...'
$gamingCls = $null
$AcerWmiReport = [ordered]@{
    namespace       = 'root\wmi'
    discoveredClasses = @()
    gamingFunction  = [ordered]@{
        present             = $false
        methods             = @()
        supportedModesMask  = $null
        supportedModes      = @()
        currentMode         = $null
        gpuMuxMode          = $null
        sensors             = [ordered]@{}
        fanTableReadProbe   = $null
    }
    apgeAction      = [ordered]@{
        present           = $false
        methods           = @()
        coolBoostKind     = $null
        coolBoostState    = $null
        usbChargingState  = $null
    }
    batteryControl  = [ordered]@{
        present = $false
        methods = @()
    }
}

try {
    $matchedMap = [ordered]@{}
    foreach ($pat in @('*Acer*', '*APGe*', '*Gaming*', '*BatteryControl*', '*Nitro*', '*Predator*')) {
        foreach ($cls in @(Get-CimClass -Namespace 'root\wmi' -ClassName $pat -ErrorAction SilentlyContinue)) {
            if ($cls -and -not $matchedMap.Contains($cls.CimClassName)) {
                $matchedMap[$cls.CimClassName] = $cls
            }
        }
    }
    $matchedClasses = @($matchedMap.Values)

    foreach ($cls in $matchedClasses) {
        $mList = @()
        try {
            $mList = @($cls.CimClassMethods | ForEach-Object {
                $pList = @()
                try { $pList = @($_.Parameters | ForEach-Object { "$($_.Name):$($_.CimType)" }) } catch {}
                [ordered]@{
                    name       = $_.Name
                    returnType = $_.ReturnType.ToString()
                    parameters = $pList
                }
            })
        } catch {}
        $pNames = @()
        try {
            $pNames = @($cls.CimClassProperties | Where-Object { -not $_.Name.StartsWith('__') } | ForEach-Object {
                "$($_.Name):$($_.CimType)"
            })
        } catch {}
        $AcerWmiReport.discoveredClasses += [ordered]@{
            className  = $cls.CimClassName
            methods    = $mList
            properties = $pNames
        }
    }

    $gamingCls = $matchedClasses | Where-Object { $_.CimClassName -eq 'AcerGamingFunction' } | Select-Object -First 1
    if ($gamingCls) {
        $AcerWmiReport.gamingFunction.present = $true
        $AcerWmiReport.gamingFunction.methods = @($gamingCls.CimClassMethods.Name)

        $modesRes = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000A
        if ($modesRes.ok) {
            $mask = [byte](($modesRes.outputU64 -shr 8) -band 0xFF)
            $modeMap = @{
                0x00 = 'Quiet'
                0x01 = 'Balanced'
                0x04 = 'Performance'
                0x05 = 'Turbo'
                0x06 = 'Eco'
            }
            $decoded = [System.Collections.Generic.List[string]]::new()
            foreach ($bit in 0..7) {
                if (($mask -band (1 -shl $bit)) -ne 0) {
                    if ($modeMap.ContainsKey($bit)) {
                        $decoded.Add("$($modeMap[$bit]) (0x{0:X2})" -f $bit)
                    }
                    else {
                        $decoded.Add(('Unknown (0x{0:X2})' -f $bit))
                    }
                }
            }
            $AcerWmiReport.gamingFunction.supportedModesMask = ('0x{0:X2}' -f $mask)
            $AcerWmiReport.gamingFunction.supportedModes = @($decoded)
        }

        $curModeRes = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
        if ($curModeRes.ok) {
            $curByte = [byte](($curModeRes.outputU64 -shr 8) -band 0xFF)
            $AcerWmiReport.gamingFunction.currentMode = ('0x{0:X2}' -f $curByte)
        }

        $muxRes = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x0002
        if ($muxRes.ok) {
            $muxByte = [byte](($muxRes.outputU64 -shr 8) -band 0xFF)
            $muxLabel = switch ($muxByte) {
                1 { 'Optimus' }
                2 { 'Discrete (NVIDIA GPU Only)' }
                3 { 'Automatic (DDS)' }
                default { "Unknown ($muxByte)" }
            }
            $AcerWmiReport.gamingFunction.gpuMuxMode = [ordered]@{
                rawByte = $muxByte
                label   = $muxLabel
            }
        }

        foreach ($sensor in @(
            @{ key = 'cpuTempC'; id = 0x01 },
            @{ key = 'cpuFanRpm'; id = 0x02 },
            @{ key = 'gpuFanRpm'; id = 0x06 },
            @{ key = 'gpuTempC'; id = 0x0A }
        )) {
            $AcerWmiReport.gamingFunction.sensors[$sensor.key] = Read-AcerGamingSensor -SensorId $sensor.id
        }

        if ($AcerWmiReport.gamingFunction.methods -contains 'GetGamingFanTable') {
            $ftRes = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingFanTable' -InputValue 0x0001
            $AcerWmiReport.gamingFunction.fanTableReadProbe = $ftRes
        }

        $Capabilities.Add((New-ProbeResult -Name 'AcerGamingFunctionWmi' -Status 'supported' -Detail "Methods: $($AcerWmiReport.gamingFunction.methods.Count); Modes: $($AcerWmiReport.gamingFunction.supportedModes -join ', ')" -Source 'root\wmi:AcerGamingFunction'))
    }
    else {
        $Capabilities.Add((New-ProbeResult -Name 'AcerGamingFunctionWmi' -Status 'unsupported' -Detail 'AcerGamingFunction class not present in root\wmi' -Source 'root\wmi'))
    }

    $apgeCls = $matchedClasses | Where-Object { $_.CimClassName -eq 'APGeAction' } | Select-Object -First 1
    if ($apgeCls) {
        $AcerWmiReport.apgeAction.present = $true
        $AcerWmiReport.apgeAction.methods = @($apgeCls.CimClassMethods.Name)
        $AcerWmiReport.apgeAction.coolBoostKind = Invoke-AcerWmiMethod -ClassName 'APGeAction' -MethodName 'GetFunction' -InputValue 0x0007
        $AcerWmiReport.apgeAction.coolBoostState = Invoke-AcerWmiMethod -ClassName 'APGeAction' -MethodName 'GetFunction' -InputValue 0x0207
        $AcerWmiReport.apgeAction.usbChargingState = Invoke-AcerWmiMethod -ClassName 'APGeAction' -MethodName 'GetFunction' -InputValue 0x0004
        $Capabilities.Add((New-ProbeResult -Name 'AcerApgeActionWmi' -Status 'supported' -Detail "Methods: $($AcerWmiReport.apgeAction.methods -join ', ')" -Source 'root\wmi:APGeAction'))
    }
    else {
        $Capabilities.Add((New-ProbeResult -Name 'AcerApgeActionWmi' -Status 'unsupported' -Detail 'APGeAction class not present in root\wmi' -Source 'root\wmi'))
    }

    $batCls = $matchedClasses | Where-Object { $_.CimClassName -eq 'BatteryControl' } | Select-Object -First 1
    if ($batCls) {
        $AcerWmiReport.batteryControl.present = $true
        $AcerWmiReport.batteryControl.methods = @($batCls.CimClassMethods.Name)
    }
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "Acer WMI discovery failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'AcerGamingFunctionWmi' -Status 'failed' -Detail 'root\wmi enumeration failed' -Source 'root\wmi' -Error $_.Exception.Message))
}

#endregion

#region 5. Fan Capabilities & Optional -MeasureFans

Write-CollectorLog -Level 'INFO' -Message 'Evaluating fan capabilities...'
$CoolBoostStatus = 'unsupported'
$CoolBoostEnabled = $null
if ($AcerWmiReport.apgeAction.present -and $AcerWmiReport.apgeAction.coolBoostKind.ok) {
    $kindByte = [byte](($AcerWmiReport.apgeAction.coolBoostKind.outputU64 -shr 16) -band 0xFF)
    if ($kindByte -eq 1 -and $AcerWmiReport.apgeAction.coolBoostState.ok) {
        $CoolBoostStatus = 'supported'
        $CoolBoostEnabled = (([byte](($AcerWmiReport.apgeAction.coolBoostState.outputU64 -shr 8) -band 0xFF)) -eq 1)
    }
}

$NativeFanTableStatus = if ($AcerWmiReport.gamingFunction.methods -contains 'GetGamingFanTable' -or $AcerWmiReport.gamingFunction.methods -contains 'SetGamingFanTable') {
    if ($AcerWmiReport.gamingFunction.fanTableReadProbe -and $AcerWmiReport.gamingFunction.fanTableReadProbe.ok) { 'unverified' } else { 'unsupported' }
} else {
    'unsupported'
}

$FanControlStatus = if ($AcerWmiReport.gamingFunction.present -and ($AcerWmiReport.gamingFunction.methods -contains 'SetGamingFanBehavior')) {
    'supported'
} else {
    'unsupported'
}

$FansReport = [ordered]@{
    fanControlStatus      = $FanControlStatus
    supportedFanModes     = if ($FanControlStatus -eq 'supported') { @('Auto', 'Max', 'Custom') } else { @() }
    supportedOperatingModes = $AcerWmiReport.gamingFunction.supportedModes
    coolBoost             = [ordered]@{
        status  = $CoolBoostStatus
        enabled = $CoolBoostEnabled
    }
    nativeFanTable        = [ordered]@{
        status    = $NativeFanTableStatus
        getMethod = ($AcerWmiReport.gamingFunction.methods -contains 'GetGamingFanTable')
        setMethod = ($AcerWmiReport.gamingFunction.methods -contains 'SetGamingFanTable')
        readProbe = $AcerWmiReport.gamingFunction.fanTableReadProbe
    }
    baselineSensors       = [ordered]@{
        cpuFanRpm = $AcerWmiReport.gamingFunction.sensors['cpuFanRpm']
        gpuFanRpm = $AcerWmiReport.gamingFunction.sensors['gpuFanRpm']
        cpuTempC  = $AcerWmiReport.gamingFunction.sensors['cpuTempC']
        gpuTempC  = $AcerWmiReport.gamingFunction.sensors['gpuTempC']
    }
    maxFanMeasurement     = [ordered]@{
        executed = $false
        status   = 'unverified'
        note     = 'Run with -MeasureFans to temporarily set Max fan mode, sample stabilized RPMs, and restore original settings.'
        samples  = @()
    }
}

if ($ValidateCompassBoost) {
    $ownsControllerMutex = $false
    $controllerMutex = [System.Threading.Mutex]::new($true, 'PreySenseApp_Unique_System_Mutex_999', [ref]$ownsControllerMutex)
    try {
        $FansReport['compassBoostValidation'] = if ($ownsControllerMutex) {
            Invoke-CompassBoostValidation -Identity $SystemInfo -Gaming $AcerWmiReport.gamingFunction
        } else {
            [ordered]@{ status = 'skipped'; detail = 'The PreySense controller is active.' }
        }
    }
    finally {
        if ($ownsControllerMutex) { $controllerMutex.ReleaseMutex() }
        $controllerMutex.Dispose()
    }
}

if ($MeasureFans) {
    $activeControllers = @(Get-Process -Name 'PreySense', 'PredatorSense', 'NitroSense' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty ProcessName -Unique)
    if ($activeControllers.Count -gt 0) {
        $FansReport.maxFanMeasurement.status = 'unavailable'
        $FansReport.maxFanMeasurement.note = "Active fan controller detected ($($activeControllers -join ', ')). Close it first so -MeasureFans does not compete with it."
    }
    elseif ($FanControlStatus -ne 'supported') {
        $FansReport.maxFanMeasurement.status = 'unsupported'
        $FansReport.maxFanMeasurement.note = 'SetGamingFanBehavior not supported on this machine.'
    }
    elseif ($AcerWmiReport.gamingFunction.currentMode -notmatch '^0x(0[01456])$') {
        $FansReport.maxFanMeasurement.status = 'unavailable'
        $FansReport.maxFanMeasurement.note = 'Skipped Max because a known starting performance mode could not be captured for restoration.'
    }
    else {
        Write-CollectorLog -Level 'INFO' -Message "Starting -MeasureFans test (timeout=${FanSampleTimeoutSeconds}s)..."
        $origMode = [Convert]::ToByte($AcerWmiReport.gamingFunction.currentMode.Substring(2), 16)
        $origCoolBoost = $CoolBoostEnabled
        $samples = [System.Collections.Generic.List[object]]::new()
        $stabilized = $false

        try {
            # 0x820009 = Max fan mode (0x410009 = Auto, 0xC30009 = Custom)
            $maxRes = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'SetGamingFanBehavior' -InputValue 0x820009
            if (-not $maxRes.ok) {
                $FansReport.maxFanMeasurement.status = 'failed'
                $FansReport.maxFanMeasurement.note = "Failed to set Max fan behavior (0x820009): $($maxRes.error)"
            }
            else {
                $FansReport.maxFanMeasurement.executed = $true
                $sw = [System.Diagnostics.Stopwatch]::StartNew()
                $stableCount = 0
                $prevCpu = -1
                $prevGpu = -1

                while ($sw.Elapsed.TotalSeconds -lt $FanSampleTimeoutSeconds) {
                    Start-Sleep -Seconds 1
                    $cRpm = Read-AcerGamingSensor -SensorId 0x02 -Unavailable -1
                    $gRpm = Read-AcerGamingSensor -SensorId 0x06 -Unavailable -1

                    $samples.Add([ordered]@{
                        elapsedSec = [math]::Round($sw.Elapsed.TotalSeconds, 1)
                        cpuFanRpm  = $cRpm
                        gpuFanRpm  = $gRpm
                    })

                    if ($cRpm -gt 0 -and $gRpm -gt 0 -and $prevCpu -gt 0 -and $prevGpu -gt 0 -and
                        [math]::Abs($cRpm - $prevCpu) -le 100 -and
                        [math]::Abs($gRpm - $prevGpu) -le 100) {
                        $stableCount++
                        if ($stableCount -ge 3) {
                            $stabilized = $true
                            break
                        }
                    }
                    else {
                        $stableCount = 0
                    }
                    $prevCpu = $cRpm
                    $prevGpu = $gRpm
                }
                $sw.Stop()
                $validCpu = @($samples | Where-Object { $_.cpuFanRpm -gt 0 } | ForEach-Object { $_.cpuFanRpm })
                $validGpu = @($samples | Where-Object { $_.gpuFanRpm -gt 0 } | ForEach-Object { $_.gpuFanRpm })
                $FansReport.maxFanMeasurement.status = if ($validCpu.Count -eq 0 -and $validGpu.Count -eq 0) {
                    'failed'
                } elseif ($stabilized) {
                    'verified_stabilized'
                } else {
                    'timeout_peak'
                }
                $FansReport.maxFanMeasurement.stabilized = $stabilized
                $FansReport.maxFanMeasurement.samples = $samples.ToArray()
                $FansReport.maxFanMeasurement.stabilizedCpuRpm = if ($stabilized -and $validCpu.Count -gt 0) { $validCpu[-1] } else { $null }
                $FansReport.maxFanMeasurement.stabilizedGpuRpm = if ($stabilized -and $validGpu.Count -gt 0) { $validGpu[-1] } else { $null }
                $FansReport.maxFanMeasurement.peakCpuRpm = if ($validCpu.Count -gt 0) { ($validCpu | Measure-Object -Maximum).Maximum } else { $null }
                $FansReport.maxFanMeasurement.peakGpuRpm = if ($validGpu.Count -gt 0) { ($validGpu | Measure-Object -Maximum).Maximum } else { $null }
                $FansReport.maxFanMeasurement.note = if ($stabilized) {
                    "Stabilized after $([math]::Round($sw.Elapsed.TotalSeconds, 1))s ($($samples.Count) samples)."
                } else {
                    "Timed out at $([math]::Round($sw.Elapsed.TotalSeconds, 1))s before stabilization; peak RPM recorded."
                }
            }
        }
        catch {
            $FansReport.maxFanMeasurement.status = 'failed'
            $FansReport.maxFanMeasurement.note = $_.Exception.Message
            Write-CollectorLog -Level 'ERROR' -Message "-MeasureFans failed: $($_.Exception.Message)"
        }
        finally {
            # Restore Auto fan behavior (0x410009) and original operating mode / CoolBoost
            $restoreFan = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'SetGamingFanBehavior' -InputValue 0x410009
            $restoreMode = $null
            if ($null -ne $origMode) {
                $payload = [uint64](0x0B -bor (([uint64]$origMode) -shl 8))
                $restoreMode = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'SetGamingMiscSetting' -InputValue $payload
            }
            $restoreCb = $null
            if ($CoolBoostStatus -eq 'supported' -and $null -ne $origCoolBoost) {
                $cbPayload = if ($origCoolBoost) { 0x10007 } else { 0x0007 }
                $restoreCb = Invoke-AcerWmiMethod -ClassName 'APGeAction' -MethodName 'SetFunction' -InputValue $cbPayload
            }
            $restoreAllOk = $restoreFan.ok -and ($null -eq $restoreMode -or $restoreMode.ok) -and ($null -eq $restoreCb -or $restoreCb.ok)
            $FansReport.maxFanMeasurement.restored = [ordered]@{
                allOk         = $restoreAllOk
                fanAutoOk     = $restoreFan.ok
                operatingMode = if ($restoreMode) { $restoreMode.ok } else { $null }
                coolBoostOk   = if ($restoreCb) { $restoreCb.ok } else { $null }
            }
            if (-not $restoreAllOk) {
                $FansReport.maxFanMeasurement.note += ' WARNING: Fan/mode restoration failed; verify Auto fan mode manually.'
                Write-CollectorLog -Level 'ERROR' -Message "Fan restoration failed: fanAuto=$($restoreFan.ok), mode=$(if($restoreMode){$restoreMode.ok}else{'n/a'})."
            } else {
                Write-CollectorLog -Level 'INFO' -Message "Restored fan Auto=$($restoreFan.ok)."
            }
        }
    }
}

$Capabilities.Add((New-ProbeResult -Name 'FanControl' -Status $FanControlStatus -Detail "Modes: $($FansReport.supportedFanModes -join ', '); CoolBoost: $CoolBoostStatus; NativeFanTable: $NativeFanTableStatus" -Source 'root\wmi:AcerGamingFunction, APGeAction'))

#endregion

#region 6. CPU, Power Limits & PreySenseDriver

Write-CollectorLog -Level 'INFO' -Message 'Collecting CPU, MCHBAR/power limit interfaces, and PreySenseDriver status...'
$CpuReport = [ordered]@{
    processors          = @()
    hostBridges         = @()
    thermalPlatformServices = @()
    activePowerPlan     = $null
    mchbarCapability    = 'unverified'
    preySenseDriver     = [ordered]@{
        serviceName = 'PreySenseDriver'
        status      = 'unavailable'
        state       = $null
        startType   = $null
        exitCode    = $null
        sysPresent  = $false
        sysSha256   = $null
        error       = $null
    }
}

try {
    $procs = @(Get-SafeCim -ClassName 'Win32_Processor')
    $CpuReport.processors = @($procs | ForEach-Object {
        Add-SensitiveLiteral -Value $_.ProcessorId
        [ordered]@{
            name                      = $_.Name.Trim()
            manufacturer              = $_.Manufacturer
            description               = $_.Description
            socketDesignation         = $_.SocketDesignation
            numberOfCores             = $_.NumberOfCores
            numberOfLogicalProcessors = $_.NumberOfLogicalProcessors
            maxClockSpeedMhz          = $_.MaxClockSpeed
            architecture              = $_.Architecture
        }
    })

    $CpuReport.hostBridges = @($PciDevices | Where-Object {
        $_.vendorId -eq '8086' -and ($_.name -match 'Host Bridge|DRAM|PCI Express Root' -or $_.pnpClass -eq 'System')
    } | Select-Object -First 12)

    $dttSvcs = @(Get-SafeCim -ClassName 'Win32_Service' -Filter "Name LIKE '%esif%' OR Name LIKE '%ipf%' OR Name LIKE '%dtt%' OR Name LIKE '%Intel%Dynamic%' OR Name LIKE '%Ryzen%'")
    $CpuReport.thermalPlatformServices = @($dttSvcs | ForEach-Object {
        [ordered]@{
            name        = $_.Name
            displayName = $_.DisplayName
            state       = $_.State
            startMode   = $_.StartMode
        }
    })

    $plan = Get-SafeCim -Namespace 'root\cimv2\power' -ClassName 'Win32_PowerPlan' -Filter 'IsActive = TRUE' | Select-Object -First 1
    if ($plan) {
        $CpuReport.activePowerPlan = [ordered]@{
            elementName = $plan.ElementName
            instanceId  = $plan.InstanceID
        }
    }
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "CPU collection failed: $($_.Exception.Message)"
}

try {
    $drv = Get-SafeCim -ClassName 'Win32_SystemDriver' -Filter "Name='PreySenseDriver'" | Select-Object -First 1
    $progDataSys = Join-Path $env:ProgramData 'PreySense\Drivers\PreySenseDriver.sys'
    if (Test-Path -LiteralPath $progDataSys) {
        $CpuReport.preySenseDriver.sysPresent = $true
        $CpuReport.preySenseDriver.sysSha256 = (Get-FileHash -LiteralPath $progDataSys -Algorithm SHA256).Hash
    }

    if ($drv) {
        $CpuReport.preySenseDriver.state = $drv.State
        $CpuReport.preySenseDriver.startType = $drv.StartMode
        $CpuReport.preySenseDriver.exitCode = $drv.ExitCode
        $CpuReport.preySenseDriver.status = if ($drv.State -eq 'Running') { 'supported' } else { 'unavailable' }
        $Capabilities.Add((New-ProbeResult -Name 'PreySenseDriver' -Status $CpuReport.preySenseDriver.status -Detail "State=$($drv.State), StartMode=$($drv.StartMode), ExitCode=$($drv.ExitCode)" -Source 'Win32_SystemDriver'))
    }
    else {
        $CpuReport.preySenseDriver.status = 'unavailable'
        $Capabilities.Add((New-ProbeResult -Name 'PreySenseDriver' -Status 'unavailable' -Detail 'PreySenseDriver service not installed' -Source 'Win32_SystemDriver'))
    }

    $isIntel = @($CpuReport.processors | Where-Object { $_.manufacturer -match 'GenuineIntel' }).Count -gt 0
    if ($isIntel) {
        $CpuReport.mchbarCapability = 'unverified' # Presence is not actual register readback
        $Capabilities.Add((New-ProbeResult -Name 'CpuPowerLimitsMchbar' -Status $CpuReport.mchbarCapability -Detail "Intel CPU + HostBridge present; PreySenseDriver=$($CpuReport.preySenseDriver.status)" -Source 'Win32_Processor, Win32_SystemDriver'))
    }
    else {
        $CpuReport.mchbarCapability = 'unsupported'
        $Capabilities.Add((New-ProbeResult -Name 'CpuPowerLimitsMchbar' -Status 'unsupported' -Detail 'Non-Intel CPU (MCHBAR layout is Intel-specific)' -Source 'Win32_Processor'))
    }
}
catch {
    $CpuReport.preySenseDriver.status = 'failed'
    $CpuReport.preySenseDriver.error = $_.Exception.Message
    Write-CollectorLog -Level 'ERROR' -Message "PreySenseDriver query failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'PreySenseDriver' -Status 'failed' -Detail 'Driver query failed' -Source 'Win32_SystemDriver' -Error $_.Exception.Message))
}

#endregion

#region 7. GPU Power Limits, vBIOS, Dynamic Boost, MUX & DDS

Write-CollectorLog -Level 'INFO' -Message 'Collecting GPU, vBIOS, NVPCF, and MUX/DDS capabilities...'
$GpuReport = [ordered]@{
    adapters        = @()
    nvidiaSmi       = [ordered]@{ status = 'unavailable'; data = $null }
    nvpcf           = [ordered]@{ status = 'unsupported'; devices = @(); service = $null }
    muxDds          = [ordered]@{
        status         = 'unverified'
        acerWmiMuxMode = $AcerWmiReport.gamingFunction.gpuMuxMode
    }
}

try {
    $gpus = @(Get-SafeCim -ClassName 'Win32_VideoController')
    $GpuReport.adapters = @($gpus | ForEach-Object {
        $ids = Parse-PciIds -HardwareIds @($_.PNPDeviceID)
        [ordered]@{
            name                 = $_.Name
            adapterCompatibility = $_.AdapterCompatibility
            driverVersion        = $_.DriverVersion
            driverDate           = if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { $null }
            adapterRamBytes      = $_.AdapterRAM
            videoModeDescription = $_.VideoModeDescription
            currentRefreshRate   = $_.CurrentRefreshRate
            minRefreshRate       = $_.MinRefreshRate
            maxRefreshRate       = $_.MaxRefreshRate
            vendorId             = $ids.vendorId
            deviceId             = $ids.deviceId
            subsystemId          = $ids.subsystemId
            revision             = $ids.revision
        }
    })

    $nvpcfDevs = @(Get-SafeCim -ClassName 'Win32_PnPEntity' -Filter "PNPDeviceID LIKE '%NVDA0820%' OR Name LIKE '%Platform Controllers and Framework%'")
    $nvpcfSvc = Get-SafeCim -ClassName 'Win32_SystemDriver' -Filter "Name='nvpcf'" | Select-Object -First 1
    if ($nvpcfDevs.Count -gt 0 -or $null -ne $nvpcfSvc) {
        $GpuReport.nvpcf.status = 'supported'
        $GpuReport.nvpcf.devices = @($nvpcfDevs | ForEach-Object { [ordered]@{ name = $_.Name; status = $_.Status; hardwareId = @($_.HardwareID) } })
        $GpuReport.nvpcf.service = if ($nvpcfSvc) { [ordered]@{ state = $nvpcfSvc.State; startMode = $nvpcfSvc.StartMode } } else { $null }
    }

    $hasNvidia = @($GpuReport.adapters | Where-Object { $_.vendorId -eq '10DE' -or $_.name -match 'NVIDIA' }).Count -gt 0
    if ($hasNvidia) {
        $smiPath = @(
            (Join-Path ([Environment]::SystemDirectory) 'nvidia-smi.exe'),
            (Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'NVIDIA Corporation\NVSMI\nvidia-smi.exe')
        ) | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue } | Select-Object -First 1

        if ($smiPath) {
            try {
                $smiOut = & $smiPath '--query-gpu=name,vbios_version,driver_version,power.default_limit,power.min_limit,power.max_limit,pstate' '--format=csv,noheader,nounits' 2>&1
                if ($LASTEXITCODE -eq 0 -and $smiOut) {
                    $enforced = & $smiPath '--query-gpu=index,enforced.power.limit' '--format=csv,noheader,nounits' 2>&1
                    $enforcedOk = $LASTEXITCODE -eq 0 -and $enforced
                    $GpuReport.nvidiaSmi = [ordered]@{
                        status = 'supported'
                        data   = @($smiOut | ForEach-Object { Format-NvidiaSmiRow $_.ToString() })
                        enforcedPowerLimit = [ordered]@{
                            status = if ($enforcedOk) { 'queried' } else { 'unavailable' }
                            data   = if ($enforcedOk) { @($enforced | ForEach-Object { $_.ToString().Trim() }) } else { @() }
                        }
                    }
                }
                else {
                    $GpuReport.nvidiaSmi = [ordered]@{
                        status = 'unavailable'
                        data   = ($smiOut | Out-String).Trim()
                    }
                }
            }
            catch {
                $GpuReport.nvidiaSmi = [ordered]@{ status = 'failed'; error = $_.Exception.Message }
            }
        }
    }
    else {
        $GpuReport.nvidiaSmi.status = 'unsupported'
    }

    if ($null -ne $AcerWmiReport.gamingFunction.gpuMuxMode) {
        $GpuReport.muxDds.status = 'supported'
    }
    elseif ($hasNvidia) {
        $GpuReport.muxDds.status = 'unverified'
    }
    else {
        $GpuReport.muxDds.status = 'unsupported'
    }

    $muxLabelText = if ($null -ne $AcerWmiReport.gamingFunction.gpuMuxMode) { $AcerWmiReport.gamingFunction.gpuMuxMode.label } else { 'unavailable' }
    $Capabilities.Add((New-ProbeResult -Name 'GpuPowerAndDynamicBoost' -Status $(if ($hasNvidia) { 'unverified' } else { 'unsupported' }) -Detail "NVIDIA=$($hasNvidia), NVPCF=$($GpuReport.nvpcf.status), nvidia-smi=$($GpuReport.nvidiaSmi.status); power and boost controls were not exercised" -Source 'Win32_VideoController, NVPCF, nvidia-smi'))
    $Capabilities.Add((New-ProbeResult -Name 'GpuMuxDds' -Status $GpuReport.muxDds.status -Detail "AcerWMI MUX=$muxLabelText" -Source 'root\wmi:AcerGamingFunction(GetGamingMiscSetting(2))'))
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "GPU collection failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'GpuPowerAndDynamicBoost' -Status 'failed' -Detail 'GPU query failed' -Source 'CIM/nvidia-smi' -Error $_.Exception.Message))
}

#endregion

#region 8. Display EDID & Refresh Rates

Write-CollectorLog -Level 'INFO' -Message 'Collecting display EDID and supported refresh rates...'
$DisplayReport = [ordered]@{
    monitors     = @()
    displayModes = @()
}

try {
    $monIds = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'WmiMonitorID')
    $monBasic = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'WmiMonitorBasicDisplayParams')
    $monConn = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'WmiMonitorConnectionParams')

    $decodeU16Chars = {
        param([uint16[]]$arr)
        if (-not $arr) { return '' }
        $chars = $arr | Where-Object { $_ -ne 0 } | ForEach-Object { [char]$_ }
        return (-join $chars).Trim()
    }

    for ($i = 0; $i -lt $monIds.Count; $i++) {
        $m = $monIds[$i]
        $basic = $monBasic | Where-Object { $_.InstanceName -eq $m.InstanceName } | Select-Object -First 1
        $conn = $monConn | Where-Object { $_.InstanceName -eq $m.InstanceName } | Select-Object -First 1

        $DisplayReport.monitors += [ordered]@{
            manufacturer          = (& $decodeU16Chars $m.ManufacturerName)
            productCodeId         = (& $decodeU16Chars $m.ProductCodeID)
            userFriendlyName      = (& $decodeU16Chars $m.UserFriendlyName)
            serialNumberId        = '<REDACTED>'
            yearOfManufacture     = $m.YearOfManufacture
            weekOfManufacture     = $m.WeekOfManufacture
            maxHorizontalSizeCm   = if ($basic) { $basic.MaxHorizontalImageSize } else { $null }
            maxVerticalSizeCm     = if ($basic) { $basic.MaxVerticalImageSize } else { $null }
            videoOutputTechnology = if ($conn) { $conn.VideoOutputTechnology } else { $null }
        }
    }

    # Query supported display modes via user32 EnumDisplaySettingsW
    $displayHelperType = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class DisplayModeProbe {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmDeviceName;
        public ushort dmSpecVersion;
        public ushort dmDriverVersion;
        public ushort dmSize;
        public ushort dmDriverExtra;
        public uint dmFields;
        public int dmPositionX;
        public int dmPositionY;
        public uint dmDisplayOrientation;
        public uint dmDisplayFixedOutput;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmFormName;
        public ushort dmLogPixels;
        public uint dmBitsPerPel;
        public uint dmPelsWidth;
        public uint dmPelsHeight;
        public uint dmDisplayFlags;
        public uint dmDisplayFrequency;
        public uint dmICMMethod;
        public uint dmICMIntent;
        public uint dmMediaType;
        public uint dmDitherType;
        public uint dmReserved1;
        public uint dmReserved2;
        public uint dmPanningWidth;
        public uint dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool EnumDisplaySettings(string deviceName, int modeNum, ref DEVMODE devMode);

    public static string[] GetModes() {
        var set = new SortedSet<string>();
        var dm = new DEVMODE();
        dm.dmSize = (ushort)Marshal.SizeOf(typeof(DEVMODE));
        int i = 0;
        while (EnumDisplaySettings(null, i, ref dm)) {
            if (dm.dmBitsPerPel >= 24) {
                set.Add(string.Format("{0}x{1}@{2}Hz", dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
            }
            i++;
        }
        var arr = new string[set.Count];
        set.CopyTo(arr);
        return arr;
    }
}
'@
    if (-not ('DisplayModeProbe' -as [type])) {
        Add-Type -TypeDefinition $displayHelperType -ErrorAction Stop
    }
    $DisplayReport.displayModes = @([DisplayModeProbe]::GetModes())
    $displayStatus = if ($DisplayReport.monitors.Count -or $DisplayReport.displayModes.Count) { 'supported' } else { 'unavailable' }
    $Capabilities.Add((New-ProbeResult -Name 'DisplayEdidAndRefreshRates' -Status $displayStatus -Detail "Monitors: $($DisplayReport.monitors.Count), Modes: $($DisplayReport.displayModes.Count)" -Source 'root\wmi:WmiMonitor*, user32:EnumDisplaySettings'))
}
catch {
    Write-CollectorLog -Level 'ERROR' -Message "Display collection failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'DisplayEdidAndRefreshRates' -Status 'failed' -Detail 'Display/EDID query failed' -Source 'root\wmi:WmiMonitor*' -Error $_.Exception.Message))
}

#endregion

#region 9. Keyboard Lighting & Battery

function Read-AcerSmbiosLighting {
    param([byte[]]$Bytes)
    for ($position = 0; $position + 4 -le $Bytes.Length;) {
        $length = [int]$Bytes[$position + 1]
        $end = $position + $length
        if ($length -lt 4 -or $end -gt $Bytes.Length) { throw 'Invalid SMBIOS structure length.' }
        if ($Bytes[$position] -eq 172) {
            if ($length -lt 6) { throw 'Truncated Acer SMBIOS type 172.' }
            $entries = @{}
            for ($offset = $position + 6; $offset + 3 -le $end; $offset += 3) {
                $entries[[int]$Bytes[$offset]] = [int]$Bytes[$offset + 1] -bor ([int]$Bytes[$offset + 2] -shl 8)
            }
            $zones = $entries[8]
            $rgb = $entries[10] -eq 2
            return [ordered]@{
                major = [int]$Bytes[$position + 4]
                minor = [int]$Bytes[$position + 5]
                keyboardZoneDeclaration = $zones
                rgbKeyboardDeclared = $rgb
                keyboardZoneCount = if ($rgb -and $zones -in 1, 3, 4) { $zones } else { $null }
                lightbarsDeclared = $entries[23] -eq 1
            }
        }
        if ($Bytes[$position] -eq 127) { break }
        $position = $end
        while ($position + 1 -lt $Bytes.Length -and ($Bytes[$position] -ne 0 -or $Bytes[$position + 1] -ne 0)) { $position++ }
        if ($position + 1 -ge $Bytes.Length) { throw 'Unterminated SMBIOS string area.' }
        $position += 2
    }
}

function Get-AcerWmiLighting {
    param($GamingClass)
    $report = [ordered]@{
        keyboardStatus = 'unverified'
        smbiosStatus = 'unavailable'
        smbiosError = $null
        smbios = $null
        methods = [ordered]@{}
        lightbarProbe = [ordered]@{ status = 'unverified'; firmwareStatus = $null; ledCounts = $null; error = $null }
        lightbarInterfaceDetected = $false
        instanceError = $null
    }
    try {
        $tables = @(Get-CimInstance -Namespace 'root\wmi' -ClassName 'MSSmBios_RawSMBiosTables' -ErrorAction Stop)
        if ($tables.Count) { $report.smbiosStatus = 'notDetected' }
        foreach ($row in $tables) {
            if (-not $row.SMBiosData) { continue }
            $report.smbios = Read-AcerSmbiosLighting -Bytes $row.SMBiosData
            if ($report.smbios) {
                $report.smbiosStatus = 'detected'
                break
            }
        }
    }
    catch {
        $report.smbiosStatus = 'failed'
        $report.smbiosError = $_.Exception.Message
    }

    $signatures = [ordered]@{
        SetGamingKBBacklight = @{ gmInput = 'UInt8Array'; gmOutput = 'UInt32' }
        SetGamingRgbKb = @{ gmInput = 'UInt64'; gmOutput = 'UInt32' }
        SetGamingLED = @{ gmInput = 'UInt8Array'; gmOutput = 'UInt32' }
        GetGamingLED = @{ gmInput = 'UInt32'; gmOutput = 'UInt8Array'; gmReturn = 'UInt8' }
    }
    foreach ($name in $signatures.Keys) {
        $method = if ($GamingClass) { $GamingClass.CimClassMethods[$name] }
        $parameters = [ordered]@{}
        if ($method) {
            foreach ($parameter in $method.Parameters) {
                $direction = if ($parameter.Name -eq 'gmInput') { 'In' } else { 'Out' }
                $qualifier = $parameter.Qualifiers[$direction]
                $parameters[$parameter.Name] = [ordered]@{
                    type = [string]$parameter.CimType
                    directionMatches = ($null -ne $qualifier -and $qualifier.Value -eq $true)
                }
            }
        }
        $matchesSignature = [bool]$method
        foreach ($parameterName in $signatures[$name].Keys) {
            $parameter = $parameters[$parameterName]
            if (-not $parameter -or -not $parameter.directionMatches -or
                $parameter.type -ne $signatures[$name][$parameterName]) { $matchesSignature = $false }
        }
        $report.methods[$name] = [ordered]@{
            present = [bool]$method
            signatureMatches = $matchesSignature
            parameters = $parameters
        }
    }

    if ($report.smbiosStatus -eq 'failed') { $report.keyboardStatus = 'failed' }
    if (-not $GamingClass -or -not $report.smbios) { return $report }
    $declaredKeyboard = $report.smbios.keyboardZoneCount
    $declaredBars = $report.smbios.lightbarsDeclared
    if (-not ($declaredKeyboard -or $declaredBars)) { return $report }
    $settersMatch = $report.methods.SetGamingKBBacklight.signatureMatches -and
        $report.methods.SetGamingRgbKb.signatureMatches -and $report.methods.SetGamingLED.signatureMatches
    try {
        $instance = Get-CimInstance -Namespace 'root\wmi' -ClassName 'AcerGamingFunction' -ErrorAction Stop |
            Select-Object -First 1
    }
    catch {
        $report.keyboardStatus = 'failed'
        $report.instanceError = $_.Exception.Message
        return $report
    }
    if (-not $instance) {
        $report.keyboardStatus = 'unavailable'
        return $report
    }
    if ($declaredKeyboard -and $settersMatch) { $report.keyboardStatus = 'supported' }

    # Same read-only query and version-dependent masks as AcerEcLightingProtocol.
    $major = $report.smbios.major
    $minor = $report.smbios.minor
    $extended = $major -gt 2 -or ($major -eq 2 -and $minor -ge 91)
    if (-not ($declaredBars -and $report.methods.GetGamingLED.signatureMatches -and
        ($extended -or ($major -eq 2 -and $minor -ge 86)))) { return $report }
    $probe = $report.lightbarProbe
    try {
        $result = Invoke-CimMethod -InputObject $instance -MethodName 'GetGamingLED' -Arguments @{ gmInput = [uint32]0x10 } -ErrorAction Stop
        $probe.firmwareStatus = $result.gmReturn
        if ($null -eq $result.gmReturn -or $result.gmReturn -ne 0) { throw 'GetGamingLED did not return a successful firmware status.' }
        $width = if ($extended) { 2 } else { 1 }
        if ($result.gmOutput.Count -lt (5 + 4 * $width)) { throw 'Truncated GetGamingLED capability response.' }
        $counts = [ordered]@{}
        $offset = 5
        foreach ($side in 'front', 'left', 'right', 'rear') {
            $mask = [int]$result.gmOutput[$offset]
            if ($extended) { $mask = $mask -bor ([int]$result.gmOutput[$offset + 1] -shl 8) }
            $counts[$side] = 0
            for ($i = 0; $i -lt 4 * $width; $i++) {
                if ((($mask -shr (2 * $i)) -band 3) -ne 3) { $counts[$side]++ }
            }
            $offset += $width
        }
        $probe.ledCounts = $counts
        $probe.status = 'supported'
        $report.lightbarInterfaceDetected = $settersMatch -and [bool]($counts.Values | Where-Object { $_ -gt 0 })
    }
    catch {
        $probe.status = 'failed'
        $probe.error = $_.Exception.Message
    }
    return $report
}

function Get-HidLightingDescriptors {
    param(
        [string[]]$Filter = @('ENEK5130', '1025174B', 'VID_048D', 'VID_04F2', 'VID_0B05', 'VID_0D62', 'VID_05AF', 'ENEK', 'PID_667B', 'PID_0117', 'PID_BA51')
    )
    if (-not ('PreySenseHidLightingProbe' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public sealed class PreySenseHidFeatureField
{
    public string ReportId { get; set; }
    public string UsagePage { get; set; }
    public string Usage { get; set; }
    public bool IsRange { get; set; }
    public int BitSize { get; set; }
    public int ReportCount { get; set; }
}

public sealed class PreySenseHidCollectionInfo
{
    public int EnumerationIndex { get; set; }
    public string SanitizedPath { get; set; }
    public bool OpenSucceeded { get; set; }
    public int OpenWin32Error { get; set; }
    public string VendorId { get; set; }
    public string ProductId { get; set; }
    public string VersionNumber { get; set; }
    public string UsagePage { get; set; }
    public string Usage { get; set; }
    public int InputReportByteLength { get; set; }
    public int OutputReportByteLength { get; set; }
    public int FeatureReportByteLength { get; set; }
    public int FeatureValueCapsCount { get; set; }
    public int FeatureButtonCapsCount { get; set; }
    public List<string> FeatureReportIds { get; set; }
    public List<PreySenseHidFeatureField> FeatureFields { get; set; }
    public bool HasReportA1 { get; set; }
    public bool HasReportA2 { get; set; }
    public bool HasReportA3 { get; set; }
    public bool HasReportA4 { get; set; }
    public string ReadOnlyReportA1Hex { get; set; }
    public List<string> AdvertisedTargets { get; set; }
    public int ReportA1Win32Error { get; set; }
}

public static class PreySenseHidLightingProbe
{
    [StructLayout(LayoutKind.Sequential)]
    private struct SP_DEVICE_INTERFACE_DATA
    {
        public uint cbSize;
        public Guid InterfaceClassGuid;
        public uint Flags;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HIDD_ATTRIBUTES
    {
        public uint Size;
        public ushort VendorID;
        public ushort ProductID;
        public ushort VersionNumber;
    }

    [DllImport("hid.dll", SetLastError = true)]
    private static extern void HidD_GetHidGuid(out Guid hidGuid);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetAttributes(SafeFileHandle handle, ref HIDD_ATTRIBUTES attrs);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle handle, out IntPtr data);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_FreePreparsedData(IntPtr data);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern int HidP_GetCaps(IntPtr data, [Out] byte[] caps);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern int HidP_GetValueCaps(int reportType, [Out] byte[] valueCaps, ref ushort valueCapsLength, IntPtr data);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetFeature(SafeFileHandle handle, [In, Out] byte[] report, int length);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern IntPtr SetupDiGetClassDevs(ref Guid classGuid, IntPtr enumerator, IntPtr hwndParent, uint flags);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern bool SetupDiEnumDeviceInterfaces(IntPtr devInfo, IntPtr devInfoData, ref Guid guid, uint index, ref SP_DEVICE_INTERFACE_DATA data);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern bool SetupDiGetDeviceInterfaceDetail(IntPtr devInfo, ref SP_DEVICE_INTERFACE_DATA data, IntPtr detail, uint size, out uint reqSize, IntPtr devInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr devInfo);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr sec, uint disp, uint flags, IntPtr tmpl);

    public static string SanitizePath(string rawPath)
    {
        if (string.IsNullOrEmpty(rawPath)) return "";
        string[] parts = rawPath.Split('#');
        if (parts.Length >= 4)
        {
            parts[2] = "<INSTANCE_REDACTED>";
            return string.Join("#", parts);
        }
        return rawPath;
    }

    private static bool MatchesAnyFilter(string path, string[] filters)
    {
        if (filters == null || filters.Length == 0) return false;
        foreach (string f in filters)
        {
            if (!string.IsNullOrEmpty(f) && path.IndexOf(f, StringComparison.OrdinalIgnoreCase) >= 0)
                return true;
        }
        return false;
    }

    public static List<PreySenseHidCollectionInfo> Enumerate(string[] filters)
    {
        var results = new List<PreySenseHidCollectionInfo>();
        Guid hidGuid;
        HidD_GetHidGuid(out hidGuid);
        IntPtr hDevInfo = SetupDiGetClassDevs(ref hidGuid, IntPtr.Zero, IntPtr.Zero, 0x12);
        if (hDevInfo == (IntPtr)(-1)) return results;

        try
        {
            var did = new SP_DEVICE_INTERFACE_DATA();
            did.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVICE_INTERFACE_DATA));
            uint index = 0;
            while (SetupDiEnumDeviceInterfaces(hDevInfo, IntPtr.Zero, ref hidGuid, index, ref did))
            {
                int currentIdx = (int)index;
                index++;

                uint reqSize = 0;
                SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, IntPtr.Zero, 0, out reqSize, IntPtr.Zero);
                if (reqSize <= 4) continue;

                IntPtr pDetail = Marshal.AllocHGlobal((int)reqSize);
                try
                {
                    Marshal.WriteInt32(pDetail, IntPtr.Size == 8 ? 8 : 6);
                    if (!SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, pDetail, reqSize, out reqSize, IntPtr.Zero))
                        continue;

                    IntPtr pPath = new IntPtr(pDetail.ToInt64() + 4);
                    string path = Marshal.PtrToStringAuto(pPath) ?? "";
                    bool filterMatch = MatchesAnyFilter(path, filters);

                    var item = new PreySenseHidCollectionInfo();
                    item.EnumerationIndex = currentIdx;
                    item.SanitizedPath = SanitizePath(path);
                    item.FeatureReportIds = new List<string>();
                    item.FeatureFields = new List<PreySenseHidFeatureField>();
                    item.AdvertisedTargets = new List<string>();

                    using (SafeFileHandle handle = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero))
                    {
                        if (handle.IsInvalid)
                        {
                            item.OpenSucceeded = false;
                            item.OpenWin32Error = Marshal.GetLastWin32Error();
                            if (filterMatch) results.Add(item);
                            continue;
                        }

                        item.OpenSucceeded = true;

                        var attrs = new HIDD_ATTRIBUTES();
                        attrs.Size = (uint)Marshal.SizeOf(typeof(HIDD_ATTRIBUTES));
                        if (HidD_GetAttributes(handle, ref attrs))
                        {
                            item.VendorId = string.Format("0x{0:X4}", attrs.VendorID);
                            item.ProductId = string.Format("0x{0:X4}", attrs.ProductID);
                            item.VersionNumber = string.Format("0x{0:X4}", attrs.VersionNumber);
                        }

                        bool isVendorLightingPage = false;
                        IntPtr pp;
                        if (HidD_GetPreparsedData(handle, out pp))
                        {
                            try
                            {
                                byte[] caps = new byte[64];
                                if (HidP_GetCaps(pp, caps) >= 0)
                                {
                                    ushort usage = BitConverter.ToUInt16(caps, 0);
                                    ushort usagePage = BitConverter.ToUInt16(caps, 2);
                                    item.Usage = string.Format("0x{0:X4}", usage);
                                    item.UsagePage = string.Format("0x{0:X4}", usagePage);
                                    item.InputReportByteLength = BitConverter.ToUInt16(caps, 4);
                                    item.OutputReportByteLength = BitConverter.ToUInt16(caps, 6);
                                    item.FeatureReportByteLength = BitConverter.ToUInt16(caps, 8);
                                    item.FeatureButtonCapsCount = BitConverter.ToUInt16(caps, 58);
                                    item.FeatureValueCapsCount = BitConverter.ToUInt16(caps, 60);

                                    if (usagePage == 0xFF5A || usagePage == 0xFF01 || usagePage == 0xFF02)
                                        isVendorLightingPage = true;

                                    if (!filterMatch && !isVendorLightingPage)
                                        continue;

                                    if (item.FeatureValueCapsCount > 0 && item.FeatureValueCapsCount <= 256)
                                    {
                                        ushort count = (ushort)item.FeatureValueCapsCount;
                                        byte[] vc = new byte[count * 72];
                                        if (HidP_GetValueCaps(2, vc, ref count, pp) >= 0)
                                        {
                                            var reportIds = new HashSet<byte>();
                                            for (int i = 0; i < count; i++)
                                            {
                                                int o = i * 72;
                                                ushort fieldUp = BitConverter.ToUInt16(vc, o);
                                                byte rid = vc[o + 2];
                                                bool isRange = vc[o + 12] != 0;
                                                ushort bitSize = BitConverter.ToUInt16(vc, o + 18);
                                                ushort rptCount = BitConverter.ToUInt16(vc, o + 20);
                                                ushort usageMin = BitConverter.ToUInt16(vc, o + 56);
                                                ushort usageMax = BitConverter.ToUInt16(vc, o + 58);

                                                reportIds.Add(rid);
                                                if (rid == 0xA1) item.HasReportA1 = true;
                                                if (rid == 0xA2) item.HasReportA2 = true;
                                                if (rid == 0xA3) item.HasReportA3 = true;
                                                if (rid == 0xA4) item.HasReportA4 = true;

                                                var fi = new PreySenseHidFeatureField();
                                                fi.ReportId = string.Format("0x{0:X2}", rid);
                                                fi.UsagePage = string.Format("0x{0:X4}", fieldUp);
                                                fi.IsRange = isRange;
                                                fi.Usage = isRange
                                                    ? string.Format("0x{0:X4}..0x{1:X4}", usageMin, usageMax)
                                                    : string.Format("0x{0:X4}", usageMin);
                                                fi.BitSize = bitSize;
                                                fi.ReportCount = rptCount;
                                                item.FeatureFields.Add(fi);
                                            }
                                            var sorted = new List<byte>(reportIds);
                                            sorted.Sort();
                                            foreach (byte r in sorted)
                                                item.FeatureReportIds.Add(string.Format("0x{0:X2}", r));
                                        }
                                    }

                                    // Strictly read-only GetFeature(0xA1) query on UsagePage 0xFF5A collections
                                    if (usagePage == 0xFF5A && item.FeatureReportByteLength >= 2 && item.FeatureReportByteLength <= 4096)
                                    {
                                        byte[] buf = new byte[item.FeatureReportByteLength];
                                        buf[0] = 0xA1;
                                        if (HidD_GetFeature(handle, buf, buf.Length))
                                        {
                                            item.ReadOnlyReportA1Hex = BitConverter.ToString(buf);
                                            if (buf[0] == 0xA1 && buf[1] <= buf.Length - 2)
                                            {
                                                for (int t = 0; t < buf[1]; t++)
                                                    item.AdvertisedTargets.Add(string.Format("0x{0:X2}", buf[2 + t]));
                                            }
                                        }
                                        else
                                        {
                                            item.ReportA1Win32Error = Marshal.GetLastWin32Error();
                                        }
                                    }
                                }
                            }
                            finally
                            {
                                HidD_FreePreparsedData(pp);
                            }
                        }

                        if (filterMatch || isVendorLightingPage)
                            results.Add(item);
                    }
                }
                finally
                {
                    Marshal.FreeHGlobal(pDetail);
                }
            }
        }
        finally
        {
            SetupDiDestroyDeviceInfoList(hDevInfo);
        }

        return results;
    }
}
'@ -Language CSharp -ErrorAction Stop
    }

    $raw = [PreySenseHidLightingProbe]::Enumerate($Filter)
    return @($raw | ForEach-Object {
        [ordered]@{
            enumerationIndex        = $_.EnumerationIndex
            sanitizedPath           = $_.SanitizedPath
            openSucceeded           = $_.OpenSucceeded
            openWin32Error          = $_.OpenWin32Error
            vendorId                = $_.VendorId
            productId               = $_.ProductId
            versionNumber           = $_.VersionNumber
            usagePage               = $_.UsagePage
            usage                   = $_.Usage
            inputReportByteLength   = $_.InputReportByteLength
            outputReportByteLength  = $_.OutputReportByteLength
            featureReportByteLength = $_.FeatureReportByteLength
            featureValueCapsCount   = $_.FeatureValueCapsCount
            featureButtonCapsCount  = $_.FeatureButtonCapsCount
            featureReportIds        = @($_.FeatureReportIds)
            featureFields           = @($_.FeatureFields | ForEach-Object {
                [ordered]@{
                    reportId    = $_.ReportId
                    usagePage   = $_.UsagePage
                    usage       = $_.Usage
                    isRange     = $_.IsRange
                    bitSize     = $_.BitSize
                    reportCount = $_.ReportCount
                }
            })
            hasReportA1             = $_.HasReportA1
            hasReportA2             = $_.HasReportA2
            hasReportA3             = $_.HasReportA3
            hasReportA4             = $_.HasReportA4
            readOnlyReportA1Hex     = $_.ReadOnlyReportA1Hex
            advertisedTargets       = @($_.AdvertisedTargets)
            reportA1Win32Error      = $_.ReportA1Win32Error
        }
    })
}

function Get-KeyboardLighting {
    param($GamingClass)
    $report = [ordered]@{
        status              = 'unverified'
        hidDevices          = @()
        hidDescriptors      = @()
        hidDescriptorStatus = 'notDetected'
        hidDescriptorError  = $null
        hidStatus           = 'notDetected'
        hidError            = $null
        wmi                 = Get-AcerWmiLighting -GamingClass $GamingClass
        controlVerified     = $false
    }
    try {
        $kbHids = @(Get-CimInstance -ClassName 'Win32_PnPEntity' -ErrorAction Stop -Filter "PNPDeviceID LIKE 'HID\\%VID_048D%' OR PNPDeviceID LIKE 'HID\\%1025174B%' OR PNPDeviceID LIKE 'HID\\%VID_04F2%' OR PNPDeviceID LIKE 'HID\\%VID_0B05%' OR PNPDeviceID LIKE 'HID\\%VID_0D62%' OR PNPDeviceID LIKE 'HID\\%VID_05AF%' OR PNPDeviceID LIKE 'HID\\%ENEK%'")
        $report.hidDevices = @($kbHids | ForEach-Object {
            [ordered]@{
                name       = $_.Name
                status     = $_.Status
                service    = $_.Service
                hardwareId = @($_.HardwareID | Select-Object -First 4)
            }
        })
    }
    catch {
        $report.hidError = $_.Exception.Message
    }

    if (Get-Command -Name 'Get-HidLightingDescriptors' -ErrorAction SilentlyContinue) {
        try {
            $report.hidDescriptors = @(Get-HidLightingDescriptors)
            if ($report.hidDescriptors.Count) { $report.hidDescriptorStatus = 'candidatesDetected' }
        }
        catch {
            $report.hidDescriptorStatus = 'failed'
            $report.hidDescriptorError = $_.Exception.Message
        }
    }
    else {
        $report.hidDescriptorStatus = 'unavailable'
    }

    if ($report.hidDevices.Count -or $report.hidDescriptors.Count) {
        $report.hidStatus = 'candidatesDetected'
    }
    elseif ($report.hidError -or $report.hidDescriptorStatus -eq 'failed') {
        $report.hidStatus = 'failed'
    }

    if ($report.wmi.keyboardStatus -eq 'supported') { $report.status = 'supported' }
    elseif ($report.wmi.keyboardStatus -eq 'failed' -and $report.hidStatus -ne 'candidatesDetected') { $report.status = 'failed' }
    elseif ($report.hidStatus -eq 'failed') { $report.status = 'failed' }
    return $report
}

Write-CollectorLog -Level 'INFO' -Message 'Collecting keyboard lighting and battery capabilities...'
$KeyboardLighting = Get-KeyboardLighting -GamingClass $gamingCls
$LightingWmi = $KeyboardLighting.wmi
$zones = if ($LightingWmi.smbios -and $LightingWmi.smbios.keyboardZoneCount) { $LightingWmi.smbios.keyboardZoneCount } else { 'unknown' }
$ff5aDescriptorCount = @($KeyboardLighting.hidDescriptors | Where-Object { $_.usagePage -eq '0xFF5A' }).Count
$lightingError = @($KeyboardLighting.hidError, $KeyboardLighting.hidDescriptorError, $LightingWmi.smbiosError, $LightingWmi.instanceError) | Where-Object { $_ }
$Capabilities.Add((New-ProbeResult -Name 'KeyboardLighting' -Status $KeyboardLighting.status -Detail "Acer WMI keyboard: $($LightingWmi.keyboardStatus); declared zones: $zones; HID PnP candidates: $($KeyboardLighting.hidDevices.Count); HID descriptors: $($KeyboardLighting.hidDescriptors.Count) (0xFF5A: $ff5aDescriptorCount, $($KeyboardLighting.hidDescriptorStatus)); HID status: $($KeyboardLighting.hidStatus); lighting writes not tested" -Source 'Acer SMBIOS type 172, AcerGamingFunction, Win32_PnPEntity, SetupDi/HID' -Error ($lightingError -join '; ')))
$lightbarCounts = if ($LightingWmi.lightbarProbe.ledCounts) {
    ($LightingWmi.lightbarProbe.ledCounts.GetEnumerator() | ForEach-Object { "$($_.Key): $($_.Value)" }) -join ', '
} else { 'unknown' }
$Capabilities.Add((New-ProbeResult -Name 'AcerWmiLightbars' -Status $LightingWmi.lightbarProbe.status -Detail "Read-only LED counts: $lightbarCounts; declared WMI interface detected: $($LightingWmi.lightbarInterfaceDetected); lighting writes not tested" -Source 'AcerGamingFunction:GetGamingLED' -Error $LightingWmi.lightbarProbe.error))

$BatteryReport = [ordered]@{
    status          = 'unavailable'
    win32Battery    = @()
    staticData      = @()
    fullCharged     = @()
    cycleCount      = @()
    chargingControl = [ordered]@{
        status = if ($AcerWmiReport.batteryControl.present) { 'supported' } else { 'unsupported' }
        class  = 'root\wmi:BatteryControl'
        methods = $AcerWmiReport.batteryControl.methods
    }
}

try {
    try {
        $w32Bat = @(Get-SafeCim -ClassName 'Win32_Battery')
        $BatteryReport.win32Battery = @($w32Bat | ForEach-Object {
            [ordered]@{
                name                     = $_.Name
                chemistry                = $_.Chemistry
                designVoltageMv          = $_.DesignVoltage
                estimatedChargeRemaining = $_.EstimatedChargeRemaining
                batteryStatus            = $_.BatteryStatus
            }
        })
    } catch { Write-CollectorLog -Level 'WARN' -Message "Win32_Battery unavailable: $($_.Exception.Message)" }

    try {
        $staticBat = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'BatteryStaticData')
        $BatteryReport.staticData = @($staticBat | ForEach-Object {
            Add-SensitiveLiteral -Value $_.SerialNumber
            Add-SensitiveLiteral -Value $_.UniqueID
            [ordered]@{
                deviceName       = $_.DeviceName
                manufactureName  = $_.ManufactureName
                designedCapacity = $_.DesignedCapacity
                chemistry        = if ($_.Chemistry) { [System.Text.Encoding]::ASCII.GetString([BitConverter]::GetBytes([uint32]$_.Chemistry)).Trim([char]0) } else { $null }
                serialNumber     = '<REDACTED>'
                uniqueId         = '<REDACTED>'
            }
        })
    } catch { Write-CollectorLog -Level 'WARN' -Message "BatteryStaticData unavailable: $($_.Exception.Message)" }

    try {
        $fullBat = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'BatteryFullChargedCapacity')
        $BatteryReport.fullCharged = @($fullBat | ForEach-Object { [ordered]@{ fullChargedCapacity = $_.FullChargedCapacity } })
    } catch { Write-CollectorLog -Level 'WARN' -Message "BatteryFullChargedCapacity unavailable: $($_.Exception.Message)" }

    try {
        $cycleBat = @(Get-SafeCim -Namespace 'root\wmi' -ClassName 'BatteryCycleCount')
        $BatteryReport.cycleCount = @($cycleBat | ForEach-Object { [ordered]@{ cycleCount = $_.CycleCount } })
    } catch { Write-CollectorLog -Level 'WARN' -Message "BatteryCycleCount unavailable: $($_.Exception.Message)" }

    if ($BatteryReport.win32Battery.Count -gt 0 -or $BatteryReport.staticData.Count -gt 0) {
        $BatteryReport.status = 'supported'
    }
    $Capabilities.Add((New-ProbeResult -Name 'BatteryAndChargeLimit' -Status $BatteryReport.status -Detail "Batteries: $($BatteryReport.win32Battery.Count); ChargeLimit WMI: $($BatteryReport.chargingControl.status)" -Source 'Win32_Battery, root\wmi:Battery*'))
}
catch {
    $BatteryReport.status = 'failed'
    Write-CollectorLog -Level 'ERROR' -Message "Battery collection failed: $($_.Exception.Message)"
    $Capabilities.Add((New-ProbeResult -Name 'BatteryAndChargeLimit' -Status 'failed' -Detail 'Battery query failed' -Source 'root\wmi:Battery*' -Error $_.Exception.Message))
}

#endregion

# Inventory USB-C connector and AC adapter devices using hardware IDs only.
$PowerInput = [ordered]@{ status = 'unavailable'; devices = @() }
try {
    $powerDevices = @(Get-SafeCim -ClassName 'Win32_PnPEntity' -Filter "PNPDeviceID LIKE 'ACPI\\PNP0C0A%' OR PNPDeviceID LIKE 'ACPI\\ACPI0003%' OR Service LIKE 'Ucm%' OR Name LIKE '%UCSI%'")
    $PowerInput.devices = @($powerDevices | ForEach-Object {
        [ordered]@{ name = $_.Name; service = $_.Service; status = $_.Status; hardwareId = @($_.HardwareID) }
    })
    if ($PowerInput.devices.Count) { $PowerInput.status = 'supported' }
    $Capabilities.Add((New-ProbeResult -Name 'PowerInputInterfaces' -Status $PowerInput.status -Detail "USB-C and ACPI power interface devices: $($PowerInput.devices.Count)" -Source 'Win32_PnPEntity'))
}
catch {
    $PowerInput.status = 'failed'
    $Capabilities.Add((New-ProbeResult -Name 'PowerInputInterfaces' -Status 'failed' -Detail 'Power input interface inventory failed' -Source 'Win32_PnPEntity' -Error $_.Exception.Message))
}

#region 10. Optional Extract-FirmwareInfo.ps1 Invocation

$FirmwareReport = [ordered]@{
    status = 'unavailable'
    scriptPath = 'tools/hardware-research/Extract-FirmwareInfo.ps1'
    detail = 'Extract-FirmwareInfo.ps1 not present; skipped.'
}

$ExtractScript = Join-Path $PSScriptRoot 'Extract-FirmwareInfo.ps1'
if (Test-Path -LiteralPath $ExtractScript) {
    Write-CollectorLog -Level 'INFO' -Message 'Invoking Extract-FirmwareInfo.ps1...'
    try {
        $cmdInfo = Get-Command -Name $ExtractScript -ErrorAction Stop
        $fwParams = @{}
        if ($cmdInfo.Parameters.ContainsKey('OutputDir')) { $fwParams['OutputDir'] = $FirmwareDir }
        elseif ($cmdInfo.Parameters.ContainsKey('OutDir')) { $fwParams['OutDir'] = $FirmwareDir }
        elseif ($cmdInfo.Parameters.ContainsKey('OutputPath')) { $fwParams['OutputPath'] = $FirmwareDir }

        $fwParams['PassThru'] = $true
        $fwParams['AcquireOfficialFirmware'] = $AcquireOfficialFirmware
        $fwParams['IncludeComparisonFirmware'] = $IncludeComparisonFirmware
        $fwParams['IncludeUnrecognizedFirmware'] = $IncludeUnrecognizedFirmware
        $manifest = & $ExtractScript @fwParams
        $FirmwareReport.status = if ($manifest.local_images_found -gt 0) { 'unverified' } else { 'unavailable' }
        $FirmwareReport.detail = "Source images found: $($manifest.local_images_found). See firmware-manifest.json for acquisition and extraction status."
        $Capabilities.Add((New-ProbeResult -Name 'FirmwareExtraction' -Status $FirmwareReport.status -Detail $FirmwareReport.detail -Source 'Extract-FirmwareInfo.ps1'))
    }
    catch {
        $FirmwareReport.status = 'failed'
        $FirmwareReport.detail = $_.Exception.Message
        Write-CollectorLog -Level 'WARN' -Message "Extract-FirmwareInfo.ps1 failed (non-fatal): $($_.Exception.Message)"
        $Capabilities.Add((New-ProbeResult -Name 'FirmwareExtraction' -Status 'failed' -Detail 'Extract-FirmwareInfo.ps1 failed' -Source 'Extract-FirmwareInfo.ps1' -Error $_.Exception.Message))
    }
}
else {
    $Capabilities.Add((New-ProbeResult -Name 'FirmwareExtraction' -Status 'unavailable' -Detail 'Extract-FirmwareInfo.ps1 not found; skipped' -Source 'tools/hardware-research'))
}

#endregion

#region 11. Write JSON Reports, SUMMARY.md, Logs & ZIP

Write-CollectorLog -Level 'INFO' -Message 'Writing JSON artifacts and SUMMARY.md...'

$HardwareJson = [ordered]@{
    system           = $SystemInfo
    ecDiscovery      = $EcDiscovery
    keyboardLighting = $KeyboardLighting
    battery          = $BatteryReport
    powerInput       = $PowerInput
    pciDevices       = $PciDevices
}

$CapabilitiesJson = [ordered]@{
    collectorVersion = $ScriptVersion
    collectedAtUtc   = $SystemInfo.collectedAtUtc
    taxonomy         = @('supported', 'unsupported', 'unavailable', 'unverified', 'failed')
    capabilities     = $Capabilities
}

# Optional read-only live EC XRAM 0x054E / 0x0554 / 0x0800..0x0883 collection when PreySenseDriver is already running (PS 5.1 & PS 7 compatible)
$FansReport['liveEcXram'] = [ordered]@{
    status = 'unavailable'
    detail = 'PreySenseDriver service is not running'
}
if ($CpuReport.preySenseDriver.status -eq 'supported') {
    try {
        if (-not ('PreySenseEcProbe' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class PreySenseEcProbe
{
    private const uint GENERIC_READ = 0x80000000;
    private const uint GENERIC_WRITE = 0x40000000;
    private const uint OPEN_EXISTING = 3;
    private const uint IOCTL_PORT_READ = 0x80006430;
    private const uint IOCTL_PORT_WRITE = 0x80006434;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateFileW(string lpFileName, uint dwDesiredAccess, uint dwShareMode, IntPtr lpSecurityAttributes, uint dwCreationDisposition, uint dwFlagsAndAttributes, IntPtr hTemplateFile);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool DeviceIoControl(IntPtr hDevice, uint dwIoControlCode, byte[] lpInBuffer, int nInBufferSize, byte[] lpOutBuffer, int nOutBufferSize, out int lpBytesReturned, IntPtr lpOverlapped);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);

    private static bool ReadPortByte(IntPtr h, ushort port, out byte value)
    {
        value = 0;
        byte[] inBuf = BitConverter.GetBytes(port);
        byte[] outBuf = new byte[1];
        int ret;
        if (!DeviceIoControl(h, IOCTL_PORT_READ, inBuf, inBuf.Length, outBuf, 1, out ret, IntPtr.Zero) || ret != 1)
            return false;
        value = outBuf[0];
        return true;
    }

    private static bool WritePortByte(IntPtr h, ushort port, byte val)
    {
        byte[] inBuf = new byte[5];
        BitConverter.GetBytes(port).CopyTo(inBuf, 0);
        inBuf[4] = val;
        int ret;
        return DeviceIoControl(h, IOCTL_PORT_WRITE, inBuf, inBuf.Length, null, 0, out ret, IntPtr.Zero);
    }

    public static bool TryReadIteXram(out ushort chipId, out byte xram054E, out byte xram0554, out byte[] table132, out bool coherent, out string detail)
    {
        chipId = 0;
        xram054E = 0;
        xram0554 = 0;
        table132 = new byte[132];
        coherent = false;
        detail = "Could not open \\\\.\\PreySenseDriver";

        IntPtr h = CreateFileW("\\\\.\\PreySenseDriver", GENERIC_READ | GENERIC_WRITE, 0, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
        if (h == IntPtr.Zero || h == new IntPtr(-1))
        {
            detail = "CreateFileW(\\\\.\\PreySenseDriver) failed (Win32=" + Marshal.GetLastWin32Error() + ")";
            return false;
        }
        try
        {
            ushort idxPort = 0, datPort = 0;
            ushort[] pairs = new ushort[] { 0x2E, 0x2F, 0x4E, 0x4F };
            string detection = "";
            for (int p = 0; p < pairs.Length; p += 2)
            {
                byte hi, lo;
                if (WritePortByte(h, pairs[p], 0x20) && ReadPortByte(h, pairs[p + 1], out hi) &&
                    WritePortByte(h, pairs[p], 0x21) && ReadPortByte(h, pairs[p + 1], out lo))
                {
                    ushort id = (ushort)((hi << 8) | lo);
                    detection += string.Format(" 0x{0:X2}/0x{1:X2}=0x{2:X4};", pairs[p], pairs[p+1], id);
                    if (id != 0xFFFF && id != 0x0000 && (hi == 0x55 || hi == 0x85 || hi == 0x89 || hi == 0x82))
                    {
                        idxPort = pairs[p];
                        datPort = pairs[p + 1];
                        chipId = id;
                        break;
                    }
                }
                else detection += string.Format(" 0x{0:X2}/0x{1:X2}=I/O failed (Win32={2});", pairs[p], pairs[p+1], Marshal.GetLastWin32Error());
            }
            if (idxPort == 0)
            {
                detail = "No supported ITE Super I/O chip detected. Raw probe:" + detection;
                return false;
            }

            if (!ReadXramByte(h, idxPort, datPort, 0x054E, out xram054E) ||
                !ReadXramByte(h, idxPort, datPort, 0x0554, out xram0554))
            {
                detail = "EC2I XRAM read failed at 0x054E/0x0554.";
                return false;
            }

            byte[] second = new byte[132];
            if (!ReadXramRange(h, idxPort, datPort, 0x0800, table132) ||
                !ReadXramRange(h, idxPort, datPort, 0x0800, second))
            {
                detail = "EC2I XRAM read failed at 0x0800..0x0883.";
                return false;
            }

            byte finalFanm;
            coherent = ReadXramByte(h, idxPort, datPort, 0x0554, out finalFanm) && finalFanm == xram0554;
            for (int i = 0; i < 132; i++)
            {
                if (table132[i] != second[i]) { coherent = false; break; }
            }
            byte[] extra = new byte[6];
            bool hasBacklight =
                ReadXramByte(h, idxPort, datPort, 0x0548, out extra[0]) &&
                ReadXramByte(h, idxPort, datPort, 0x032F, out extra[1]) &&
                ReadXramByte(h, idxPort, datPort, 0x0F44, out extra[2]) &&
                ReadXramByte(h, idxPort, datPort, 0x05F2, out extra[3]) &&
                ReadXramByte(h, idxPort, datPort, 0x0A0A, out extra[4]) &&
                ReadXramByte(h, idxPort, datPort, 0x0561, out extra[5]);
            byte r016F = 0, r0549 = 0, r054A = 0, r0563 = 0, r0564 = 0, r0AF0 = 0, r0AF1 = 0, r0AF2 = 0;
            byte r0558 = 0, r0559 = 0, r056D = 0, r05DE = 0, r05DF = 0, r0B4D = 0;
            bool ok016F = ReadXramByte(h, idxPort, datPort, 0x016F, out r016F);
            bool ok0549 = ReadXramByte(h, idxPort, datPort, 0x0549, out r0549);
            bool ok054A = ReadXramByte(h, idxPort, datPort, 0x054A, out r054A);
            bool ok0563 = ReadXramByte(h, idxPort, datPort, 0x0563, out r0563);
            bool ok0564 = ReadXramByte(h, idxPort, datPort, 0x0564, out r0564);
            bool ok0AF0 = ReadXramByte(h, idxPort, datPort, 0x0AF0, out r0AF0);
            bool ok0AF1 = ReadXramByte(h, idxPort, datPort, 0x0AF1, out r0AF1);
            bool ok0AF2 = ReadXramByte(h, idxPort, datPort, 0x0AF2, out r0AF2);
            bool ok0558 = ReadXramByte(h, idxPort, datPort, 0x0558, out r0558);
            bool ok0559 = ReadXramByte(h, idxPort, datPort, 0x0559, out r0559);
            bool ok056D = ReadXramByte(h, idxPort, datPort, 0x056D, out r056D);
            bool ok05DE = ReadXramByte(h, idxPort, datPort, 0x05DE, out r05DE) & ReadXramByte(h, idxPort, datPort, 0x05DF, out r05DF);
            bool ok0B4D = ReadXramByte(h, idxPort, datPort, 0x0B4D, out r0B4D);
            string cfSummary = string.Format(
                " CF(slot={0},EFN={1}/{2},0x0563={3},0x0564={4},0x0AF0..2={5}/{6}/{7},CTMP={8},GTMP={9},ACTP={10},0x05DE={11},EUBC={12})",
                ok016F ? r016F.ToString() : "?",
                ok0549 ? r0549.ToString() : "?",
                ok054A ? r054A.ToString() : "?",
                ok0563 ? string.Format("0x{0:X2}", r0563) : "?",
                ok0564 ? string.Format("0x{0:X2}", r0564) : "?",
                ok0AF0 ? string.Format("{0:X2}", r0AF0) : "?",
                ok0AF1 ? r0AF1.ToString() : "?",
                ok0AF2 ? r0AF2.ToString() : "?",
                ok0558 ? r0558.ToString() : "?",
                ok0559 ? r0559.ToString() : "?",
                ok056D ? string.Format("0x{0:X2}", r056D) : "?",
                ok05DE ? (r05DE | (r05DF << 8)).ToString() : "?",
                ok0B4D ? string.Format("0x{0:X2}", r0B4D) : "?");
            detail = string.Format("ITE EC2I 0x{0:X2}/0x{1:X2} ChipID=0x{2:X4}", idxPort, datPort, chipId) +
                (hasBacklight ? string.Format(" KBD(0x0548=0x{0:X2},step={1},pwm={2}%,to={3}s,rem={4}s,0x0561=0x{5:X2})",
                    extra[0], extra[1], extra[2], extra[3], extra[4], extra[5]) : "") +
                cfSummary;
            return true;
        }
        finally
        {
            CloseHandle(h);
        }
    }

    // Bounded reads of the ACPI-declared EC power fields and ERM4 profile window.
    public static bool TryReadAcpiRange(ulong address, int length, out byte[] bytes, out string detail)
    {
        bytes = null;
        detail = "Address not qualified";
        if (!((length == 4 && (address == 0xFE800514UL || address == 0xFE708514UL)) ||
              (length == 256 && (address == 0xFE800400UL || address == 0xFE708400UL)))) return false;
        IntPtr h = CreateFileW("\\\\.\\PreySenseDriver", GENERIC_READ | GENERIC_WRITE, 0,
            IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
        if (h == IntPtr.Zero || h == new IntPtr(-1))
        {
            detail = "Driver open failed (Win32=" + Marshal.GetLastWin32Error() + ")";
            return false;
        }
        try
        {
            byte[] data = new byte[length];
            byte[] one = new byte[1];
            for (int i = 0; i < length; i++)
            {
                int ret;
                byte[] input = BitConverter.GetBytes(address + (ulong)i);
                if (!DeviceIoControl(h, 0x80006498, input, input.Length, one, 1, out ret, IntPtr.Zero) || ret != 1)
                {
                    detail = "Physical read failed at offset " + i + " (Win32=" + Marshal.GetLastWin32Error() + ")";
                    return false;
                }
                data[i] = one[0];
            }
            bytes = data;
            detail = "Read-only ACPI memory capture";
            return true;
        }
        finally { CloseHandle(h); }
    }

    private static bool ReadXramByte(IntPtr h, ushort idxPort, ushort datPort, ushort addr, out byte val)
    {
        val = 0;
        return WritePortByte(h, idxPort, 0x2E) && WritePortByte(h, datPort, 0x11) &&
               WritePortByte(h, idxPort, 0x2F) && WritePortByte(h, datPort, (byte)(addr >> 8)) &&
               WritePortByte(h, idxPort, 0x2E) && WritePortByte(h, datPort, 0x10) &&
               WritePortByte(h, idxPort, 0x2F) && WritePortByte(h, datPort, (byte)(addr & 0xFF)) &&
               WritePortByte(h, idxPort, 0x2E) && WritePortByte(h, datPort, 0x12) &&
               WritePortByte(h, idxPort, 0x2F) && ReadPortByte(h, datPort, out val);
    }

    private static bool ReadXramRange(IntPtr h, ushort idxPort, ushort datPort, ushort start, byte[] buf)
    {
        int lastHi = -1;
        for (int i = 0; i < buf.Length; i++)
        {
            ushort addr = (ushort)(start + i);
            byte hi = (byte)(addr >> 8);
            if (hi != lastHi)
            {
                if (!WritePortByte(h, idxPort, 0x2E) || !WritePortByte(h, datPort, 0x11) ||
                    !WritePortByte(h, idxPort, 0x2F) || !WritePortByte(h, datPort, hi))
                    return false;
                lastHi = hi;
            }
            if (!WritePortByte(h, idxPort, 0x2E) || !WritePortByte(h, datPort, 0x10) ||
                !WritePortByte(h, idxPort, 0x2F) || !WritePortByte(h, datPort, (byte)(addr & 0xFF)) ||
                !WritePortByte(h, idxPort, 0x2E) || !WritePortByte(h, datPort, 0x12) ||
                !WritePortByte(h, idxPort, 0x2F) || !ReadPortByte(h, datPort, out buf[i]))
                return false;
        }
        return true;
    }
}
'@ -ErrorAction Stop
        }

        [uint16]$chipId = 0
        [byte]$xram054E = 0
        [byte]$xram0554 = 0
        $table132 = $null
        [bool]$coherent = $false
        [string]$ecDetail = $null
        $modeBefore = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
        $okEc = [PreySenseEcProbe]::TryReadIteXram([ref]$chipId, [ref]$xram054E, [ref]$xram0554, [ref]$table132, [ref]$coherent, [ref]$ecDetail)
        $modeAfter = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
        $modeBeforeHex = if ($modeBefore.ok) { '0x{0:X2}' -f (($modeBefore.outputU64 -shr 8) -band 0xFF) } else { $null }
        $modeAfterHex = if ($modeAfter.ok) { '0x{0:X2}' -f (($modeAfter.outputU64 -shr 8) -band 0xFF) } else { $null }

        $decodedObj = if ($okEc -and $coherent -and $modeBeforeHex -and $modeBeforeHex -eq $modeAfterHex) { ConvertFrom-AcerFanTable $table132 $SystemInfo $chipId }

        $FansReport['liveEcXram'] = [ordered]@{
            status        = if ($okEc) { 'supported' } else { 'unavailable' }
            chipId        = if ($okEc) { ('0x{0:X4}' -f $chipId) } else { $null }
            xram054E      = if ($okEc) { ('0x{0:X2}' -f $xram054E) } else { $null }
            esidVariant   = if ($okEc) { [int]($xram054E -band 1) } else { $null }
            xram0554Fanm  = if ($okEc) { [int]$xram0554 } else { $null }
            detail        = $ecDetail
            tableCoherent = $coherent
            wmiModeBefore = $modeBeforeHex
            wmiModeAfter  = $modeAfterHex
            stableWmiMode = if ($okEc -and $coherent -and $modeBeforeHex -and $modeBeforeHex -eq $modeAfterHex) { $modeBeforeHex } else { $null }
            raw0800Hex    = if ($okEc) { [System.BitConverter]::ToString($table132).Replace('-', '').ToLowerInvariant() } else { $null }
            decodedTable  = $decodedObj
        }
        $Capabilities.Add((New-ProbeResult -Name 'LiveEcXramFanTable' -Status $FansReport['liveEcXram'].status -Detail "$ecDetail; 0x054E=$(('0x{0:X2}' -f $xram054E)); coherent=$coherent" -Source 'PreySenseDriver EC2I'))
    }
    catch {
        $FansReport['liveEcXram'] = [ordered]@{
            status = 'unavailable'
            detail = $_.Exception.Message
        }
    }
}

# Independent of EC2I availability: inspect only DSDT-confirmed, model-qualified regions.
$CpuReport['acpiEcMemory'] = [ordered]@{ status = 'unavailable'; detail = 'No qualified ACPI capture' }
if ($CpuReport.preySenseDriver.status -eq 'supported' -and ('PreySenseEcProbe' -as [type])) {
    try {
        $model = [string]$SystemInfo.computerSystem.model
        $board = [string]$SystemInfo.baseBoard.product
        $base = $null
        if ($model -match '^(Predator\s+)?PHN16S-I51$' -and $board -eq 'FPACE_PTB') { $base = [uint64]4269802496 }
        elseif (($model -match '^(Predator\s+)?PH16-71
        if ($null -ne $base) {
            $confirmed = $false
            foreach ($file in @(Get-ChildItem -LiteralPath $AcpiDir -Filter 'DSDT_*.bin' -File)) {
                $hex = [BitConverter]::ToString([IO.File]::ReadAllBytes($file.FullName)).Replace('-', '')
                $eram = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]($base + 0x100))).Replace('-', '')
                $erm4 = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]$base)).Replace('-', '')
                if ($hex.Contains('5B804552414D000C' + $eram + '0B0001') -and
                    $hex.Contains('5B8045524D34000C' + $erm4 + '0B0001')) { $confirmed = $true; break }
            }
            if ($confirmed) {
                $before = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                [byte[]]$power = $null; [byte[]]$power2 = $null; [byte[]]$erm = $null; [byte[]]$erm2 = $null
                [string]$detail = ''; [string]$detail2 = ''; [string]$profileDetail = ''; [string]$profileDetail2 = ''
                $powerOk = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power, [ref]$detail)
                $powerOk2 = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power2, [ref]$detail2)
                $ermOk = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm, [ref]$profileDetail)
                $ermOk2 = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm2, [ref]$profileDetail2)
                $after = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                $modeStable = $before.ok -and $after.ok -and (($before.outputU64 -shr 8) -band 0xFF) -eq (($after.outputU64 -shr 8) -band 0xFF)
                $powerHex = if ($powerOk) { [BitConverter]::ToString($power) } else { $null }
                $powerHex2 = if ($powerOk2) { [BitConverter]::ToString($power2) } else { $null }
                $ermHex = if ($ermOk) { [BitConverter]::ToString($erm) } else { $null }
                $ermHex2 = if ($ermOk2) { [BitConverter]::ToString($erm2) } else { $null }
                $CpuReport['acpiEcMemory'] = [ordered]@{
                    status = $(if ($powerOk -or $ermOk) { 'unverified' } else { 'unavailable' })
                    detail = 'Static DSDT addresses confirmed; raw observations only'
                    eramPl1Pl2Hex = $powerHex
                    eramPl1Pl2SecondHex = $powerHex2
                    eramPowerCoherent = ($modeStable -and $powerOk -and $powerOk2 -and $powerHex -eq $powerHex2)
                    eramReadDetail = @($detail, $detail2)
                    erm4Hex = $ermHex
                    erm4SecondHex = $ermHex2
                    erm4Coherent = ($modeStable -and $ermOk -and $ermOk2 -and $ermHex -eq $ermHex2)
                    erm4ReadDetail = @($profileDetail, $profileDetail2)
                    stableWmiMode = $(if ($modeStable) { '0x{0:X2}' -f (($before.outputU64 -shr 8) -band 0xFF) })
                }
            } else { $CpuReport.acpiEcMemory.detail = 'Expected static ERAM/ERM4 declarations were not found' }
        }
    } catch { $CpuReport.acpiEcMemory.detail = $_.Exception.Message }
}

Write-SafeJson -Data $HardwareJson -Path (Join-Path $ReportDir 'hardware.json')
Write-SafeJson -Data $CapabilitiesJson -Path (Join-Path $ReportDir 'capabilities.json')
Write-SafeJson -Data $AcerWmiReport -Path (Join-Path $ReportDir 'acer-wmi.json')
Write-SafeJson -Data $FansReport -Path (Join-Path $ReportDir 'fans.json')
Write-SafeJson -Data $CpuReport -Path (Join-Path $ReportDir 'cpu.json')
Write-SafeJson -Data $GpuReport -Path (Join-Path $ReportDir 'gpu.json')
Write-SafeJson -Data $DisplayReport -Path (Join-Path $ReportDir 'display.json')
Write-SafeJson -Data $FirmwareReport -Path (Join-Path $FirmwareDir 'firmware-status.json')

$capRows = ($Capabilities | ForEach-Object {
    "| $($_.name) | ``$($_.status)`` | $($_.detail) |"
}) -join "`n"

$gpuNames = ($GpuReport.adapters | ForEach-Object { "- $($_.name) (VEN_$($_.vendorId) DEV_$($_.deviceId), Driver $($_.driverVersion))" }) -join "`n"
$cpuNames = ($CpuReport.processors | ForEach-Object { "- $($_.name) ($($_.numberOfCores)C/$($_.numberOfLogicalProcessors)T)" }) -join "`n"

$productName = if ($SystemInfo.product) { $SystemInfo.product.name }
$SummaryMd = @"
# PreySense Hardware Research Report

- **Generated (UTC)**: $($SystemInfo.collectedAtUtc)
- **Collector Version**: $ScriptVersion
- **Elevated (Admin)**: $IsAdmin
- **System Model**: $($SystemInfo.computerSystem.model) ($($SystemInfo.computerSystem.manufacturer))
- **Product**: $productName
- **Motherboard**: $($SystemInfo.baseBoard.manufacturer) $($SystemInfo.baseBoard.product) ($($SystemInfo.baseBoard.version))
- **BIOS / EC**: $($SystemInfo.bios.smbiosBiosVersion) ($($SystemInfo.bios.releaseDate)) / EC $($SystemInfo.ecVersion)
- **OS**: $($SystemInfo.os.caption) ($($SystemInfo.os.version), Build $($SystemInfo.os.buildNumber))

## CPU
$cpuNames

## GPUs
$gpuNames

## Lighting discovery
The lighting capability rows distinguish Acer SMBIOS/WMI discovery from HID PnP candidates and read-only HID descriptor inspection (``UsagePage``, report byte lengths, Feature Report IDs, and read-only ``GetFeature(0xA1)`` targets on ``0xFF5A``). The probe does not exercise lighting writes.

## Capability Matrix
| Capability | Status | Detail |
| --- | --- | --- |
$capRows

## Files Included
- ``hardware.json`` - System identity, EC discovery, keyboard lighting, battery, PCI IDs
- ``capabilities.json`` - Normalized capability matrix (``supported``, ``unsupported``, ``unavailable``, ``unverified``, ``failed``)
- ``acer-wmi.json`` - ``root\wmi`` Acer classes, methods, and safe read-only probes
- ``fans.json`` - Fan modes, CoolBoost, native fan table probe, optional ``-MeasureFans`` RPM samples, and optional ``-ValidateCompassBoost`` write/readback/restoration results
- ``cpu.json`` - CPU topology, Intel host bridge PCI IDs, thermal services, and ``PreySenseDriver`` status
- ``gpu.json`` - GPU adapters, NVPCF, ``nvidia-smi`` power/vBIOS, and MUX/DDS status
- ``display.json`` - Monitor EDID metadata (serials redacted) and supported display modes
- ``acpi/`` - Exported ``HKLM\HARDWARE\ACPI`` binary tables (excluding ``MSDM``/``SLIC``) + ``acpi-index.json``
- ``firmware/`` - Output from ``Extract-FirmwareInfo.ps1`` if present
- ``logs/collector.log`` - Execution log
"@

[System.IO.File]::WriteAllText((Join-Path $ReportDir 'SUMMARY.md'), (Protect-RedactedText -Text $SummaryMd), [System.Text.UTF8Encoding]::new($false))
Write-CollectorLog -Level 'INFO' -Message 'Collection complete.'
[System.IO.File]::WriteAllLines($LogPath, $script:LogEntries, [System.Text.UTF8Encoding]::new($false))

Add-Type -AssemblyName System.IO.Compression.FileSystem -ErrorAction Stop
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $ReportDir, $ZipPath, [System.IO.Compression.CompressionLevel]::Optimal, $true)

[PSCustomObject]@{
    ReportDirectory = $ReportDir
    ZipArchive      = $ZipPath
    Capabilities    = $Capabilities.Count
}
 -and $board -eq 'Discovery_RTX') -or
                ($model -match '^(Predator\s+)?PH18-71
        if ($null -ne $base) {
            $confirmed = $false
            foreach ($file in @(Get-ChildItem -LiteralPath $AcpiDir -Filter 'DSDT_*.bin' -File)) {
                $hex = [BitConverter]::ToString([IO.File]::ReadAllBytes($file.FullName)).Replace('-', '')
                $eram = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]($base + 0x100))).Replace('-', '')
                $erm4 = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]$base)).Replace('-', '')
                if ($hex.Contains('5B804552414D000C' + $eram + '0B0001') -and
                    $hex.Contains('5B8045524D34000C' + $erm4 + '0B0001')) { $confirmed = $true; break }
            }
            if ($confirmed) {
                $before = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                [byte[]]$power = $null; [byte[]]$power2 = $null; [byte[]]$erm = $null; [byte[]]$erm2 = $null
                [string]$detail = ''; [string]$detail2 = ''; [string]$profileDetail = ''; [string]$profileDetail2 = ''
                $powerOk = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power, [ref]$detail)
                $powerOk2 = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power2, [ref]$detail2)
                $ermOk = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm, [ref]$profileDetail)
                $ermOk2 = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm2, [ref]$profileDetail2)
                $after = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                $modeStable = $before.ok -and $after.ok -and (($before.outputU64 -shr 8) -band 0xFF) -eq (($after.outputU64 -shr 8) -band 0xFF)
                $powerHex = if ($powerOk) { [BitConverter]::ToString($power) } else { $null }
                $powerHex2 = if ($powerOk2) { [BitConverter]::ToString($power2) } else { $null }
                $ermHex = if ($ermOk) { [BitConverter]::ToString($erm) } else { $null }
                $ermHex2 = if ($ermOk2) { [BitConverter]::ToString($erm2) } else { $null }
                $CpuReport['acpiEcMemory'] = [ordered]@{
                    status = $(if ($powerOk -or $ermOk) { 'unverified' } else { 'unavailable' })
                    detail = 'Static DSDT addresses confirmed; raw observations only'
                    eramPl1Pl2Hex = $powerHex
                    eramPl1Pl2SecondHex = $powerHex2
                    eramPowerCoherent = ($modeStable -and $powerOk -and $powerOk2 -and $powerHex -eq $powerHex2)
                    eramReadDetail = @($detail, $detail2)
                    erm4Hex = $ermHex
                    erm4SecondHex = $ermHex2
                    erm4Coherent = ($modeStable -and $ermOk -and $ermOk2 -and $ermHex -eq $ermHex2)
                    erm4ReadDetail = @($profileDetail, $profileDetail2)
                    stableWmiMode = $(if ($modeStable) { '0x{0:X2}' -f (($before.outputU64 -shr 8) -band 0xFF) })
                }
            } else { $CpuReport.acpiEcMemory.detail = 'Expected static ERAM/ERM4 declarations were not found' }
        }
    } catch { $CpuReport.acpiEcMemory.detail = $_.Exception.Message }
}

Write-SafeJson -Data $HardwareJson -Path (Join-Path $ReportDir 'hardware.json')
Write-SafeJson -Data $CapabilitiesJson -Path (Join-Path $ReportDir 'capabilities.json')
Write-SafeJson -Data $AcerWmiReport -Path (Join-Path $ReportDir 'acer-wmi.json')
Write-SafeJson -Data $FansReport -Path (Join-Path $ReportDir 'fans.json')
Write-SafeJson -Data $CpuReport -Path (Join-Path $ReportDir 'cpu.json')
Write-SafeJson -Data $GpuReport -Path (Join-Path $ReportDir 'gpu.json')
Write-SafeJson -Data $DisplayReport -Path (Join-Path $ReportDir 'display.json')
Write-SafeJson -Data $FirmwareReport -Path (Join-Path $FirmwareDir 'firmware-status.json')

$capRows = ($Capabilities | ForEach-Object {
    "| $($_.name) | ``$($_.status)`` | $($_.detail) |"
}) -join "`n"

$gpuNames = ($GpuReport.adapters | ForEach-Object { "- $($_.name) (VEN_$($_.vendorId) DEV_$($_.deviceId), Driver $($_.driverVersion))" }) -join "`n"
$cpuNames = ($CpuReport.processors | ForEach-Object { "- $($_.name) ($($_.numberOfCores)C/$($_.numberOfLogicalProcessors)T)" }) -join "`n"

$productName = if ($SystemInfo.product) { $SystemInfo.product.name }
$SummaryMd = @"
# PreySense Hardware Research Report

- **Generated (UTC)**: $($SystemInfo.collectedAtUtc)
- **Collector Version**: $ScriptVersion
- **Elevated (Admin)**: $IsAdmin
- **System Model**: $($SystemInfo.computerSystem.model) ($($SystemInfo.computerSystem.manufacturer))
- **Product**: $productName
- **Motherboard**: $($SystemInfo.baseBoard.manufacturer) $($SystemInfo.baseBoard.product) ($($SystemInfo.baseBoard.version))
- **BIOS / EC**: $($SystemInfo.bios.smbiosBiosVersion) ($($SystemInfo.bios.releaseDate)) / EC $($SystemInfo.ecVersion)
- **OS**: $($SystemInfo.os.caption) ($($SystemInfo.os.version), Build $($SystemInfo.os.buildNumber))

## CPU
$cpuNames

## GPUs
$gpuNames

## Lighting discovery
The lighting capability rows distinguish Acer SMBIOS/WMI discovery from HID PnP candidates and read-only HID descriptor inspection (``UsagePage``, report byte lengths, Feature Report IDs, and read-only ``GetFeature(0xA1)`` targets on ``0xFF5A``). The probe does not exercise lighting writes.

## Capability Matrix
| Capability | Status | Detail |
| --- | --- | --- |
$capRows

## Files Included
- ``hardware.json`` - System identity, EC discovery, keyboard lighting, battery, PCI IDs
- ``capabilities.json`` - Normalized capability matrix (``supported``, ``unsupported``, ``unavailable``, ``unverified``, ``failed``)
- ``acer-wmi.json`` - ``root\wmi`` Acer classes, methods, and safe read-only probes
- ``fans.json`` - Fan modes, CoolBoost, native fan table probe, optional ``-MeasureFans`` RPM samples, and optional ``-ValidateCompassBoost`` write/readback/restoration results
- ``cpu.json`` - CPU topology, Intel host bridge PCI IDs, thermal services, and ``PreySenseDriver`` status
- ``gpu.json`` - GPU adapters, NVPCF, ``nvidia-smi`` power/vBIOS, and MUX/DDS status
- ``display.json`` - Monitor EDID metadata (serials redacted) and supported display modes
- ``acpi/`` - Exported ``HKLM\HARDWARE\ACPI`` binary tables (excluding ``MSDM``/``SLIC``) + ``acpi-index.json``
- ``firmware/`` - Output from ``Extract-FirmwareInfo.ps1`` if present
- ``logs/collector.log`` - Execution log
"@

[System.IO.File]::WriteAllText((Join-Path $ReportDir 'SUMMARY.md'), (Protect-RedactedText -Text $SummaryMd), [System.Text.UTF8Encoding]::new($false))
Write-CollectorLog -Level 'INFO' -Message 'Collection complete.'
[System.IO.File]::WriteAllLines($LogPath, $script:LogEntries, [System.Text.UTF8Encoding]::new($false))

Add-Type -AssemblyName System.IO.Compression.FileSystem -ErrorAction Stop
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $ReportDir, $ZipPath, [System.IO.Compression.CompressionLevel]::Optimal, $true)

[PSCustomObject]@{
    ReportDirectory = $ReportDir
    ZipArchive      = $ZipPath
    Capabilities    = $Capabilities.Count
}
 -and $board -eq 'EQS_RTX')) { $base = [uint64]4268786688 }
        if ($null -ne $base) {
            $confirmed = $false
            foreach ($file in @(Get-ChildItem -LiteralPath $AcpiDir -Filter 'DSDT_*.bin' -File)) {
                $hex = [BitConverter]::ToString([IO.File]::ReadAllBytes($file.FullName)).Replace('-', '')
                $eram = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]($base + 0x100))).Replace('-', '')
                $erm4 = [BitConverter]::ToString([BitConverter]::GetBytes([uint32]$base)).Replace('-', '')
                if ($hex.Contains('5B804552414D000C' + $eram + '0B0001') -and
                    $hex.Contains('5B8045524D34000C' + $erm4 + '0B0001')) { $confirmed = $true; break }
            }
            if ($confirmed) {
                $before = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                [byte[]]$power = $null; [byte[]]$power2 = $null; [byte[]]$erm = $null; [byte[]]$erm2 = $null
                [string]$detail = ''; [string]$detail2 = ''; [string]$profileDetail = ''; [string]$profileDetail2 = ''
                $powerOk = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power, [ref]$detail)
                $powerOk2 = [PreySenseEcProbe]::TryReadAcpiRange(($base + 0x114), 4, [ref]$power2, [ref]$detail2)
                $ermOk = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm, [ref]$profileDetail)
                $ermOk2 = [PreySenseEcProbe]::TryReadAcpiRange($base, 256, [ref]$erm2, [ref]$profileDetail2)
                $after = Invoke-AcerWmiMethod -ClassName 'AcerGamingFunction' -MethodName 'GetGamingMiscSetting' -InputValue 0x000B
                $modeStable = $before.ok -and $after.ok -and (($before.outputU64 -shr 8) -band 0xFF) -eq (($after.outputU64 -shr 8) -band 0xFF)
                $powerHex = if ($powerOk) { [BitConverter]::ToString($power) } else { $null }
                $powerHex2 = if ($powerOk2) { [BitConverter]::ToString($power2) } else { $null }
                $ermHex = if ($ermOk) { [BitConverter]::ToString($erm) } else { $null }
                $ermHex2 = if ($ermOk2) { [BitConverter]::ToString($erm2) } else { $null }
                $CpuReport['acpiEcMemory'] = [ordered]@{
                    status = $(if ($powerOk -or $ermOk) { 'unverified' } else { 'unavailable' })
                    detail = 'Static DSDT addresses confirmed; raw observations only'
                    eramPl1Pl2Hex = $powerHex
                    eramPl1Pl2SecondHex = $powerHex2
                    eramPowerCoherent = ($modeStable -and $powerOk -and $powerOk2 -and $powerHex -eq $powerHex2)
                    eramReadDetail = @($detail, $detail2)
                    erm4Hex = $ermHex
                    erm4SecondHex = $ermHex2
                    erm4Coherent = ($modeStable -and $ermOk -and $ermOk2 -and $ermHex -eq $ermHex2)
                    erm4ReadDetail = @($profileDetail, $profileDetail2)
                    stableWmiMode = $(if ($modeStable) { '0x{0:X2}' -f (($before.outputU64 -shr 8) -band 0xFF) })
                }
            } else { $CpuReport.acpiEcMemory.detail = 'Expected static ERAM/ERM4 declarations were not found' }
        }
    } catch { $CpuReport.acpiEcMemory.detail = $_.Exception.Message }
}

Write-SafeJson -Data $HardwareJson -Path (Join-Path $ReportDir 'hardware.json')
Write-SafeJson -Data $CapabilitiesJson -Path (Join-Path $ReportDir 'capabilities.json')
Write-SafeJson -Data $AcerWmiReport -Path (Join-Path $ReportDir 'acer-wmi.json')
Write-SafeJson -Data $FansReport -Path (Join-Path $ReportDir 'fans.json')
Write-SafeJson -Data $CpuReport -Path (Join-Path $ReportDir 'cpu.json')
Write-SafeJson -Data $GpuReport -Path (Join-Path $ReportDir 'gpu.json')
Write-SafeJson -Data $DisplayReport -Path (Join-Path $ReportDir 'display.json')
Write-SafeJson -Data $FirmwareReport -Path (Join-Path $FirmwareDir 'firmware-status.json')

$capRows = ($Capabilities | ForEach-Object {
    "| $($_.name) | ``$($_.status)`` | $($_.detail) |"
}) -join "`n"

$gpuNames = ($GpuReport.adapters | ForEach-Object { "- $($_.name) (VEN_$($_.vendorId) DEV_$($_.deviceId), Driver $($_.driverVersion))" }) -join "`n"
$cpuNames = ($CpuReport.processors | ForEach-Object { "- $($_.name) ($($_.numberOfCores)C/$($_.numberOfLogicalProcessors)T)" }) -join "`n"

$productName = if ($SystemInfo.product) { $SystemInfo.product.name }
$SummaryMd = @"
# PreySense Hardware Research Report

- **Generated (UTC)**: $($SystemInfo.collectedAtUtc)
- **Collector Version**: $ScriptVersion
- **Elevated (Admin)**: $IsAdmin
- **System Model**: $($SystemInfo.computerSystem.model) ($($SystemInfo.computerSystem.manufacturer))
- **Product**: $productName
- **Motherboard**: $($SystemInfo.baseBoard.manufacturer) $($SystemInfo.baseBoard.product) ($($SystemInfo.baseBoard.version))
- **BIOS / EC**: $($SystemInfo.bios.smbiosBiosVersion) ($($SystemInfo.bios.releaseDate)) / EC $($SystemInfo.ecVersion)
- **OS**: $($SystemInfo.os.caption) ($($SystemInfo.os.version), Build $($SystemInfo.os.buildNumber))

## CPU
$cpuNames

## GPUs
$gpuNames

## Lighting discovery
The lighting capability rows distinguish Acer SMBIOS/WMI discovery from HID PnP candidates and read-only HID descriptor inspection (``UsagePage``, report byte lengths, Feature Report IDs, and read-only ``GetFeature(0xA1)`` targets on ``0xFF5A``). The probe does not exercise lighting writes.

## Capability Matrix
| Capability | Status | Detail |
| --- | --- | --- |
$capRows

## Files Included
- ``hardware.json`` - System identity, EC discovery, keyboard lighting, battery, PCI IDs
- ``capabilities.json`` - Normalized capability matrix (``supported``, ``unsupported``, ``unavailable``, ``unverified``, ``failed``)
- ``acer-wmi.json`` - ``root\wmi`` Acer classes, methods, and safe read-only probes
- ``fans.json`` - Fan modes, CoolBoost, native fan table probe, optional ``-MeasureFans`` RPM samples, and optional ``-ValidateCompassBoost`` write/readback/restoration results
- ``cpu.json`` - CPU topology, Intel host bridge PCI IDs, thermal services, and ``PreySenseDriver`` status
- ``gpu.json`` - GPU adapters, NVPCF, ``nvidia-smi`` power/vBIOS, and MUX/DDS status
- ``display.json`` - Monitor EDID metadata (serials redacted) and supported display modes
- ``acpi/`` - Exported ``HKLM\HARDWARE\ACPI`` binary tables (excluding ``MSDM``/``SLIC``) + ``acpi-index.json``
- ``firmware/`` - Output from ``Extract-FirmwareInfo.ps1`` if present
- ``logs/collector.log`` - Execution log
"@

[System.IO.File]::WriteAllText((Join-Path $ReportDir 'SUMMARY.md'), (Protect-RedactedText -Text $SummaryMd), [System.Text.UTF8Encoding]::new($false))
Write-CollectorLog -Level 'INFO' -Message 'Collection complete.'
[System.IO.File]::WriteAllLines($LogPath, $script:LogEntries, [System.Text.UTF8Encoding]::new($false))

Add-Type -AssemblyName System.IO.Compression.FileSystem -ErrorAction Stop
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $ReportDir, $ZipPath, [System.IO.Compression.CompressionLevel]::Optimal, $true)

[PSCustomObject]@{
    ReportDirectory = $ReportDir
    ZipArchive      = $ZipPath
    Capabilities    = $Capabilities.Count
}
