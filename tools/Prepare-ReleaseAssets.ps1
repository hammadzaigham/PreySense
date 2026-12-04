<#
.SYNOPSIS
    Builds the portable PreySense application under dist/.
.DESCRIPTION
    Prepares the application executable without creating a git tag or GitHub release.
    Use Prepare-ProbePackage.ps1 to package the independently distributed PreySense Probe.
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

if ($Experimental) {
    if ((Get-Item -LiteralPath $exe).VersionInfo.ProductName -cne 'PreySense Experimental') {
        throw 'The build did not produce an experimental executable. Refusing to rename or package it.'
    }
    $experimentalExe = Join-Path $outputPath 'PreySense-Experimental.exe'
    Move-Item -LiteralPath $exe -Destination $experimentalExe
    $exe = $experimentalExe
    foreach ($name in @('Run-PH16-73-Diagnostic.ps1', 'Run-PH16-73-ReadOnly-Diagnostics.ps1',
            'Run-PH16-73-FanWrite-Validation.ps1', 'Inspect-HidLightingDescriptors.ps1')) {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot "LightingDiagnostics/$name") -Destination $outputPath
    }
}

Write-Host ''
Write-Host 'Prepared assets:' -ForegroundColor Green
$item = Get-Item -LiteralPath $exe
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash.ToLowerInvariant()
[pscustomobject]@{ Name = $item.Name; Length = $item.Length; Sha256 = $hash } |
    Format-Table Name, Length, Sha256 -AutoSize
Write-Host 'Do not tag or publish until explicitly authorized.' -ForegroundColor Yellow
