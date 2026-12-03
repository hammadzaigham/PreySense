<#
.SYNOPSIS
    Central command dispatcher for PreySense developer & prototyping test tools.
.EXAMPLE
    .\test_tools\Run.ps1 -SmokeTest
    .\test_tools\Run.ps1 -SmokeTest -Full
    .\test_tools\Run.ps1 -Screenshots -Scenario Fans
    .\test_tools\Run.ps1 -Restart
    .\test_tools\Run.ps1 -Monitor
    .\test_tools\Run.ps1 -Capture
    .\test_tools\Run.ps1 -Inspect -Sliders
    .\test_tools\Run.ps1 -Open Lighting
#>
[CmdletBinding()]
param(
    [switch]$Restart,
    [switch]$Monitor,
    [switch]$Capture,
    [switch]$Inspect,
    [string]$Open,
    [switch]$SmokeTest,
    [switch]$Full,
    [switch]$Screenshots,
    [string[]]$Scenario = @('Fans'),
    [string]$Theme = 'Graphite',
    [string]$ExecutablePath,

    # Pass-through options
    [switch]$Watch,
    [switch]$Sliders,
    [switch]$Switches,
    [switch]$Buttons,
    [switch]$Text,
    [string]$Query,
    [string]$WindowTitle = "PreySense",
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'

if ($Restart) {
    $restartArgs = @{}
    if ($NoBuild) { $restartArgs.NoBuild = $true }
    if ($ExecutablePath) { $restartArgs.ExecutablePath = $ExecutablePath }
    & "$PSScriptRoot\Restart-PreySense.ps1" @restartArgs
}
elseif ($Monitor) {
    if ($Watch) {
        & "$PSScriptRoot\Monitor-Window.ps1" -Watch
    } else {
        & "$PSScriptRoot\Monitor-Window.ps1"
    }
}
elseif ($Capture) {
    & "$PSScriptRoot\Capture-Window.ps1" -WindowTitle $WindowTitle
}
elseif ($Screenshots) {
    $capArgs = @{ Scenario = $Scenario; Theme = $Theme }
    if ($ExecutablePath) { $capArgs.ExecutablePath = $ExecutablePath }
    if (-not $NoBuild) { } # Capture-Screenshots reuses existing builds by default
    & "$PSScriptRoot\Capture-Screenshots.ps1" @capArgs
}
elseif ($Inspect) {
    $inspectArgs = @{ WindowTitle = $WindowTitle }
    if ($Sliders) { $inspectArgs['Sliders'] = $true }
    if ($Switches) { $inspectArgs['Switches'] = $true }
    if ($Buttons) { $inspectArgs['Buttons'] = $true }
    if ($Text) { $inspectArgs['Text'] = $true }
    if ($Query) { $inspectArgs['Query'] = $Query }
    & "$PSScriptRoot\Inspect-UiTree.ps1" @inspectArgs
}
elseif ($Open) {
    & "$PSScriptRoot\Open-Subwindow.ps1" -Window $Open -Capture -Inspect
}
elseif ($SmokeTest) {
    $smokeArgs = @{}
    if ($NoBuild) { $smokeArgs.SkipBuild = $true }
    if ($Full) { $smokeArgs.Full = $true }
    if ($ExecutablePath) { $smokeArgs.ExecutablePath = $ExecutablePath }
    & "$PSScriptRoot\Test-UiWorkflow.ps1" @smokeArgs
}
else {
    Write-Host "=== PreySense Test & Rapid Prototyping Tools ===" -ForegroundColor Cyan
    Write-Host "Usage:" -ForegroundColor Yellow
    Write-Host "  .\test_tools\Run.ps1 -SmokeTest              # Lightweight, non-disruptive smoke test"
    Write-Host "  .\test_tools\Run.ps1 -SmokeTest -Full        # Full interactive navigation & lifecycle suite"
    Write-Host "  .\test_tools\Run.ps1 -Screenshots -Scenario Fans # Unified screenshot runner"
    Write-Host "  .\test_tools\Run.ps1 -Restart                # Rebuild & launch on interactive desktop"
    Write-Host "  .\test_tools\Run.ps1 -Monitor                # Check process, memory, HWND, and crash logs"
    Write-Host "  .\test_tools\Run.ps1 -Capture                # Take high-res screenshot of PreySense"
    Write-Host "  .\test_tools\Run.ps1 -Inspect [-Sliders]     # Inspect UI Automation visual tree"
    Write-Host "  .\test_tools\Run.ps1 -Open [Lighting|Fans|.] # Programmatically open and test subwindow"
}
