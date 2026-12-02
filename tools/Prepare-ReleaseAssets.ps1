<#
.SYNOPSIS
    Builds portable PreySense.exe and packages PreySense-EC-Probe.zip under dist/.
.DESCRIPTION
    Prepares local release assets under dist/ without creating a git tag or GitHub release.
    GitHub Releases provides native SHA-256 digests for uploaded assets.
#>
[CmdletBinding()]
param(
    [string]$Configuration = 'Release',
    [string]$Output = 'dist'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host '=== PreySense release asset preparation (no publish/tag) ===' -ForegroundColor Cyan

& (Join-Path $root '.github\publish.ps1') -Configuration $Configuration -Output $Output
if ($LASTEXITCODE -ne 0) { throw "publish.ps1 failed with exit code $LASTEXITCODE." }

$outputPath = if ([IO.Path]::IsPathRooted($Output)) { $Output } else { Join-Path $root $Output }
$exe = Join-Path $outputPath 'PreySense.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Missing $exe" }

$staging = Join-Path $root 'artifacts\ec-probe-staging'
New-Item -ItemType Directory -Force -Path $staging | Out-Null
$probeFiles = @(
    'tools\hardware-research\Collect-HardwareReport.ps1'
    'tools\hardware-research\Extract-FirmwareInfo.ps1'
    'tools\hardware-research\Get-AcerFirmwarePackage.ps1'
    'tools\extract_factory_fans.py'
    'tools\hardware-research\extract_sfx_firmware.py'
    'tools\hardware-research\analyze_reports.py'
)
$stagedFiles = @(foreach ($relativePath in $probeFiles) {
    $source = Join-Path $root $relativePath
    Copy-Item -LiteralPath $source -Destination $staging -Force
    Join-Path $staging (Split-Path $source -Leaf)
})
$userGuide = Join-Path $root 'tools\hardware-research\USER-GUIDE.md'
$researchReadme = Join-Path $root 'tools\hardware-research\README.md'
$zipReadme = if (Test-Path -LiteralPath $userGuide) { $userGuide } else { $researchReadme }
Copy-Item $zipReadme (Join-Path $staging 'README.md') -Force
$stagedFiles += Join-Path $staging 'README.md'

$probeZip = Join-Path $outputPath 'PreySense-EC-Probe.zip'
if (Test-Path -LiteralPath $probeZip) { Remove-Item -LiteralPath $probeZip -Force }
Compress-Archive -LiteralPath $stagedFiles -DestinationPath $probeZip -Force

foreach ($stale in @("$exe.sha256", "$probeZip.sha256", (Join-Path $outputPath 'SHA256SUMS.txt'))) {
    if (Test-Path -LiteralPath $stale) { Remove-Item -LiteralPath $stale -Force }
}

Write-Host ''
Write-Host 'Prepared assets:' -ForegroundColor Green
@($exe, $probeZip) | ForEach-Object {
    $item = Get-Item -LiteralPath $_
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $_).Hash.ToLowerInvariant()
    [pscustomobject]@{ Name = $item.Name; Length = $item.Length; Sha256 = $hash }
} | Format-Table Name, Length, Sha256 -AutoSize
Write-Host 'Do not tag or publish until explicitly authorized.' -ForegroundColor Yellow
