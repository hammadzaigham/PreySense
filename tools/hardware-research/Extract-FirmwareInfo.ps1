<#
.SYNOPSIS
    Discovers local Acer BIOS/EC firmware images, extracts understood EC payloads,
    and records firmware/EC metadata for PreySense hardware compatibility research.

.DESCRIPTION
    Read-only offline firmware inspection tool. Discovers locally available Acer BIOS
    update packages or firmware images (such as C:\Windows\Firmware\*.fd and local
    Acer update directories), identifies EC architecture, board IDs, version strings,
    and SHA-256 checksums, extracts embedded EC payloads when the layout is understood
    (e.g., ITE EC-V / Quanta ZBJ-KQ / Insyde $_IFLASH_ECIMG), and optionally invokes
    tools/extract_factory_fans.py for verified layouts.

    When no local firmware image is found, records local SMBIOS/BIOS/EC reference
    metadata and Acer support download guidance.

    SAFETY: Never flashes firmware and never dumps SPI flash or NVRAM.

.PARAMETER FirmwarePath
    Optional path to a specific firmware file (.fd, .bin, .rom, .cap) or directory.

.PARAMETER SearchPaths
    Optional list of directories to scan for firmware images. When omitted, scans
    standard Windows/Acer firmware locations (e.g., C:\Windows\Firmware).

.PARAMETER OutputDir
    Directory where firmware-manifest.json, extracted EC payloads, and decoded
    factory fan tables are written. Defaults to .\firmware-info.

.PARAMETER NoExtract
    If set, records metadata and hashes without writing extracted EC payload files.

.PARAMETER Quiet
    Suppresses informational console output.

.PARAMETER PassThru
    Returns the manifest object to the pipeline.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $false)]
    [string]$FirmwarePath,

    [Parameter(Mandatory = $false)]
    [string[]]$SearchPaths,

    [Parameter(Mandatory = $false)]
    [string]$OutputDir = (Join-Path (Get-Location).Path "firmware-info"),

    [switch]$AcquireOfficialFirmware,
    [switch]$IncludeComparisonFirmware,
    [switch]$IncludeUnrecognizedFirmware,
    [string]$AcerModel,
    [string]$AcerBiosVersion,
    [switch]$NoExtract,

    [switch]$Quiet,

    [switch]$PassThru
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Info {
    param([string]$Message)
    if (-not $Quiet) {
        Write-Host $Message
    }
}

function Redact-Path {
    param([string]$PathValue)
    if ([string]::IsNullOrWhiteSpace($PathValue)) {
        return $PathValue
    }
    $result = $PathValue
    if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {
        $escapedProfile = [regex]::Escape($env:USERPROFILE)
        $result = [regex]::Replace($result, $escapedProfile, 'C:\Users\<REDACTED>', [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    }
    $result = [regex]::Replace($result, '(?i)([A-Za-z]:\\Users\\)([^\\/:*?"<>|]+)', '$1<REDACTED>')
    return $result
}

function Get-Sha256Hex {
    param([byte[]]$Bytes)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $hash = $sha.ComputeHash($Bytes)
        return ([System.BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
    }
    finally {
        $sha.Dispose()
    }
}

function Get-SystemReferenceMetadata {
    $manufacturer = $null
    $model = $null
    $biosVersion = $null
    $biosReleaseDate = $null
    $ecVersion = $null
    $queryStatus = "supported"

    try {
        $cs = Get-CimInstance -ClassName Win32_ComputerSystem -Property Manufacturer, Model -ErrorAction Stop
        $manufacturer = $cs.Manufacturer
        $model = $cs.Model
    }
    catch {
        $queryStatus = "partial"
    }

    try {
        $bios = Get-CimInstance -ClassName Win32_BIOS -ErrorAction Stop
        $biosVersion = $bios.SMBIOSBIOSVersion
        if ($bios.ReleaseDate) {
            $biosReleaseDate = $bios.ReleaseDate.ToString("yyyy-MM-dd")
        }
        $ecMajor = $bios.EmbeddedControllerMajorVersion
        $ecMinor = $bios.EmbeddedControllerMinorVersion
        if ($null -ne $ecMajor -and $null -ne $ecMinor -and $ecMajor -ne 255 -and $ecMinor -ne 255) {
            $ecVersion = "$ecMajor.$($ecMinor.ToString('00'))"
        }
    }
    catch {
        $queryStatus = "partial"
    }

    $motherboard = $null
    $firmwareIds = @()
    try {
        $board = Get-CimInstance -ClassName Win32_BaseBoard -Property Product -ErrorAction Stop | Select-Object -First 1
        if ($board) { $motherboard = $board.Product }
        $firmwareIds = @(Get-CimInstance -ClassName Win32_PnPEntity -Filter "PNPClass='Firmware'" -Property HardwareID -ErrorAction Stop |
            ForEach-Object { $_.HardwareID } |
            Where-Object { $_ -match '^UEFI\\RES_\{[0-9A-Fa-f-]{36}\}$' } |
            Sort-Object -Unique)
    } catch {
        $queryStatus = "partial"
    }

    return [ordered]@{
        query_status      = $queryStatus
        manufacturer      = $manufacturer
        model             = $model
        bios_version      = $biosVersion
        bios_release_date = $biosReleaseDate
        ec_version        = $ecVersion
        motherboard       = $motherboard
        uefi_resource_ids = $firmwareIds
        acer_support_url  = "https://www.acer.com/us-en/support/drivers-and-manuals"
        notes             = "If no local BIOS/EC image was discovered, download the official Acer BIOS package for your model, extract its .fd/.bin/.rom payload (without flashing), and re-run Extract-FirmwareInfo.ps1 -FirmwarePath <path>."
    }
}

function Inspect-FirmwareFile {
    param(
        [System.IO.FileInfo]$File,
        [string]$ExtractDir,
        [bool]$ShouldExtract,
        [string]$FactoryFanScript
    )

    if ($File.Length -eq 0) {
        return [ordered]@{
            file_name    = $File.Name
            source_path  = Redact-Path $File.FullName
            size_bytes   = $File.Length
            source_sha256 = (Get-FileHash -LiteralPath $File.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            status       = "source_only"
            reason       = "The source is empty."
        }
    }

    function Read-FirmwareRange {
        param([System.IO.Stream]$Stream, [long]$Offset, [int]$Length)

        $buffer = New-Object byte[] $Length
        $Stream.Position = $Offset
        $read = 0
        while ($read -lt $Length) {
            $count = $Stream.Read($buffer, $read, $Length - $read)
            if ($count -eq 0) { throw "Unexpected end of firmware at offset $($Offset + $read)." }
            $read += $count
        }
        return ,$buffer
    }

    function Export-FirmwareRange {
        param([System.IO.Stream]$Stream, [long]$Offset, [long]$Length, [string]$OutputPath)

        $sha = [System.Security.Cryptography.SHA256]::Create()
        $temporary = $null
        $output = $null
        try {
            if ($OutputPath) {
                $temporary = $OutputPath + '.' + [guid]::NewGuid().ToString('N') + '.tmp'
                $output = [System.IO.File]::Create($temporary)
            }
            $Stream.Position = $Offset
            $buffer = New-Object byte[] 1MB
            while ($Length -gt 0) {
                $count = $Stream.Read($buffer, 0, [int][Math]::Min($buffer.Length, $Length))
                if ($count -eq 0) { throw "Unexpected end of firmware at offset $($Stream.Position)." }
                [void]$sha.TransformBlock($buffer, 0, $count, $null, 0)
                if ($output) { $output.Write($buffer, 0, $count) }
                $Length -= $count
            }
            [void]$sha.TransformFinalBlock([byte[]]@(), 0, 0)
            if ($output) {
                $output.Dispose()
                if ([System.IO.File]::Exists($OutputPath)) {
                    $backup = $temporary + '.previous'
                    [System.IO.File]::Replace($temporary, $OutputPath, $backup)
                    [System.IO.File]::Delete($backup)
                }
                else {
                    [System.IO.File]::Move($temporary, $OutputPath)
                }
            }
            return ([System.BitConverter]::ToString($sha.Hash) -replace '-', '').ToLowerInvariant()
        }
        finally {
            if ($output) { $output.Dispose() }
            if ($temporary) { [System.IO.File]::Delete($temporary) }
            $sha.Dispose()
        }
    }

    $markers = New-Object System.Collections.Generic.HashSet[string]
    $ecPayloads = New-Object System.Collections.Generic.List[object]
    $iteMatches = New-Object System.Collections.Generic.List[object]
    $iflashCount = 0
    $iflashEcOffsets = New-Object System.Collections.Generic.List[long]
    $iflashRecordOffsets = New-Object System.Collections.Generic.List[long]
    $boardIds = New-Object System.Collections.Generic.HashSet[string]
    $ecVersions = New-Object System.Collections.Generic.HashSet[string]
    $boardPattern = '([A-Z0-9]{3}-[A-Z0-9]{2}|ZGRJ)[ \t]{1,64}\$(\d{1,6}\.\d{1,6})[ \t]{1,64}\$(\d{4}/\d{2}/\d{2})\$(\d{1,12})\$'
    $chunkSize = 1MB
    $lookAhead = 256
    $stream = [System.IO.File]::OpenRead($File.FullName)
    try {
        $sourceSha256 = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        for ([long]$offset = 0; $offset -lt $stream.Length; $offset += $chunkSize) {
            $length = [int][Math]::Min($chunkSize + $lookAhead, $stream.Length - $offset)
            $ascii = [System.Text.Encoding]::ASCII.GetString((Read-FirmwareRange $stream $offset $length))
            if ($ascii.Contains('ITE EC-V')) {
                foreach ($m in [regex]::Matches($ascii, 'ITE EC-V\d{1,6}\.\d{1,6}[ \t]{0,64}\x00(?:QUANTA\x00)?')) {
                    if ($m.Index -lt $chunkSize) {
                        $iteMatches.Add(@{ Index = $offset + $m.Index; Value = $m.Value })
                    }
                }
            }
            if ($ascii.Contains('$_IFLASH')) {
                foreach ($m in [regex]::Matches($ascii, '\$_IFLASH(?:_EC_IMG_|_ECIMG)?')) {
                    if ($m.Index -ge $chunkSize) { continue }
                    $iflashCount++
                    if ($m.Value -eq '$_IFLASH_ECIMG') { $iflashEcOffsets.Add($offset + $m.Index) }
                    if ($m.Value -eq '$_IFLASH_EC_IMG_') { $iflashRecordOffsets.Add($offset + $m.Index) }
                }
            }
            foreach ($marker in @("QUANTA", "Insyde", "NUVOTON")) {
                if ($ascii.Contains($marker)) { [void]$markers.Add($marker) }
            }
            if ($ascii.Contains('ENE') -and [regex]::IsMatch($ascii, 'ENE[ \t]{1,64}(?:KB9|EC)')) {
                [void]$markers.Add("ENE EC")
            }
            if ($ascii.Contains('$')) {
                foreach ($m in [regex]::Matches($ascii, $boardPattern)) {
                    [void]$boardIds.Add($m.Groups[1].Value)
                    [void]$ecVersions.Add("$($m.Groups[2].Value) ($($m.Groups[3].Value))")
                }
            }
        }

        if ($iteMatches.Count -gt 0) { [void]$markers.Add("ITE EC-V") }
        if ($iflashCount -gt 0) { [void]$markers.Add('$_IFLASH') }
        if ($iflashEcOffsets.Count -gt 0) { [void]$markers.Add('$_IFLASH_ECIMG') }
        if ($iflashRecordOffsets.Count -gt 0) { [void]$markers.Add('$_IFLASH_EC_IMG_') }

        $ecArchitecture = "Unknown"
        if ($iteMatches.Count -gt 0) {
            $ecArchitecture = "ITE (8051/RISC-V EC)"
        }
        elseif ($iflashEcOffsets.Count -gt 0 -or $iflashRecordOffsets.Count -gt 0) {
            $ecArchitecture = "Insyde EC"
        }
        elseif ($markers.Contains("ENE EC")) {
            $ecArchitecture = "ENE EC"
        }
        elseif ($markers.Contains("NUVOTON")) {
            $ecArchitecture = "Nuvoton EC"
        }

        $payloadIndex = 0
        $completeRanges = New-Object System.Collections.Generic.List[object]
        $safeBase = [System.IO.Path]::GetFileNameWithoutExtension($File.Name) -replace '[^A-Za-z0-9._-]', '_'
        foreach ($offset in $iflashRecordOffsets) {
            $dataOffset = $offset + 24
            if ($dataOffset -gt $stream.Length) { continue }
            $sizes = Read-FirmwareRange $stream ($offset + 16) 8
            $span = [long][System.BitConverter]::ToUInt32($sizes, 0)
            $len = [long][System.BitConverter]::ToUInt32($sizes, 4)
            $next = $dataOffset + $span
            if ($len -eq 0 -or $span -ne ($len + 8) -or ($next + 24) -gt $stream.Length) { continue }
            $paddingAndHeader = Read-FirmwareRange $stream ($next - 8) 32
            if ([System.BitConverter]::ToUInt64($paddingAndHeader, 0) -ne 0 -or
                [System.Text.Encoding]::ASCII.GetString($paddingAndHeader, 8, 16) -ne '$_IFLASH_BIOSCER') { continue }
            $certificateSpan = [long][System.BitConverter]::ToUInt32($paddingAndHeader, 24)
            $certificateLength = [long][System.BitConverter]::ToUInt32($paddingAndHeader, 28)
            if ($certificateLength -eq 0 -or $certificateSpan -lt $certificateLength -or
                ($next + 24 + $certificateSpan) -gt $stream.Length) { continue }

            $path = if ($ShouldExtract) { Join-Path $ExtractDir ("${safeBase}_iflash_ec_${payloadIndex}.bin") }
            $ecSha256 = Export-FirmwareRange $stream $dataOffset $len $path
            $ecPayloads.Add([ordered]@{
                index                  = $payloadIndex
                format                 = 'Insyde-$_IFLASH_EC_IMG_'
                ec_architecture        = "Insyde EC"
                marker_text            = '$_IFLASH_EC_IMG_'
                payload_offset         = ('0x{0:X}' -f $dataOffset)
                payload_size_bytes     = $len
                payload_sha256         = $ecSha256
                extraction_status      = "complete"
                boundary_evidence      = "Declared component length, zero padding and adjacent in-bounds BIOS certificate record."
                board_id               = $null
                ec_version             = $null
                ec_build_date          = $null
                extracted_payload_file = Redact-Path $path
            })
            $completeRanges.Add(@{ Start = $dataOffset; End = $dataOffset + $len })
            $payloadIndex++
        }
        foreach ($m in $iteMatches) {
            $markerOffset = $m.Index
            $insideCompleteComponent = $false
            foreach ($range in $completeRanges) {
                if ($markerOffset -ge $range.Start -and $markerOffset -lt $range.End) {
                    $insideCompleteComponent = $true
                    break
                }
            }
            if ($insideCompleteComponent) { continue }
            $base = $markerOffset - 0x1000
            if ($base -lt 0) {
                continue
            }

            $defaultSize = 0x27000
            $available = $stream.Length - $base
            $payloadSize = [Math]::Min($defaultSize, $available)
            if ($payloadSize -lt 0x2000) {
                continue
            }

            $ecBytes = Read-FirmwareRange $stream $base $payloadSize
            $ecSha256 = Get-Sha256Hex -Bytes $ecBytes
            $ecAscii = [System.Text.Encoding]::ASCII.GetString($ecBytes)

            $localBoardId = $null
            $localVer = $null
            $localBuild = $null
            $vm = [regex]::Match($ecAscii, $boardPattern)
            if ($vm.Success) {
                $localBoardId = $vm.Groups[1].Value
                $localVer = $vm.Groups[2].Value
                $localBuild = $vm.Groups[3].Value
            }

            $hasQuantaSignature = ($ecBytes.Length -ge 8 -and
                $ecBytes[0] -eq 0x02 -and $ecBytes[1] -eq 0x01 -and
                $ecBytes[2] -eq 0x00 -and $ecBytes[3] -eq 0x02)

            $extractedPath = $null
            if ($ShouldExtract) {
                $ecFileName = "{0}_ec_{1}.bin" -f $safeBase, $payloadIndex
                $ecOutPath = Join-Path $ExtractDir $ecFileName
                [System.IO.File]::WriteAllBytes($ecOutPath, $ecBytes)
                $extractedPath = Redact-Path $ecOutPath
            }

            $ecPayloads.Add([ordered]@{
                index                  = $payloadIndex
                format                 = if ($hasQuantaSignature) { "ITE-EC-Quanta" } else { "ITE-EC" }
                ec_architecture        = $ecArchitecture
                marker_text            = ($m.Value -replace '\x00', ' ').Trim()
                payload_offset         = ('0x{0:X}' -f $base)
                payload_size_bytes     = $payloadSize
                payload_sha256         = $ecSha256
                extraction_status      = if ($available -lt $defaultSize) { "partial" } else { "unverified" }
                boundary_evidence      = "ITE marker and legacy research window without a declared payload length."
                board_id               = $localBoardId
                ec_version             = $localVer
                ec_build_date          = $localBuild
                extracted_payload_file = $extractedPath
            })
            $payloadIndex++
        }

        if ($ecPayloads.Count -eq 0 -and $iflashEcOffsets.Count -gt 0) {
            foreach ($offset in $iflashEcOffsets) {
                $headerSize = 24
                if ($offset + $headerSize -le $stream.Length) {
                    $len = [System.BitConverter]::ToUInt32((Read-FirmwareRange $stream ($offset + 16) 4), 0)
                    $dataOffset = $offset + $headerSize
                    if ($len -ge 0x1000 -and $len -le 0x100000 -and ($dataOffset + $len) -le $stream.Length) {
                        $ecBytes = Read-FirmwareRange $stream $dataOffset $len
                        $ecSha256 = Get-Sha256Hex -Bytes $ecBytes
                        $extractedPath = $null
                        if ($ShouldExtract) {
                            $ecFileName = "{0}_iflash_ec_{1}.bin" -f $safeBase, $payloadIndex
                            $ecOutPath = Join-Path $ExtractDir $ecFileName
                            [System.IO.File]::WriteAllBytes($ecOutPath, $ecBytes)
                            $extractedPath = Redact-Path $ecOutPath
                        }
                        $ecPayloads.Add([ordered]@{
                            index                  = $payloadIndex
                            format                 = 'Insyde-$_IFLASH_ECIMG'
                            ec_architecture        = "Insyde EC"
                            marker_text            = '$_IFLASH_ECIMG'
                            payload_offset         = ('0x{0:X}' -f $dataOffset)
                            payload_size_bytes     = $len
                            payload_sha256         = $ecSha256
                            extraction_status      = "unverified"
                            boundary_evidence      = "Length from legacy IFLASH header interpretation."
                            board_id               = $null
                            ec_version             = $null
                            ec_build_date          = $null
                            extracted_payload_file = $extractedPath
                        })
                        $payloadIndex++
                    }
                }
            }
        }

    }
    finally {
        $stream.Dispose()
    }

    $fanDecodeStatus = "not_run"
    $fanTablesFile = $null
    if ($ShouldExtract -and ($boardIds.Contains("ZBJ-KQ") -or $boardIds.Contains("ZGRJ")) -and -not [string]::IsNullOrWhiteSpace($FactoryFanScript) -and (Test-Path $FactoryFanScript)) {
        $pythonCmd = Get-Command python -ErrorAction SilentlyContinue
        if ($null -eq $pythonCmd) {
            $pythonCmd = Get-Command python3 -ErrorAction SilentlyContinue
        }
        if ($null -ne $pythonCmd) {
            $safeBase = [System.IO.Path]::GetFileNameWithoutExtension($File.Name) -replace '[^A-Za-z0-9._-]', '_'
            $fanOutDir = Join-Path $ExtractDir ("fan-tables-" + $safeBase)
            try {
                $procOutput = & $pythonCmd.Source $FactoryFanScript $File.FullName $fanOutDir 2>&1
                if ($LASTEXITCODE -eq 0 -and (Test-Path (Join-Path $fanOutDir "factory-fan-tables.json"))) {
                    $fanDecodeStatus = "decoded"
                    $fanTablesFile = Redact-Path (Join-Path $fanOutDir "factory-fan-tables.json")
                }
                else {
                    $fanDecodeStatus = "unsupported_layout"
                }
            }
            catch {
                $fanDecodeStatus = "failed"
            }
        }
        else {
            $fanDecodeStatus = "python_unavailable"
        }
    }

    return [ordered]@{
        file_name             = $File.Name
        source_path           = Redact-Path $File.FullName
        size_bytes            = $File.Length
        source_sha256         = $sourceSha256
        status                = "inspected"
        ec_architecture       = $ecArchitecture
        detected_markers      = @($markers | Sort-Object)
        iflash_marker_count   = $iflashCount
        board_ids             = [string[]]$boardIds
        ec_version_strings    = [string[]]$ecVersions
        extracted_ec_payloads = $ecPayloads.ToArray()
        factory_fan_tables    = [ordered]@{
            status     = $fanDecodeStatus
            json_file  = $fanTablesFile
        }
    }
}

# --- Main execution ---
$shouldExtract = -not $NoExtract.IsPresent
if (-not (Test-Path $OutputDir)) {
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
}
$resolvedOutputDir = (Resolve-Path $OutputDir).Path

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..") -ErrorAction SilentlyContinue
$factoryFanScript = $null
$bundledDecoder = Join-Path $PSScriptRoot 'extract_factory_fans.py'
if (Test-Path -LiteralPath $bundledDecoder) {
    $factoryFanScript = $bundledDecoder
}
elseif ($null -ne $repoRoot) {
    $candidate = Join-Path $repoRoot.Path "tools\extract_factory_fans.py"
    if (Test-Path $candidate) {
        $factoryFanScript = $candidate
    }
}

$candidateFiles = New-Object System.Collections.Generic.List[System.IO.FileInfo]
$seenPaths = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
$extensions = @(".fd", ".bin", ".rom", ".cap")
$systemRef = Get-SystemReferenceMetadata
$officialPackages = @()
if ($AcquireOfficialFirmware) {
    $acquisitionScript = Join-Path $PSScriptRoot 'Get-AcerFirmwarePackage.ps1'
    $acquisitionParams = @{
        Model = if ($AcerModel) { $AcerModel } else { $systemRef.model }
        BiosVersion = if ($AcerBiosVersion) { $AcerBiosVersion } else { $systemRef.bios_version }
        OutputDir = Join-Path $resolvedOutputDir 'official'
        IncludeComparison = $IncludeComparisonFirmware
    }
    $officialPackages = @(& $acquisitionScript @acquisitionParams)
    foreach ($package in $officialPackages) {
        foreach ($component in $package.components) {
            if ($component.extension -in @('.fd', '.bin', '.rom', '.cap', '.exe')) {
                $file = Get-Item -LiteralPath (Join-Path $resolvedOutputDir "official/$($component.relative_path)")
                if ($seenPaths.Add($file.FullName)) { $candidateFiles.Add($file) }
            }
        }
    }
}

if (-not [string]::IsNullOrWhiteSpace($FirmwarePath)) {
    if (Test-Path $FirmwarePath -PathType Leaf) {
        $fi = Get-Item $FirmwarePath
        if ($seenPaths.Add($fi.FullName)) {
            $candidateFiles.Add($fi)
        }
    }
    elseif (Test-Path $FirmwarePath -PathType Container) {
        $SearchPaths = @($FirmwarePath)
    }
    else {
        Write-Warning "Specified FirmwarePath does not exist: $FirmwarePath"
    }
}

if ($candidateFiles.Count -eq 0) {
    if ($null -eq $SearchPaths -or $SearchPaths.Count -eq 0) {
        $SearchPaths = @(
            "C:\Windows\Firmware",
            "C:\Acer",
            "C:\Drivers",
            "C:\ProgramData\Acer"
        )
        if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
            $SearchPaths += (Join-Path $env:LOCALAPPDATA "Acer")
        }
    }

    foreach ($dir in $SearchPaths) {
        if ([string]::IsNullOrWhiteSpace($dir) -or -not (Test-Path $dir -PathType Container)) {
            continue
        }
        try {
            $files = Get-ChildItem -Path $dir -Recurse -File -Depth 3 -ErrorAction SilentlyContinue |
                Where-Object { $extensions -contains $_.Extension.ToLowerInvariant() }
            foreach ($f in $files) {
                # For broad Acer/Drivers folders, filter to plausible BIOS/EC filenames unless under C:\Windows\Firmware or explicit -SearchPaths
                if ($dir -notlike "*Firmware*" -and -not $FirmwarePath -and -not $PSBoundParameters.ContainsKey("SearchPaths")) {
                    if ($f.Name -notmatch '(?i)(bios|ec|fw|firmware|zbj|insyde|predator|nitro)') {
                        continue
                    }
                }
                if ($seenPaths.Add($f.FullName)) {
                    $candidateFiles.Add($f)
                }
            }
        }
        catch {
            Write-Info "Skipping inaccessible path: $(Redact-Path $dir)"
        }
    }
}

$inspectedImages = New-Object System.Collections.Generic.List[object]

$sfxScript = Join-Path $PSScriptRoot 'extract_sfx_firmware.py'
$python = Get-Command python, python3 -ErrorAction SilentlyContinue | Select-Object -First 1
foreach ($file in $candidateFiles) {
    Write-Info "Inspecting firmware image: $($file.Name) ($($file.Length) bytes)"
    $imageOutputDir = Join-Path $resolvedOutputDir ('images/' + (Get-FileHash -LiteralPath $file.FullName).Hash.ToLowerInvariant())
    if ($shouldExtract) { [void](New-Item -ItemType Directory -Path $imageOutputDir -Force) }
    $info = Inspect-FirmwareFile -File $file -ExtractDir $imageOutputDir -ShouldExtract $shouldExtract -FactoryFanScript $factoryFanScript
    if ($shouldExtract -and $file.Extension -eq '.exe') {
        $info.container_status = 'unsupported_or_protected'
        if ($null -eq $python) {
            $info.container_status = 'python_unavailable'
        }
        else {
            $membersDir = Join-Path $imageOutputDir 'members'
            try {
                $memberNames = @(& $python.Source $sfxScript $file.FullName $membersDir)
                if ($LASTEXITCODE -ne 0) {
                    throw "Offline SFX extraction exited with code $LASTEXITCODE."
                }
                $info.container_members = @(foreach ($name in $memberNames) {
                    $member = Get-Item -LiteralPath (Join-Path $membersDir $name)
                    Inspect-FirmwareFile -File $member -ExtractDir $membersDir -ShouldExtract $shouldExtract -FactoryFanScript $factoryFanScript
                })
                if ($memberNames.Count) { $info.container_status = 'extracted_standard_7zip' }
            }
            catch {
                $info.container_status = 'failed'
                $info.container_error = $_.Exception.Message
            }
        }
    }
    # Explicit opt-in for an existing update capsule, not a live flash/NVRAM dump.
    # Only preserve bounded, identified Insyde update images when EC extraction failed.
    if ($IncludeUnrecognizedFirmware -and $shouldExtract -and
        $info.status -eq 'inspected' -and @($info.extracted_ec_payloads).Count -eq 0 -and
        $file.Extension -in @('.fd', '.cap') -and $file.Length -le 64MB -and
        $info.detected_markers -contains 'Insyde' -and $info.detected_markers -contains '$_IFLASH') {
        $sourceName = 'unrecognized-update' + $file.Extension.ToLowerInvariant()
        $sourcePath = Join-Path $imageOutputDir $sourceName
        Copy-Item -LiteralPath $file.FullName -Destination $sourcePath -Force
        $copiedHash = (Get-FileHash -LiteralPath $sourcePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($copiedHash -ne $info.source_sha256) {
            Remove-Item -LiteralPath $sourcePath -Force
            throw 'Preserved firmware update hash mismatch.'
        }
        $info['preserved_update_file'] = 'images/' + $info.source_sha256 + '/' + $sourceName
    }
    $inspectedImages.Add($info)
}

$manifest = [ordered]@{
    schema_version    = "1.0"
    generated_utc     = (Get-Date).ToUniversalTime().ToString("o")
    tool              = "Extract-FirmwareInfo.ps1"
    safety_policy     = "Read-only offline image inspection; no SPI flash or NVRAM dumping; no flashing."
    system_reference  = $systemRef
    searched_paths     = [string[]]@($SearchPaths | ForEach-Object { Redact-Path $_ })
    local_images_found = $inspectedImages.Count
    firmware_images    = $inspectedImages.ToArray()
    official_packages  = $officialPackages
}

$manifestPath = Join-Path $resolvedOutputDir "firmware-manifest.json"
$json = $manifest | ConvertTo-Json -Depth 10
[System.IO.File]::WriteAllText($manifestPath, $json + "`n", (New-Object System.Text.UTF8Encoding($false)))

Write-Info "Wrote firmware manifest: $(Redact-Path $manifestPath) (images found: $($inspectedImages.Count))"

if ($PassThru) {
    return [pscustomobject]$manifest
}
