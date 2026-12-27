<#
.SYNOPSIS
    Launches (and optionally rebuilds) PreySense.Frontend on the interactive desktop (WinSta0\Default).
.PARAMETER NoBuild
    Skip building the solution and just restart the application.
.PARAMETER Config
    Build configuration: 'Debug' (default) or 'Release'.
.PARAMETER ExecutablePath
    Optional explicit path to PreySense.exe (implies -NoBuild).
.PARAMETER ReuseExisting
    Reuse an already running instance from the same ExecutablePath if automation-ready.
.PARAMETER CaptureSession
    Launch with PREYSENSE_CAPTURE_SESSION=1 for non-disruptive screenshot/smoke sessions.
.PARAMETER TimeoutSeconds
    Maximum seconds to wait for window initialization (default: 12).
#>
[CmdletBinding()]
param(
    [switch]$NoBuild,
    [string]$Config = 'Debug',
    [string]$ExecutablePath,
    [switch]$ReuseExisting,
    [switch]$CaptureSession,
    [int]$TimeoutSeconds = 12
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"
. "$PSScriptRoot\ProcessManagement.ps1"
[PreySense.TestTools.WindowHelper]::EnsureDpiAware()

$deskCode = Invoke-OnInteractiveDesktopIfNeeded -ScriptPath $PSCommandPath -BoundParameters $PSBoundParameters
if ($null -ne $deskCode) { exit $deskCode }

$repoRoot = (Resolve-Path "$PSScriptRoot\..\..").Path
$exePath = Resolve-PreySenseExecutable -RepoRoot $repoRoot -ExplicitPath $ExecutablePath -BuildConfig $Config -ForceBuild:(-not $NoBuild -and -not $ExecutablePath)

return (Start-OrReusePreySense -ExecutablePath $exePath -ReuseExisting:$ReuseExisting -CaptureSession:$CaptureSession -TimeoutSeconds $TimeoutSeconds)
