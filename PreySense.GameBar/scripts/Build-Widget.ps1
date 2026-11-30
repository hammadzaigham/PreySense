<#
.SYNOPSIS
    Builds and packages PreySense.GameBar (classic C# UWP / Xbox Game Bar widget).

.DESCRIPTION
    Locates Visual Studio / MSBuild via vswhere.exe, restores NuGet packages
    (including Microsoft.Gaming.XboxGameBar 7.3.2607010), and builds the UWP
    AppX/MSIX package. Classic UAP10.0 XAML projects require Visual Studio or
    VS Build Tools with the Universal Windows Platform development workload.
#>
[CmdletBinding()]
param(
    [ValidateSet("Debug", "Release")]
    [string]$Configuration = "Release",

    [ValidateSet("x64")]
    [string]$Platform = "x64"
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$projectDir = Split-Path -Parent $scriptDir
$csprojPath = Join-Path $projectDir "PreySense.GameBar.csproj"

if (-not (Test-Path $csprojPath)) {
    throw "Project file not found: $csprojPath"
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) {
    throw "vswhere.exe not found. Install Visual Studio 2022 or Visual Studio Build Tools with the 'Universal Windows Platform development' workload."
}

$msbuild = & $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find "MSBuild\**\Bin\MSBuild.exe" | Select-Object -First 1
if (-not $msbuild -or -not (Test-Path $msbuild)) {
    throw "MSBuild.exe not found. Install Visual Studio 2022 (or Build Tools) with the 'Universal Windows Platform development' workload and Windows 10/11 SDK."
}

Write-Host "Using MSBuild: $msbuild" -ForegroundColor Cyan
Write-Host "Building PreySense.GameBar ($Configuration|$Platform)..." -ForegroundColor Cyan

$appxPackagesDir = Join-Path $projectDir "AppPackages"

$msbuildArgs = @(
    $csprojPath
    "/t:Restore,Build"
    "/p:Configuration=$Configuration"
    "/p:Platform=$Platform"
    "/p:UapAppxPackageBuildMode=SideloadOnly"
    "/p:AppxPackageSigningEnabled=false"
    "/p:AppxPackageDir=$appxPackagesDir\"
)

$uapPlatformsRoot = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\Platforms\UAP"
$preferredSdk = "10.0.22621.0"
if (-not (Test-Path (Join-Path $uapPlatformsRoot $preferredSdk)) -and (Test-Path $uapPlatformsRoot)) {
    $fallbackSdk = Get-ChildItem -Path $uapPlatformsRoot -Directory |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        Select-Object -First 1
    if ($fallbackSdk) {
        Write-Host "Windows SDK $preferredSdk not found; using installed UAP SDK $($fallbackSdk.Name)." -ForegroundColor Yellow
        $msbuildArgs += "/p:TargetPlatformVersion=$($fallbackSdk.Name)"
    }
}

& $msbuild @msbuildArgs

if ($LASTEXITCODE -ne 0) {
    throw "MSBuild failed with exit code $LASTEXITCODE."
}

Write-Host "Build succeeded. Check '$appxPackagesDir' for the generated .msix/.appx package." -ForegroundColor Green
