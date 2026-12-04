param(
    [Parameter(Mandatory)]
    [ValidateSet('--diagnose-zpc-actp', '--validate-zpc-fan-write')]
    [string]$Command
)

$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath (Join-Path $PSScriptRoot 'PreySense-Experimental.exe')
if ($exe.VersionInfo.ProductName -cne 'PreySense Experimental') {
    throw "Wrong executable product: $($exe.VersionInfo.ProductName). Extract the experimental package again."
}

$arguments = @($Command)
if ($Command -eq '--validate-zpc-fan-write') { $arguments += '--confirm-experimental-write' }
$process = Start-Process -FilePath $exe.FullName -WorkingDirectory $PSScriptRoot -ArgumentList $arguments -Wait -PassThru
$code = $process.ExitCode
if ($null -eq $code) { throw 'The diagnostic process did not return an exit code.' }
Write-Host "PreySense diagnostic exited with code $code."
exit $code
