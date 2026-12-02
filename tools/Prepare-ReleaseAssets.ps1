<#
.SYNOPSIS
    Builds portable PreySense.exe, packages PreySense-EC-Probe.zip, and writes SHA256SUMS.
.DESCRIPTION
    Prepares local release assets under dist/ without creating a git tag or GitHub release.
    Follows existing naming: PreySense.exe + PreySense.exe.sha256, plus PreySense-EC-Probe.zip
    and SHA256SUMS.txt for multi-asset verification.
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
Copy-Item (Join-Path $root 'tools\hardware-research\Collect-HardwareReport.ps1') $staging -Force
Copy-Item (Join-Path $root 'tools\hardware-research\Extract-FirmwareInfo.ps1') $staging -Force
Copy-Item (Join-Path $root 'tools\hardware-research\analyze_reports.py') $staging -Force
$userGuide = Join-Path $root 'tools\hardware-research\USER-GUIDE.md'
$researchReadme = Join-Path $root 'tools\hardware-research\README.md'
$zipReadme = if (Test-Path -LiteralPath $userGuide) { $userGuide } else { $researchReadme }
Copy-Item $zipReadme (Join-Path $staging 'README.md') -Force

$probeZip = Join-Path $outputPath 'PreySense-EC-Probe.zip'
if (Test-Path -LiteralPath $probeZip) { Remove-Item -LiteralPath $probeZip -Force }
Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $probeZip -Force

function Write-Sha256File([string]$Path) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
    $name = Split-Path -Leaf $Path
    $sidecar = "$Path.sha256"
    Set-Content -LiteralPath $sidecar -Value "$hash  $name" -Encoding ascii
    return [pscustomobject]@{ Name = $name; Hash = $hash }
}

$entries = @(
    (Write-Sha256File $exe)
    (Write-Sha256File $probeZip)
)

$sumPath = Join-Path $outputPath 'SHA256SUMS.txt'
$entries | ForEach-Object { "$($_.Hash)  $($_.Name)" } | Set-Content -LiteralPath $sumPath -Encoding ascii

Write-Host ''
Write-Host 'Prepared assets:' -ForegroundColor Green
Get-ChildItem -LiteralPath $outputPath -File | Sort-Object Name | Format-Table Name, Length -AutoSize
Write-Host "SHA256SUMS: $sumPath"
Write-Host 'Do not tag or publish until explicitly authorized.' -ForegroundColor Yellow
