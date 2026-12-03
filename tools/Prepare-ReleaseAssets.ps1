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
    [string]$Output = 'dist',
    [switch]$Experimental
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host '=== PreySense release asset preparation (no publish/tag) ===' -ForegroundColor Cyan

$outputPath = if ([IO.Path]::IsPathRooted($Output)) { $Output } else { Join-Path $root $Output }
if ($Experimental -and (Split-Path -Leaf ([IO.Path]::GetFullPath($outputPath).TrimEnd('\', '/'))) -notlike 'experimental-*') {
    throw 'Choose a dedicated output directory such as dist/experimental-phn16-71.'
}
& (Join-Path $root '.github\publish.ps1') -Configuration $Configuration -Output $Output -Experimental:$Experimental
if ($LASTEXITCODE -ne 0) { throw "publish.ps1 failed with exit code $LASTEXITCODE." }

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
if ($Experimental) {
    $probeFiles += @(
        'tools\LightingDiagnostics\Inspect-HidLightingDescriptors.ps1'
        'docs\ph16-73-test-build.md'
        'docs\phn16-71-test-build.md'
        'docs\gpu-power-capability-test.md'
    )
}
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

if ($Experimental) {
    $experimentalExe = Join-Path $outputPath 'PreySense-Experimental.exe'
    $experimentalProbe = Join-Path $outputPath 'PreySense-EC-Probe-Experimental.zip'
    Move-Item -LiteralPath $exe -Destination $experimentalExe
    Move-Item -LiteralPath $probeZip -Destination $experimentalProbe
    $exe = $experimentalExe
    $probeZip = $experimentalProbe
}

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
