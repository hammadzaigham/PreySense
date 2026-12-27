[CmdletBinding(DefaultParameterSetName = 'List')]
param(
    [Parameter(ParameterSetName = 'List')][switch]$ListWindows,
    [Parameter(ParameterSetName = 'List')][switch]$Diagnostic,
    [Parameter(ParameterSetName = 'Open', Mandatory)][string]$OpenWindow,
    [Parameter(ParameterSetName = 'Open')][ValidateRange(1,60)][int]$TimeoutSeconds = 8,
    [Parameter(ParameterSetName = 'Open')][string]$NavigationId,
    [Parameter(ParameterSetName = 'Open')][switch]$Repeat,
    [Parameter(ParameterSetName = 'Close', Mandatory)][string]$CloseWindow,
    [Parameter(ParameterSetName = 'Tree', Mandatory)][switch]$DumpTree,
    [Parameter(ParameterSetName = 'Inspect', Mandatory)][string]$Inspect,
    [Parameter(ParameterSetName = 'Invoke', Mandatory)][string]$Invoke,
    [Parameter(ParameterSetName = 'Select', Mandatory)][string]$Select,
    [Parameter(ParameterSetName = 'Select', Mandatory)][string]$Option,
    [Parameter(ParameterSetName = 'Capture', Mandatory)][string]$Capture,
    [Parameter(ParameterSetName = 'Capture')][string]$OutputPath,
    [Parameter(ParameterSetName = 'Tree')]
    [Parameter(ParameterSetName = 'Inspect')]
    [Parameter(ParameterSetName = 'Invoke')]
    [Parameter(ParameterSetName = 'Select')]
    [Parameter(ParameterSetName = 'Capture')]
    [switch]$AlwaysOnTop,
    [Parameter(ParameterSetName = 'Capture')]
    [switch]$AllowForegroundFallback,
    [string]$Window = '*',
    [uint32]$ProcessId = 0
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"
. "$PSScriptRoot\ProcessManagement.ps1"
[PreySense.TestTools.WindowHelper]::EnsureDpiAware()

$deskCode = Invoke-OnInteractiveDesktopIfNeeded -ScriptPath $PSCommandPath -BoundParameters $PSBoundParameters
if ($null -ne $deskCode) { exit $deskCode }

$navigation = @{
    Dashboard = @($null, $null)
    Settings = @('Dashboard', 'BtnSettings')
    Tuning = @('Dashboard', 'BtnNavMode')
    Fans = @('Dashboard', 'BtnNavFans')
    AdvancedStageEditor = @('Fans', 'Fans.OpenNativeAdvancedButton')
    Lighting = @('Dashboard', 'BtnNavLighting')
    Overlay = @('Dashboard', 'BtnNavMetrics')
    Games = @('Dashboard', 'BtnNavGames')
    QuickGaming = @($null, $null)
    GameLauncher = @($null, $null)
    Update = @('Settings', 'BtnCheckUpdates')
    GameConfiguration = @('Games', $null)
    GameDiscovery = @('Games', 'Games.ImportToolbar')
    Confirmation = @('GameConfiguration', $null)
    OverlaySettings = @('Overlay', $null)
    TuningSettings = @('Settings', $null)
    FanSettings = @('Settings', $null)
    LightingSettings = @('Settings', $null)
}

function Get-WindowRecords {
    $windows = if ($ProcessId) { [PreySense.TestTools.WindowHelper]::FindWindows($ProcessId, '*') }
        else { [PreySense.TestTools.WindowHelper]::FindPreySenseWindows('*') }
    foreach ($native in $windows) {
        $id = $null
        $uiaError = $null
        if (!$native.IsHung) {
            try { $id = [System.Windows.Automation.AutomationElement]::FromHandle($native.HWnd).Current.AutomationId }
            catch { $uiaError = $_.Exception.Message }
        }
        $state = if ($native.IsHung) { 'Unresponsive' }
            elseif ($native.IsMinimized) { 'Minimized' }
            elseif (!$native.IsVisible) { 'Hidden' }
            elseif ($native.IsOffScreen) { 'Offscreen' }
            else { 'Visible' }
        [pscustomobject]@{
            Id = $id; Title = $native.Title; Hwnd = $native.HWnd.ToInt64()
            ProcessId = $native.ProcessId; OwnerHwnd = $native.Owner.ToInt64()
            State = $state
            Visible = $native.IsVisible; Minimized = $native.IsMinimized
            Offscreen = $native.IsOffScreen; Unresponsive = $native.IsHung
            Bounds = [ordered]@{ X = $native.Left; Y = $native.Top; Width = $native.Width; Height = $native.Height }
            UiaError = $uiaError
        }
    }
}

function Find-Destination($name, $records) {
    if (!$name) { return }
    $aliasIds = @{
        AdvancedStageEditor = 'Fans.NativeAdvancedWindow'
        GameLauncher = 'QuickGaming.Window'
    }
    $targetId = if ($aliasIds.ContainsKey($name)) { $aliasIds[$name] } else { "$name.Window" }
    $exact = @($records | Where-Object Id -eq $targetId)
    if ($exact.Count) { return $exact }
    # Compatibility with older English builds. Other languages require the compiled ID.
    $titles = @{
        Dashboard = 'PreySense'
        Settings = 'PreySense • Settings'
        Tuning = 'PreySense • Tuning'
        Fans = 'PreySense • Fans'
        Lighting = 'PreySense • Lighting'
        Overlay = 'PreySense • Overlay'
        Games = 'PreySense • Games'
        Update = 'PreySense • Update'
        GameConfiguration = 'PreySense • Game Configuration'
        GameDiscovery = 'PreySense • Discover Games'
        OverlaySettings = 'PreySense • Overlay Settings'
        TuningSettings = 'PreySense • Tuning Settings'
        FanSettings = 'PreySense • Fan Settings'
        LightingSettings = 'PreySense • Lighting Settings'
    }
    $title = if ($titles.ContainsKey($name)) { $titles[$name] } else { $name }
    $records | Where-Object {
        $_.Title -eq $title -or
        ($name -ne 'Dashboard' -and ($_.Title -eq $name -or $_.Title -eq "PreySense • $name"))
    }
}

function Is-UsableWindow($record) {
    $record.Visible -and !$record.Minimized -and !$record.Offscreen -and !$record.Unresponsive
}

function Restore-Dashboard([int]$timeoutSeconds = 5) {
    $records = @(Get-WindowRecords)
    $dashboard = @(Find-Destination 'Dashboard' $records | Where-Object { Is-UsableWindow $_ })
    if ($dashboard.Count -eq 1) { return $dashboard[0] }

    try {
        $showEvent = [System.Threading.EventWaitHandle]::OpenExisting('PreySense_Show_App_Event')
        [void]$showEvent.Set()
        $showEvent.Dispose()
    } catch {
        throw "BLOCKED: Dashboard is hidden and PreySense_Show_App_Event could not be signaled: $($_.Exception.Message)"
    }

    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 100
        $records = @(Get-WindowRecords)
        $dashboard = @(Find-Destination 'Dashboard' $records | Where-Object { Is-UsableWindow $_ })
        if ($dashboard.Count -eq 1) { return $dashboard[0] }
    } while ($clock.Elapsed.TotalSeconds -lt $timeoutSeconds)

    throw "BLOCKED: Dashboard did not become visible after tray/second-instance restore. Windows: $($records | ConvertTo-Json -Compress -Depth 4)"
}

if ($Diagnostic) {
    $records = @(Get-WindowRecords)
    $targetProcesses = if ($ProcessId) { Get-Process -Id $ProcessId -ErrorAction SilentlyContinue }
        else { Get-Process PreySense -ErrorAction SilentlyContinue }
    $processes = foreach ($p in $targetProcesses) {
        [pscustomobject]@{ ProcessId = $p.Id; SessionId = $p.SessionId; Integrity = [PreySense.TestTools.WindowHelper]::IntegrityLevel($p.Id) }
    }
    [pscustomobject]@{
        CallerSessionId = (Get-Process -Id $PID).SessionId
        CallerIntegrity = [PreySense.TestTools.WindowHelper]::IntegrityLevel($PID)
        InputDesktopReadable = [PreySense.TestTools.WindowHelper]::CanReadInputDesktop()
        Processes = @($processes); Windows = $records
    } | ConvertTo-Json -Depth 5
    return
}

if ($OpenWindow -or $CloseWindow) {
    $name = if ($OpenWindow) { $OpenWindow } else { $CloseWindow }
    if (!$navigation.ContainsKey($name)) { throw "Unknown window '$name'." }
    $records = @(Get-WindowRecords)
    $targets = @(Find-Destination $name $records)
    if ($targets.Count -gt 1) { throw "Duplicate '$name' HWNDs: $($targets.Hwnd -join ', ')." }
    if ($CloseWindow) {
        if (!$targets.Count) { return }
        $element = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$targets[0].Hwnd)
        $element.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            $remaining = @(Find-Destination $name @(Get-WindowRecords) | Where-Object Visible)
            if (!$remaining.Count) { return }
            Start-Sleep -Milliseconds 100
        } while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds)
        throw "'$name' remained visible after Close."
    }
    if ($name -eq 'Dashboard') {
        if ($targets.Count -eq 1 -and (Is-UsableWindow $targets[0]) -and !$Repeat) {
            $targets[0] | ConvertTo-Json -Depth 4
            return
        }
        $restored = Restore-Dashboard $TimeoutSeconds
        $restored | ConvertTo-Json -Depth 4
        return
    }
    if (!$Repeat -and $targets.Count -eq 1 -and (Is-UsableWindow $targets[0])) {
        $targets[0] | ConvertTo-Json -Depth 4
        return
    }
    if ($name -eq 'QuickGaming') { throw 'Open Game Launcher or Game Tuning with Predator Key + G before inspecting it.' }
    $source, $defaultId = $navigation[$name]
    $id = if ($NavigationId) { $NavigationId } else { $defaultId }
    # Option C: opening a feature hides the Dashboard flyout. Restore it before Dashboard-sourced navigation.
    if ($source -eq 'Dashboard') {
        $null = Restore-Dashboard $TimeoutSeconds
        $records = @(Get-WindowRecords)
    }
    $parent = @(Find-Destination $source $records | Where-Object { Is-UsableWindow $_ })
    if ($source -and $parent.Count -ne 1 -and $source -ne 'Dashboard') {
        $parentNav = $navigation[$source]
        if ($parentNav -and $parentNav[0] -eq 'Dashboard' -and $parentNav[1]) {
            $null = Restore-Dashboard $TimeoutSeconds
            $records = @(Get-WindowRecords)
            $dash = @(Find-Destination 'Dashboard' $records | Where-Object { Is-UsableWindow $_ })
            if ($dash.Count -eq 1) {
                $dashRoot = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$dash[0].Hwnd)
                $parentCond = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $parentNav[1])
                $parentBtn = $dashRoot.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $parentCond)
                if ($parentBtn -and $parentBtn.Current.IsEnabled) {
                    $parentBtn.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
                    $parentWait = [Diagnostics.Stopwatch]::StartNew()
                    while ($parentWait.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
                        Start-Sleep -Milliseconds 100
                        $records = @(Get-WindowRecords)
                        $parent = @(Find-Destination $source $records | Where-Object { Is-UsableWindow $_ })
                        if ($parent.Count -eq 1) { break }
                    }
                }
            }
        }
    }
    if (!$id -or $parent.Count -ne 1) {
        throw "BLOCKED: Cannot navigate to '$name'. Source '$source' must be visible and responsive, and a navigation ID is required. Windows: $($records | ConvertTo-Json -Compress -Depth 4)"
    }
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$parent[0].Hwnd)
    $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $id)
    $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if (!$button) {
        $count = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition).Count
        $status = if ($count) { 'FAIL' } else { 'BLOCKED' }
        throw "${status}: Navigation control '$id' missing from '$source' HWND $($parent[0].Hwnd). UIA returned $count descendants. Check the compiled build and use -Diagnostic to compare integrity and desktop access."
    }
    if (!$button.Current.IsEnabled -or $button.Current.IsOffscreen) { throw "Navigation control '$id' is disabled or off-screen." }
    $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    if ($name -eq 'GameDiscovery' -and !$NavigationId) {
        $allStoresItem = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'Games.ImportStoresMenu')
        $processCondition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$parent[0].ProcessId)
        do {
            $item = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $allStoresItem)
            if (!$item) {
                $popupRoots = [System.Windows.Automation.AutomationElement]::RootElement.FindAll(
                    [System.Windows.Automation.TreeScope]::Children, $processCondition)
                foreach ($popup in $popupRoots) {
                    $item = $popup.FindFirst([System.Windows.Automation.TreeScope]::Subtree, $allStoresItem)
                    if ($item -and !$item.Current.IsOffscreen) { break }
                }
            }
            if ($item -and !$item.Current.IsOffscreen) { break }
            Start-Sleep -Milliseconds 75
        } while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds)
        if (!$item -or $item.Current.IsOffscreen) { throw "The Import menu opened without a visible 'Games.ImportStoresMenu' item." }
        $item.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    }
    do {
        $records = @(Get-WindowRecords)
        $targets = @(Find-Destination $name $records | Where-Object ProcessId -eq $parent[0].ProcessId)
        if ($targets.Count -gt 1) { throw "Duplicate '$name' HWNDs: $($targets.Hwnd -join ', ')." }
        if ($targets.Count -eq 1 -and (Is-UsableWindow $targets[0]) -and (!$Repeat -or $clock.ElapsedMilliseconds -ge 350)) {
            $destRoot = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$targets[0].Hwnd)
            $hasChild = $destRoot -and $null -ne $destRoot.FindFirst([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
            if ($hasChild) {
                $targets[0] | ConvertTo-Json -Depth 4
                return
            }
        }
        Start-Sleep -Milliseconds 100
    } while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds)
    $state = if ($targets.Count) { 'present but hidden, minimized, off-screen or unresponsive' } else { 'missing' }
    throw "'$name' is $state after invoking '$id'. Windows: $($records | ConvertTo-Json -Compress -Depth 4)"
}
if ($Capture) { $Window = $Capture }
$nativeWindows = if ($ProcessId) { [PreySense.TestTools.WindowHelper]::FindWindows($ProcessId, '*') }
    else { [PreySense.TestTools.WindowHelper]::FindPreySenseWindows('*') }
$elements = foreach ($nativeWindow in $nativeWindows) {
    if (!$nativeWindow.IsVisible) { continue }
    $element = [System.Windows.Automation.AutomationElement]::FromHandle($nativeWindow.HWnd)
    if ($Window -eq '*' -or $nativeWindow.Title -like "*$Window*" -or
        $element.Current.AutomationId -eq "$Window.Window" -or $element.Current.AutomationId -eq $Window) {
        $element
    }
}
$elements = @($elements)
if ($Window -ne '*') {
    $exact = @($elements | Where-Object { $_.Current.Name -eq $Window -or $_.Current.AutomationId -in @($Window, "$Window.Window") })
    if ($exact.Count) { $elements = $exact }
}

function DescribeElement($element) {
    $current = $element.Current
    $result = [ordered]@{
        Id = $current.AutomationId; Name = $current.Name; Type = $current.ControlType.ProgrammaticName
        Enabled = $current.IsEnabled; Offscreen = $current.IsOffscreen; HasFocus = $current.HasKeyboardFocus
        Hwnd = $current.NativeWindowHandle; ProcessId = $current.ProcessId
        Patterns = @($element.GetSupportedPatterns() | ForEach-Object ProgrammaticName)
    }
    $pattern = $null
    if (!$current.IsPassword -and $element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        $result.Value = $pattern.Current.Value
    }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$pattern)) {
        $result.Value = $pattern.Current.Value
    }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) {
        $result.Toggle = "$($pattern.Current.ToggleState)"
    }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
        $result.Selected = $pattern.Current.IsSelected
    }
    [pscustomobject]$result
}

if ($PSCmdlet.ParameterSetName -eq 'List') {
    ConvertTo-Json -InputObject @($elements | ForEach-Object { DescribeElement $_ }) -Depth 4
    return
}
if (!$elements.Count) { throw 'No matching visible PreySense window. Open the window and check that the shell and application run at compatible integrity levels.' }
$topmostSnapshot = [ordered]@{}
try {
    if ($AlwaysOnTop) {
        if ($elements.Count -ne 1) { throw '-AlwaysOnTop requires a single visible test target. Use -Window to narrow the search.' }
        $targetProcessId = $elements[0].Current.ProcessId
        $targetHandle = [IntPtr]$elements[0].Current.NativeWindowHandle
        $topmostSnapshot.Add($targetHandle, [PreySense.TestTools.WindowHelper]::IsTopmost($targetHandle))
        # Windows raises owned dialogs with their owner. Save their original flags
        # before raising the target and restore owner before descendants.
        $windows = [PreySense.TestTools.WindowHelper]::FindWindows($targetProcessId, '*')
        do {
            $previousCount = $topmostSnapshot.Count
            foreach ($candidate in $windows) {
                if (!$topmostSnapshot.Contains($candidate.HWnd) -and $topmostSnapshot.Contains($candidate.Owner)) {
                    $topmostSnapshot.Add($candidate.HWnd, [PreySense.TestTools.WindowHelper]::IsTopmost($candidate.HWnd))
                }
            }
        } while ($topmostSnapshot.Count -ne $previousCount)
        if (!$topmostSnapshot[$targetHandle] -and ![PreySense.TestTools.WindowHelper]::SetTestTopmost($targetHandle, $true)) {
            throw 'Could not raise the test target. Check process integrity and desktop access.'
        }
    }

    if ($Capture) {
        if ($elements.Count -ne 1) { throw 'Specify one window by its AutomationId or unique title.' }
        $captureArgs = @{
            Hwnd = $elements[0].Current.NativeWindowHandle
            ProcessId = [uint32]$elements[0].Current.ProcessId
            Retries = 3
        }
        if ($OutputPath) { $captureArgs.OutputPath = $OutputPath }
        if ($AllowForegroundFallback -or $AlwaysOnTop) { $captureArgs.AllowForegroundFallback = $true }
        & "$PSScriptRoot\Capture-Window.ps1" @captureArgs
        return
    }
    if ($DumpTree) {
        $tree = foreach ($element in $elements) {
            [pscustomobject]@{
                Window = DescribeElement $element
                Controls = @($element.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                    [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { DescribeElement $_ })
            }
        }
        ConvertTo-Json -InputObject @($tree) -Depth 5
        return
    }

    $id = if ($Inspect) { $Inspect } elseif ($Invoke) { $Invoke } else { $Select }
    $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $id)
    $matches = @(
        foreach ($element in $elements) {
            $element.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition)
        }
    )
    if ($matches.Count -ne 1) { throw "Expected one control with AutomationId '$id', found $($matches.Count). Narrow the search with -Window." }
    $control = $matches[0]
    if ($Invoke) {
        $pattern = $null
        if ($control.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
            $pattern.Invoke()
        } elseif ($control.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
            $pattern.Select()
        } elseif ($control.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) {
            $pattern.Toggle()
        } else {
            throw "Control '$id' does not support Invoke, SelectionItem, or Toggle pattern."
        }
    } elseif ($Select) {
        $expand = $control.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
        $selection = $control.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern)
        $wasCollapsed = $expand.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed
        try {
            if ($wasCollapsed) { $expand.Expand() }
            # Prefer ListItem rows. NameProperty alone can match a nested Text element
            # (ThemeChoice ToString vs display text), which has no SelectionItemPattern.
            $listType = [System.Windows.Automation.PropertyCondition]::new(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::ListItem)
            $item = $null
            foreach ($candidate in @($control.FindAll([System.Windows.Automation.TreeScope]::Descendants, $listType))) {
                $name = $candidate.Current.Name
                if ($name -eq $Option -or $name -like "*Name = $Option,*" -or $name -like "*Name = $Option }") {
                    $item = $candidate
                    break
                }
                $label = $candidate.FindFirst(
                    [System.Windows.Automation.TreeScope]::Children,
                    [System.Windows.Automation.PropertyCondition]::new(
                        [System.Windows.Automation.AutomationElement]::NameProperty, $Option))
                if ($label) { $item = $candidate; break }
            }
            if (!$item) { throw "Option '$Option' was not found." }
            $selPattern = $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
            $selPattern.Select()
            $selected = @()
            for ($attempt = 0; $attempt -lt 5; $attempt++) {
                $selected = @($selection.Current.GetSelection())
                if ($selected.Count -eq 1 -and ($selected[0].Equals($item) -or $selected[0].Current.Name -eq $item.Current.Name)) {
                    break
                }
                Start-Sleep -Milliseconds 30
            }
            $isConfirmed = ($selected.Count -eq 1 -and ($selected[0].Equals($item) -or $selected[0].Current.Name -eq $item.Current.Name)) -or $selPattern.Current.IsSelected
            if (-not $isConfirmed) {
                throw "ComboBox did not report '$Option' as selected."
            }
        } finally {
            if ($wasCollapsed -and $expand.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                $expand.Collapse()
            }
        }
    } else {
        DescribeElement $control | ConvertTo-Json -Depth 4
    }
} finally {
    foreach ($entry in $topmostSnapshot.GetEnumerator()) {
        [uint32]$currentProcessId = 0
        $null = [PreySense.TestTools.WindowHelper]::GetWindowThreadProcessId($entry.Key, [ref]$currentProcessId)
        if ($currentProcessId -eq $targetProcessId -and
            [PreySense.TestTools.WindowHelper]::IsTopmost($entry.Key) -ne $entry.Value -and
            ![PreySense.TestTools.WindowHelper]::SetTestTopmost($entry.Key, $entry.Value)) {
            Write-Warning "Could not restore the original Topmost state of HWND $($entry.Key)."
        }
    }
}
