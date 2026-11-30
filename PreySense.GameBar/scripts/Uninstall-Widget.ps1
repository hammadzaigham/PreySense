<#
.SYNOPSIS
    Uninstalls the PreySense.GameBarWidget UWP package.
#>
[CmdletBinding()]
param(
    [switch]$RemoveCertificate
)

$ErrorActionPreference = "Stop"

$packages = Get-AppxPackage -Name "PreySense.GameBarWidget"
if (-not $packages) {
    Write-Host "PreySense.GameBarWidget is not currently installed." -ForegroundColor Yellow
}
else {
    foreach ($pkg in $packages) {
        Write-Host "Removing $($pkg.PackageFullName)..." -ForegroundColor Cyan
        Remove-AppxPackage -Package $pkg.PackageFullName
    }
    Write-Host "PreySense.GameBarWidget uninstalled." -ForegroundColor Green
}

if ($RemoveCertificate) {
    $certs = Get-ChildItem -Path Cert:\CurrentUser\My | Where-Object { $_.Subject -eq "CN=PreySenseDev" }
    foreach ($c in $certs) {
        Remove-Item -Path $c.PSPath
        Write-Host "Removed dev certificate $($c.Thumbprint) from CurrentUser\My." -ForegroundColor Cyan
    }
    Write-Host "If you previously trusted the cert in LocalMachine\TrustedPeople, remove it from certlm.msc manually." -ForegroundColor Yellow
}
