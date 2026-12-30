<#
.SYNOPSIS
    Reusable end-to-end UI Automation functional and optional visual audit for PreySense.
.DESCRIPTION
    Launches PreySense against a disposable copy of preysense.json using direct process creation
    (UseShellExecute = $false) so local unsigned builds never trigger ShellExecute warnings,
    never mutates user configuration, and skips destructive hardware writes (Battery Calibration,
    Boot Logo flash, Clear Logs, Quit). Walks every window and verifies UIA tree integrity,
    interactive controls, popups, tabs, and clean close/reopen lifecycle.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\tools\ui\Test-PreySenseFunctionalAudit.ps1
    powershell -ExecutionPolicy Bypass -File .\tools\ui\Test-PreySenseFunctionalAudit.ps1 -Theme Graphite -CaptureDir .artifacts\dev\audit-graphite
    powershell -ExecutionPolicy Bypass -File .\tools\ui\Test-PreySenseFunctionalAudit.ps1 -Simulate phn16s-71 -Exhaustive
#>
[CmdletBinding()]
param(
    [string]$ExecutablePath,
    [string]$ConfigPath,
    [string]$Theme,
    [string]$Simulate,
    [string]$SeedGameExe,
    [switch]$TestAdvancedOptimus,
    [switch]$TestIgpuOnly,
    [switch]$TestIntelEpo,
    [switch]$SkipBaselineSuite,
    [switch]$TraceActions,
    [switch]$Exhaustive,
    [string]$CaptureDir,
    [string]$JsonReportPath,
    [int]$StartupTimeoutSeconds = 12
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing

if (-not ('PreySense.Audit.Win32' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
namespace PreySense.Audit {
    public static class Win32 {
        [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
        [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    }
}
"@
}

$repoRoot = (Resolve-Path "$PSScriptRoot\..\..").Path
if (-not $ExecutablePath) {
    $candidates = @(
        (Join-Path $repoRoot '.artifacts\dev\test-build\PreySense.exe'),
        (Join-Path $repoRoot 'target\release\PreySense.exe'),
        (Join-Path $repoRoot 'target\debug\PreySense.exe')
    )
    $ExecutablePath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $ExecutablePath -or -not (Test-Path $ExecutablePath)) {
    throw "PreySense.exe not found. Pass -ExecutablePath explicitly."
}
$ExecutablePath = (Resolve-Path $ExecutablePath).Path

if (-not $ConfigPath) {
    $beside = Join-Path (Split-Path -Parent $ExecutablePath) 'preysense.json'
    if (Test-Path $beside) { $ConfigPath = $beside }
}
if (-not $JsonReportPath) {
    $JsonReportPath = Join-Path $repoRoot '.artifacts\dev\captures\functional-audit-report.json'
}
$reportDir = Split-Path -Parent $JsonReportPath
New-Item -ItemType Directory -Force -Path $reportDir | Out-Null
if ($CaptureDir) {
    New-Item -ItemType Directory -Force -Path $CaptureDir | Out-Null
}

# Prepare isolated disposable working directory.
$workDir = Join-Path $repoRoot ('.artifacts\dev\uia-work-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $workDir | Out-Null
$workExe = Join-Path $workDir 'PreySense.exe'
Copy-Item -Force $ExecutablePath $workExe
if ($ConfigPath -and (Test-Path $ConfigPath)) {
    $cfg = Get-Content -LiteralPath $ConfigPath -Raw | ConvertFrom-Json
    if ($Theme) {
        if ($null -eq $cfg.General) {
            $cfg | Add-Member -NotePropertyName General -NotePropertyValue ([PSCustomObject]@{}) -Force
        }
        $cfg.General | Add-Member -NotePropertyName Theme -NotePropertyValue $Theme -Force
    }
    if ($SeedGameExe -and (Test-Path -LiteralPath $SeedGameExe)) {
        if ($null -eq $cfg.Games) {
            $cfg | Add-Member -NotePropertyName Games -NotePropertyValue ([PSCustomObject]@{}) -Force
        }
        $gameName = [System.IO.Path]::GetFileNameWithoutExtension($SeedGameExe)
        $seed = [PSCustomObject]@{
            Id             = 'audit-target-game'
            ExecutablePath = (Resolve-Path -LiteralPath $SeedGameExe).Path
            DisplayName    = $gameName
            PowerMode      = 5
            Enabled        = $true
        }
        $existing = @($cfg.Games.Profiles) | Where-Object { $null -ne $_ -and $_.Id -ne 'audit-target-game' }
        $cfg.Games | Add-Member -NotePropertyName Profiles -NotePropertyValue (@($seed) + $existing) -Force
    } elseif ($Exhaustive -and $Simulate) {
        $devGameSrc = Join-Path $repoRoot 'tools\ui\fixtures\DevGame.exe'
        if (Test-Path $devGameSrc) {
            if ($null -eq $cfg.Games) {
                $cfg | Add-Member -NotePropertyName Games -NotePropertyValue ([PSCustomObject]@{}) -Force
            }
            $existing = @($cfg.Games.Profiles) | Where-Object { $null -ne $_ }
            if ($existing.Count -eq 0) {
                $seed = [PSCustomObject]@{
                    Id             = 'audit-dev-game'
                    ExecutablePath = $devGameSrc
                    DisplayName    = 'Audit Dev Game'
                    PowerMode      = 5
                    Enabled        = $true
                }
                $cfg.Games | Add-Member -NotePropertyName Profiles -NotePropertyValue @($seed) -Force
            }
        }
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $workDir 'preysense.json'), ($cfg | ConvertTo-Json -Depth 16), $utf8NoBom)
} elseif ($Exhaustive -and $Simulate) {
    $devGameSrc = Join-Path $repoRoot 'tools\ui\fixtures\DevGame.exe'
    $seedCfg = [PSCustomObject]@{
        SchemaVersion = 5
        General       = [PSCustomObject]@{
            Theme = $(if ($Theme) { $Theme } else { 'Graphite' })
        }
        Games         = [PSCustomObject]@{
            Profiles = $(if (Test-Path $devGameSrc) {
                @([PSCustomObject]@{
                    Id             = 'audit-dev-game'
                    ExecutablePath = $devGameSrc
                    DisplayName    = 'Audit Dev Game'
                    PowerMode      = 5
                    Enabled        = $true
                })
            } else { @() })
        }
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $workDir 'preysense.json'), ($seedCfg | ConvertTo-Json -Depth 16), $utf8NoBom)
}

$results = [System.Collections.Generic.List[PSCustomObject]]::new()
function Record([string]$Name, [string]$Status, [string]$Detail = '') {
    $results.Add([PSCustomObject]@{ Check = $Name; Status = $Status; Detail = $Detail })
    $tag = $Status.PadRight(4)
    if ($Detail) {
        Write-Host "$tag  $Name [$Detail]"
    } else {
        Write-Host "$tag  $Name"
    }
}

function Save-WindowShot($Win, [string]$FileName) {
    if (-not $CaptureDir -or $null -eq $Win) { return }
    $h = [IntPtr]$Win.Current.NativeWindowHandle
    [PreySense.Audit.Win32]::SetWindowPos($h, [IntPtr](-1), 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0040) | Out-Null
    [PreySense.Audit.Win32]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 350
    $r = New-Object PreySense.Audit.Win32+RECT
    [PreySense.Audit.Win32]::GetWindowRect($h, [ref]$r) | Out-Null
    $w = [Math]::Max(1, $r.Right - $r.Left)
    $ht = [Math]::Max(1, $r.Bottom - $r.Top)
    $bmp = New-Object System.Drawing.Bitmap($w, $ht)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size)
    $g.Dispose()
    $bmp.Save((Join-Path $CaptureDir $FileName), [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    [PreySense.Audit.Win32]::SetWindowPos($h, [IntPtr](-2), 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0010) | Out-Null
}

function Find-El($Parent, [string]$Aid) {
    $c = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $Aid
    )
    return $Parent.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
}

function Invoke-El($Parent, [string]$Aid) {
    $el = Find-El $Parent $Aid
    if ($null -eq $el) { return $false }
    $p = $null
    if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    if ($el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $p.Toggle(); return $true }
    if ($el.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select(); return $true }
    if ($el.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$p)) { $p.Expand(); return $true }
    return $false
}

function Invoke-ByName($Parent, [string]$Name) {
    $c = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name
    )
    $el = $Parent.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
    if ($null -eq $el) { return $false }
    $p = $null
    if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    if ($el.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select(); return $true }
    return $false
}

# Walks descendants via a bounded BFS with runtime-ID cycle detection so broken trees fail fast instead of hanging.
function Inspect-TreeBounded($Win, [int]$MaxNodes = 300) {
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    $ids = [System.Collections.Generic.List[string]]::new()
    $idCounts = @{}
    $unnamed = [System.Collections.Generic.List[string]]::new()
    $zeroBounds = [System.Collections.Generic.List[string]]::new()
    $elements = [System.Collections.Generic.List[System.Windows.Automation.AutomationElement]]::new()
    $queue = [System.Collections.Generic.Queue[System.Windows.Automation.AutomationElement]]::new()
    $queue.Enqueue($Win)
    $dupes = 0
    while ($queue.Count -gt 0 -and $seen.Count -lt $MaxNodes) {
        $cur = $queue.Dequeue()
        $rid = ($cur.GetRuntimeId() -join '.')
        if (-not $seen.Add($rid)) { $dupes++; continue }
        $elements.Add($cur)
        $aid = $cur.Current.AutomationId
        if ($aid) {
            $ids.Add($aid)
            if ($idCounts.ContainsKey($aid)) { $idCounts[$aid]++ } else { $idCounts[$aid] = 1 }
        }
        $ctype = $cur.Current.ControlType.ProgrammaticName
        $isInteractive = $ctype -in @('ControlType.Button','ControlType.CheckBox','ControlType.ComboBox','ControlType.Slider','ControlType.TabItem','ControlType.Edit')
        if ($isInteractive -and $cur.Current.IsEnabled -and -not $cur.Current.IsOffscreen) {
            if ([string]::IsNullOrWhiteSpace($cur.Current.Name)) {
                $unnamed.Add($(if ($aid) { $aid } else { $ctype }))
            }
            $br = $cur.Current.BoundingRectangle
            if ($br.Width -le 0 -or $br.Height -le 0) {
                $zeroBounds.Add($(if ($aid) { $aid } else { $cur.Current.Name }))
            }
        }
        $child = $walker.GetFirstChild($cur)
        $hops = 0
        while ($null -ne $child -and $hops -lt 160) {
            $crid = ($child.GetRuntimeId() -join '.')
            if ($seen.Contains($crid)) { $dupes++; break }
            $queue.Enqueue($child)
            $child = $walker.GetNextSibling($child)
            $hops++
        }
    }
    $dupIds = @($idCounts.GetEnumerator() | Where-Object { $_.Value -gt 1 } | ForEach-Object { "$($_.Key)(x$($_.Value))" })
    return [PSCustomObject]@{
        NodeCount  = $seen.Count
        Ids        = @($ids | Select-Object -Unique)
        DupIds     = $dupIds
        Unnamed    = @($unnamed)
        ZeroBounds = @($zeroBounds)
        Elements   = $elements
        Dupes      = $dupes
        Truncated  = ($queue.Count -gt 0)
    }
}

function Audit-TreeContracts([string]$Label, $Tree) {
    $ok = ($Tree.Dupes -eq 0 -and -not $Tree.Truncated -and $Tree.DupIds.Count -eq 0)
    $detail = "nodes=$($Tree.NodeCount) dupes=$($Tree.Dupes)"
    if ($Tree.DupIds.Count -gt 0) { $detail += " dupIds=$($Tree.DupIds -join ',')" }
    if ($Tree.Truncated) { $detail += " TRUNCATED" }
    Record "$Label.TreeIntegrity" ($(if ($ok) { 'PASS' } else { 'FAIL' })) $detail
    if ($Exhaustive) {
        if ($Tree.Unnamed.Count -gt 0) {
            Record "$Label.AccessibleNames" 'FAIL' "unnamed=$($Tree.Unnamed -join ',')"
        } else {
            Record "$Label.AccessibleNames" 'PASS'
        }
        if ($Tree.ZeroBounds.Count -gt 0) {
            Record "$Label.VisibleBounds" 'FAIL' "zero=$($Tree.ZeroBounds -join ',')"
        } else {
            Record "$Label.VisibleBounds" 'PASS'
        }
    }
}

function Test-Toggle([string]$Label, $Win, [string]$Aid, [switch]$Restore = $true) {
    $el = Find-El $Win $Aid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$Aid"; return }
    if (-not $el.Current.IsEnabled) { Record $Label 'SKIP' "disabled:$Aid"; return }
    $tp = $null
    if (-not $el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp)) {
        Record $Label 'FAIL' "missing TogglePattern:$Aid"
        return
    }
    $before = $tp.Current.ToggleState
    $tp.Toggle()
    Start-Sleep -Milliseconds 140
    $el2 = Find-El $Win $Aid
    $tp2 = $null
    if ($null -eq $el2 -or -not $el2.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp2)) {
        Record $Label 'FAIL' "disappeared after toggle:$Aid"
        return
    }
    $after = $tp2.Current.ToggleState
    if ($Restore -and $after -ne $before) {
        $tp2.Toggle()
        Start-Sleep -Milliseconds 120
    }
    if ($after -ne $before) {
        Record $Label 'PASS' "$before->$after"
    } else {
        Record $Label 'FAIL' "unchanged:$before"
    }
}

function Test-Slider([string]$Label, $Win, [string]$Aid, [double]$TargetOverride = [double]::NaN) {
    $el = Find-El $Win $Aid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$Aid"; return }
    if (-not $el.Current.IsEnabled) { Record $Label 'SKIP' "disabled:$Aid"; return }
    $rp = $null
    if (-not $el.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$rp)) {
        Record $Label 'FAIL' "missing RangeValuePattern:$Aid"
        return
    }
    $orig = $rp.Current.Value
    $min = $rp.Current.Minimum
    $max = $rp.Current.Maximum
    if ($max -le $min) { Record $Label 'SKIP' "fixed-range:$min..$max"; return }
    $step = [Math]::Max(1.0, $rp.Current.SmallChange)
    $target = if (-not [double]::IsNaN($TargetOverride)) {
        $TargetOverride
    } elseif (($orig + $step) -le $max) {
        $orig + $step
    } else {
        [Math]::Max($min, $orig - $step)
    }
    try {
        $rp.SetValue($target)
        Start-Sleep -Milliseconds 120
        $el2 = Find-El $Win $Aid
        $rp2 = $null
        if ($null -eq $el2 -or -not $el2.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$rp2)) {
            Record $Label 'FAIL' "disappeared after SetValue:$Aid"
            return
        }
        $actual = $rp2.Current.Value
        $rp2.SetValue($orig)
        Start-Sleep -Milliseconds 80
        if ([Math]::Abs($actual - $orig) -gt 0.001) {
            Record $Label 'PASS' "$orig->$actual (range=$min..$max)"
        } else {
            Record $Label 'FAIL' "unchanged:$orig target=$target"
        }
    } catch {
        Record $Label 'FAIL' $_.Exception.Message
    }
}

function Test-DefaultValue([string]$Label, $Win, [string]$Aid, [string]$Expected = '', [switch]$NonEmpty) {
    $el = Find-El $Win $Aid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$Aid"; return }
    $val = $null
    $vp = $null
    $rp = $null
    $tp = $null
    if ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
        $val = [string]$vp.Current.Value
    } elseif ($el.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$rp)) {
        $val = [string]$rp.Current.Value
    } elseif ($el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp)) {
        $val = [string]$tp.Current.ToggleState
    } else {
        $val = [string]$el.Current.Name
    }
    if ($Expected -ne '') {
        if ($val -eq $Expected) {
            Record $Label 'PASS' "value=$val"
        } else {
            Record $Label 'FAIL' "got='$val' expected='$Expected'"
        }
    } elseif ($NonEmpty) {
        if (-not [string]::IsNullOrWhiteSpace($val) -and $val -ne '—') {
            Record $Label 'PASS' "value=$val"
        } else {
            Record $Label 'FAIL' "empty/placeholder:'$val'"
        }
    } else {
        Record $Label 'PASS' "value=$val"
    }
}

function Test-ComboPopup([string]$Label, $Win, [string]$Aid, [string]$ItemPrefix = '') {
    $el = Find-El $Win $Aid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$Aid"; return }
    if (-not $el.Current.IsEnabled) { Record $Label 'SKIP' "disabled:$Aid"; return }
    if (-not (Invoke-El $Win $Aid)) {
        Record $Label 'FAIL' "invoke failed:$Aid"
        return
    }
    Start-Sleep -Milliseconds 220
    $tree = Inspect-TreeBounded $Win
    $items = if ($ItemPrefix) {
        @($tree.Ids | Where-Object { $_ -like "$ItemPrefix*" })
    } else {
        @($tree.Ids | Where-Object { $_ -like "$Aid.Item.*" -or $_ -like '*.Item.*' })
    }
    $closed = Invoke-El $Win $Aid
    Start-Sleep -Milliseconds 160
    $afterTree = Inspect-TreeBounded $Win
    $remaining = if ($ItemPrefix) {
        @($afterTree.Ids | Where-Object { $_ -like "$ItemPrefix*" }).Count
    } else {
        @($afterTree.Ids | Where-Object { $_ -like "$Aid.Item.*" -or $_ -like '*.Item.*' }).Count
    }
    if ($items.Count -gt 0 -and $closed -and $remaining -eq 0) {
        Record $Label 'PASS' "items=$($items.Count) closed=$closed"
    } elseif ($tree.Dupes -eq 0) {
        Record $Label 'FAIL' "popup items=$($items.Count) closed=$closed remaining=$remaining"
    } else {
        Record $Label 'FAIL' "dupes=$($tree.Dupes) items=$($items.Count)"
    }
}

function Test-EditBox([string]$Label, $Win, [string]$Aid, [string]$Sample = 'AuditTest') {
    $el = Find-El $Win $Aid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$Aid"; return }
    if (-not $el.Current.IsEnabled) { Record $Label 'SKIP' "disabled:$Aid"; return }
    $vp = $null
    if (-not $el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
        Record $Label 'FAIL' "missing ValuePattern:$Aid"
        return
    }
    $orig = $vp.Current.Value
    $vp.SetValue($Sample)
    Start-Sleep -Milliseconds 100
    $after = $vp.Current.Value
    $vp.SetValue($orig)
    Start-Sleep -Milliseconds 80
    if ($after -eq $Sample) {
        Record $Label 'PASS' "set/restored"
    } else {
        Record $Label 'FAIL' "got='$after' expected='$Sample'"
    }
}

function Test-ModalCancel([string]$Label, $Win, [string]$TriggerAid) {
    $el = Find-El $Win $TriggerAid
    if ($null -eq $el) { Record $Label 'SKIP' "absent:$TriggerAid"; return }
    if (-not $el.Current.IsEnabled) { Record $Label 'SKIP' "disabled:$TriggerAid"; return }
    if (-not (Invoke-El $Win $TriggerAid)) {
        Record $Label 'FAIL' "invoke failed:$TriggerAid"
        return
    }
    $modal = Wait-Win 'Confirmation.Window' 2500
    if (-not $modal) { $modal = Wait-Win 'CustomModalDialog' 600 }
    if (-not $modal) {
        Record $Label 'FAIL' "modal did not open"
        return
    }
    $mt = Inspect-TreeBounded $modal
    Audit-TreeContracts "$Label.Modal" $mt
    $cancelled = (Invoke-El $modal 'Confirmation.CancelButton') -or (Invoke-El $modal 'Confirmation.BtnCancel') -or (Invoke-El $modal 'Modal.BtnCancel') -or (Invoke-El $modal 'BtnCancel') -or (Invoke-ByName $modal 'Cancel') -or (Close-Win $modal)
    Start-Sleep -Milliseconds 180
    $stillOpen = ($null -ne (Find-Win 'Confirmation.Window')) -or ($null -ne (Find-Win 'CustomModalDialog'))
    Record $Label ($(if ($cancelled -and -not $stillOpen) { 'PASS' } else { 'FAIL' })) "cancelled=$cancelled stillOpen=$stillOpen"
}

$proc = $null
try {
    # Ensure no conflicting single-instance dev process holds the mutex.
    Get-Process PreySense -ErrorAction SilentlyContinue | ForEach-Object {
        $_.CloseMainWindow() | Out-Null
        if (-not $_.WaitForExit(1500)) { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
    }
    Start-Sleep -Milliseconds 350

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $workExe
    $psi.WorkingDirectory = $workDir
    $psi.UseShellExecute = $false
    $argList = @()
    if ($Simulate) { $argList += "--simulate=$Simulate" }
    if ($TraceActions) { $argList += "--trace-actions" }
    if ($argList.Count -gt 0) { $psi.Arguments = ($argList -join ' ') }
    $proc = [System.Diagnostics.Process]::Start($psi)

    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $procCond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$proc.Id
    )
    function Find-Win([string]$Aid) {
        foreach ($w in $root.FindAll([System.Windows.Automation.TreeScope]::Children, $procCond)) {
            if ($w.Current.AutomationId -eq $Aid) { return $w }
        }
        return $null
    }
    function Wait-Win([string]$Aid, [int]$TimeoutMs = 4000) {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
            $w = Find-Win $Aid
            if ($null -ne $w) { return $w }
            Start-Sleep -Milliseconds 150
        }
        return $null
    }
    function Close-Win($Win) {
        $aid = $Win.Current.AutomationId
        if (-not (Invoke-El $Win "$aid.BtnClose")) { [void](Invoke-El $Win 'BtnClose') }
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        while ($sw.ElapsedMilliseconds -lt 5000) {
            if ($null -eq (Find-Win $aid)) { return $true }
            Start-Sleep -Milliseconds 120
        }
        return $false
    }

    # 1. Dashboard
    $dash = Wait-Win 'Dashboard.Window' ($StartupTimeoutSeconds * 1000)
    Record 'Dashboard.Open' ($(if ($dash) { 'PASS' } else { 'FAIL' }))
    if ($null -eq $dash) { return }
    $dashTree = Inspect-TreeBounded $dash
    Audit-TreeContracts 'Dashboard' $dashTree
    foreach ($id in @('BtnModeEco','BtnModeQuiet','BtnModeBalanced','BtnModePerformance','BtnModeTurbo','Dashboard.RefreshRate','Dashboard.BatteryDetails','BtnNavMode','BtnNavLighting','BtnNavGames','BtnNavMetrics','BtnSettings')) {
        Record "Dashboard.Control:$id" ($(if ($dashTree.Ids -contains $id) { 'PASS' } else { 'FAIL' }))
    }
    if ($Exhaustive) {
        # Record current active mode first, switch to Eco (or Quiet if already Eco), wait past 2 s settle cooldown, and restore.
        $origMode = @('BtnModeEco','BtnModeQuiet','BtnModeBalanced','BtnModePerformance','BtnModeTurbo') | Where-Object {
            $e = Find-El $dash $_
            $sp = $null
            $e -and $e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sp) -and $sp.Current.IsSelected
        } | Select-Object -First 1
        if (-not $origMode) { $origMode = 'BtnModeBalanced' }
        $altMode = if ($origMode -eq 'BtnModeEco') { 'BtnModeQuiet' } else { 'BtnModeEco' }
        $okAlt = Invoke-El $dash $altMode
        Start-Sleep -Milliseconds 350
        $altEl = Find-El $dash $altMode
        $spAlt = $null
        $altSel = $false
        if ($altEl -and $altEl.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spAlt)) {
            $altSel = $spAlt.Current.IsSelected
        }
        Record "Dashboard.Mode:$altMode" ($(if ($okAlt -and $altSel) { 'PASS' } else { 'FAIL' })) "from=$origMode selected=$altSel"
        Start-Sleep -Milliseconds 2200
        $okRestore = Invoke-El $dash $origMode
        Start-Sleep -Milliseconds 350
        $resEl = Find-El $dash $origMode
        $spRes = $null
        $resSel = $false
        if ($resEl -and $resEl.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spRes)) {
            $resSel = $spRes.Current.IsSelected
        }
        Record "Dashboard.ModeRestore:$origMode" ($(if ($okRestore -and $resSel) { 'PASS' } else { 'FAIL' })) "selected=$resSel"
        Test-Toggle 'Dashboard.AutoRefresh' $dash 'Dashboard.AutoRefresh'
        if ($dashTree.Ids -contains 'Dashboard.DisplaySelector') {
            Test-ComboPopup 'Dashboard.DisplaySelectorPopup' $dash 'Dashboard.DisplaySelector' 'Dashboard.DisplaySelector.Item.'
        }
        if ($TestAdvancedOptimus) {
            $origGpu = @('BtnGpuAuto','BtnGpuOptimus','BtnGpuDgpu') | Where-Object {
                $e = Find-El $dash $_
                $sp = $null
                $e -and $e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sp) -and $sp.Current.IsSelected
            } | Select-Object -First 1
            if (-not $origGpu) { $origGpu = 'BtnGpuAuto' }
            $ddsSequence = @('BtnGpuOptimus','BtnGpuDgpu',$origGpu) | Select-Object -Unique
            foreach ($tile in $ddsSequence) {
                $elG = Find-El $dash $tile
                if ($null -eq $elG -or -not $elG.Current.IsEnabled) {
                    Record "Dashboard.AdvancedOptimus:$tile" 'SKIP' 'disabled or absent'
                    continue
                }
                $okG = Invoke-El $dash $tile
                $swG = [System.Diagnostics.Stopwatch]::StartNew()
                $selG = $false
                while ($swG.ElapsedMilliseconds -lt 15000) {
                    Start-Sleep -Milliseconds 500
                    $elG2 = Find-El $dash $tile
                    $spG = $null
                    if ($elG2 -and $elG2.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spG) -and $spG.Current.IsSelected) {
                        $selG = $true
                        break
                    }
                }
                Record "Dashboard.AdvancedOptimus:$tile" ($(if ($okG -and $selG) { 'PASS' } else { 'FAIL' })) "selected=$selG elapsedMs=$($swG.ElapsedMilliseconds)"
                Save-WindowShot $dash ("01b-gpu-$tile.png")
            }
        }
        Record 'Dashboard.GpuMuxRebootModes' 'SKIP' 'requires reboot (BIOS MUX switch)'
    }
    $rrEl = Find-El $dash 'Dashboard.RefreshRate'
    if ($Simulate -and $rrEl -and -not $rrEl.Current.IsEnabled) {
        Record 'Dashboard.RefreshPopup' 'SKIP' 'no simulated CCD display targets'
    } else {
        $openOk = Invoke-El $dash 'Dashboard.RefreshRate'
        Start-Sleep -Milliseconds 300
        Save-WindowShot $dash '01-dashboard-popup.png'
        $rrTree = Inspect-TreeBounded $dash
        $rrItems = @($rrTree.Ids | Where-Object { $_ -like 'Dashboard.RefreshRate.Item.*' }).Count
        Record 'Dashboard.RefreshPopup' ($(if ($openOk -and $rrItems -gt 0) { 'PASS' } else { 'FAIL' })) "items=$rrItems"
        [void](Invoke-El $dash 'Dashboard.RefreshRate')
        Start-Sleep -Milliseconds 200
    }

    # Optional targeted live checks for iGPU Only and Intel EPO Override.
    if ($TestIgpuOnly) {
        # Wait for the initial asynchronous GPU capability probe to leave the pending state.
        $swCap = [System.Diagnostics.Stopwatch]::StartNew()
        $igpuEl = $null
        while ($swCap.ElapsedMilliseconds -lt 12000) {
            $igpuEl = Find-El $dash 'BtnGpuIgpuOnly'
            if ($igpuEl -and $igpuEl.Current.IsEnabled) { break }
            Start-Sleep -Milliseconds 300
        }
        $origTile = @('BtnGpuAuto','BtnGpuOptimus','BtnGpuDgpu','BtnGpuIgpuOnly') | Where-Object {
            $e = Find-El $dash $_
            $sp = $null
            $e -and $e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sp) -and $sp.Current.IsSelected
        } | Select-Object -First 1
        if (-not $origTile -or $origTile -eq 'BtnGpuIgpuOnly') { $origTile = 'BtnGpuAuto' }
        if ($null -eq $igpuEl -or -not $igpuEl.Current.IsEnabled) {
            Record 'IgpuOnly.Available' 'FAIL' "origTile=$origTile enabled=$($igpuEl -and $igpuEl.Current.IsEnabled) waitedMs=$($swCap.ElapsedMilliseconds)"
        } else {
            Record 'IgpuOnly.Available' 'PASS' "origTile=$origTile waitedMs=$($swCap.ElapsedMilliseconds)"
            # Check if already in iGPU Only; if not, click it and accept either modal (apps active) or direct switch (no apps active).
            $alreadyIgpu = $false
            $spCheck = $null
            if ($igpuEl.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spCheck) -and $spCheck.Current.IsSelected) {
                $alreadyIgpu = $true
            }
            $confirmed = $true
            $modalShown = $false
            $swI = [System.Diagnostics.Stopwatch]::StartNew()
            $igpuActive = $alreadyIgpu
            if (-not $alreadyIgpu) {
                [void](Invoke-El $dash 'BtnGpuIgpuOnly')
                while ($swI.ElapsedMilliseconds -lt 25000) {
                    $m = Find-Win 'Confirmation.Window'
                    if ($m) {
                        $modalShown = $true
                        Audit-TreeContracts 'IgpuOnly.ConfirmModal' (Inspect-TreeBounded $m)
                        Save-WindowShot $m '01c-igpu-confirm.png'
                        $cancelled = (Invoke-El $m 'Confirmation.CancelButton') -or (Invoke-ByName $m 'Cancel')
                        Start-Sleep -Milliseconds 300
                        $stillOpen = $null -ne (Find-Win 'Confirmation.Window')
                        Record 'IgpuOnly.CancelKeepsOriginal' ($(if ($cancelled -and -not $stillOpen) { 'PASS' } else { 'FAIL' })) "cancelled=$cancelled stillOpen=$stillOpen"
                        [void](Invoke-El $dash 'BtnGpuIgpuOnly')
                        $m2 = Wait-Win 'Confirmation.Window' 8000
                        if ($m2) {
                            $confirmed = (Invoke-El $m2 'Confirmation.ConfirmButton') -or (Invoke-ByName $m2 'Switch')
                        } else {
                            $confirmed = $false
                        }
                        break
                    }
                    $eI = Find-El $dash 'BtnGpuIgpuOnly'
                    $spI = $null
                    if ($eI -and $eI.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spI) -and $spI.Current.IsSelected) {
                        $igpuActive = $true
                        break
                    }
                    Start-Sleep -Milliseconds 300
                }
                if ($modalShown -and $confirmed -and -not $igpuActive) {
                    while ($swI.ElapsedMilliseconds -lt 30000) {
                        Start-Sleep -Milliseconds 500
                        $eI = Find-El $dash 'BtnGpuIgpuOnly'
                        $spI = $null
                        if ($eI -and $eI.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spI) -and $spI.Current.IsSelected) {
                            $igpuActive = $true
                            break
                        }
                    }
                }
            }
            Save-WindowShot $dash '01d-igpu-active.png'
            $dgpuOnlyEl = Find-El $dash 'BtnGpuDgpuOnly'
            $dgpuBlocked = ($null -ne $dgpuOnlyEl) -and (-not $dgpuOnlyEl.Current.IsEnabled)
            if (-not $modalShown -and -not $alreadyIgpu) {
                Record 'IgpuOnly.DirectSwitchNoApps' 'PASS' 'no active NVIDIA apps; switched directly'
            }
            Record 'IgpuOnly.Enter' ($(if ($confirmed -and $igpuActive) { 'PASS' } else { 'FAIL' })) "already=$alreadyIgpu modal=$modalShown confirmed=$confirmed active=$igpuActive elapsedMs=$($swI.ElapsedMilliseconds)"
            Record 'IgpuOnly.BlocksDgpuOnly' ($(if ($dgpuBlocked) { 'PASS' } else { 'FAIL' })) "dgpuOnlyDisabled=$dgpuBlocked"
            # Restore back to original tile (Auto / Optimus).
            [void](Invoke-El $dash $origTile)
            $swR = [System.Diagnostics.Stopwatch]::StartNew()
            $restored = $false
            while ($swR.ElapsedMilliseconds -lt 30000) {
                Start-Sleep -Milliseconds 500
                $eR = Find-El $dash $origTile
                $spR = $null
                if ($eR -and $eR.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spR) -and $spR.Current.IsSelected) {
                    $restored = $true
                    break
                }
            }
            Save-WindowShot $dash '01e-igpu-restored.png'
            Record "IgpuOnly.Restore:$origTile" ($(if ($restored) { 'PASS' } else { 'FAIL' })) "elapsedMs=$($swR.ElapsedMilliseconds)"
        }
    }

    if ($TestIntelEpo) {
        [void](Invoke-El $dash 'BtnNavMode')
        $tunE = Wait-Win 'Tuning.Window' 5000
        if ($tunE) {
            Start-Sleep -Milliseconds 800
            $freqBefore = Find-El $tunE 'EnableCpuFrequency'
            Record 'IntelEpo.FreqBlockedBefore' ($(if ($freqBefore -and -not $freqBefore.Current.IsEnabled) { 'PASS' } else { 'FAIL' })) "enabled=$($freqBefore -and $freqBefore.Current.IsEnabled)"
            [void](Invoke-El $tunE 'Tuning.BtnSettings')
            $tsE = Wait-Win 'TuningSettings.Window' 5000
            if ($tsE) {
                Start-Sleep -Milliseconds 1200
                $epoEl = Find-El $tsE 'TuningSettings.IntelEpoToggle'
                $epoTp = $null
                if ($epoEl -and $epoEl.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$epoTp)) {
                    $origEpo = $epoTp.Current.ToggleState
                    Record 'IntelEpo.InitialState' ($(if ($origEpo -eq 'Off') { 'PASS' } else { 'FAIL' })) "state=$origEpo"
                    Save-WindowShot $tsE '04b-epo-before.png'
                    # Toggle ON (apply granular EPO override + restart Intel DTT service).
                    $epoTp.Toggle()
                    $swOn = [System.Diagnostics.Stopwatch]::StartNew()
                    $isOn = $false
                    while ($swOn.ElapsedMilliseconds -lt 20000) {
                        Start-Sleep -Milliseconds 400
                        $e2 = Find-El $tsE 'TuningSettings.IntelEpoToggle'
                        $tp2 = $null
                        if ($e2 -and $e2.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp2) -and $tp2.Current.ToggleState -eq 'On') {
                            $isOn = $true
                            break
                        }
                    }
                    # Wait for background apply + re-probe to finish.
                    Start-Sleep -Milliseconds 4000
                    $eOnCheck = Find-El $tsE 'TuningSettings.IntelEpoToggle'
                    $tpOnCheck = $null
                    $stayedOn = $eOnCheck -and $eOnCheck.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tpOnCheck) -and $tpOnCheck.Current.ToggleState -eq 'On'
                    Save-WindowShot $tsE '04c-epo-on.png'
                    Record 'IntelEpo.ApplyOn' ($(if ($isOn -and $stayedOn) { 'PASS' } else { 'FAIL' })) "isOn=$isOn stayedOn=$stayedOn elapsedMs=$($swOn.ElapsedMilliseconds)"
                    [void](Close-Win $tsE)
                    Start-Sleep -Milliseconds 700
                    $freqAfterOn = Find-El $tunE 'EnableCpuFrequency'
                    $unlocked = $freqAfterOn -and $freqAfterOn.Current.IsEnabled
                    Record 'IntelEpo.FreqUnlockedWhileOn' ($(if ($unlocked) { 'PASS' } else { 'FAIL' })) "enabled=$unlocked"
                    if ($unlocked) {
                        Test-Toggle 'IntelEpo.FreqToggleWhileOn' $tunE 'EnableCpuFrequency'
                    }
                    # Reopen Tuning Settings and restore EPO override OFF.
                    [void](Invoke-El $tunE 'Tuning.BtnSettings')
                    $tsE2 = Wait-Win 'TuningSettings.Window' 5000
                    if ($tsE2) {
                        Start-Sleep -Milliseconds 800
                        $eOff = Find-El $tsE2 'TuningSettings.IntelEpoToggle'
                        $tpOff = $null
                        if ($eOff -and $eOff.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tpOff)) {
                            $tpOff.Toggle()
                            $swOff = [System.Diagnostics.Stopwatch]::StartNew()
                            $isOff = $false
                            while ($swOff.ElapsedMilliseconds -lt 20000) {
                                Start-Sleep -Milliseconds 400
                                $e3 = Find-El $tsE2 'TuningSettings.IntelEpoToggle'
                                $tp3 = $null
                                if ($e3 -and $e3.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp3) -and $tp3.Current.ToggleState -eq 'Off') {
                                    $isOff = $true
                                    break
                                }
                            }
                            Start-Sleep -Milliseconds 4000
                            $eOffCheck = Find-El $tsE2 'TuningSettings.IntelEpoToggle'
                            $tpOffCheck = $null
                            $stayedOff = $eOffCheck -and $eOffCheck.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tpOffCheck) -and $tpOffCheck.Current.ToggleState -eq 'Off'
                            Record 'IntelEpo.RestoreOff' ($(if ($isOff -and $stayedOff) { 'PASS' } else { 'FAIL' })) "isOff=$isOff stayedOff=$stayedOff elapsedMs=$($swOff.ElapsedMilliseconds)"
                        } else {
                            Record 'IntelEpo.RestoreOff' 'FAIL' 'toggle absent after reopen'
                        }
                        [void](Close-Win $tsE2)
                    } else {
                        Record 'IntelEpo.RestoreOff' 'FAIL' 'TuningSettings did not reopen'
                    }
                    Start-Sleep -Milliseconds 700
                    $freqAfterOff = Find-El $tunE 'EnableCpuFrequency'
                    Record 'IntelEpo.FreqReblockedAfterOff' ($(if ($freqAfterOff -and -not $freqAfterOff.Current.IsEnabled) { 'PASS' } else { 'FAIL' })) "enabled=$($freqAfterOff -and $freqAfterOff.Current.IsEnabled)"
                } else {
                    Record 'IntelEpo.TogglePresent' 'FAIL' 'TuningSettings.IntelEpoToggle absent'
                    [void](Close-Win $tsE)
                }
            } else {
                Record 'IntelEpo.SettingsOpen' 'FAIL' 'TuningSettings.Window did not open'
            }
            [void](Close-Win $tunE)
        } else {
            Record 'IntelEpo.TuningOpen' 'FAIL' 'Tuning.Window did not open'
        }
    }

    if ($SkipBaselineSuite) {
        $workLog = Join-Path $workDir 'preysense.log'
        if (Test-Path $workLog) {
            if ($TraceActions) {
                Copy-Item -Force $workLog (Join-Path $reportDir 'igpu-epo-trace.log')
            }
            $errs = @(Get-Content -LiteralPath $workLog | Where-Object { $_ -match '\[ERR\]|panic|fatal' })
            Record 'Log.NoErrors' ($(if ($errs.Count -eq 0) { 'PASS' } else { 'FAIL' })) "errors=$($errs.Count)"
        } else {
            Record 'Log.NoErrors' 'PASS' 'no log written'
        }
        return
    }

    # 2. Battery Details
    [void](Invoke-El $dash 'Dashboard.BatteryDetails')
    $bat = Wait-Win 'Battery.Window'
    Record 'Battery.Open' ($(if ($bat) { 'PASS' } else { 'FAIL' }))
    if ($bat) {
        $bt = Inspect-TreeBounded $bat
        Audit-TreeContracts 'Battery' $bt
        Save-WindowShot $bat '02-battery.png'
        Record 'Battery.StartCalibrationPresent' ($(if ($bt.Ids -contains 'Battery.StartCalibration') { 'PASS' } else { 'FAIL' }))
        if ($Exhaustive) {
            Test-ModalCancel 'Battery.StartCalibrationModal' $bat 'Battery.StartCalibration'
        } else {
            Record 'Battery.StartCalibrationModal' 'SKIP' 'non-exhaustive run'
        }
        Record 'Battery.Close' ($(if (Close-Win $bat) { 'PASS' } else { 'FAIL' }))
    }

    # 3. Tuning & Tuning Settings
    [void](Invoke-El $dash 'BtnNavMode')
    $tun = Wait-Win 'Tuning.Window'
    Record 'Tuning.Open' ($(if ($tun) { 'PASS' } else { 'FAIL' }))
    if ($tun) {
        $tt = Inspect-TreeBounded $tun
        Audit-TreeContracts 'Tuning' $tt
        Record 'Tuning.HasEnableWindowsPowerMode' ($(if ($tt.Ids -contains 'EnableWindowsPowerMode') { 'PASS' } else { 'FAIL' }))
        Record 'Tuning.HasSettingsBtn' ($(if ($tt.Ids -contains 'Tuning.BtnSettings') { 'PASS' } else { 'FAIL' }))
        Record 'Tuning.HasModeCombo' ($(if ($tt.Ids -contains 'Tuning.ComboModeSelect') { 'PASS' } else { 'FAIL' }))
        Record 'Tuning.HasFansPane' ($(if ($tt.Ids -contains 'Fans.Pane') { 'PASS' } else { 'FAIL' }))
        Save-WindowShot $tun '03-tuning.png'
        if ($Exhaustive -and ($tt.Ids -contains 'Tuning.BtnSettings')) {
            $okDirect = Invoke-El $tun 'Tuning.BtnSettings'
            $tsDirect = Wait-Win 'TuningSettings.Window' 4000
            if ($tsDirect) {
                $tstD = Inspect-TreeBounded $tsDirect
                Audit-TreeContracts 'TuningSettings' $tstD
                Save-WindowShot $tsDirect '04-tuning-settings.png'
                Record 'TuningSettings.OpenDirect' 'PASS' "invoked=$okDirect"
                Record 'TuningSettings.NoThermalToggle' ($(if ($tstD.Ids -notcontains 'TuningSettings.ThermalToggle') { 'PASS' } else { 'FAIL' }))
                $thEl = Find-El $tsDirect 'TuningSettings.ThermalSlider'
                $thRp = $null
                if ($thEl -and $thEl.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$thRp)) {
                    $thVal = $thRp.Current.Value
                    $thOk = $thVal -ge $thRp.Current.Minimum -and $thVal -le $thRp.Current.Maximum
                    Record 'TuningSettings.Default:ThermalSlider' ($(if ($thOk) { 'PASS' } else { 'FAIL' })) "value=$thVal range=$($thRp.Current.Minimum)..$($thRp.Current.Maximum)"
                }
                Test-DefaultValue 'TuningSettings.Default:AdapterPowerLimitSlider' $tsDirect 'TuningSettings.AdapterPowerLimitSlider' -NonEmpty
                Test-DefaultValue 'TuningSettings.Default:SliderHysteresis' $tsDirect 'TuningSettings.SliderHysteresis' -NonEmpty
                Test-DefaultValue 'TuningSettings.Default:SliderResponse' $tsDirect 'TuningSettings.SliderResponse' -NonEmpty
                Test-DefaultValue 'TuningSettings.Default:MethodSwitch' $tsDirect 'TuningSettings.MethodSwitch' -NonEmpty
                if ($Simulate) {
                    Test-Toggle 'TuningSettings.IntelEpo' $tsDirect 'TuningSettings.IntelEpoToggle'
                } else {
                    Record 'TuningSettings.IntelEpo' 'SKIP' 'live Intel EPO apply/restore restarts DTT service'
                }
                Test-Toggle 'TuningSettings.CoolBoost' $tsDirect 'TuningSettings.CoolBoostSwitch'
                Test-Toggle 'TuningSettings.FanMethod' $tsDirect 'TuningSettings.MethodSwitch'
                foreach ($el in $tstD.Elements) {
                    $aid = $el.Current.AutomationId
                    if ($el.Current.ControlType.ProgrammaticName -eq 'ControlType.Slider' -and $aid) {
                        if ($aid -eq 'TuningSettings.AdapterPowerLimitSlider') {
                            $adEl = Find-El $tsDirect $aid
                            $adRp = $null
                            if ($adEl -and $adEl.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$adRp)) {
                                $adOrig = $adRp.Current.Value
                                $adSafe = if ($adOrig -ge 1) { 0 } else { 1 }
                                Test-Slider "TuningSettings.Slider:$aid" $tsDirect $aid $adSafe
                                if ($adRp.Current.Maximum -ge 2 -and $adOrig -lt 2) {
                                    $adEl = Find-El $tsDirect $aid
                                    $adRp = $null
                                    if ($adEl -and $adEl.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$adRp)) {
                                        $adRp.SetValue(2)
                                        $adModal = Wait-Win 'Confirmation.Window' 2000
                                        if ($adModal) {
                                            $cancelled = (Invoke-El $adModal 'Confirmation.BtnCancel') -or (Invoke-ByName $adModal 'Cancel') -or (Close-Win $adModal)
                                            Start-Sleep -Milliseconds 180
                                            $adEl2 = Find-El $tsDirect $aid
                                            $adRp2 = $null
                                            $kept = $adEl2 -and $adEl2.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$adRp2) -and ([Math]::Abs($adRp2.Current.Value - $adOrig) -lt 0.01)
                                            Record 'TuningSettings.Adapter330WConfirmModal' ($(if ($cancelled -and $kept) { 'PASS' } else { 'FAIL' })) "cancelled=$cancelled kept=$kept"
                                        } else {
                                            Record 'TuningSettings.Adapter330WConfirmModal' 'FAIL' '330 W confirmation modal did not open'
                                        }
                                    }
                                }
                            }
                        } else {
                            Test-Slider "TuningSettings.Slider:$aid" $tsDirect $aid
                        }
                    }
                }
                Record 'TuningSettings.PersistenceAcrossReboot' 'SKIP' 'requires reboot/resume (PROCHOT & ACTP 330 W)'
                Record 'TuningSettings.CloseDirect' ($(if (Close-Win $tsDirect) { 'PASS' } else { 'FAIL' }))
            } else {
                Record 'TuningSettings.OpenDirect' 'FAIL' "invoked=$okDirect"
            }
        }
        if ($Exhaustive) {
            Test-DefaultValue 'Tuning.Default:ModeCombo' $tun 'Tuning.ComboModeSelect' -NonEmpty
            Test-ComboPopup 'Tuning.ModeCombo' $tun 'Tuning.ComboModeSelect' 'Tuning.ComboModeSelect.Item.'
            foreach ($swId in @('EnableWindowsPowerMode','EnableCpuBoost','EnableCpuPowerLimits','EnableCpuFrequency','EnableGpuPowerLimits')) {
                Test-DefaultValue "Tuning.Default:$swId" $tun $swId -NonEmpty
            }
            foreach ($swId in @('EnableWindowsPowerMode','EnableCpuBoost','EnableCpuPowerLimits','EnableCpuFrequency','EnableGpuPowerLimits')) {
                Test-Toggle "Tuning.Toggle:$swId" $tun $swId
            }
            # Enable each section briefly to verify default slider population & interaction, then restore OFF.
            $sectionSliders = @(
                @{ Toggle = 'EnableCpuPowerLimits'; Sliders = @('ModePl1Value','ModePl2Value','Tuning.SliderTau') },
                @{ Toggle = 'EnableCpuFrequency';   Sliders = @('Tuning.RowPCoreMaxFrequency','Tuning.RowECoreMaxFrequency') },
                @{ Toggle = 'EnableGpuPowerLimits'; Sliders = @('Tuning.RowGpuPowerCap') }
            )
            foreach ($sec in $sectionSliders) {
                $swEl = Find-El $tun $sec.Toggle
                $tp = $null
                $wasOff = $false
                if ($swEl -and $swEl.Current.IsEnabled -and $swEl.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp)) {
                    if ($tp.Current.ToggleState -eq 'Off') {
                        $tp.Toggle()
                        $wasOff = $true
                        Start-Sleep -Milliseconds 180
                    }
                }
                foreach ($slId in $sec.Sliders) {
                    if ($slId -eq 'Tuning.RowGpuPowerCap') {
                        $gpuEl = Find-El $tun $slId
                        $rp = $null
                        if ($gpuEl -and $gpuEl.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$rp)) {
                            $isValid = ($rp.Current.Value -gt 5.0) -and ($rp.Current.Value -le $rp.Current.Maximum)
                            Record 'Tuning.Default:GpuPowerCap' ($(if ($isValid) { 'PASS' } else { 'FAIL' })) "value=$($rp.Current.Value) range=$($rp.Current.Minimum)..$($rp.Current.Maximum)"
                        }
                    } elseif ($slId -in @('ModePl1Value','ModePl2Value')) {
                        $plEl = Find-El $tun $slId
                        $vp = $null
                        $rp = $null
                        $plText = ''
                        $plVal = 0.0
                        if ($plEl) {
                            if ($plEl.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) { $plText = [string]$vp.Current.Value }
                            if ($plEl.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$rp)) { $plVal = [double]$rp.Current.Value }
                            $okPl = ($plText -ne '' -and $plText -ne '—' -and $plVal -gt 5.0)
                            Record "Tuning.Default:$slId" ($(if ($okPl) { 'PASS' } else { 'FAIL' })) "text='$plText' value=$plVal"
                        }
                    } elseif ($slId -eq 'Tuning.SliderTau') {
                        $tauEl = Find-El $tun $slId
                        $vp = $null
                        if ($tauEl -and $tauEl.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
                            $tauText = [string]$vp.Current.Value
                            Record 'Tuning.Default:Tau' ($(if (-not [string]::IsNullOrWhiteSpace($tauText) -and $tauText -ne '—') { 'PASS' } else { 'FAIL' })) "text='$tauText'"
                        }
                    }
                    Test-Slider "Tuning.Slider:$slId" $tun $slId
                }
                if ($wasOff) {
                    $swEl2 = Find-El $tun $sec.Toggle
                    $tp2 = $null
                    if ($swEl2 -and $swEl2.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tp2)) {
                        if ($tp2.Current.ToggleState -eq 'On') { $tp2.Toggle(); Start-Sleep -Milliseconds 120 }
                    }
                }
            }
            # Verify CPU Boost combo popup when EnableCpuBoost is ON.
            $boostEl = Find-El $tun 'EnableCpuBoost'
            $btp = $null
            if ($boostEl -and $boostEl.Current.IsEnabled -and $boostEl.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$btp)) {
                $bWasOff = $btp.Current.ToggleState -eq 'Off'
                if ($bWasOff) { $btp.Toggle(); Start-Sleep -Milliseconds 160 }
                Test-ComboPopup 'Tuning.CpuBoostCombo' $tun 'Tuning.ComboCpuBoost' 'Tuning.ComboCpuBoost.Item.'
                if ($bWasOff) {
                    $boostEl2 = Find-El $tun 'EnableCpuBoost'
                    $btp2 = $null
                    if ($boostEl2 -and $boostEl2.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$btp2)) {
                        if ($btp2.Current.ToggleState -eq 'On') { $btp2.Toggle(); Start-Sleep -Milliseconds 120 }
                    }
                }
            }
            foreach ($fm in @('Fans.ModeMax','Fans.ModeCustom','Fans.ModeAuto')) {
                if (Find-El $tun $fm) {
                    Record "Tuning.FanMode:$fm" ($(if (Invoke-El $tun $fm) { 'PASS' } else { 'FAIL' }))
                    Start-Sleep -Milliseconds 120
                }
            }
            foreach ($ft in @('Fans.TabGpu','Fans.TabCpu')) {
                if (Find-El $tun $ft) {
                    Record "Tuning.FanTab:$ft" ($(if (Invoke-El $tun $ft) { 'PASS' } else { 'FAIL' }))
                    Start-Sleep -Milliseconds 120
                }
            }
            if ($tt.Ids -contains 'Tuning.BtnReset') {
                Record 'Tuning.BtnResetPresent' 'PASS'
            }
            if ($tt.Ids -contains 'Tuning.BtnSave') {
                Record 'Tuning.BtnSavePresent' 'PASS'
            }
            if (Find-El $tun 'Fans.BtnAdvancedStageEditor') {
                [void](Invoke-El $tun 'Fans.BtnAdvancedStageEditor')
                $se = Wait-Win 'NativeEcStageEditor.Window' 2000
                if ($se) {
                    Audit-TreeContracts 'StageEditor' (Inspect-TreeBounded $se)
                    Record 'StageEditor.Open' 'PASS'
                    Record 'StageEditor.Close' ($(if (Close-Win $se) { 'PASS' } else { 'FAIL' }))
                } else {
                    Record 'StageEditor.Open' 'FAIL'
                }
            }
        }
        if ($tt.Ids -contains 'Tuning.BtnSettings') {
            $okTs = Invoke-El $tun 'Tuning.BtnSettings'
            $ts = Wait-Win 'TuningSettings.Window' 5000
            $winsNow = ($root.FindAll([System.Windows.Automation.TreeScope]::Children, $procCond) | ForEach-Object { $_.Current.AutomationId }) -join ','
            Record 'TuningSettings.OpenAfterControls' ($(if ($ts) { 'PASS' } else { 'FAIL' })) "invoked=$okTs wins=$winsNow"
            if ($ts) {
                Record 'TuningSettings.CloseAfterControls' ($(if (Close-Win $ts) { 'PASS' } else { 'FAIL' }))
            }
        }
        Record 'Tuning.Close' ($(if (Close-Win $tun) { 'PASS' } else { 'FAIL' }))
    }

    # 4. Lighting
    [void](Invoke-El $dash 'BtnNavLighting')
    $lit = Wait-Win 'Keyboard.Window'
    if (-not $lit) { $lit = Wait-Win 'Lighting.Window' 2000 }
    Record 'Lighting.Open' ($(if ($lit) { 'PASS' } else { 'FAIL' })) $(if ($lit) { $lit.Current.AutomationId } else { '' })
    if ($lit) {
        $lt = Inspect-TreeBounded $lit
        Audit-TreeContracts 'Lighting' $lt
        Save-WindowShot $lit '05-lighting.png'
        foreach ($tabName in @('Effect Gallery','Animations','Lighting')) {
            if (Invoke-ByName $lit $tabName) {
                Start-Sleep -Milliseconds 250
                Record "Lighting.Tab:$tabName" 'PASS'
                if ($Exhaustive) {
                    Audit-TreeContracts "Lighting.$($tabName -replace '\s','')" (Inspect-TreeBounded $lit)
                    if ($tabName -eq 'Effect Gallery') {
                        Test-EditBox 'Lighting.GallerySearch' $lit 'Lighting.GallerySearchBox' 'Wave'
                    }
                }
            }
        }
        if ($Exhaustive) {
            if (Find-El $lit 'Lighting.BtnSettings') {
                [void](Invoke-El $lit 'Lighting.BtnSettings')
                $ls = Wait-Win 'LightingSettings.Window' 2500
                if ($ls) {
                    $lst = Inspect-TreeBounded $ls
                    Audit-TreeContracts 'LightingSettings' $lst
                    foreach ($el in $lst.Elements) {
                        $aid = $el.Current.AutomationId
                        if ($el.Current.ControlType.ProgrammaticName -eq 'ControlType.Slider' -and $aid) {
                            Test-Slider "LightingSettings.Slider:$aid" $ls $aid
                        }
                    }
                    Record 'LightingSettings.Close' ($(if (Close-Win $ls) { 'PASS' } else { 'FAIL' }))
                } else {
                    Record 'LightingSettings.Open' 'FAIL'
                }
            }
            foreach ($devName in @('Turbo Key','Cover Logo','Light Bar','Keyboard')) {
                if (Invoke-ByName $lit $devName) {
                    Start-Sleep -Milliseconds 180
                    Record "Lighting.Device:$devName" 'PASS'
                }
            }
        }
        Record 'Lighting.Close' ($(if (Close-Win $lit) { 'PASS' } else { 'FAIL' }))
    }

    # 5. Games
    [void](Invoke-El $dash 'BtnNavGames')
    $gm = Wait-Win 'Games.Window'
    Record 'Games.Open' ($(if ($gm) { 'PASS' } else { 'FAIL' }))
    if ($gm) {
        $gt = Inspect-TreeBounded $gm
        Audit-TreeContracts 'Games' $gt
        $sb = Find-El $gm 'Games.SearchBox'
        if ($sb) {
            $vp = $null
            if ($sb.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
                $vp.SetValue('Test')
                Start-Sleep -Milliseconds 120
                Record 'Games.SearchEdit' ($(if ($vp.Current.Value -eq 'Test') { 'PASS' } else { 'FAIL' })) $vp.Current.Value
                $vp.SetValue('')
            }
        }
        [void](Invoke-El $gm 'Games.ImportToolbar')
        Start-Sleep -Milliseconds 200
        Save-WindowShot $gm '06-games-import.png'
        [void](Invoke-El $gm 'Games.ImportToolbar')
        Start-Sleep -Milliseconds 150
        if ($Exhaustive) {
            if (Find-El $gm 'Games.SortDropdown') {
                Test-DefaultValue 'Games.Default:SortDropdown' $gm 'Games.SortDropdown' -NonEmpty
            }
            if (Find-El $gm 'Games.BtnAddGame') {
                Record 'Games.AddGameDialog' 'SKIP' 'native OS file dialog blocks UIA'
            }
        }
        [void](Invoke-El $gm 'Games.BtnLibrarySettings')
        Start-Sleep -Milliseconds 250
        $gpTree = Inspect-TreeBounded $gm
        Record 'Games.SettingsPopover' ($(if (($gpTree.Ids -contains 'Games.SteamGridDbApiKeyBox') -and ($gpTree.Ids -contains 'Games.ClearCache')) { 'PASS' } else { 'FAIL' }))
        Save-WindowShot $gm '07-games-settings.png'
        if ($Exhaustive) {
            $keyEl = Find-El $gm 'Games.SteamGridDbApiKeyBox'
            if ($keyEl) {
                $isPwd = [bool]$keyEl.Current.IsPassword
                Record 'Games.ApiKeyBoxMasked' ($(if ($isPwd) { 'PASS' } else { 'FAIL' })) "isPassword=$isPwd"
            } else {
                Record 'Games.ApiKeyBoxMasked' 'FAIL' 'absent:Games.SteamGridDbApiKeyBox'
            }
        }
        [void](Invoke-El $gm 'Games.BtnLibrarySettings')
        Start-Sleep -Milliseconds 180
        if ($Exhaustive) {
            $afterClose = Inspect-TreeBounded $gm
            Record 'Games.SettingsPopoverClose' ($(if ($afterClose.Ids -notcontains 'Games.ClearCache') { 'PASS' } else { 'FAIL' }))
        }
        $launchedViaCard = $false
        $origModeG = @('BtnModeEco','BtnModeQuiet','BtnModeBalanced','BtnModePerformance','BtnModeTurbo') | Where-Object {
            $e = Find-El $dash $_
            $sp = $null
            $e -and $e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sp) -and $sp.Current.IsSelected
        } | Select-Object -First 1
        if (-not $origModeG) { $origModeG = 'BtnModeBalanced' }
        function Get-AdapterText {
            $adEl = Find-El $dash 'Dashboard.ActiveAdapter'
            if (-not $adEl) { return '' }
            $vp = $null
            if ($adEl.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) { return [string]$vp.Current.Value }
            return [string]$adEl.Current.Name
        }
        $adapterBefore = Get-AdapterText
        if ($SeedGameExe -and (Test-Path -LiteralPath $SeedGameExe)) {
            $gtSeed = Inspect-TreeBounded $gm
            $hasCard = $gtSeed.Ids -contains 'Games.Card.audit-target-game'
            Record 'Games.SeededCardPresent' ($(if ($hasCard) { 'PASS' } else { 'FAIL' })) "card=Games.Card.audit-target-game"
            Save-WindowShot $gm '06b-games-seeded.png'
            if ($hasCard) {
                $launchedViaCard = Invoke-El $gm 'Games.Card.audit-target-game'
                Record 'Games.LaunchViaCard' ($(if ($launchedViaCard) { 'PASS' } else { 'FAIL' })) "card=Games.Card.audit-target-game"
                Start-Sleep -Milliseconds 600
            }
        }
        Record 'Games.Close' ($(if (Close-Win $gm) { 'PASS' } else { 'FAIL' }))
        if ($SeedGameExe -and (Test-Path -LiteralPath $SeedGameExe)) {
            $gameProc = $null
            try {
                if (-not $launchedViaCard) {
                    $gpsi = New-Object System.Diagnostics.ProcessStartInfo
                    $gpsi.FileName = (Resolve-Path -LiteralPath $SeedGameExe).Path
                    $gpsi.WorkingDirectory = Split-Path -Parent $gpsi.FileName
                    $gpsi.UseShellExecute = $true
                    $gameProc = [System.Diagnostics.Process]::Start($gpsi)
                }
                $swGame = [System.Diagnostics.Stopwatch]::StartNew()
                $enteredTurbo = $false
                $switchedToDgpu = $false
                while ($swGame.ElapsedMilliseconds -lt 25000) {
                    Start-Sleep -Milliseconds 500
                    $liveGame = @(Get-Process Dawnwalker* -ErrorAction SilentlyContinue)
                    $adNow = Get-AdapterText
                    if ($adNow -match 'NVIDIA') { $switchedToDgpu = $true }
                    $tEl = Find-El $dash 'BtnModeTurbo'
                    $spT = $null
                    if ($tEl -and $tEl.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spT) -and $spT.Current.IsSelected) {
                        $enteredTurbo = $true
                    }
                    if ($enteredTurbo -and $switchedToDgpu) { break }
                    if ($liveGame.Count -eq 0 -and $swGame.ElapsedMilliseconds -gt 3000) { break }
                }
                $adapterDuring = Get-AdapterText
                Record 'AutoDds.SwitchToDgpu' ($(if ($switchedToDgpu) { 'PASS' } else { 'FAIL' })) "before='$adapterBefore' during='$adapterDuring'"
                Record 'GameSession.AutoApplyTurbo' ($(if ($enteredTurbo) { 'PASS' } else { 'FAIL' })) "elapsedMs=$($swGame.ElapsedMilliseconds) viaCard=$launchedViaCard"
                Save-WindowShot $dash '06d-game-session-active.png'
                Get-Process Dawnwalker* -ErrorAction SilentlyContinue | ForEach-Object {
                    $_.CloseMainWindow() | Out-Null
                    if (-not $_.WaitForExit(4000)) {
                        Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
                    }
                }
                # Wait for PreySense to detect exit, restore the original mode, and for Auto DDS to return to iGPU.
                $swExit = [System.Diagnostics.Stopwatch]::StartNew()
                $restored = $false
                $backToIgpu = $false
                while ($swExit.ElapsedMilliseconds -lt 25000) {
                    Start-Sleep -Milliseconds 500
                    $oEl = Find-El $dash $origModeG
                    $spO = $null
                    if ($oEl -and $oEl.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$spO) -and $spO.Current.IsSelected) {
                        $restored = $true
                    }
                    $adAfterNow = Get-AdapterText
                    if ($adAfterNow -match 'Intel') { $backToIgpu = $true }
                    if ($restored -and $backToIgpu) { break }
                }
                $adapterAfter = Get-AdapterText
                Record "GameSession.Restore:$origModeG" ($(if ($restored) { 'PASS' } else { 'FAIL' })) "elapsedMs=$($swExit.ElapsedMilliseconds)"
                Record 'AutoDds.RestoreToIgpu' ($(if ($backToIgpu) { 'PASS' } else { 'FAIL' })) "after='$adapterAfter' elapsedMs=$($swExit.ElapsedMilliseconds)"
            } catch {
                Record 'GameSession.LaunchTest' 'FAIL' $_.Exception.Message
            } finally {
                Get-Process Dawnwalker* -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
            }
        }
    }

    # 6. Overlay / Metrics
    [void](Invoke-El $dash 'BtnNavMetrics')
    $ov = Wait-Win 'Overlay.Window'
    if (-not $ov) { $ov = Wait-Win 'OverlaySettings.Window' 2000 }
    Record 'Overlay.Open' ($(if ($ov) { 'PASS' } else { 'FAIL' })) $(if ($ov) { $ov.Current.AutomationId } else { '' })
    if ($ov) {
        $ot = Inspect-TreeBounded $ov
        Audit-TreeContracts 'Overlay' $ot
        Save-WindowShot $ov '08-overlay-design.png'
        foreach ($tabName in @('Appearance','Metrics','Design')) {
            if (Invoke-ByName $ov $tabName) {
                Start-Sleep -Milliseconds 250
                Record "Overlay.Tab:$tabName" 'PASS'
                if ($tabName -eq 'Appearance') { Save-WindowShot $ov '08b-overlay-appearance.png' }
                if ($Exhaustive) {
                    $tabTree = Inspect-TreeBounded $ov
                    Audit-TreeContracts "Overlay.$tabName" $tabTree
                    if ($tabName -eq 'Appearance') {
                        Test-DefaultValue 'Overlay.Default:HudScale' $ov 'OverlaySettings.SliderHudScale' '100%'
                        Test-DefaultValue 'Overlay.Default:Opacity' $ov 'OverlaySettings.SliderOpacity' '100%'
                        Test-DefaultValue 'Overlay.Default:TextOpacity' $ov 'OverlaySettings.SliderTextOpacity' '100%'
                    }
                    foreach ($el in $tabTree.Elements) {
                        $aid = $el.Current.AutomationId
                        if ($el.Current.ControlType.ProgrammaticName -eq 'ControlType.Slider' -and $aid) {
                            Test-Slider "Overlay.$tabName.Slider:$aid" $ov $aid
                        }
                    }
                }
            }
        }
        Record 'Overlay.Close' ($(if (Close-Win $ov) { 'PASS' } else { 'FAIL' }))
    }

    # 7. Settings + Personalization + Hotkeys + Diagnostics
    [void](Invoke-El $dash 'BtnSettings')
    $st = Wait-Win 'Settings.Window'
    Record 'Settings.Open' ($(if ($st) { 'PASS' } else { 'FAIL' }))
    if ($st) {
        $stt = Inspect-TreeBounded $st
        Audit-TreeContracts 'Settings' $stt
        Save-WindowShot $st '09-settings.png'
        if ($Exhaustive) {
            foreach ($swId in @('Settings.BatteryChargeLimit','Settings.LcdOverdrive')) {
                Test-Toggle "Settings.Toggle:$swId" $st $swId
            }
            if ($stt.Ids -contains 'Settings.RunOnStartup') {
                Record 'Settings.RunOnStartup' 'SKIP' 'requires restart / mutates Task Scheduler'
            }
            Test-DefaultValue 'Settings.Default:UpdateCheckFrequency' $st 'Settings.UpdateCheckFrequency' -NonEmpty
            Test-DefaultValue 'Settings.Default:UsbChargingSlider' $st 'Settings.UsbChargingSlider' -NonEmpty
            Record 'Settings.UpdateInstallRestart' 'SKIP' 'requires app restart'
            foreach ($el in $stt.Elements) {
                $aid = $el.Current.AutomationId
                $ct = $el.Current.ControlType.ProgrammaticName
                if ($ct -eq 'ControlType.ComboBox' -and $aid) {
                    Test-ComboPopup "Settings.Combo:$aid" $st $aid
                } elseif ($ct -eq 'ControlType.Slider' -and $aid) {
                    Test-Slider "Settings.Slider:$aid" $st $aid
                }
            }
        }

        [void](Invoke-El $st 'Settings.Personalization')
        $ps = Wait-Win 'Personalization.Window'
        Record 'Personalization.Open' ($(if ($ps) { 'PASS' } else { 'FAIL' }))
        if ($ps) {
            $pst = Inspect-TreeBounded $ps
            Audit-TreeContracts 'Personalization' $pst
            Save-WindowShot $ps '10-personalization.png'
            if ($Exhaustive) {
                Test-DefaultValue 'Personalization.Default:Language' $ps 'Settings.Language' -NonEmpty
                Test-DefaultValue 'Personalization.Default:Theme' $ps 'Settings.Theme' -NonEmpty
                Record 'Personalization.BootLogoAndAnimationReboot' 'SKIP' 'requires reboot'
                foreach ($el in $pst.Elements) {
                    $aid = $el.Current.AutomationId
                    if ($el.Current.ControlType.ProgrammaticName -eq 'ControlType.ComboBox' -and $aid) {
                        Test-ComboPopup "Personalization.Combo:$aid" $ps $aid
                    }
                }
            }
            Record 'Personalization.Close' ($(if (Close-Win $ps) { 'PASS' } else { 'FAIL' }))
        }

        [void](Invoke-El $st 'Settings.Hotkeys')
        $hk = Wait-Win 'Hotkeys.Window'
        Record 'Hotkeys.Open' ($(if ($hk) { 'PASS' } else { 'FAIL' }))
        if ($hk) {
            $hkt = Inspect-TreeBounded $hk
            Audit-TreeContracts 'Hotkeys' $hkt
            Save-WindowShot $hk '11-hotkeys.png'
            if ($Exhaustive) {
                Test-DefaultValue 'Hotkeys.Default:ModeKeyBehavior' $hk 'Hotkeys.ModeKeyBehavior' -NonEmpty
                foreach ($el in $hkt.Elements) {
                    $aid = $el.Current.AutomationId
                    if ($el.Current.ControlType.ProgrammaticName -eq 'ControlType.ComboBox' -and $aid) {
                        Test-ComboPopup "Hotkeys.Combo:$aid" $hk $aid
                    }
                }
            }
            Record 'Hotkeys.Close' ($(if (Close-Win $hk) { 'PASS' } else { 'FAIL' }))
        }

        [void](Invoke-El $st 'Settings.HardwareDiagnostics')
        $dg = Wait-Win 'Diagnostics.Window'
        Record 'Diagnostics.Open' ($(if ($dg) { 'PASS' } else { 'FAIL' }))
        if ($dg) {
            Start-Sleep -Milliseconds 900
            $dgt = Inspect-TreeBounded $dg
            Audit-TreeContracts 'Diagnostics' $dgt
            foreach ($sec in @('Diagnostics.ExpCpuPower','Diagnostics.ExpGpuDisplay','Diagnostics.ExpFansThermal','Diagnostics.ExpBatteryAc','Diagnostics.ExpLightingEc','Diagnostics.ExpFailures')) {
                Record "Diagnostics.Toggle:$sec" ($(if (Invoke-El $dg $sec) { 'PASS' } else { 'FAIL' }))
                Start-Sleep -Milliseconds 100
            }
            if ($Exhaustive -and (Find-El $dg 'Diagnostics.Refresh')) {
                Record 'Diagnostics.Refresh' ($(if (Invoke-El $dg 'Diagnostics.Refresh') { 'PASS' } else { 'FAIL' }))
            }
            Save-WindowShot $dg '12-diagnostics.png'
            Record 'Diagnostics.Close' ($(if (Close-Win $dg) { 'PASS' } else { 'FAIL' }))
        }

        Record 'Settings.Close' ($(if (Close-Win $st) { 'PASS' } else { 'FAIL' }))
    }

    # Check disposable log for crashes, panics, or [ERR] lines.
    $workLog = Join-Path $workDir 'preysense.log'
    if (Test-Path $workLog) {
        if ($TraceActions) {
            $traceCopy = Join-Path $reportDir 'live-trace.log'
            Copy-Item -Force $workLog $traceCopy
        }
        $errs = @(Get-Content -LiteralPath $workLog | Where-Object { $_ -match '\[ERR\]|panic|fatal' })
        Record 'Log.NoErrors' ($(if ($errs.Count -eq 0) { 'PASS' } else { 'FAIL' })) "errors=$($errs.Count)"
    } else {
        Record 'Log.NoErrors' 'PASS' 'no log written'
    }
} finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 250
    Remove-Item -Recurse -Force $workDir -ErrorAction SilentlyContinue
    $passCount = @($results | Where-Object Status -eq 'PASS').Count
    $failCount = @($results | Where-Object Status -eq 'FAIL').Count
    $skipCount = @($results | Where-Object Status -eq 'SKIP').Count
    $summary = [PSCustomObject]@{
        GeneratedUtc = (Get-Date).ToUniversalTime().ToString('o')
        Executable   = $ExecutablePath
        Theme        = $(if ($Theme) { $Theme } else { '(from config)' })
        Simulate     = $(if ($Simulate) { $Simulate } else { '(live)' })
        Exhaustive   = [bool]$Exhaustive
        Passed       = $passCount
        Failed       = $failCount
        Skipped      = $skipCount
        Results      = $results
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($JsonReportPath, ($summary | ConvertTo-Json -Depth 6), $utf8NoBom)
    Write-Host "`nSUMMARY: PASS=$passCount FAIL=$failCount SKIP=$skipCount REPORT=$JsonReportPath"
    if ($failCount -gt 0) { exit 1 }
}
