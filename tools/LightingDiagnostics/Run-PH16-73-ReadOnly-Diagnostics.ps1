#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'Inspect-HidLightingDescriptors.ps1') -OutputJson (Join-Path $PSScriptRoot 'hid-lighting-descriptors.json')
& (Join-Path $PSScriptRoot 'Run-PH16-73-Diagnostic.ps1') -Command '--diagnose-zpc-actp'
exit $LASTEXITCODE
