#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'Run-PH16-73-Diagnostic.ps1') -Command '--validate-zpc-fan-write'
$code = $LASTEXITCODE
if ($code -ne 0 -and (Test-Path (Join-Path $PSScriptRoot 'zpc-fan-*.recovery.json'))) {
    Write-Warning 'A recovery journal exists. Follow the recovery instructions in the PH16-73 guide.'
}
exit $code
