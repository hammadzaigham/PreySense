<#
.SYNOPSIS
    Packages PreySense Probe independently of the application.
.DESCRIPTION
    Creates PreySense-Probe.zip and a SHA-256 checksum locally. Does not publish
    anything to GitHub. Historical and experimental diagnostic assets are separate.
#>
[CmdletBinding()]
param(
    [string]$Output = 'dist/probe'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$outputPath = if ([IO.Path]::IsPathRooted($Output)) { $Output } else { Join-Path $root $Output }
$outputPath = [IO.Path]::GetFullPath($outputPath)
New-Item -ItemType Directory -Path $outputPath -Force | Out-Null
$zipPath = Join-Path $outputPath 'PreySense-Probe.zip'
$checksumPath = "$zipPath.sha256"
if ((Test-Path -LiteralPath $zipPath) -or (Test-Path -LiteralPath $checksumPath)) {
    throw 'A Probe package or checksum already exists. Choose a fresh output directory.'
}

$files = [ordered]@{
    'README.md'                    = 'tools/hardware-research/USER-GUIDE.md'
    'Create Report.cmd'            = 'tools/hardware-research/Create Report.cmd'
    'Collect-HardwareReport.ps1'    = 'tools/hardware-research/Collect-HardwareReport.ps1'
    'Extract-FirmwareInfo.ps1'      = 'tools/hardware-research/Extract-FirmwareInfo.ps1'
    'Get-AcerFirmwarePackage.ps1'   = 'tools/hardware-research/Get-AcerFirmwarePackage.ps1'
    'extract_factory_fans.py'      = 'tools/extract_factory_fans.py'
    'extract_sfx_firmware.py'      = 'tools/hardware-research/extract_sfx_firmware.py'
    'analyze_reports.py'            = 'tools/hardware-research/analyze_reports.py'
    'probe-definitions.json'        = 'tools/hardware-research/probe-definitions.json'
}
foreach ($source in $files.Values) {
    if (!(Test-Path -LiteralPath (Join-Path $root $source) -PathType Leaf)) {
        throw "Probe source file is missing: $source"
    }
}

Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zipPath, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($entry in $files.GetEnumerator()) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $archive, (Join-Path $root $entry.Value), $entry.Key, [IO.Compression.CompressionLevel]::Optimal)
    }
}
finally {
    $archive.Dispose()
}

$hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath $checksumPath -Value "$hash  PreySense-Probe.zip" -Encoding ascii
Write-Output "$hash  $zipPath"
