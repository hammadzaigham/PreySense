[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [uint32]$ProcessId = 0,
    [ValidateRange(5,120)][int]$CommandTimeoutSeconds = 20,
    [switch]$DevelopmentProfile,
    [string]$GameId
)

$ErrorActionPreference = 'Stop'
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
$tool = Join-Path $PSScriptRoot 'UiAutomation.ps1'
$shell = (Get-Process -Id $PID).Path

function Run-UiCommand([string[]]$arguments) {
    $allArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $tool) + $arguments
    if ($ProcessId) {
        $allArgs += @('-ProcessId', [string]$ProcessId)
    }
    $escaped = foreach ($arg in $allArgs) {
        if ($arg -match '[\s"]') { '"' + ($arg -replace '"', '\"') + '"' } else { $arg }
    }
    $start = [Diagnostics.ProcessStartInfo]::new($shell)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.Arguments = $escaped -join ' '
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $errorOutput = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit($CommandTimeoutSeconds * 1000)) {
            $process.Kill($true)
            throw "BLOCKED: UIA command exceeded the ${CommandTimeoutSeconds}s watchdog."
        }
        if ($process.ExitCode) { throw $errorOutput.GetAwaiter().GetResult().Trim() }
        $output.GetAwaiter().GetResult()
    } finally { $process.Dispose() }
}

$diagnostic = Run-UiCommand @('-Diagnostic') | ConvertFrom-Json
$obsoleteStandalone = [ordered]@{
    TuningSettings = 'Consolidated into Tuning expander'
    FanSettings = 'Consolidated into Fans expander'
    LightingSettings = 'Consolidated into Lighting editor'
    OverlaySettings = 'Consolidated into Overlay tabs'
}
$routes = [ordered]@{
    Dashboard = $null; Settings = $null; Tuning = $null; Fans = $null; Lighting = $null
    Overlay = $null; Games = $null; GameConfiguration = $null; GameDiscovery = $null
    Update = $null; Confirmation = $null
}
if ($GameId) { $routes.GameConfiguration = "Games.Configure.$GameId" }

$scenarioNames = @($routes.Keys) + @($obsoleteStandalone.Keys)
$results = foreach ($name in $scenarioNames) {
    $result = [ordered]@{ Window = $name; Result = 'BLOCKED'; Opened = $null; Capture = $null; Detail = $null }
    try {
        if ($obsoleteStandalone.Contains($name)) {
            throw "BLOCKED: Obsolete standalone window — $($obsoleteStandalone[$name])."
        }
        if (!$DevelopmentProfile -and $name -ne 'Dashboard') {
            throw 'BLOCKED: Navigation is restricted to a confirmed development profile. No settings or hardware were changed.'
        }
        if ($name -eq 'Confirmation') { throw 'BLOCKED: A confirmation needs an explicit, safe development scenario.' }
        if ($name -eq 'GameConfiguration' -and !$routes[$name]) {
            throw 'BLOCKED: GameConfiguration requires -GameId for Games.Configure.<id>.'
        }

        # Dashboard remains visible when opening features. Restore only if it was auto-hidden externally.
        if ($name -ne 'Dashboard') {
            $null = Run-UiCommand @('-OpenWindow', 'Dashboard')
        }

        $arguments = @('-OpenWindow', $name)
        if ($routes[$name]) { $arguments += @('-NavigationId', $routes[$name]) }
        $opened = Run-UiCommand $arguments | ConvertFrom-Json
        if (!$opened.Visible -or $opened.Minimized -or $opened.Offscreen -or $opened.Unresponsive) {
            throw "FAIL: '$name' has no usable destination HWND."
        }
        $result.Opened = $opened
        if ($name -ne 'Dashboard') {
            $diagAfter = Run-UiCommand @('-Diagnostic') | ConvertFrom-Json
            $dashboardStillOpen = @($diagAfter.Windows | Where-Object {
                $_.Id -eq 'Dashboard.Window' -and $_.Visible -and !$_.Minimized -and !$_.Offscreen
            })
            if ($dashboardStillOpen.Count -ne 1) {
                throw "FAIL: Dashboard should remain visible after opening '$name'."
            }
        }
        try {
            $path = Join-Path $OutputDirectory "$name.png"
            $selector = if ($opened.Id) { $opened.Id } else { $opened.Title }
            $null = Run-UiCommand @('-Capture', $selector, '-OutputPath', $path)
            $result.Capture = $path
        } catch {
            $result.Detail = "Capture unavailable: $($_.Exception.Message)"
        }
        if ($name -ne 'Dashboard') {
            if ($name -ne 'GameDiscovery') {
                $repeated = Run-UiCommand ($arguments + '-Repeat') | ConvertFrom-Json
                if ($repeated.Hwnd -ne $opened.Hwnd) { throw 'FAIL: Repeated navigation did not reuse the destination HWND.' }
            }
            $null = Run-UiCommand @('-CloseWindow', $name)
            $reopened = Run-UiCommand $arguments | ConvertFrom-Json
            if (!$reopened.Visible -or $reopened.Minimized -or $reopened.Offscreen -or $reopened.Unresponsive) {
                throw 'FAIL: Reopen did not return a usable destination HWND.'
            }
            if ($name -eq 'Lighting') {
                $lightingTree = Run-UiCommand @('-DumpTree', '-Window', 'Lighting') | ConvertFrom-Json
                $tabIds = @($lightingTree.Controls | Where-Object { $_.Id -in @('Lighting.TabLighting', 'Lighting.TabGallery', 'Lighting.TabAnimations') -and -not $_.Offscreen } | ForEach-Object Id)
                if ($tabIds -contains 'Lighting.TabGallery') {
                    $null = Run-UiCommand @('-Invoke', 'Lighting.TabGallery', '-Window', 'Lighting')
                    $searchBox = Run-UiCommand @('-Inspect', 'Lighting.GallerySearchBox', '-Window', 'Lighting') | ConvertFrom-Json
                    if ($searchBox.Offscreen) { throw 'FAIL: Lighting.GallerySearchBox remained off-screen after switching to Effect Gallery tab.' }
                }
                if ($tabIds -contains 'Lighting.TabAnimations') {
                    $null = Run-UiCommand @('-Invoke', 'Lighting.TabAnimations', '-Window', 'Lighting')
                    $animPicker = Run-UiCommand @('-Inspect', 'Lighting.AnimPicker', '-Window', 'Lighting') | ConvertFrom-Json
                    if ($animPicker.Offscreen) { throw 'FAIL: Lighting.AnimPicker remained off-screen after switching to Animations tab.' }
                }
                if ($tabIds -contains 'Lighting.TabLighting') {
                    $null = Run-UiCommand @('-Invoke', 'Lighting.TabLighting', '-Window', 'Lighting')
                    $effectCombo = Run-UiCommand @('-Inspect', 'Lighting.ComboSoftwareSelect', '-Window', 'Lighting') | ConvertFrom-Json
                    if ($effectCombo.Offscreen) { throw 'FAIL: Lighting.ComboSoftwareSelect remained off-screen after returning to Lighting tab.' }
                }
            }
            # Keep parent windows available for the routes that follow.
            if ($name -notin @('Settings', 'Games')) { $null = Run-UiCommand @('-CloseWindow', $name) }
        }
        $result.Result = if ($result.Capture) { 'PASS' } else { 'BLOCKED' }
    } catch {
        $message = $_.Exception.Message
        $result.Result = if ($message -match 'BLOCKED:') { 'BLOCKED' } else { 'FAIL' }
        $result.Detail = $message
    }
    [pscustomobject]$result
}

$report = [pscustomobject]@{ Diagnostics = $diagnostic; Scenarios = @($results) }
$report | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 -LiteralPath (Join-Path $OutputDirectory 'navigation-report.json')
$results | Select-Object Window, Result | Format-Table -AutoSize
if ($results.Result -contains 'FAIL') { exit 1 }
if ($results.Result -contains 'BLOCKED') { exit 2 }
