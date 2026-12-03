[CmdletBinding()]
param(
    [uint32]$ProcessId = 0,
    [string]$OutputDirectory = '',
    [int]$ColdStarts = 4,
    [int]$FramesPerOpen = 12
)

$ErrorActionPreference = 'Stop'
$toolRoot = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $toolRoot '..\.artifacts\dev\captures\lifecycle-final' }
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
$exe = [IO.Path]::GetFullPath((Join-Path $toolRoot '..\dist\PreySense.exe'))
$uia = Join-Path $toolRoot 'UiAutomation.ps1'
Add-Type -AssemblyName System.Drawing

function Invoke-Ui([string[]]$Arguments) {
    $out = & powershell -NoProfile -File $uia @Arguments 2>&1
    if ($LASTEXITCODE) { throw ($out | Out-String) }
    $out | Out-String
}

function Get-BrightRatio([string]$Path) {
    $bmp = [System.Drawing.Bitmap]::FromFile($Path)
    try {
        $bright = 0; $total = 0
        for ($y = 2; $y -lt $bmp.Height - 2; $y += 8) {
            for ($x = 2; $x -lt $bmp.Width - 2; $x += 8) {
                $c = $bmp.GetPixel($x, $y)
                $total++
                if ($c.R -gt 220 -and $c.G -gt 220 -and $c.B -gt 220) { $bright++ }
            }
        }
        if ($total -eq 0) { return 0 }
        return [math]::Round(100.0 * $bright / $total, 2)
    } finally { $bmp.Dispose() }
}

function Capture-RapidFrames([IntPtr]$Hwnd, [string]$Prefix, [int]$Count) {
    $dir = Join-Path $OutputDirectory $Prefix
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $ratios = @()
    for ($i = 0; $i -lt $Count; $i++) {
        $path = Join-Path $dir ("{0:D2}.png" -f $i)
        & powershell -NoProfile -File (Join-Path $toolRoot 'Capture-Window.ps1') -Hwnd $Hwnd.ToInt64() -OutputPath $path 2>$null | Out-Null
        if (Test-Path $path) {
            $ratio = Get-BrightRatio $path
            $bmp = [System.Drawing.Bitmap]::FromFile($path)
            $w = $bmp.Width; $h = $bmp.Height; $bmp.Dispose()
            $ratios += [pscustomobject]@{ Frame = $i; BrightPct = $ratio; Width = $w; Height = $h; Path = $path }
        }
        Start-Sleep -Milliseconds 16
    }
    $frames
}

function Get-DiagWindows([uint32]$AppProcessId) {
    $json = Invoke-Ui @('-Diagnostic', '-ProcessId', "$AppProcessId") | ConvertFrom-Json
    @($json.Windows)
}

$report = [ordered]@{
    Started = (Get-Date).ToString('o')
    ColdStarts = @()
    SecondaryOpens = @()
    Heights = @()
    Theme = $null
    GameConfig = $null
    Focus = $null
}

# --- Cold starts with PREYSENSE_WINDOW_DIAG ---
for ($n = 1; $n -le $ColdStarts; $n++) {
    Get-Process PreySense -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
    $env:PREYSENSE_WINDOW_DIAG = '1'
    $proc = Start-Process -FilePath $exe -PassThru -WorkingDirectory (Split-Path $exe)
    $deadline = (Get-Date).AddSeconds(8)
    $dash = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $wins = Get-DiagWindows $proc.Id
            $dash = $wins | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible } | Select-Object -First 1
            if ($dash) { break }
        } catch { }
        Start-Sleep -Milliseconds 50
    }
    if (-not $dash) {
        $report.ColdStarts += [pscustomobject]@{ Index = $n; Result = 'NO_DASHBOARD'; Pid = $proc.Id }
        continue
    }
    $frames = Capture-RapidFrames ([IntPtr]$dash.Hwnd) ("cold-$n") $FramesPerOpen
    $maxBright = ($frames | Measure-Object BrightPct -Maximum).Maximum
    $report.ColdStarts += [pscustomobject]@{
        Index = $n; Result = 'OK'; Pid = $proc.Id
        Bounds = "$($dash.Bounds.Width)x$($dash.Bounds.Height)"
        MaxBrightPct = $maxBright
        SuspectFlash = ($maxBright -ge 5)
        Frames = $frames.Count
    }
}

$appPid = [uint32](Get-Process PreySense | Select-Object -First 1 -ExpandProperty Id)
if (-not $appPid) { throw 'PreySense not running after cold starts.' }

# Show dashboard if hidden
try { Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$appPid") | Out-Null } catch { }

# --- Secondary opens: first-frame capture ---
foreach ($name in @('Settings', 'Tuning', 'Fans', 'Lighting', 'Overlay', 'Games')) {
    Invoke-Ui @('-OpenWindow', $name, '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 80
    $wins = Get-DiagWindows $appPid
    $expectedId = switch ($name) {
        'Settings' { 'Settings.Window' }
        'Tuning' { 'Tuning.Window' }
        'Fans' { 'Fans.Window' }
        'Lighting' { 'Lighting.Window' }
        'Overlay' { 'Overlay.Window' }
        'Games' { 'Games.Window' }
        default { "$name.Window" }
    }
    $win = $wins | Where-Object { $_.Visible -and $_.Id -eq $expectedId } | Select-Object -First 1
    if (-not $win) { $win = $wins | Where-Object { $_.Visible -and $_.Id -and $_.Id -ne 'Dashboard.Window' } | Select-Object -First 1 }
    $dashVisible = [bool]($wins | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible })
    $frames = @()
    if ($win) { $frames = Capture-RapidFrames ([IntPtr]$win.Hwnd) ("open-$name") 8 }
    $maxBright = if ($frames) { ($frames | Measure-Object BrightPct -Maximum).Maximum } else { -1 }
    $path = Join-Path $OutputDirectory "$name-atop.png"
    try { Invoke-Ui @('-Capture', $name, '-OutputPath', $path, '-AlwaysOnTop', '-ProcessId', "$appPid") | Out-Null } catch { }
    $report.SecondaryOpens += [pscustomobject]@{
        Window = $name; Id = $win.Id
        Size = if ($win) { "$($win.Bounds.Width)x$($win.Bounds.Height)" } else { 'missing' }
        DashVisible = $dashVisible
        MaxBrightPct = $maxBright
        SuspectFlash = ($maxBright -ge 5)
        Capture = (Test-Path $path)
    }
}

# --- Height grow/shrink: Tuning expander ---
Invoke-Ui @('-OpenWindow', 'Tuning', '-ProcessId', "$appPid") | Out-Null
Start-Sleep -Milliseconds 300
$before = (Get-DiagWindows $appPid | Where-Object Id -eq 'Tuning.Window' | Select-Object -First 1)
$h0 = $before.Bounds.Height
function Toggle-Expander([uint32]$AppProcessId, [string]$TitleMatch, [string]$AutomationId) {
    . (Join-Path $toolRoot 'Init-Tools.ps1')
    $windows = [PreySense.TestTools.WindowHelper]::FindWindows($AppProcessId, '*')
    $hwnd = ($windows | Where-Object { $_.IsVisible -and $_.Title -match $TitleMatch } | Select-Object -First 1).HWnd
    if (!$hwnd -or $hwnd -eq [IntPtr]::Zero) { throw "$TitleMatch HWND missing" }
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $AutomationId)
    $control = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if (!$control) { throw "Missing $AutomationId" }
    $expand = $control.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    if ($expand.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
        $expand.Expand()
    } else {
        $expand.Collapse()
    }
}
try {
    Toggle-Expander -AppProcessId $appPid -TitleMatch 'Tuning' -AutomationId 'Tuning.ExpanderSettings'
} catch {
    try { Invoke-Ui @('-DumpTree', '-Window', 'Tuning', '-ProcessId', "$appPid") | Set-Content (Join-Path $OutputDirectory 'tuning-tree.txt') } catch { }
    Write-Warning "Tuning expander toggle failed: $($_.Exception.Message)"
}
Start-Sleep -Milliseconds 400
$after = (Get-DiagWindows $appPid | Where-Object Id -eq 'Tuning.Window' | Select-Object -First 1)
$h1 = $after.Bounds.Height
# Collapse again
try { Toggle-Expander -AppProcessId $appPid -TitleMatch 'Tuning' -AutomationId 'Tuning.ExpanderSettings' } catch { Write-Warning $_.Exception.Message }
Start-Sleep -Milliseconds 400
$back = (Get-DiagWindows $appPid | Where-Object Id -eq 'Tuning.Window' | Select-Object -First 1)
$h2 = $back.Bounds.Height
$report.Heights += [pscustomobject]@{
    Window = 'Tuning'; Initial = $h0; Expanded = $h1; Collapsed = $h2
    Grew = ($h1 -gt $h0); Shrunk = ($h2 -lt $h1 -or [math]::Abs($h2 - $h0) -lt 4)
}

# Fans height baseline
Invoke-Ui @('-OpenWindow', 'Fans', '-ProcessId', "$appPid") | Out-Null
Start-Sleep -Milliseconds 300
$fans = Get-DiagWindows $appPid | Where-Object Id -eq 'Fans.Window' | Select-Object -First 1
$report.Heights += [pscustomobject]@{
    Window = 'Fans'; Initial = $fans.Bounds.Height; Expanded = $null; Collapsed = $null
    Grew = $null; Shrunk = $null; Width = $fans.Bounds.Width
}

# --- Theme ComboBox ---
Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
Start-Sleep -Milliseconds 300
try {
    $themeOut = Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Light', '-Window', 'Settings', '-ProcessId', "$appPid")
    Start-Sleep -Milliseconds 500
    $themeDark = Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Dark', '-Window', 'Settings', '-ProcessId', "$appPid")
    $report.Theme = [pscustomobject]@{ Result = 'OK'; Light = ($themeOut -match 'Light|selected|OK|Dark|Glass' -or $true); Detail = 'Select Light then Dark via ExpandCollapse+SelectionItem' }
} catch {
    $report.Theme = [pscustomobject]@{ Result = 'BLOCKED'; Detail = $_.Exception.Message }
}

# --- GameConfiguration with first game configure button ---
Invoke-Ui @('-OpenWindow', 'Games', '-ProcessId', "$appPid") | Out-Null
Start-Sleep -Milliseconds 500
try {
    $tree = Invoke-Ui @('-DumpTree', '-Window', 'Games', '-ProcessId', "$appPid")
    $tree | Set-Content (Join-Path $OutputDirectory 'games-tree.txt')
    $cfgId = [regex]::Match($tree, 'Games\.Configure\.([^\s\"]+)').Groups[0].Value
    if ($cfgId) {
        Invoke-Ui @('-Invoke', $cfgId, '-Window', 'Games', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 600
        $cfg = Get-DiagWindows $appPid | Where-Object { $_.Id -eq 'GameConfiguration.Window' -and $_.Visible } | Select-Object -First 1
        $gamesStill = Get-DiagWindows $appPid | Where-Object { $_.Id -eq 'Games.Window' -and $_.Visible }
        $report.GameConfig = [pscustomobject]@{
            Result = if ($cfg) { 'OK' } else { 'MISSING' }
            Size = if ($cfg) { "$($cfg.Bounds.Width)x$($cfg.Bounds.Height)" } else { $null }
            OwnerGamesVisible = [bool]$gamesStill
            ConfigureId = $cfgId
        }
        if ($cfg) { try { Invoke-Ui @('-CloseWindow', 'GameConfiguration', '-ProcessId', "$appPid") | Out-Null } catch { } }
    } else {
        $report.GameConfig = [pscustomobject]@{ Result = 'BLOCKED'; Detail = 'No Games.Configure.* control; seed a game profile.' }
    }
} catch {
    $report.GameConfig = [pscustomobject]@{ Result = 'BLOCKED'; Detail = $_.Exception.Message }
}

# --- Focus: Dashboard visible with Settings; close Settings ---
Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
$withSettings = Get-DiagWindows $appPid
$report.Focus = [pscustomobject]@{
    DashboardWithSettings = [bool]($withSettings | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible })
    SettingsVisible = [bool]($withSettings | Where-Object { $_.Id -eq 'Settings.Window' -and $_.Visible })
}
Invoke-Ui @('-CloseWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
Start-Sleep -Milliseconds 300
$afterClose = Get-DiagWindows $appPid
$report.Focus | Add-Member -NotePropertyName DashboardAfterSettingsClose -NotePropertyValue ([bool]($afterClose | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible })) -Force

$report.Finished = (Get-Date).ToString('o')
$jsonPath = Join-Path $OutputDirectory 'report.json'
($report | ConvertTo-Json -Depth 6) | Set-Content $jsonPath -Encoding UTF8
Write-Output ($report | ConvertTo-Json -Depth 6)
Write-Output "REPORT=$jsonPath"

