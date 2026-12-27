<#
.SYNOPSIS
    Automated smoke test workflow for PreySense WPF frontend.
.DESCRIPTION
    Default mode is lightweight and non-disruptive: verifies startup/init, window construction,
    UIA readiness, and crash logs without flashing every subwindow or stealing focus.
    Pass -Full for full interactive/visible-window navigation & lifecycle verification.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$Build,
    [switch]$Full,
    [string]$ExecutablePath,
    [ValidateSet('Release', 'Debug')]
    [string]$Config = 'Release'
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"
. "$PSScriptRoot\ProcessManagement.ps1"
[PreySense.TestTools.WindowHelper]::EnsureDpiAware()

$deskCode = Invoke-OnInteractiveDesktopIfNeeded -ScriptPath $PSCommandPath -BoundParameters $PSBoundParameters
if ($null -ne $deskCode) { exit $deskCode }

$repoRoot = (Resolve-Path "$PSScriptRoot\..\..").Path
$capturesDir = Join-Path $repoRoot '.artifacts\dev\captures'
New-Item -ItemType Directory -Path $capturesDir -Force | Out-Null
$reportPath = Join-Path $capturesDir 'smoke_test_report.md'
$jsonReportPath = Join-Path $capturesDir 'smoke_test_report.json'

$exePath = Resolve-PreySenseExecutable -RepoRoot $repoRoot -ExplicitPath $ExecutablePath -BuildConfig $Config -ForceBuild:($Build -and -not $SkipBuild -and -not $ExecutablePath)
$binDir = Split-Path -Parent $exePath
$testResults = [System.Collections.Generic.List[PSCustomObject]]::new()

Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host (" PreySense Smoke Test ({0})" -f $(if ($Full) { 'Full' } else { 'Lightweight / Non-Disruptive' })) -ForegroundColor Cyan
Write-Host "==========================================================" -ForegroundColor Cyan

# 1. Startup / Init (reuse existing dev instance where safe)
$main = Start-OrReusePreySense -ExecutablePath $exePath -ReuseExisting -CaptureSession -TimeoutSeconds 12
$targetPid = [uint32]$main.ProcessId

$testResults.Add([PSCustomObject]@{
    Phase  = 'StartupInit'
    Status = if ($main -and $main.HWnd) { 'PASS' } else { 'FAIL' }
    Notes  = "PID $($main.ProcessId) (Reused=$($main.Reused), Exe=$exePath)"
})

# 2. Window Construction & UIA Readiness (non-disruptive)
$diag = (& "$PSScriptRoot\UiAutomation.ps1" -Diagnostic -ProcessId $targetPid) | ConvertFrom-Json
$dash = @($diag.Windows | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible -and -not $_.Unresponsive })
$testResults.Add([PSCustomObject]@{
    Phase  = 'WindowConstruction'
    Status = if ($dash.Count -eq 1 -and $diag.InputDesktopReadable) { 'PASS' } else { 'FAIL' }
    Notes  = "Dashboard HWND=$($dash[0].Hwnd), InputDesktopReadable=$($diag.InputDesktopReadable), Integrity=$($diag.CallerIntegrity)"
})

# 3. Navigation & Lifecycle
if ($Full) {
    $navOutDir = Join-Path $capturesDir 'smoke-full'
    & "$PSScriptRoot\Test-PreySenseNavigation.ps1" -OutputDirectory $navOutDir -ProcessId $targetPid -DevelopmentProfile
    $navCode = $LASTEXITCODE
    $navStatus = switch ($navCode) { 0 { 'PASS' } 2 { 'BLOCKED' } default { 'FAIL' } }
    $testResults.Add([PSCustomObject]@{
        Phase  = 'NavigationLifecycle'
        Status = $navStatus
        Notes  = "Test-PreySenseNavigation.ps1 exit=$navCode (report: $navOutDir\navigation-report.json)"
    })
} else {
    $btnCheck = (& "$PSScriptRoot\UiAutomation.ps1" -Window 'Dashboard' -Inspect 'BtnNavFans' -ProcessId $targetPid) | ConvertFrom-Json
    $lightingBtnCheck = (& "$PSScriptRoot\UiAutomation.ps1" -Window 'Dashboard' -Inspect 'BtnNavLighting' -ProcessId $targetPid) | ConvertFrom-Json
    $testResults.Add([PSCustomObject]@{
        Phase  = 'NavigationLifecycle'
        Status = if ($btnCheck -and $btnCheck.Enabled -and $lightingBtnCheck -and $lightingBtnCheck.Enabled) { 'PASS' } else { 'FAIL' }
        Notes  = 'Lightweight UIA check (BtnNavFans and BtnNavLighting enabled). Use -Full for visible subwindow and Lighting studio tab lifecycle.'
    })
}

# 4. Crash log check
$crashFiles = @(Get-ChildItem -Path $binDir -Filter 'crash*.log' -ErrorAction SilentlyContinue)
$testResults.Add([PSCustomObject]@{
    Phase  = 'CrashLogs'
    Status = if ($crashFiles.Count -eq 0) { 'PASS' } else { 'FAIL' }
    Notes  = if ($crashFiles.Count -eq 0) { '0 crash logs' } else { ($crashFiles.Name -join ', ') }
})

$sb = [System.Text.StringBuilder]::new()
$null = $sb.AppendLine('# PreySense WPF UI Automated Smoke Test Report')
$null = $sb.AppendLine("Generated: $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')`n")
$null = $sb.AppendLine('| Phase | Status | Notes |')
$null = $sb.AppendLine('|---|---|---|')
foreach ($r in $testResults) {
    $null = $sb.AppendLine("| **$($r.Phase)** | $($r.Status) | $($r.Notes) |")
}
Set-Content -LiteralPath $reportPath -Value $sb.ToString() -Encoding UTF8
$testResults | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $jsonReportPath -Encoding UTF8

$testResults | Format-Table -AutoSize
Write-Host "[OK] Smoke test report: file:///$($reportPath -replace '\\', '/')" -ForegroundColor Green

if (@($testResults | Where-Object Status -eq 'FAIL').Count -gt 0) {
    exit 1
}
if (@($testResults | Where-Object Status -eq 'BLOCKED').Count -gt 0) {
    exit 2
}
