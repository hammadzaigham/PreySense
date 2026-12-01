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

function Find-AsciiPattern {
    param(
        [string]$Haystack,
        [string]$Needle
    )
    $results = New-Object System.Collections.Generic.List[int]
    if ([string]::IsNullOrEmpty($Haystack) -or [string]::IsNullOrEmpty($Needle)) {
        return ,$results
    }
    $pos = 0
    while ($pos -le ($Haystack.Length - $Needle.Length)) {
        $idx = $Haystack.IndexOf($Needle, $pos, [System.StringComparison]::Ordinal)
        if ($idx -lt 0) {
            break
        }
        $results.Add($idx)
        $pos = $idx + $Needle.Length
    }
    return ,$results
}

function Get-SystemReferenceMetadata {
    $manufacturer = $null
    $model = $null
    $sku = $null
    $biosVersion = $null
    $biosReleaseDate = $null
    $ecVersion = $null
    $queryStatus = "supported"

    try {
        $cs = Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction Stop
        $manufacturer = $cs.Manufacturer
        $model = $cs.Model
        $sku = $cs.SystemSKUNumber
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

    return [ordered]@{
        query_status      = $queryStatus
        manufacturer      = $manufacturer
        model             = $model
        system_sku        = $sku
        bios_version      = $biosVersion
        bios_release_date = $biosReleaseDate
        ec_version        = $ecVersion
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

    $maxBytes = 128MB
    if ($File.Length -le 0 -or $File.Length -gt $maxBytes) {
        return [ordered]@{
            file_name    = $File.Name
            source_path  = Redact-Path $File.FullName
            size_bytes   = $File.Length
            status       = "skipped"
            reason       = "File size outside supported inspection range (1B..128MB)."
        }
    }

    $bytes = [System.IO.File]::ReadAllBytes($File.FullName)
    $sourceSha256 = Get-Sha256Hex -Bytes $bytes
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)

    $markers = New-Object System.Collections.Generic.List[string]
    $ecPayloads = New-Object System.Collections.Generic.List[object]

    $iteMatches = [regex]::Matches($ascii, 'ITE EC-V\d+\.\d+\s*\x00(?:QUANTA\x00)?')
    $iflashOffsets = @(Find-AsciiPattern -Haystack $ascii -Needle '$_IFLASH')
    $iflashEcOffsets = @(Find-AsciiPattern -Haystack $ascii -Needle '$_IFLASH_ECIMG')

    if ($iteMatches.Count -gt 0) { $markers.Add("ITE EC-V") }
    if ($ascii.Contains("QUANTA")) { $markers.Add("QUANTA") }
    if ($iflashOffsets.Count -gt 0) { $markers.Add('$_IFLASH') }
    if ($iflashEcOffsets.Count -gt 0) { $markers.Add('$_IFLASH_ECIMG') }
    if ($ascii.Contains("Insyde")) { $markers.Add("Insyde") }
    if ([regex]::IsMatch($ascii, 'ENE\s+KB9|ENE\s+EC')) { $markers.Add("ENE EC") }
    if ($ascii.Contains("NUVOTON")) { $markers.Add("NUVOTON") }

    $boardIds = New-Object System.Collections.Generic.HashSet[string]
    $ecVersions = New-Object System.Collections.Generic.HashSet[string]

    $quantaVerMatches = [regex]::Matches($ascii, '([A-Z0-9]{3}-[A-Z0-9]{2})\s+\$([0-9]+\.[0-9]+)\s+\$(\d{4}/\d{2}/\d{2})\$(\d+)\$')
    foreach ($m in $quantaVerMatches) {
        [void]$boardIds.Add($m.Groups[1].Value)
        [void]$ecVersions.Add("$($m.Groups[2].Value) ($($m.Groups[3].Value))")
    }

    $ecArchitecture = "Unknown"
    if ($iteMatches.Count -gt 0) {
        $ecArchitecture = "ITE (8051/RISC-V EC)"
    }
    elseif ($iflashEcOffsets.Count -gt 0) {
        $ecArchitecture = "Insyde EC"
    }
    elseif ($markers.Contains("ENE EC")) {
        $ecArchitecture = "ENE EC"
    }
    elseif ($markers.Contains("NUVOTON")) {
        $ecArchitecture = "Nuvoton EC"
    }

    $payloadIndex = 0
    foreach ($m in $iteMatches) {
        $markerOffset = $m.Index
        $base = $markerOffset - 0x1000
        if ($base -lt 0) {
            continue
        }

        $defaultSize = 0x27000
        $available = $bytes.Length - $base
        $payloadSize = [Math]::Min($defaultSize, $available)
        if ($payloadSize -lt 0x2000) {
            continue
        }

        $ecBytes = New-Object byte[] $payloadSize
        [System.Array]::Copy($bytes, $base, $ecBytes, 0, $payloadSize)
        $ecSha256 = Get-Sha256Hex -Bytes $ecBytes
        $ecAscii = [System.Text.Encoding]::ASCII.GetString($ecBytes)

        $localBoardId = $null
        $localVer = $null
        $localBuild = $null
        $vm = [regex]::Match($ecAscii, '([A-Z0-9]{3}-[A-Z0-9]{2})\s+\$([0-9]+\.[0-9]+)\s+\$(\d{4}/\d{2}/\d{2})\$(\d+)\$')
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
            $safeBase = [System.IO.Path]::GetFileNameWithoutExtension($File.Name) -replace '[^A-Za-z0-9._-]', '_'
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
            if ($offset + $headerSize -le $bytes.Length) {
                $len = [System.BitConverter]::ToUInt32($bytes, $offset + 16)
                $dataOffset = $offset + $headerSize
                if ($len -ge 0x1000 -and $len -le 0x100000 -and ($dataOffset + $len) -le $bytes.Length) {
                    $ecBytes = New-Object byte[] $len
                    [System.Array]::Copy($bytes, $dataOffset, $ecBytes, 0, $len)
                    $ecSha256 = Get-Sha256Hex -Bytes $ecBytes
                    $extractedPath = $null
                    if ($ShouldExtract) {
                        $safeBase = [System.IO.Path]::GetFileNameWithoutExtension($File.Name) -replace '[^A-Za-z0-9._-]', '_'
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

    $fanDecodeStatus = "not_run"
    $fanTablesFile = $null
    if ($ShouldExtract -and -not [string]::IsNullOrWhiteSpace($FactoryFanScript) -and (Test-Path $FactoryFanScript)) {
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
                    if (Test-Path $fanOutDir) {
                        Remove-Item -Path $fanOutDir -Recurse -Force -ErrorAction SilentlyContinue
                    }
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
        detected_markers      = $markers.ToArray()
        iflash_marker_count   = $iflashOffsets.Count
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
if ($null -ne $repoRoot) {
    $candidate = Join-Path $repoRoot.Path "tools\extract_factory_fans.py"
    if (Test-Path $candidate) {
        $factoryFanScript = $candidate
    }
}

$candidateFiles = New-Object System.Collections.Generic.List[System.IO.FileInfo]
$seenPaths = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
$extensions = @(".fd", ".bin", ".rom", ".cap")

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
                if ($dir -notlike "*Firmware*" -and $PSBoundParameters.ContainsKey("SearchPaths") -eq $false) {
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

$systemRef = Get-SystemReferenceMetadata
$inspectedImages = New-Object System.Collections.Generic.List[object]

foreach ($file in $candidateFiles) {
    Write-Info "Inspecting firmware image: $($file.Name) ($($file.Length) bytes)"
    $info = Inspect-FirmwareFile -File $file -ExtractDir $resolvedOutputDir -ShouldExtract $shouldExtract -FactoryFanScript $factoryFanScript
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
}

$manifestPath = Join-Path $resolvedOutputDir "firmware-manifest.json"
$json = $manifest | ConvertTo-Json -Depth 10
[System.IO.File]::WriteAllText($manifestPath, $json + "`n", (New-Object System.Text.UTF8Encoding($false)))

Write-Info "Wrote firmware manifest: $(Redact-Path $manifestPath) (images found: $($inspectedImages.Count))"

if ($PassThru) {
    return [pscustomobject]$manifest
}
