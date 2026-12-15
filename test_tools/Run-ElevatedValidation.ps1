[CmdletBinding()]
param(
    [string]$ValidationExe = 'D:\Development\PreySense\publish\validation\PreySense.exe',
    [string]$OutputDirectory = "$PSScriptRoot\..\.artifacts\dev\captures\elevated-validation",
    [string]$NavReportPath = '',
    [string]$GameId = 'dev-game-profile'
)

$ErrorActionPreference = 'Stop'
$toolRoot = $PSScriptRoot
$uia = Join-Path $toolRoot 'UiAutomation.ps1'
$capture = Join-Path $toolRoot 'Capture-Window.ps1'
$navScript = Join-Path $toolRoot 'Test-PreySenseNavigation.ps1'

New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
if (!$NavReportPath) { $NavReportPath = Join-Path $OutputDirectory 'navigation-report.json' }
$navOut = Join-Path $OutputDirectory 'nav'
New-Item -ItemType Directory -Path $navOut -Force | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class EvNative {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public struct RECT { public int L, T, R, B; }
}
"@
. (Join-Path $toolRoot 'Init-Tools.ps1')

function Invoke-Ui([string[]]$Arguments) {
    $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $uia @Arguments 2>&1
    if ($LASTEXITCODE) { throw ($out | Out-String).Trim() }
    $out | Out-String
}

function Get-Diag([uint32]$AppPid) {
    Invoke-Ui @('-Diagnostic', '-ProcessId', "$AppPid") | ConvertFrom-Json
}

function Get-Win([uint32]$AppPid, [string]$Id) {
    (Get-Diag $AppPid).Windows | Where-Object { $_.Id -eq $Id -and $_.Visible } | Select-Object -First 1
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

function Sample-Pixel([string]$Path, [int]$X, [int]$Y) {
    $bmp = [Drawing.Bitmap]::FromFile($Path)
    try {
        $c = $bmp.GetPixel([math]::Min([math]::Max(0, $X), $bmp.Width - 1), [math]::Min([math]::Max(0, $Y), $bmp.Height - 1))
        '{0:X2}{1:X2}{2:X2}' -f $c.R, $c.G, $c.B
    } finally { $bmp.Dispose() }
}

function Try-Capture([string]$WindowName, [string]$Path, [uint32]$AppPid) {
    try {
        Start-Sleep -Milliseconds 250
        Invoke-Ui @('-Capture', $WindowName, '-OutputPath', $Path, '-AlwaysOnTop', '-ProcessId', "$AppPid") | Out-Null
        return (Test-Path $Path)
    } catch {
        Write-Warning "Capture failed for '$WindowName' ($Path): $($_.Exception.Message)"
        return $false
    }
}

function Capture-Hwnd([IntPtr]$Hwnd, [string]$Path) {
    try {
        & powershell -NoProfile -ExecutionPolicy Bypass -File $capture -Hwnd $Hwnd.ToInt64() -OutputPath $Path 2>$null | Out-Null
        return (Test-Path $Path)
    } catch {
        return $false
    }
}

if (-not (Test-Path -LiteralPath $ValidationExe -PathType Leaf)) {
    throw "Validation executable not found: $ValidationExe"
}

Get-Process PreySense -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500

$proc = Start-Process -FilePath $ValidationExe -PassThru -WorkingDirectory (Split-Path -Parent $ValidationExe)
$appPid = [uint32]$proc.Id

try {
    $deadline = (Get-Date).AddSeconds(12)
    $dash = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $dash = Get-Win $appPid 'Dashboard.Window'
            if ($dash) { break }
        } catch { }
        Start-Sleep -Milliseconds 100
    }
    if (-not $dash) { throw 'Dashboard did not appear for validation build.' }

    $diag0 = Get-Diag $appPid
    $report = [ordered]@{
        Started = (Get-Date).ToString('o')
        ValidationExe = $ValidationExe
        CallerIntegrity = $diag0.CallerIntegrity
        TargetIntegrity = ($diag0.Processes | Select-Object -First 1 -ExpandProperty Integrity)
        InputDesktopReadable = $diag0.InputDesktopReadable
        DpiScale = [math]::Round([Drawing.Graphics]::FromHwnd([IntPtr]::Zero).DpiX / 96.0, 2)
        WorkArea = ([System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea | Select-Object X, Y, Width, Height)
    }

    # 1. Complete Navigation Smoke Test
    $navExit = 0
    try {
        & powershell -NoProfile -ExecutionPolicy Bypass -File $navScript -OutputDirectory $navOut -ProcessId $appPid -DevelopmentProfile -GameId $GameId | Out-Null
        $navExit = $LASTEXITCODE
    } catch {
        $navExit = if ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
    }
    $navJsonPath = Join-Path $navOut 'navigation-report.json'
    if (Test-Path $navJsonPath) {
        Copy-Item -LiteralPath $navJsonPath -Destination $NavReportPath -Force
        $report.NavigationExitCode = $navExit
        $report.NavigationSummary = (Get-Content -LiteralPath $NavReportPath -Raw | ConvertFrom-Json).Scenarios | Select-Object Window, Result, Detail
    }

    # 2. Dynamic Sizing & GameConfiguration 600 DIP across 3 tabs + Configure->Close->Configure
    Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$appPid") | Out-Null
    Invoke-Ui @('-OpenWindow', 'Games', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 500
    $cfgId = "Games.Configure.$GameId"
    $gameCfg = [ordered]@{ ConfigureId = $cfgId; Cycles = @(); Tabs = @() }

    for ($i = 1; $i -le 2; $i++) {
        Invoke-Ui @('-Invoke', $cfgId, '-Window', 'Games', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 700
        $cfg = Get-Win $appPid 'GameConfiguration.Window'
        $cycle = [ordered]@{
            Cycle = $i
            Visible = [bool]$cfg
            Size = (SizeOf $cfg)
            Width = if ($cfg) { $cfg.Bounds.Width } else { 0 }
            Height = if ($cfg) { $cfg.Bounds.Height } else { 0 }
        }
        if ($cfg -and $i -eq 1) {
            foreach ($tab in @('GameConfiguration.TabGeneralRadio', 'GameConfiguration.TabLaunchingRadio', 'GameConfiguration.TabPerformanceRadio')) {
                Invoke-Ui @('-Invoke', $tab, '-Window', 'GameConfiguration', '-ProcessId', "$appPid") | Out-Null
                Start-Sleep -Milliseconds 350
                $tw = Get-Win $appPid 'GameConfiguration.Window'
                $tabPng = Join-Path $OutputDirectory "GameConfig-$($tab.Split('.')[1]).png"
                $capOk = Try-Capture 'GameConfiguration' $tabPng $appPid
                $gameCfg.Tabs += [pscustomobject]@{ Tab = $tab; Size = (SizeOf $tw); Width = $tw.Bounds.Width; Height = $tw.Bounds.Height; Capture = $(if ($capOk) { $tabPng } else { $null }) }
            }
        }
        if ($cfg) {
            Invoke-Ui @('-CloseWindow', 'GameConfiguration', '-ProcessId', "$appPid") | Out-Null
            Start-Sleep -Milliseconds 350
            $cycle.Closed = ($null -eq (Get-Win $appPid 'GameConfiguration.Window'))
        }
        $gameCfg.Cycles += $cycle
    }
    $report.GameConfiguration = $gameCfg
    Invoke-Ui @('-CloseWindow', 'Games', '-ProcessId', "$appPid") | Out-Null

    # 3. Tuning, Fans, Lighting, Overlay, Settings, Updater sizing
    $sizing = @()
    # Tuning
    Invoke-Ui @('-OpenWindow', 'Tuning', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 350
    $t0 = Get-Win $appPid 'Tuning.Window'
    Toggle-Expander $appPid 'Tuning' 'Tuning.ExpanderSettings'
    Start-Sleep -Milliseconds 400
    $t1 = Get-Win $appPid 'Tuning.Window'
    $null = Try-Capture 'Tuning' (Join-Path $OutputDirectory 'Tuning-Expanded.png') $appPid
    Toggle-Expander $appPid 'Tuning' 'Tuning.ExpanderSettings'
    Start-Sleep -Milliseconds 400
    $t2 = Get-Win $appPid 'Tuning.Window'
    $sizing += [pscustomobject]@{ Window = 'Tuning'; Initial = (SizeOf $t0); Expanded = (SizeOf $t1); Collapsed = (SizeOf $t2); Grew = ($t1.Bounds.Height -gt $t0.Bounds.Height); Shrunk = ($t2.Bounds.Height -le $t0.Bounds.Height + 4) }
    Invoke-Ui @('-CloseWindow', 'Tuning', '-ProcessId', "$appPid") | Out-Null

    # Fans
    Invoke-Ui @('-OpenWindow', 'Fans', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 350
    $f0 = Get-Win $appPid 'Fans.Window'
    try { Invoke-Ui @('-Invoke', 'Fans.CustomOption', '-Window', 'Fans', '-ProcessId', "$appPid") | Out-Null } catch { }
    Start-Sleep -Milliseconds 350
    $fC = Get-Win $appPid 'Fans.Window'
    Toggle-Expander $appPid 'Fans' 'Fans.ExpanderSettings'
    Start-Sleep -Milliseconds 400
    $fE = Get-Win $appPid 'Fans.Window'
    $null = Try-Capture 'Fans' (Join-Path $OutputDirectory 'Fans-Expanded.png') $appPid
    Toggle-Expander $appPid 'Fans' 'Fans.ExpanderSettings'
    Start-Sleep -Milliseconds 350
    try { Invoke-Ui @('-Invoke', 'Fans.AutoOption', '-Window', 'Fans', '-ProcessId', "$appPid") | Out-Null } catch { }
    Start-Sleep -Milliseconds 350
    $fA = Get-Win $appPid 'Fans.Window'
    $sizing += [pscustomobject]@{
        Window = 'Fans'; Initial = (SizeOf $f0); Custom = (SizeOf $fC); Expanded = (SizeOf $fE); Collapsed = (SizeOf $fA)
        GrewCustom = ($fC.Bounds.Height -gt $f0.Bounds.Height)
        GrewExpander = ($fE.Bounds.Height -gt $fC.Bounds.Height)
        Shrunk = ($fA.Bounds.Height -le $f0.Bounds.Height + 8)
    }
    Invoke-Ui @('-CloseWindow', 'Fans', '-ProcessId', "$appPid") | Out-Null

    # Lighting
    Invoke-Ui @('-OpenWindow', 'Lighting', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 400
    $l0 = Get-Win $appPid 'Lighting.Window'
    $lTree = Invoke-Ui @('-DumpTree', '-Window', 'Lighting', '-ProcessId', "$appPid")
    $lDevices = @([regex]::Matches($lTree, 'Lighting\.Device\.[^\s"]+') | ForEach-Object { $_.Value } | Select-Object -Unique)
    $lDeviceSizes = @()
    foreach ($dev in $lDevices) {
        Invoke-Ui @('-Invoke', $dev, '-Window', 'Lighting', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 300
        $lw = Get-Win $appPid 'Lighting.Window'
        $lDeviceSizes += [pscustomobject]@{ Device = $dev; Size = (SizeOf $lw) }
    }
    foreach ($tabId in @('Lighting.TabGallery', 'Lighting.TabAnimations', 'Lighting.TabLighting')) {
        if ($lTree -match [regex]::Escape($tabId)) {
            Invoke-Ui @('-Invoke', $tabId, '-Window', 'Lighting', '-ProcessId', "$appPid") | Out-Null
            Start-Sleep -Milliseconds 300
        }
    }
    $null = Try-Capture 'Lighting' (Join-Path $OutputDirectory 'Lighting.png') $appPid
    $sizing += [pscustomobject]@{ Window = 'Lighting'; Initial = (SizeOf $l0); Devices = $lDeviceSizes }
    Invoke-Ui @('-CloseWindow', 'Lighting', '-ProcessId', "$appPid") | Out-Null

    # Overlay + Tab
    Invoke-Ui @('-OpenWindow', 'Overlay', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 350
    $o0 = Get-Win $appPid 'Overlay.Window'
    $oTree = Invoke-Ui @('-DumpTree', '-Window', 'Overlay', '-ProcessId', "$appPid")
    $oTabId = [regex]::Match($oTree, 'Overlay\.Tab[^\s"]+').Value
    $o1 = $null
    if ($oTabId) {
        Invoke-Ui @('-Invoke', $oTabId, '-Window', 'Overlay', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 350
        $o1 = Get-Win $appPid 'Overlay.Window'
        $null = Try-Capture 'Overlay' (Join-Path $OutputDirectory 'Overlay-Tab2.png') $appPid
    }
    $sizing += [pscustomobject]@{ Window = 'Overlay'; Initial = (SizeOf $o0); TabId = $oTabId; AfterTab = (SizeOf $o1) }
    Invoke-Ui @('-CloseWindow', 'Overlay', '-ProcessId', "$appPid") | Out-Null

    # 4. Shared Controls: Hover / Rapid Reversal / Focus across Dark, Light, Glass
    $hover = @()
    foreach ($theme in @('Dark', 'Light', 'Glass')) {
        Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
        Invoke-Ui @('-Select', 'Settings.Theme', '-Option', $theme, '-Window', 'Settings', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 650
        $sw = Get-Win $appPid 'Settings.Window'
        $hwnd = [IntPtr]$sw.Hwnd
        $null = Try-Capture 'Settings' (Join-Path $OutputDirectory "Settings-$theme.png") $appPid

        # Use actual UIA control bounds for BtnCheckUpdates, sampling background pixel away from centered text/borders
        $btnInfo = Invoke-Ui @('-Inspect', 'BtnCheckUpdates', '-Window', 'Settings', '-ProcessId', "$appPid") | ConvertFrom-Json
        $screenX = [int]($btnInfo.Bounds.X + 10)
        $screenY = [int]($btnInfo.Bounds.Y + 8)
        $relX = $screenX - $sw.Bounds.X
        $relY = $screenY - $sw.Bounds.Y

        [EvNative]::SetCursorPos($sw.Bounds.X + 20, $sw.Bounds.Y + 40) | Out-Null
        Start-Sleep -Milliseconds 160
        $restPng = Join-Path $OutputDirectory "hover-$theme-rest.png"
        $restOk = Capture-Hwnd $hwnd $restPng
        $rest = if ($restOk) { Sample-Pixel $restPng $relX $relY } else { 'UNAVAILABLE' }

        [EvNative]::SetCursorPos($screenX, $screenY) | Out-Null
        Start-Sleep -Milliseconds 160
        $onPng = Join-Path $OutputDirectory "hover-$theme-on.png"
        $onOk = Capture-Hwnd $hwnd $onPng
        $on = if ($onOk) { Sample-Pixel $onPng $relX $relY } else { 'UNAVAILABLE' }

        for ($k = 0; $k -lt 6; $k++) {
            if ($k % 2 -eq 0) { [EvNative]::SetCursorPos($screenX, $screenY) | Out-Null }
            else { [EvNative]::SetCursorPos($sw.Bounds.X + 20, $sw.Bounds.Y + 40) | Out-Null }
            Start-Sleep -Milliseconds 45
        }
        [EvNative]::SetCursorPos($sw.Bounds.X + 20, $sw.Bounds.Y + 40) | Out-Null
        Start-Sleep -Milliseconds 200
        $afterPng = Join-Path $OutputDirectory "hover-$theme-after.png"
        $afterOk = Capture-Hwnd $hwnd $afterPng
        $after = if ($afterOk) { Sample-Pixel $afterPng $relX $relY } else { 'UNAVAILABLE' }

        $hover += [pscustomobject]@{
            Theme = $theme; SamplePoint = "$relX,$relY"; Rest = $rest; Hover = $on; AfterLeave = $after
            HoverChanged = ($restOk -and $onOk -and $rest -ne $on); ReturnedToRest = ($restOk -and $afterOk -and $after -eq $rest)
        }
    }
    Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Dark', '-Window', 'Settings', '-ProcessId', "$appPid") | Out-Null

    # Enumerate Settings.Theme options via UIA to verify 9 themes (System removed)
    $themeList = @()
    try {
        $sHwnd = [IntPtr](Get-Win $appPid 'Settings.Window').Hwnd
        $sRoot = [System.Windows.Automation.AutomationElement]::FromHandle($sHwnd)
        $combo = $sRoot.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'Settings.Theme'))
        if ($combo) {
            $exp = $combo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
            $exp.Expand()
            try {
                Start-Sleep -Milliseconds 150
                $items = $combo.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem))
                foreach ($it in $items) { $themeList += $it.Current.Name }
            } finally {
                $exp.Collapse()
            }
        }
    } catch { $report.ThemeOptionsError = $_.Exception.Message }
    $report.ThemeOptions = $themeList

    Invoke-Ui @('-CloseWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null

    # 5. Keyboard focus outline check on Dashboard
    Invoke-Ui @('-OpenWindow', 'Dashboard', '-ProcessId', "$appPid") | Out-Null
    $dw = Get-Win $appPid 'Dashboard.Window'
    if ($dw) {
        [EvNative]::SetForegroundWindow([IntPtr]$dw.Hwnd) | Out-Null
        Start-Sleep -Milliseconds 150
        [System.Windows.Forms.SendKeys]::SendWait('{TAB}{TAB}')
        Start-Sleep -Milliseconds 200
        $null = Try-Capture 'Dashboard' (Join-Path $OutputDirectory 'Dashboard-Focus.png') $appPid
    }

    $report.Sizing = $sizing
    $report.Hover = $hover
    $report.Finished = (Get-Date).ToString('o')
    $summaryPath = Join-Path $OutputDirectory 'elevated-validation-summary.json'
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $summaryPath -Encoding UTF8
    Write-Output ($report | ConvertTo-Json -Depth 8)
} finally {
    Get-Process -Id $appPid -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
