[CmdletBinding()]
param(
    [string]$RcExe = 'D:\Development\PreySense\publish\rc-validation\PreySense.exe',
    [string]$OutputDirectory = "$PSScriptRoot\..\.artifacts\dev\captures\rc-validation",
    [string]$NavReportPath = '',
    [string]$GameId = 'dev-game-profile'
)

$ErrorActionPreference = 'Stop'
$toolRoot = $PSScriptRoot
$uia = Join-Path $toolRoot 'UiAutomation.ps1'
$navScript = Join-Path $toolRoot 'Test-PreySenseNavigation.ps1'
$capture = Join-Path $toolRoot 'Capture-Window.ps1'

New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
if (!$NavReportPath) { $NavReportPath = Join-Path $OutputDirectory 'navigation-report.json' }
$navOut = Join-Path $OutputDirectory 'nav'
New-Item -ItemType Directory -Path $navOut -Force | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
. (Join-Path $toolRoot 'Init-Tools.ps1')

function Test-DesktopUnlocked {
    $bmp = New-Object System.Drawing.Bitmap 1, 1
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen(0, 0, 0, 0, $bmp.Size)
        return $true
    } catch {
        return $false
    } finally {
        $g.Dispose()
        $bmp.Dispose()
    }
}

function Invoke-Ui([string[]]$Arguments) {
    $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $uia @Arguments 2>&1
    if ($LASTEXITCODE) { throw ($out | Out-String).Trim() }
    $out | Out-String
}

function Get-Win([uint32]$AppPid, [string]$Id) {
    $diag = Invoke-Ui @('-Diagnostic', '-ProcessId', "$AppPid") | ConvertFrom-Json
    $diag.Windows | Where-Object { $_.Id -eq $Id -and $_.Visible } | Select-Object -First 1
}

function Try-Capture([string]$WindowName, [string]$Path, [uint32]$AppPid) {
    try {
        Start-Sleep -Milliseconds 300
        Invoke-Ui @('-Capture', $WindowName, '-OutputPath', $Path, '-AlwaysOnTop', '-ProcessId', "$AppPid") | Out-Null
        return (Test-Path $Path)
    } catch {
        Write-Warning "Capture failed for '$WindowName': $($_.Exception.Message)"
        return $false
    }
}

$desktopUnlocked = Test-DesktopUnlocked
$sha256 = (Get-FileHash $RcExe -Algorithm SHA256).Hash
$gitHead = (git -C (Split-Path -Parent $toolRoot) rev-parse HEAD).Trim()

Get-Process PreySense -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400

$proc = Start-Process -FilePath $RcExe -PassThru -WorkingDirectory (Split-Path -Parent $RcExe)
$appPid = [uint32]$proc.Id

try {
    $deadline = (Get-Date).AddSeconds(12)
    $dash = $null
    while ((Get-Date) -lt $deadline) {
        try { $dash = Get-Win $appPid 'Dashboard.Window'; if ($dash) { break } } catch { }
        Start-Sleep -Milliseconds 100
    }
    if (-not $dash) { throw 'Dashboard did not appear.' }

    $rcReport = [ordered]@{
        Timestamp = (Get-Date).ToString('o')
        Exe = $RcExe
        Sha256 = $sha256
        GitHead = $gitHead
        DesktopUnlocked = $desktopUnlocked
    }

    # 1. Verify GameDiscoveryDialog (PreferredOwnedContentWidth=620 fix)
    Invoke-Ui @('-OpenWindow', 'Games', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 400
    Invoke-Ui @('-Invoke', 'Games.ImportToolbar', '-Window', 'Games', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 250
    # Click Games.ScanFolderMenu in popup
    $procCond = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$appPid)
    $scanItemCond = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'Games.ScanFolderMenu')
    $scanItem = $null
    foreach ($rootChild in [System.Windows.Automation.AutomationElement]::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, $procCond)) {
        $scanItem = $rootChild.FindFirst([System.Windows.Automation.TreeScope]::Subtree, $scanItemCond)
        if ($scanItem -and !$scanItem.Current.IsOffscreen) { break }
    }
    if ($scanItem) {
        $scanItem.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    }
    Start-Sleep -Milliseconds 600
    $gd1 = Get-Win $appPid 'GameDiscovery.Window'
    $gdTree = if ($gd1) { Invoke-Ui @('-DumpTree', '-Window', 'GameDiscovery', '-ProcessId', "$appPid") } else { '' }
    $gdCap1 = if ($gd1) { Try-Capture 'GameDiscovery' (Join-Path $OutputDirectory 'GameDiscovery-Scan.png') $appPid } else { $false }
    if ($gd1) {
        Invoke-Ui @('-CloseWindow', 'GameDiscovery', '-ProcessId', "$appPid") | Out-Null
        Start-Sleep -Milliseconds 300
    }
    # Reopen via Import All Stores (default UiAutomation -OpenWindow GameDiscovery)
    $gd2 = Invoke-Ui @('-OpenWindow', 'GameDiscovery', '-ProcessId', "$appPid") | ConvertFrom-Json
    Start-Sleep -Milliseconds 400
    $gd2Win = Get-Win $appPid 'GameDiscovery.Window'
    $gdCap2 = if ($gd2Win) { Try-Capture 'GameDiscovery' (Join-Path $OutputDirectory 'GameDiscovery-Steam.png') $appPid } else { $false }
    if ($gd2Win) { Invoke-Ui @('-CloseWindow', 'GameDiscovery', '-ProcessId', "$appPid") | Out-Null }
    Invoke-Ui @('-CloseWindow', 'Games', '-ProcessId', "$appPid") | Out-Null

    $rcReport.GameDiscovery = [ordered]@{
        FolderScanWidth = if ($gd1) { $gd1.Bounds.Width } else { 0 }
        FolderScanHeight = if ($gd1) { $gd1.Bounds.Height } else { 0 }
        FolderScanCapture = $gdCap1
        ReopenWidth = if ($gd2Win) { $gd2Win.Bounds.Width } else { 0 }
        ReopenHeight = if ($gd2Win) { $gd2Win.Bounds.Height } else { 0 }
        ReopenCapture = $gdCap2
        HasFoldersList = ($gdTree -match 'GameDiscovery\.FoldersListBox')
        HasCandidatesList = ($gdTree -match 'GameDiscovery\.CandidatesListBox')
        HasConfirmButton = ($gdTree -match 'GameDiscovery\.ConfirmButton')
    }

    # 2. Verify Settings-Light disabled slider thumb & reproduce/test Settings close after theme selection
    Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
    Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Light', '-Window', 'Settings', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 600
    $lightCap = Try-Capture 'Settings' (Join-Path $OutputDirectory 'Settings-Light-RC.png') $appPid
    Invoke-Ui @('-Select', 'Settings.Theme', '-Option', 'Dark', '-Window', 'Settings', '-ProcessId', "$appPid") | Out-Null
    Start-Sleep -Milliseconds 300
    $closeOk = $false
    $closeErr = $null
    try {
        Invoke-Ui @('-CloseWindow', 'Settings', '-ProcessId', "$appPid") | Out-Null
        $closeOk = $true
    } catch {
        $closeErr = $_.Exception.Message
    }
    $rcReport.SettingsLightAndClose = [ordered]@{
        LightCaptured = $lightCap
        CloseAfterThemeSelectOk = $closeOk
        CloseError = $closeErr
    }

    # 3. Re-run Navigation Smoke Test -> NAVIGATION_REPORT.json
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
    }
    $rcReport.NavigationExitCode = $navExit

    $rcJsonPath = Join-Path $OutputDirectory 'rc-validation-summary.json'
    $rcReport | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $rcJsonPath -Encoding UTF8
    Write-Output ($rcReport | ConvertTo-Json -Depth 6)
} finally {
    Get-Process -Id $appPid -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
