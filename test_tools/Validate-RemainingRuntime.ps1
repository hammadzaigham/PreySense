[CmdletBinding()]
param(
    [uint32]$AppProcessId = 0,
    [string]$OutputDirectory = "$PSScriptRoot\..\.artifacts\dev\captures\remaining-runtime"
)

$ErrorActionPreference = 'Stop'
$toolRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$uia = Join-Path $toolRoot 'UiAutomation.ps1'
$capture = Join-Path $toolRoot 'Capture-Window.ps1'
New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class RtNative {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public struct RECT { public int L, T, R, B; }
}
"@
. (Join-Path $toolRoot 'Init-Tools.ps1')

function Invoke-Ui([string[]]$Arguments) {
    $out = & powershell -NoProfile -File $uia @Arguments 2>&1
    if ($LASTEXITCODE) { throw ($out | Out-String).Trim() }
    $out | Out-String
}

function Get-Wins([uint32]$AppPid) {
    (Invoke-Ui @('-Diagnostic', '-ProcessId', "$AppPid") | ConvertFrom-Json).Windows
}

function Get-Win([uint32]$AppPid, [string]$Id) {
    Get-Wins $AppPid | Where-Object { $_.Id -eq $Id -and $_.Visible } | Select-Object -First 1
}

function SizeOf($w) { if ($w) { "$($w.Bounds.Width)x$($w.Bounds.Height)" } else { 'missing' } }

function Toggle-Expander([uint32]$AppPid, [string]$TitleMatch, [string]$AutomationId) {
    $windows = [PreySense.TestTools.WindowHelper]::FindWindows($AppPid, '*')
    $hwnd = ($windows | Where-Object { $_.IsVisible -and $_.Title -match $TitleMatch } | Select-Object -First 1).HWnd
    if (!$hwnd -or $hwnd -eq [IntPtr]::Zero) { throw "$TitleMatch HWND missing" }
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    $cond = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $AutomationId)
    $control = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
    if (!$control) { throw "Missing $AutomationId" }
    $expand = $control.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    if ($expand.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
        $expand.Expand()
    } else {
        $expand.Collapse()
    }
}

function Sample-Bright([string]$Path) {
    $bmp = [Drawing.Bitmap]::FromFile($Path)
    try {
        $bright = 0; $total = 0
        for ($y = 2; $y -lt $bmp.Height - 2; $y += 8) {
            for ($x = 2; $x -lt $bmp.Width - 2; $x += 8) {
                $c = $bmp.GetPixel($x, $y); $total++
                if ($c.R -gt 220 -and $c.G -gt 220 -and $c.B -gt 220) { $bright++ }
            }
        }
        if ($total -eq 0) { return 0 }
        [math]::Round(100.0 * $bright / $total, 3)
    } finally { $bmp.Dispose() }
}

function Sample-Pixel([string]$Path, [int]$X, [int]$Y) {
    $bmp = [Drawing.Bitmap]::FromFile($Path)
    try {
        $c = $bmp.GetPixel([math]::Min($X, $bmp.Width - 1), [math]::Min($Y, $bmp.Height - 1))
        '{0:X2}{1:X2}{2:X2}' -f $c.R, $c.G, $c.B
    } finally { $bmp.Dispose() }
}

function Capture-Hwnd([IntPtr]$Hwnd, [string]$Path) {
    & powershell -NoProfile -File $capture -Hwnd $Hwnd.ToInt64() -OutputPath $Path 2>$null | Out-Null
    Test-Path $Path
}

function Hover-Sample([IntPtr]$Hwnd, [int]$RelX, [int]$RelY, [string]$Path) {
    $r = New-Object RtNative+RECT
    [RtNative]::GetWindowRect($Hwnd, [ref]$r) | Out-Null
    [RtNative]::SetCursorPos($r.L + $RelX, $r.T + $RelY) | Out-Null
    Start-Sleep -Milliseconds 140
    Capture-Hwnd $Hwnd $Path | Out-Null
    Sample-Pixel $Path $RelX $RelY
}

if (-not $AppProcessId) {
    $AppProcessId = [uint32](Get-Process PreySense | Select-Object -First 1 -ExpandProperty Id)
}
if (-not $AppProcessId) { throw 'PreySense is not running.' }

$report = [ordered]@{ Started = (Get-Date).ToString('o'); Pid = $AppProcessId }

# --- Game Configuration open / close / reopen ---
Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-OpenWindow', 'Games', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 700
$tree = Invoke-Ui @('-DumpTree', '-Window', 'Games', '-ProcessId', "$AppProcessId")
$tree | Set-Content (Join-Path $OutputDirectory 'games-tree.txt')
$cfgId = [regex]::Match($tree, 'Games\.Configure\.[A-Za-z0-9_-]+').Value
$gameCfg = [ordered]@{ ConfigureId = $cfgId; Attempts = @() }
if (-not $cfgId) { throw 'No Games.Configure.* control — library not populated.' }

for ($i = 1; $i -le 2; $i++) {
    Invoke-Ui @('-Invoke', $cfgId, '-Window', 'Games', '-ProcessId', "$AppProcessId") | Out-Null
    Start-Sleep -Milliseconds 900
    $wins = Get-Wins $AppProcessId
    $cfg = $wins | Where-Object { $_.Id -eq 'GameConfiguration.Window' -and $_.Visible } | Select-Object -First 1
    $games = $wins | Where-Object { $_.Id -eq 'Games.Window' -and $_.Visible }
    $dash = $wins | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible }
    $attempt = [ordered]@{
        N = $i; Size = (SizeOf $cfg); WidthOk = ($cfg -and $cfg.Bounds.Width -ge 500)
        GamesVisible = [bool]$games; DashboardVisible = [bool]$dash
    }
    if ($cfg) {
        $path = Join-Path $OutputDirectory ("GameConfig-$i.png")
        Invoke-Ui @('-Capture', 'GameConfiguration', '-OutputPath', $path, '-AlwaysOnTop', '-ProcessId', "$AppProcessId") | Out-Null
        Invoke-Ui @('-CloseWindow', 'GameConfiguration', '-ProcessId', "$AppProcessId") | Out-Null
        Start-Sleep -Milliseconds 400
        $after = Get-Win $AppProcessId 'GameConfiguration.Window'
        $attempt.Closed = ($null -eq $after)
        $attempt.GamesAfterClose = [bool](Get-Win $AppProcessId 'Games.Window')
    } else {
        $attempt.Closed = $false
    }
    $gameCfg.Attempts += $attempt
}
$report.GameConfiguration = $gameCfg

# --- Dynamic heights ---
$heights = @()
Invoke-Ui @('-OpenWindow', 'Tuning', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 400
$h0 = (Get-Win $AppProcessId 'Tuning.Window').Bounds.Height
Toggle-Expander $AppProcessId 'Tuning' 'Tuning.ExpanderSettings'
Start-Sleep -Milliseconds 450
$h1 = (Get-Win $AppProcessId 'Tuning.Window').Bounds.Height
Toggle-Expander $AppProcessId 'Tuning' 'Tuning.ExpanderSettings'
Start-Sleep -Milliseconds 450
$h2 = (Get-Win $AppProcessId 'Tuning.Window').Bounds.Height
$heights += [pscustomobject]@{ Window = 'Tuning'; Initial = $h0; Expanded = $h1; Collapsed = $h2; Grew = ($h1 -gt $h0); Shrunk = ($h2 -le $h0 + 2) }

Invoke-Ui @('-OpenWindow', 'Fans', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 350
$f0 = (Get-Win $AppProcessId 'Fans.Window').Bounds.Height
# Custom mode can grow content
try { Invoke-Ui @('-Invoke', 'Fans.CustomOption', '-Window', 'Fans', '-ProcessId', "$AppProcessId") | Out-Null } catch { }
Start-Sleep -Milliseconds 400
$fCustom = (Get-Win $AppProcessId 'Fans.Window').Bounds.Height
Toggle-Expander $AppProcessId 'Fans' 'Fans.ExpanderSettings'
Start-Sleep -Milliseconds 400
$f1 = (Get-Win $AppProcessId 'Fans.Window').Bounds.Height
Toggle-Expander $AppProcessId 'Fans' 'Fans.ExpanderSettings'
Start-Sleep -Milliseconds 400
try { Invoke-Ui @('-Invoke', 'Fans.AutoOption', '-Window', 'Fans', '-ProcessId', "$AppProcessId") | Out-Null } catch { }
Start-Sleep -Milliseconds 350
$f2 = (Get-Win $AppProcessId 'Fans.Window').Bounds.Height
$heights += [pscustomobject]@{
    Window = 'Fans'; Initial = $f0; Custom = $fCustom; Expanded = $f1; CollapsedAuto = $f2
    GrewCustom = ($fCustom -ge $f0); GrewExpander = ($f1 -gt $fCustom -or $f1 -gt $f0)
    Shrunk = ($f2 -le $f0 + 8)
}

Invoke-Ui @('-OpenWindow', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 500
$l0 = Get-Win $AppProcessId 'Lighting.Window'
$lighting = [ordered]@{ Initial = (SizeOf $l0) }
try {
    $ltree = Invoke-Ui @('-DumpTree', '-Window', 'Lighting', '-ProcessId', "$AppProcessId")
    $ltree | Set-Content (Join-Path $OutputDirectory 'lighting-tree.txt')
    $devices = [regex]::Matches($ltree, 'Lighting\.Device\.[^\s\"]+') | ForEach-Object { $_.Value } | Select-Object -Unique
    $lighting.Devices = @($devices)
    $sizes = @()
    foreach ($d in $devices) {
        try {
            Invoke-Ui @('-Invoke', $d, '-Window', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
            Start-Sleep -Milliseconds 450
            $w = Get-Win $AppProcessId 'Lighting.Window'
            $sizes += [pscustomobject]@{ Device = $d; Size = (SizeOf $w) }
        } catch {
            $sizes += [pscustomobject]@{ Device = $d; Size = "ERROR:$($_.Exception.Message)" }
        }
    }
    # Studio tabs & effect combo if present (Keyboard editor)
    try {
        foreach ($tabId in @('Lighting.TabGallery', 'Lighting.TabAnimations', 'Lighting.TabLighting')) {
            if ($ltree -match [regex]::Escape($tabId)) {
                Invoke-Ui @('-Invoke', $tabId, '-Window', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
                Start-Sleep -Milliseconds 350
                $lighting["Tab_$($tabId.Split('.')[-1])"] = (SizeOf (Get-Win $AppProcessId 'Lighting.Window'))
            }
        }
        Invoke-Ui @('-Select', 'Lighting.ComboSoftwareSelect', '-Option', 'Static Color', '-Window', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
        Start-Sleep -Milliseconds 350
        $lighting.AfterStatic = (SizeOf (Get-Win $AppProcessId 'Lighting.Window'))
        Invoke-Ui @('-Select', 'Lighting.ComboSoftwareSelect', '-Option', 'Mode', '-Window', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
        Start-Sleep -Milliseconds 350
        $lighting.AfterMode = (SizeOf (Get-Win $AppProcessId 'Lighting.Window'))
    } catch {
        $lighting.EffectError = $_.Exception.Message
    }
    $lighting.DeviceSizes = $sizes
} catch {
    $lighting.Error = $_.Exception.Message
}
$heights += [pscustomobject]@{ Window = 'Lighting'; Detail = $lighting }

Invoke-Ui @('-OpenWindow', 'Overlay', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 400
$o0 = (Get-Win $AppProcessId 'Overlay.Window').Bounds.Height
try { Invoke-Ui @('-Invoke', 'Overlay.ButtonAddColumn', '-Window', 'Overlay', '-ProcessId', "$AppProcessId") | Out-Null } catch { $overlayAddError = $_.Exception.Message }
Start-Sleep -Milliseconds 450
$o1 = (Get-Win $AppProcessId 'Overlay.Window').Bounds.Height
try { Invoke-Ui @('-Invoke', 'Overlay.ButtonAddColumn', '-Window', 'Overlay', '-ProcessId', "$AppProcessId") | Out-Null } catch { }
Start-Sleep -Milliseconds 450
$o2 = (Get-Win $AppProcessId 'Overlay.Window').Bounds.Height
$heights += [pscustomobject]@{
    Window = 'Overlay'; Initial = $o0; AfterAdd1 = $o1; AfterAdd2 = $o2
    Grew = ($o1 -ge $o0); AddError = $overlayAddError
}
$report.Heights = $heights

# --- Secondary vs Dashboard accessibility ---
Invoke-Ui @('-CloseWindow', 'Tuning', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-CloseWindow', 'Fans', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-CloseWindow', 'Lighting', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-CloseWindow', 'Overlay', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-CloseWindow', 'Games', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$AppProcessId") | Out-Null
Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$AppProcessId") | Out-Null
Start-Sleep -Milliseconds 500
$wins = Get-Wins $AppProcessId
$dash = $wins | Where-Object Id -eq 'Dashboard.Window' | Select-Object -First 1
$set = $wins | Where-Object Id -eq 'Settings.Window' | Select-Object -First 1
$overlap = $false
if ($dash.Visible -and $set.Visible) {
    $overlap = -not (
        $set.Bounds.X + $set.Bounds.Width -le $dash.Bounds.X -or
        $dash.Bounds.X + $dash.Bounds.Width -le $set.Bounds.X -or
        $set.Bounds.Y + $set.Bounds.Height -le $dash.Bounds.Y -or
        $dash.Bounds.Y + $dash.Bounds.Height -le $set.Bounds.Y
    )
}
$fg = [RtNative]::GetForegroundWindow()
$settingsHwnd = [IntPtr]$set.Hwnd
$report.Placement = [ordered]@{
    Dashboard = "$(SizeOf $dash) visible=$($dash.Visible) @($($dash.Bounds.X),$($dash.Bounds.Y))"
    Settings = "$(SizeOf $set) visible=$($set.Visible) @($($set.Bounds.X),$($set.Bounds.Y))"
    Overlap = $overlap
    SettingsForeground = ($fg -eq $settingsHwnd)
    Accessible = ($set.Visible -and $set.Bounds.Width -ge 400 -and ($fg -eq $settingsHwnd -or -not $overlap -or $set.Bounds.Y -ge $dash.Bounds.Y))
}

# --- Hover Dark / Light / Glass ---
$hover = @()
foreach ($theme in @('Dark', 'Light', 'Glass')) {
    try {
        Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$AppProcessId") | Out-Null
        Invoke-Ui @('-Select', 'Settings.Theme', '-Option', $theme, '-Window', 'Settings', '-ProcessId', "$AppProcessId") | Out-Null
        Start-Sleep -Milliseconds 700
        $sw = Get-Win $AppProcessId 'Settings.Window'
        $hwnd = [IntPtr]$sw.Hwnd
        # Footer "Check for Updates" ~ left-center near bottom
        $relX = [int]($sw.Bounds.Width * 0.28)
        $relY = [int]($sw.Bounds.Height - 52)
        [RtNative]::SetCursorPos($sw.Bounds.X + 20, $sw.Bounds.Y + 40) | Out-Null
        Start-Sleep -Milliseconds 160
        $restPath = Join-Path $OutputDirectory "hover-$theme-rest.png"
        Capture-Hwnd $hwnd $restPath | Out-Null
        $rest = Sample-Pixel $restPath $relX $relY
        $hoverPath = Join-Path $OutputDirectory "hover-$theme-on.png"
        $on = Hover-Sample $hwnd $relX $relY $hoverPath
        # Rapid reversals
        $seq = @()
        for ($k = 0; $k -lt 6; $k++) {
            if ($k % 2 -eq 0) {
                [RtNative]::SetCursorPos($sw.Bounds.X + $relX, $sw.Bounds.Y + $relY) | Out-Null
            } else {
                [RtNative]::SetCursorPos($sw.Bounds.X + 20, $sw.Bounds.Y + 40) | Out-Null
            }
            Start-Sleep -Milliseconds 50
            $p = Join-Path $OutputDirectory ("hover-$theme-rapid-{0:D2}.png" -f $k)
            Capture-Hwnd $hwnd $p | Out-Null
            $seq += (Sample-Pixel $p $relX $relY)
        }
        Start-Sleep -Milliseconds 160
        $heldPath = Join-Path $OutputDirectory "hover-$theme-held.png"
        [RtNative]::SetCursorPos($sw.Bounds.X + $relX, $sw.Bounds.Y + $relY) | Out-Null
        Start-Sleep -Milliseconds 400
        Capture-Hwnd $hwnd $heldPath | Out-Null
        $held = Sample-Pixel $heldPath $relX $relY
        $hover += [pscustomobject]@{
            Theme = $theme; Rest = $rest; Hover = $on; Held = $held
            Rapid = ($seq -join ','); Changed = ($rest -ne $on); HeldStable = ($on -eq $held -or $held -ne $rest)
        }
    } catch {
        $hover += [pscustomobject]@{ Theme = $theme; Error = $_.Exception.Message }
    }
}
# Restore Dark
try { Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Dark', '-Window', 'Settings', '-ProcessId', "$AppProcessId") | Out-Null } catch { }
$report.Hover = $hover

# --- White flash: cold starts + tray restore ---
$flash = @()
$exe = 'D:\Development\PreySense\dist\PreySense.exe'
for ($n = 1; $n -le 3; $n++) {
    Get-Process PreySense -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
    $env:PREYSENSE_WINDOW_DIAG = '1'
    $p = Start-Process $exe -PassThru -WorkingDirectory (Split-Path $exe)
    $deadline = (Get-Date).AddSeconds(8)
    $dashWin = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $dashWin = Get-Win ([uint32]$p.Id) 'Dashboard.Window'
            if ($dashWin) { break }
        } catch { }
        Start-Sleep -Milliseconds 40
    }
    $dir = Join-Path $OutputDirectory "cold-$n"
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $maxBright = 0
    if ($dashWin) {
        for ($f = 0; $f -lt 10; $f++) {
            $path = Join-Path $dir ("{0:D2}.png" -f $f)
            Capture-Hwnd ([IntPtr]$dashWin.Hwnd) $path | Out-Null
            if (Test-Path $path) {
                $b = Sample-Bright $path
                if ($b -gt $maxBright) { $maxBright = $b }
            }
            Start-Sleep -Milliseconds 16
        }
        # Tray restore: hide then show
        Invoke-Ui @('-CloseWindow', 'Dashboard', '-ProcessId', "$($p.Id)") | Out-Null
        Start-Sleep -Milliseconds 300
        Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$($p.Id)") | Out-Null
        Start-Sleep -Milliseconds 50
        $dash2 = Get-Win ([uint32]$p.Id) 'Dashboard.Window'
        $restoreDir = Join-Path $OutputDirectory "tray-$n"
        New-Item -ItemType Directory -Path $restoreDir -Force | Out-Null
        $restoreBright = 0
        if ($dash2) {
            for ($f = 0; $f -lt 8; $f++) {
                $path = Join-Path $restoreDir ("{0:D2}.png" -f $f)
                Capture-Hwnd ([IntPtr]$dash2.Hwnd) $path | Out-Null
                if (Test-Path $path) {
                    $b = Sample-Bright $path
                    if ($b -gt $restoreBright) { $restoreBright = $b }
                }
                Start-Sleep -Milliseconds 16
            }
        }
        $flash += [pscustomobject]@{
            Cold = $n; Pid = $p.Id; Size = (SizeOf $dashWin)
            ColdMaxBrightPct = $maxBright; TrayMaxBrightPct = $restoreBright
            Suspect = ($maxBright -ge 8 -or $restoreBright -ge 8)
        }
        $AppProcessId = [uint32]$p.Id
    } else {
        $flash += [pscustomobject]@{ Cold = $n; Pid = $p.Id; Error = 'NO_DASHBOARD' }
    }
}
$report.WhiteFlash = $flash

# --- Idle resources (settle 8s) ---
Start-Sleep -Seconds 8
$proc = Get-Process -Id $AppProcessId
$cpu1 = $proc.TotalProcessorTime.TotalMilliseconds
Start-Sleep -Seconds 3
$proc.Refresh()
$cpu2 = $proc.TotalProcessorTime.TotalMilliseconds
$idleCpuPct = [math]::Round((($cpu2 - $cpu1) / 3000.0) * 100.0 / [Environment]::ProcessorCount, 2)
$report.Idle = [ordered]@{
    Pid = $AppProcessId
    PrivateMemoryMB = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1)
    WorkingSetMB = [math]::Round($proc.WorkingSet64 / 1MB, 1)
    Threads = $proc.Threads.Count
    Handles = $proc.HandleCount
    CpuDeltaMsOver3s = [math]::Round($cpu2 - $cpu1, 1)
    ApproxIdleCpuPctPerCoreScaled = $idleCpuPct
    Note = 'GPU idle not sampled via counters here; use GPU-Z/Task Manager if needed.'
}

$report.Finished = (Get-Date).ToString('o')
$jsonPath = Join-Path $OutputDirectory 'report.json'
($report | ConvertTo-Json -Depth 8) | Set-Content $jsonPath -Encoding UTF8
Write-Output ($report | ConvertTo-Json -Depth 8)
Write-Output "REPORT=$jsonPath"
