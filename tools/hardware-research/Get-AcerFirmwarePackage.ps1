[CmdletBinding()]
param(
    [AllowEmptyString()][string]$Model,
    [AllowEmptyString()][string]$BiosVersion,
    [Parameter(Mandatory)][string]$OutputDir,
    [switch]$IncludeComparison
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$catalog = @{
    'PHN16-71' = [ordered]@{'1.20' = '639227412011661300'; '1.18' = '638623990099824159'; '1.13' = '638303592747255842'}
    'PHN16-72' = [ordered]@{'1.20' = '639246876826178031'}
    'PH16-71' = [ordered]@{'1.16' = '638382291054125050'}
    'PH16-72' = [ordered]@{'1.11' = '638910855613503093'}
    'PH315-52' = [ordered]@{'1.12' = '637347230356713748'}
    'PH315-53' = [ordered]@{'2.04' = '637671989306103616'}
    'PH315-54' = [ordered]@{'1.15' = '638278388471826670'}
    'PT14-52T' = [ordered]@{'1.31' = '639099131075676096'}
    'ANV15-51' = [ordered]@{'1.53' = '639123351801974469'}
    'ANV16-41' = [ordered]@{'1.16' = '639147724450360032'}
}

$modelId = [regex]::Match($Model, '(?i)\b(?:PHN?\d+[A-Z]?|PT\d+|ANV\d+[A-Z]?)-\d+[A-Z]*\b').Value.ToUpperInvariant()
$version = $BiosVersion.Trim().TrimStart('V', 'v')
$support = if ($modelId) { "https://www.acer.com/us-en/support/product-support/$modelId/downloads" } else { 'https://www.acer.com/us-en/support/drivers-and-manuals' }
$versions = @()
if ($catalog.ContainsKey($modelId)) {
    $entries = $catalog[$modelId]
    if ($entries.Contains($version)) { $versions += $version }
    if ($IncludeComparison) {
        $versions += @($entries.Keys | Where-Object {
            $_ -ne $version -and -not ($modelId -eq 'PHN16-71' -and $_ -eq '1.20')
        } | Select-Object -First 1)
    }
}

if ($version -notin $versions) {
    [pscustomobject]@{
        model = $modelId; bios_version = $version; status = 'manual_lookup'
        support_url = $support; source_url = $null; components = @()
        detail = 'Select the exact BIOS version on Acer Support. If distributed through Windows Update, match the System Firmware hardware ID in Microsoft Update Catalog before acquiring its package.'
    }
}

foreach ($candidate in $versions) {
    $family = if ($modelId.StartsWith('ANV')) { 'NITRO' } else { 'PREDATOR' }
    $region = if ($modelId -eq 'PHN16-72') { 'EMEA_27' } else { 'PA_6' }
    $filename = "BIOS_Acer_${candidate}_A_A.zip"
    $source = "https://global-download.acer.com/GDFiles/BIOS/BIOS/${filename}?BC=ACER&LC=en&OS=ALL&SC=$region&Step1=&Step2=&Step3=$family+$modelId&acerid=$($catalog[$modelId][$candidate])"
    $directory = Join-Path $OutputDir "$modelId/$candidate"
    [void](New-Item -ItemType Directory -Path $directory -Force)
    $download = Join-Path $directory ([guid]::NewGuid().ToString() + '.download')
    $result = [ordered]@{
        model = $modelId; bios_version = $candidate
        version_match = if ($candidate -eq $version) { 'exact' } else { 'comparison' }
        status = 'failed'; support_url = $support; source_url = $source
        package_file = $null; package_sha256 = $null; size_bytes = $null; components = @(); detail = $null
    }
    try {
        Invoke-WebRequest -Uri $source -OutFile $download -UseBasicParsing -TimeoutSec 60 -MaximumRedirection 0
        $archive = [System.IO.Compression.ZipFile]::OpenRead($download)
        try {
            $digest = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash.ToLowerInvariant()
            $result.package_sha256 = $digest
            $result.size_bytes = (Get-Item -LiteralPath $download).Length
            $result.package_file = "$modelId/$candidate/$digest.zip"
            $savedPackage = Join-Path $OutputDir $result.package_file
            if (-not (Test-Path -LiteralPath $savedPackage)) { Copy-Item -LiteralPath $download -Destination $savedPackage }
            $index = 0
            foreach ($entry in $archive.Entries) {
                $extension = [IO.Path]::GetExtension($entry.Name).ToLowerInvariant()
                if ($extension -notin @('.exe','.fd','.bin','.rom','.cap','.cab','.pdf')) { continue }
                $safeName = $entry.Name -replace '[^A-Za-z0-9._-]', '_'
                $relative = "$modelId/$candidate/$digest-$index-$safeName"
                $destination = Join-Path $OutputDir $relative
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $true)
                $result.components += [pscustomobject]@{
                    relative_path = $relative; extension = $extension; size_bytes = $entry.Length
                    sha256 = (Get-FileHash -LiteralPath $destination).Hash.ToLowerInvariant()
                }
                $index++
            }
            $result.status = if ($result.components | Where-Object { $_.extension -ne '.pdf' }) { 'downloaded' } else { 'no_firmware_component' }
        } finally { $archive.Dispose() }
    } catch {
        $result.detail = $_.Exception.Message
    } finally {
        if (Test-Path -LiteralPath $download) { [IO.File]::Delete($download) }
    }
    [pscustomobject]$result
}

if ($modelId -eq 'PHN16-71' -and $version -eq '1.20') {
    $catalogId = 'bc00383f-1ef0-4976-9ec2-ab59070d1944'
    $digest = '0f9c5a3e9aeaf3261b7a9704c7754be22eecf042319666b13096157910750a04'
    $source = 'https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2026/07/52c684e5-abc8-424d-b1fa-d85380659ac0_11cab8fba1327081edf68bfd4fa5c87ddc19e843.cab'
    $relativeDir = "$modelId/$version/$digest"
    $directory = Join-Path $OutputDir $relativeDir
    [void](New-Item -ItemType Directory -Path $directory -Force)
    $download = Join-Path $directory ([guid]::NewGuid().ToString() + '.download')
    $result = [ordered]@{
        model = $modelId; bios_version = $version; version_match = 'exact'; status = 'failed'
        support_url = "https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=$catalogId"
        source_url = $source; package_file = $null; package_sha256 = $null; size_bytes = $null
        uefi_resource_id = 'UEFI\RES_{41434552-648C-4365-BAFD-EB869F00170F}'
        board_id = 'ZGRJ'; ec_version = '1.05'; components = @(); detail = $null
    }
    try {
        Invoke-WebRequest -Uri $source -OutFile $download -UseBasicParsing -TimeoutSec 60 -MaximumRedirection 0
        if ((Get-FileHash -LiteralPath $download).Hash -ne $digest) { throw 'The Windows Update package hash changed.' }
        $result.package_file = "$relativeDir/update.cab"
        $savedPackage = Join-Path $OutputDir $result.package_file
        if (-not (Test-Path -LiteralPath $savedPackage)) { Copy-Item -LiteralPath $download -Destination $savedPackage }
        $result.package_sha256 = $digest
        $result.size_bytes = (Get-Item -LiteralPath $download).Length
        foreach ($name in @('BIOS_1.20.fd', 'BIOS_1.20.inf')) {
            $extractOutput = & (Join-Path ([Environment]::SystemDirectory) 'expand.exe') "-F:$name" $download $directory
            if ($LASTEXITCODE -ne 0) { throw "CAB component extraction failed for $name. $extractOutput" }
            $component = Get-Item -LiteralPath (Join-Path $directory $name)
            $result.components += [pscustomobject]@{
                relative_path = "$relativeDir/$name"; extension = $component.Extension
                size_bytes = $component.Length; sha256 = (Get-FileHash -LiteralPath $component.FullName).Hash.ToLowerInvariant()
            }
        }
        $result.status = 'downloaded'
    } catch {
        $result.detail = $_.Exception.Message
    } finally {
        if (Test-Path -LiteralPath $download) { [IO.File]::Delete($download) }
    }
    [pscustomobject]$result
}
