<#
.SYNOPSIS
    Deploys PreySense.GameBar locally for Xbox Game Bar testing.

.DESCRIPTION
    Supports two deployment modes:
    1. Sideload (default): Signs a built .msix/.appx package with a local self-signed
       development certificate (CN=PreySenseDev) and installs it via Add-AppxPackage.
       Trusting a self-signed certificate in LocalMachine\TrustedPeople requires
       explicit user consent (-TrustCertificate) and an elevated PowerShell session.
    2. Register: Registers an unpacked build layout directly via
       Add-AppxPackage -Register <AppxManifest.xml>. Requires Windows Developer Mode.
#>
[CmdletBinding()]
param(
    [ValidateSet("Sideload", "Register")]
    [string]$Mode = "Sideload",

    [ValidateSet("Debug", "Release")]
    [string]$Configuration = "Release",

    [ValidateSet("x64")]
    [string]$Platform = "x64",

    [string]$PackagePath,

    [switch]$TrustCertificate
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$projectDir = Split-Path -Parent $scriptDir

if ($Mode -eq "Register") {
    $unlockKey = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock"
    $devModeEnabled = $false
    if (Test-Path $unlockKey) {
        $props = Get-ItemProperty -Path $unlockKey -ErrorAction SilentlyContinue
        if ($props.AllowDevelopmentWithoutDevLicense -eq 1) {
            $devModeEnabled = $true
        }
    }

    if (-not $devModeEnabled) {
        Write-Warning "Windows Developer Mode does not appear to be enabled (AllowDevelopmentWithoutDevLicense != 1)."
        Write-Warning "Enable it in Settings -> System -> For developers before running Add-AppxPackage -Register."
    }

    $manifestPath = Join-Path $projectDir "bin\$Platform\$Configuration\AppX\AppxManifest.xml"
    if (-not (Test-Path $manifestPath)) {
        throw "Unpacked AppxManifest.xml not found at '$manifestPath'. Build the project first in Visual Studio or via Build-Widget.ps1."
    }

    Write-Host "Registering unpacked widget from: $manifestPath" -ForegroundColor Cyan
    Add-AppxPackage -Register $manifestPath
    Write-Host "Registered PreySense.GameBarWidget. Press Win + G to open Xbox Game Bar." -ForegroundColor Green
    return
}

# Sideload mode
if (-not $PackagePath) {
    $appxDir = Join-Path $projectDir "AppPackages"
    if (Test-Path $appxDir) {
        $found = Get-ChildItem -Path $appxDir -Recurse -Include *.msix,*.appx |
            Where-Object { $_.FullName -notlike "*\Dependencies\*" } |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 1
        if ($found) {
            $PackagePath = $found.FullName
        }
    }
}

if (-not $PackagePath -or -not (Test-Path $PackagePath)) {
    throw "No .msix or .appx package found. Run Build-Widget.ps1 first or pass -PackagePath."
}

$signtool = Get-ChildItem -Path "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter "signtool.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -like "*\x64\signtool.exe" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1

if (-not $signtool) {
    throw "signtool.exe not found under Windows Kits 10. Install the Windows 10/11 SDK."
}

$subject = "CN=PreySenseDev"
$cert = Get-ChildItem -Path Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $subject } | Sort-Object NotAfter -Descending | Select-Object -First 1

if (-not $cert) {
    Write-Host "Creating self-signed code signing certificate ($subject) in CurrentUser\My..." -ForegroundColor Cyan
    $cert = New-SelfSignedCertificate `
        -Type Custom `
        -Subject $subject `
        -KeyUsage DigitalSignature `
        -FriendlyName "PreySense Game Bar Local Dev" `
        -CertStoreLocation "Cert:\CurrentUser\My" `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
}

$cerPath = Join-Path $projectDir "AppPackages\PreySenseDev.cer"
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $cerPath) | Out-Null
Export-Certificate -Cert $cert -FilePath $cerPath | Out-Null

$isTrusted = (Get-ChildItem -Path Cert:\LocalMachine\TrustedPeople -ErrorAction SilentlyContinue | Where-Object { $_.Thumbprint -eq $cert.Thumbprint }) -ne $null
if (-not $isTrusted) {
    if ($TrustCertificate) {
        $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        if (-not $isAdmin) {
            throw "Trusting '$cerPath' in LocalMachine\TrustedPeople requires an elevated (Administrator) PowerShell session."
        }

        $confirm = Read-Host "Import self-signed dev certificate ($($cert.Thumbprint)) into LocalMachine\TrustedPeople? [y/N]"
        if ($confirm -ne "y" -and $confirm -ne "Y") {
            throw "Certificate trust declined by user."
        }

        Import-Certificate -FilePath $cerPath -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
        Write-Host "Certificate trusted in LocalMachine\TrustedPeople." -ForegroundColor Green
    }
    else {
        Write-Warning "Certificate $($cert.Thumbprint) is not yet trusted in LocalMachine\TrustedPeople."
        Write-Warning "Re-run in an elevated PowerShell with -TrustCertificate, or import '$cerPath' manually into Local Machine -> Trusted People."
    }
}

Write-Host "Signing '$PackagePath' with thumbprint $($cert.Thumbprint)..." -ForegroundColor Cyan
& $signtool.FullName sign /fd SHA256 /sha1 $cert.Thumbprint $PackagePath
if ($LASTEXITCODE -ne 0) {
    throw "signtool.exe failed with exit code $LASTEXITCODE."
}

Write-Host "Installing package '$PackagePath'..." -ForegroundColor Cyan
Add-AppxPackage -Path $PackagePath -ForceApplicationShutdown
Write-Host "Installed PreySense.GameBarWidget. Press Win + G to open Xbox Game Bar." -ForegroundColor Green
