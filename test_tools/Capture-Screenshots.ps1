<#
.SYNOPSIS
    Unified, non-disruptive screenshot runner for PreySense.
.DESCRIPTION
    Supports capturing individual or grouped UI scenarios into .artifacts/dev/captures/ (or -OutputDir)
    using an isolated development configuration and PREYSENSE_CAPTURE_SESSION=1 (no auto-hide, no
    animations, no focus stealing). Preserves and restores any existing dev config and external
    running PreySense instance on exit, cancellation, or error.
.EXAMPLE
    .\test_tools\Capture-Screenshots.ps1 -Scenario Fans
    .\test_tools\Capture-Screenshots.ps1 -Scenario Dashboard -Theme Graphite
    .\test_tools\Capture-Screenshots.ps1 -Scenario All -ExecutablePath .\PreySense.Frontend\bin\Release\net10.0-windows\PreySense.exe
#>
[CmdletBinding()]
param(
    [string[]]$Scenario = @('Fans'),
    [ValidateSet('Graphite', 'Dark', 'Light', 'Glass', 'Predator', 'Charcoal', 'Midnight', 'Forest', 'Crimson')]
    [string]$Theme = 'Graphite',
    [string]$ExecutablePath,
    [string]$OutputDir,
    [ValidateSet('Release', 'Debug')]
    [string]$Config = 'Release',
    [switch]$Build,
    [switch]$AllowForegroundFallback,
    [switch]$KeepRunning
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"
. "$PSScriptRoot\ProcessManagement.ps1"
[PreySense.TestTools.WindowHelper]::EnsureDpiAware()

$deskCode = Invoke-OnInteractiveDesktopIfNeeded -ScriptPath $PSCommandPath -BoundParameters $PSBoundParameters
if ($null -ne $deskCode) { exit $deskCode }

$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
if (-not $OutputDir) {
    $OutputDir = Join-Path $repoRoot '.artifacts\dev\captures'
}
$OutputDir = [IO.Path]::GetFullPath($OutputDir)
New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null

# Expand scenario aliases (support comma-separated values too)
$requested = [System.Collections.Generic.List[string]]::new()
foreach ($entry in $Scenario) {
    foreach ($token in ($entry -split ',')) {
        $trimmed = $token.Trim()
        if (-not $trimmed) { continue }
        switch -Regex ($trimmed) {
            '^All$' {
                foreach ($s in @('Dashboard', 'Firmware', 'Software', 'SoftwareCustom', 'AdvancedStageEditor', 'FanSettings', 'Tuning', 'Lighting', 'LightingGallery', 'LightingAnimations', 'Games', 'GameConfig', 'OverlaySettings', 'AppSettings')) {
                    if (-not $requested.Contains($s)) { $requested.Add($s) }
                }
            }
            '^Fans$' {
                foreach ($s in @('Firmware', 'Software', 'SoftwareCustom', 'AdvancedStageEditor')) {
                    if (-not $requested.Contains($s)) { $requested.Add($s) }
                }
            }
            '^LightingStudio$' {
                foreach ($s in @('Lighting', 'LightingStatic', 'LightingGallery', 'LightingAnimations', 'LightingAnimationsEmpty', 'LightingTurboKey', 'LightingCoverLogo')) {
                    if (-not $requested.Contains($s)) { $requested.Add($s) }
                }
            }
            default {
                if (-not $requested.Contains($trimmed)) { $requested.Add($trimmed) }
            }
        }
    }
}

if ($requested.Count -eq 0) {
    throw 'No valid scenarios specified.'
}

# Preflight: interactive desktop access
if (-not [PreySense.TestTools.WindowHelper]::CanReadInputDesktop()) {
    throw 'BLOCKED: Interactive desktop (WinSta0\Default) is not readable from this session.'
}

# Preflight: resolve executable without unnecessary rebuilds
$exePath = Resolve-PreySenseExecutable -RepoRoot $repoRoot -ExplicitPath $ExecutablePath -BuildConfig $Config -ForceBuild:$Build
$exeDir = Split-Path -Parent $exePath
if ($exeDir.StartsWith('D:\Applications\PreySense', [StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to modify configuration in protected installation directory: '$exeDir'"
}
$devConfigPath = Join-Path $exeDir 'preysense.json'
$fixtureExe = Join-Path $PSScriptRoot 'fixtures\DevGame.exe'

function Write-IsolatedCaptureConfig {
    param(
        [int]$FanCustomMethod = 0,
        [bool]$IncludeCustomNativeCurve = $true,
        [bool]$IncludeCustomSoftwareCurve = $true
    )

    $balancedFans = [ordered]@{
        ControlMode = 2
    }
    if ($IncludeCustomSoftwareCurve) {
        # Intentionally distinct from factory-derived defaults: quieter mid-range, then a steeper climb.
        $balancedFans.SoftwareCoolingPoints = @(
            [ordered]@{ CpuTempC = 40; GpuTempC = 38; CoolingPercent = 0; CpuTargetRpm = 0; GpuTargetRpm = 0 },
            [ordered]@{ CpuTempC = 55; GpuTempC = 52; CoolingPercent = 0; CpuTargetRpm = 1200; GpuTargetRpm = 1100 },
            [ordered]@{ CpuTempC = 68; GpuTempC = 64; CoolingPercent = 0; CpuTargetRpm = 2100; GpuTargetRpm = 1950 },
            [ordered]@{ CpuTempC = 78; GpuTempC = 74; CoolingPercent = 0; CpuTargetRpm = 3600; GpuTargetRpm = 3300 },
            [ordered]@{ CpuTempC = 88; GpuTempC = 84; CoolingPercent = 0; CpuTargetRpm = 5200; GpuTargetRpm = 4800 },
            [ordered]@{ CpuTempC = 96; GpuTempC = 92; CoolingPercent = 0; CpuTargetRpm = 6800; GpuTargetRpm = 6400 }
        )
    }
    if ($IncludeCustomNativeCurve) {
        $balancedFans.UnifiedNativePoints = @(
            [ordered]@{ TempC = 48; BoostPercent = 30; TargetRpm = 2000 },
            [ordered]@{ TempC = 56; BoostPercent = 38; TargetRpm = 2600 },
            [ordered]@{ TempC = 64; BoostPercent = 49; TargetRpm = 3300 },
            [ordered]@{ TempC = 72; BoostPercent = 62; TargetRpm = 4200 },
            [ordered]@{ TempC = 80; BoostPercent = 76; TargetRpm = 5200 },
            [ordered]@{ TempC = 88; BoostPercent = 88; TargetRpm = 6000 }
        )
        $balancedFans.NativeStages = @(
            [ordered]@{ CpuRiseC = 48; CpuFallC = 0;  GpuRiseC = 48; GpuFallC = 0;  CpuTargetRpm = 0;    GpuTargetRpm = 0;    TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 56; CpuFallC = 40; GpuRiseC = 56; GpuFallC = 40; CpuTargetRpm = 2000; GpuTargetRpm = 2000; TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 64; CpuFallC = 50; GpuRiseC = 64; GpuFallC = 50; CpuTargetRpm = 2600; GpuTargetRpm = 2600; TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 72; CpuFallC = 58; GpuRiseC = 72; GpuFallC = 58; CpuTargetRpm = 3300; GpuTargetRpm = 3300; TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 80; CpuFallC = 66; GpuRiseC = 80; GpuFallC = 66; CpuTargetRpm = 4200; GpuTargetRpm = 4200; TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 88; CpuFallC = 74; GpuRiseC = 88; GpuFallC = 74; CpuTargetRpm = 5200; GpuTargetRpm = 5200; TransitionCounter = 3; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 127; CpuFallC = 82; GpuRiseC = 127; GpuFallC = 82; CpuTargetRpm = 6000; GpuTargetRpm = 6000; TransitionCounter = 0; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 127; CpuFallC = 127; GpuRiseC = 127; GpuFallC = 127; CpuTargetRpm = 6000; GpuTargetRpm = 6000; TransitionCounter = 0; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 127; CpuFallC = 127; GpuRiseC = 127; GpuFallC = 127; CpuTargetRpm = 6000; GpuTargetRpm = 6000; TransitionCounter = 0; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 127; CpuFallC = 127; GpuRiseC = 127; GpuFallC = 127; CpuTargetRpm = 6000; GpuTargetRpm = 6000; TransitionCounter = 0; FilterEnabled = $true },
            [ordered]@{ CpuRiseC = 127; CpuFallC = 127; GpuRiseC = 127; GpuFallC = 127; CpuTargetRpm = 6000; GpuTargetRpm = 6000; TransitionCounter = 0; FilterEnabled = $true }
        )
    }

    $gamesProfiles = @()
    $scanDirs = @()
    if (Test-Path -LiteralPath $fixtureExe -PathType Leaf) {
        $scanDirs = @((Split-Path -Parent $fixtureExe))
        $gamesProfiles = @(
            [ordered]@{
                Id = 'dev-game-profile'
                DisplayName = 'Dev Game Fixture'
                ExecutablePath = $fixtureExe
                PowerMode = 5
                Enabled = $true
                ApplyCpuLimits = $false
                ApplyGpuLimits = $false
                ApplyCpuBoost = $false
                ApplyFanOverride = $false
                FanMode = 0
                RuntimeExecutables = @()
            }
        )
    }

    $cfg = [ordered]@{
        SchemaVersion = 4
        General = [ordered]@{
            Language = 'en-US'
            Theme = $Theme
        }
        Session = [ordered]@{
            DesiredMode = 1
        }
        Fans = [ordered]@{
            CustomMethod = $FanCustomMethod
            HysteresisCelsius = 3
            DecreaseDelaySeconds = 0
            Balanced = $balancedFans
        }
        Games = [ordered]@{
            Enabled = $true
            ScanDirectories = $scanDirs
            ArtworkCacheEnabled = $true
            Profiles = $gamesProfiles
        }
        Lighting = [ordered]@{
            ModeBrightness = 100
            Keyboard = [ordered]@{
                Brightness = 100
                Speed = 60
                BacklightTimeoutSeconds = 30
                EffectTag = 'RS:nitro-aurora'
                SelectedColorHex = '#00AEC7'
                SecondaryColorHex = '#FF0080'
                Zone1ColorHex = '#00AEC7'
                Zone2ColorHex = '#00E5FF'
                Zone3ColorHex = '#FF0080'
                Zone4ColorHex = '#7C3AED'
            }
        }
    }

    $cfg | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $devConfigPath -Encoding UTF8
}

function Invoke-UiaTool([string[]]$Arguments, [uint32]$TargetPid) {
    $uiaScript = Join-Path $PSScriptRoot 'UiAutomation.ps1'
    $allArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $uiaScript) + $Arguments + @('-ProcessId', [string]$TargetPid)
    $out = & powershell @allArgs 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw ($out | Out-String).Trim()
    }
    $text = ($out | Where-Object { $_ -is [string] -or $_.GetType().Name -eq 'String' } | Out-String).Trim()
    return $text
}

function Wait-ControlReady([IntPtr]$Hwnd, [string]$AutomationId, [int]$TimeoutMs = 4000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $cond = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $AutomationId)
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
        if ($root) {
            $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
            if ($el -and -not $el.Current.IsOffscreen) {
                return $el
            }
        }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

function Wait-FansTelemetryReady([IntPtr]$Hwnd, [int]$TimeoutMs = 3500) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $textCond = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::Text)
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
        if ($root) {
            $texts = @($root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $textCond) | ForEach-Object { $_.Current.Name })
            $hasTemp = @($texts | Where-Object { $_ -match '^\d+°C$' }).Count -ge 2
            $hasRpm = @($texts | Where-Object { $_ -match '^[1-9]\d*\s*RPM$' }).Count -ge 1
            if ($hasTemp -and ($hasRpm -or $sw.ElapsedMilliseconds -ge 1500)) {
                return
            }
        }
        Start-Sleep -Milliseconds 150
    }
}

function Invoke-Element([System.Windows.Automation.AutomationElement]$Element) {
    $p = $null
    if ($Element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) {
        $p.Invoke(); return
    }
    if ($Element.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) {
        $p.Select(); return
    }
    if ($Element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$p)) {
        $p.Toggle(); return
    }
    if ($Element.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$p)) {
        $p.Expand(); return
    }
    throw "Element '$($Element.Current.AutomationId)' does not support Invoke/SelectionItem/Toggle/ExpandCollapse."
}

$scenarioFileMap = @{
    Dashboard           = 'Dashboard.png'
    Firmware            = 'Fans-Firmware.png'
    Software            = 'Fans-Software.png'
    SoftwareCustom      = 'Fans-Software-Custom.png'
    AdvancedStageEditor = 'Fans-Advanced-Stage-Editor.png'
    FanSettings         = 'Fans-Settings.png'
    Tuning                  = 'Tuning.png'
    Lighting                = 'Lighting.png'
    LightingStatic          = 'Lighting-Static.png'
    LightingGallery         = 'Lighting-Gallery.png'
    LightingAnimations      = 'Lighting-Animations.png'
    LightingAnimationsEmpty = 'Lighting-Animations-Empty.png'
    LightingTurboKey        = 'Lighting-Turbo-Key.png'
    LightingCoverLogo       = 'Lighting-Cover-Logo.png'
    Games                   = 'Games.png'
    GameLauncher        = 'Game-Launcher.png'
    GameConfig          = 'Game-Configuration.png'
    OverlaySettings     = 'Overlay-Settings.png'
    AppSettings         = 'Settings.png'
}

$results = [System.Collections.Generic.List[PSCustomObject]]::new()
$activePid = [uint32]0
$currentProfileKind = ''

try {
    function Start-IsolatedSession([string]$ProfileKind) {
        if ($script:currentProfileKind -eq $ProfileKind -and $script:activePid -ne 0) {
            $p = Get-Process -Id $script:activePid -ErrorAction SilentlyContinue
            if ($p -and -not $p.HasExited) { return }
        }

        if ($ProfileKind -eq 'FactoryNative') {
            Write-IsolatedCaptureConfig -FanCustomMethod 1 -IncludeCustomNativeCurve $false
        } elseif ($ProfileKind -eq 'FactorySoftware') {
            Write-IsolatedCaptureConfig -FanCustomMethod 0 -IncludeCustomNativeCurve $false -IncludeCustomSoftwareCurve $false
        } elseif ($ProfileKind -eq 'CustomFirmware') {
            Write-IsolatedCaptureConfig -FanCustomMethod 1 -IncludeCustomNativeCurve $true
        } else {
            Write-IsolatedCaptureConfig -FanCustomMethod 0 -IncludeCustomNativeCurve $true
        }

        $launched = Start-OrReusePreySense -ExecutablePath $exePath -CaptureSession -TimeoutSeconds 12
        $script:activePid = [uint32]$launched.ProcessId
        $script:currentProfileKind = $ProfileKind
        Start-Sleep -Milliseconds 350
    }

    foreach ($sc in $requested) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $fileName = if ($scenarioFileMap.ContainsKey($sc)) { $scenarioFileMap[$sc] } else { "$sc.png" }
        $outPath = Join-Path $OutputDir $fileName
        $status = 'FAIL'
        $detail = ''
        $capInfo = $null

        try {
            switch ($sc) {
                'AdvancedStageEditor' {
                    Start-IsolatedSession 'FactoryNative'
                    $fansWin = Invoke-UiaTool @('-OpenWindow', 'Fans') $activePid | ConvertFrom-Json
                    $fansHwnd = [IntPtr]$fansWin.Hwnd
                    $customOpt = Wait-ControlReady $fansHwnd 'Fans.CustomOption'
                    if ($customOpt) {
                        $sel = $null
                        if ($customOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                            $sel.Select()
                            Start-Sleep -Milliseconds 250
                        }
                    }
                    $fwOptDirect = Wait-ControlReady $fansHwnd 'Fans.NativeEcMethodOption' 400
                    $needsMethodSwitch = $true
                    if ($fwOptDirect) {
                        $selCheck = $null
                        if ($fwOptDirect.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selCheck) -and $selCheck.Current.IsSelected) {
                            $needsMethodSwitch = $false
                        }
                    }
                    if ($needsMethodSwitch) {
                        $expander = Wait-ControlReady $fansHwnd 'Fans.ExpanderSettings'
                        if ($expander) {
                            $ec = $null
                            if ($expander.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$ec)) {
                                if ($ec.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                    $ec.Expand()
                                    Start-Sleep -Milliseconds 150
                                }
                            }
                            $fwOpt = Wait-ControlReady $fansHwnd 'Fans.NativeEcMethodOption' 1500
                            if (-not $fwOpt -or -not $fwOpt.Current.IsEnabled) {
                                throw 'BLOCKED: Fans.NativeEcMethodOption is unavailable or disabled on this hardware/build.'
                            }
                            $sel = $null
                            if ($fwOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                                $sel.Select()
                                Start-Sleep -Milliseconds 250
                            }
                            if ($ec -and $ec.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                $ec.Collapse()
                                Start-Sleep -Milliseconds 200
                            }
                        }
                    }
                    $advBtn = Wait-ControlReady $fansHwnd 'Fans.OpenNativeAdvancedButton' 6000
                    if (-not $advBtn -or -not $advBtn.Current.IsEnabled) {
                        throw 'BLOCKED: Fans.OpenNativeAdvancedButton is unavailable or disabled on this hardware/build.'
                    }
                    $advWin = Invoke-UiaTool @('-OpenWindow', 'AdvancedStageEditor') $activePid | ConvertFrom-Json
                    Start-Sleep -Milliseconds 350
                    $capArgs = @{ Hwnd = [long]$advWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'AdvancedStageEditor') $activePid
                    $null = Invoke-UiaTool @('-CloseWindow', 'Fans') $activePid
                }
                'Firmware' {
                    Start-IsolatedSession 'CustomFirmware'
                    $fansWin = Invoke-UiaTool @('-OpenWindow', 'Fans') $activePid | ConvertFrom-Json
                    $fansHwnd = [IntPtr]$fansWin.Hwnd
                    $customOpt = Wait-ControlReady $fansHwnd 'Fans.CustomOption'
                    if ($customOpt) {
                        $sel = $null
                        if ($customOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                            $sel.Select()
                            Start-Sleep -Milliseconds 250
                        }
                    }
                    $fwOptDirect = Wait-ControlReady $fansHwnd 'Fans.NativeEcMethodOption' 400
                    $needsMethodSwitch = $true
                    if ($fwOptDirect) {
                        $selCheck = $null
                        if ($fwOptDirect.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selCheck) -and $selCheck.Current.IsSelected) {
                            $needsMethodSwitch = $false
                        }
                    }
                    if ($needsMethodSwitch) {
                        $expander = Wait-ControlReady $fansHwnd 'Fans.ExpanderSettings'
                        if ($expander) {
                            $ec = $null
                            if ($expander.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$ec)) {
                                if ($ec.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                    $ec.Expand()
                                    Start-Sleep -Milliseconds 150
                                }
                            }
                            $fwOpt = Wait-ControlReady $fansHwnd 'Fans.NativeEcMethodOption' 1500
                            if (-not $fwOpt -or -not $fwOpt.Current.IsEnabled) {
                                throw 'BLOCKED: Fans.NativeEcMethodOption is unavailable or disabled on this hardware/build.'
                            }
                            $sel = $null
                            if ($fwOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                                $sel.Select()
                                Start-Sleep -Milliseconds 250
                            }
                            if ($ec -and $ec.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                $ec.Collapse()
                                Start-Sleep -Milliseconds 200
                            }
                        }
                    }
                    Wait-FansTelemetryReady $fansHwnd
                    Start-Sleep -Milliseconds 200
                    $capArgs = @{ Hwnd = [long]$fansWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 4 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'Fans') $activePid
                }
                { $_ -in 'Software', 'SoftwareCustom' } {
                    if ($sc -eq 'Software') { Start-IsolatedSession 'FactorySoftware' }
                    else { Start-IsolatedSession 'CustomSoftware' }
                    $fansWin = Invoke-UiaTool @('-OpenWindow', 'Fans') $activePid | ConvertFrom-Json
                    $fansHwnd = [IntPtr]$fansWin.Hwnd
                    $customOpt = Wait-ControlReady $fansHwnd 'Fans.CustomOption'
                    if ($customOpt) {
                        $sel = $null
                        if ($customOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                            $sel.Select()
                            Start-Sleep -Milliseconds 250
                        }
                    }
                    $swOptDirect = Wait-ControlReady $fansHwnd 'Fans.SoftwareMethodOption' 400
                    $needsMethodSwitch = $true
                    if ($swOptDirect) {
                        $selCheck = $null
                        if ($swOptDirect.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selCheck) -and $selCheck.Current.IsSelected) {
                            $needsMethodSwitch = $false
                        }
                    }
                    if ($needsMethodSwitch) {
                        $expander = Wait-ControlReady $fansHwnd 'Fans.ExpanderSettings'
                        if ($expander) {
                            $ec = $null
                            if ($expander.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$ec)) {
                                if ($ec.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                    $ec.Expand()
                                    Start-Sleep -Milliseconds 150
                                }
                            }
                            $swOpt = Wait-ControlReady $fansHwnd 'Fans.SoftwareMethodOption' 1500
                            if ($swOpt -and $swOpt.Current.IsEnabled) {
                                $sel = $null
                                if ($swOpt.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$sel) -and -not $sel.Current.IsSelected) {
                                    $sel.Select()
                                    Start-Sleep -Milliseconds 250
                                }
                            }
                            if ($ec -and $ec.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Collapsed) {
                                $ec.Collapse()
                                Start-Sleep -Milliseconds 200
                            }
                        }
                    }
                    if ($sc -eq 'Software') {
                        # Guarantee factory-derived defaults for the published Software screenshot.
                        $root = [System.Windows.Automation.AutomationElement]::FromHandle($fansHwnd)
                        $btnCond = New-Object System.Windows.Automation.AndCondition(
                            (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)),
                            (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, 'Reset')))
                        $resetBtn = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $btnCond)
                        if (-not $resetBtn -or -not $resetBtn.Current.IsEnabled) {
                            throw 'BLOCKED: Reset button unavailable while capturing default Software curve.'
                        }
                        $inv = $null
                        if (-not $resetBtn.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$inv)) {
                            throw 'BLOCKED: Reset button is not invokable.'
                        }
                        $inv.Invoke()
                        Start-Sleep -Milliseconds 700
                    }
                    Wait-FansTelemetryReady $fansHwnd
                    Start-Sleep -Milliseconds 200
                    $capArgs = @{ Hwnd = [long]$fansWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 4 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'Fans') $activePid
                }
                'FanSettings' {
                    Start-IsolatedSession 'CustomSoftware'
                    $fansWin = Invoke-UiaTool @('-OpenWindow', 'Fans') $activePid | ConvertFrom-Json
                    $fansHwnd = [IntPtr]$fansWin.Hwnd
                    $expander = Wait-ControlReady $fansHwnd 'Fans.ExpanderSettings'
                    if ($expander) {
                        $ec = $null
                        if ($expander.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$ec)) {
                            $ec.Expand()
                            Start-Sleep -Milliseconds 250
                        }
                    }
                    $capArgs = @{ Hwnd = [long]$fansWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'Fans') $activePid
                }
                'Dashboard' {
                    Start-IsolatedSession 'CustomSoftware'
                    $dashWin = Invoke-UiaTool @('-OpenWindow', 'Dashboard') $activePid | ConvertFrom-Json
                    Start-Sleep -Milliseconds 300
                    $capArgs = @{ Hwnd = [long]$dashWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                }
                { $_ -in 'Lighting', 'LightingStatic', 'LightingGallery', 'LightingAnimations', 'LightingAnimationsEmpty' } {
                    $animDir = Join-Path $exeDir 'lighting\animations'
                    if ($sc -eq 'LightingAnimationsEmpty' -and (Test-Path -LiteralPath $animDir)) {
                        Get-ChildItem -LiteralPath $animDir -Filter '*.json' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
                    }
                    Start-IsolatedSession 'CustomSoftware'
                    $litWin = Invoke-UiaTool @('-OpenWindow', 'Lighting') $activePid | ConvertFrom-Json
                    $litHwnd = [IntPtr]$litWin.Hwnd
                    $tabId = switch ($sc) {
                        'LightingGallery'         { 'Lighting.TabGallery' }
                        'LightingAnimations'      { 'Lighting.TabAnimations' }
                        'LightingAnimationsEmpty' { 'Lighting.TabAnimations' }
                        default                   { 'Lighting.TabLighting' }
                    }
                    $tabEl = Wait-ControlReady $litHwnd $tabId 2500
                    if ($tabEl) {
                        Invoke-Element $tabEl
                        if ($sc -eq 'LightingStatic') {
                            $null = Invoke-UiaTool @('-Select', 'Lighting.ComboSoftwareSelect', '-Option', 'Static Color', '-Window', 'Lighting') $activePid
                            Start-Sleep -Milliseconds 300
                        }
                        if ($sc -eq 'LightingAnimations') {
                            $starterBtn = Wait-ControlReady $litHwnd 'Lighting.AnimEmptyStarter' 600
                            if ($starterBtn) {
                                Invoke-Element $starterBtn
                                Start-Sleep -Milliseconds 250
                                $firstStarter = $null
                                $popupRoot = [System.Windows.Automation.AutomationElement]::RootElement
                                $pidCond = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$activePid)
                                $menuItemCond = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem)
                                $both = [System.Windows.Automation.AndCondition]::new($pidCond, $menuItemCond)
                                $firstStarter = $popupRoot.FindFirst([System.Windows.Automation.TreeScope]::Subtree, $both)
                                if ($firstStarter) {
                                    Invoke-Element $firstStarter
                                    Start-Sleep -Milliseconds 250
                                }
                            }
                            $emptyNew = Wait-ControlReady $litHwnd 'Lighting.AnimEmptyNew' 300
                            if ($emptyNew) {
                                Invoke-Element $emptyNew
                                Start-Sleep -Milliseconds 200
                                $addFrame = Wait-ControlReady $litHwnd 'Lighting.AnimNewFrame' 1000
                                if ($addFrame) {
                                    Invoke-Element $addFrame
                                    Start-Sleep -Milliseconds 150
                                    Invoke-Element $addFrame
                                    Start-Sleep -Milliseconds 150
                                }
                            }
                        }
                        $readyId = switch ($sc) {
                            'LightingGallery'         { 'Lighting.GallerySearchBox' }
                            'LightingAnimations'      { 'Lighting.AnimPicker' }
                            'LightingAnimationsEmpty' { 'Lighting.AnimPicker' }
                            default                   { 'Lighting.ComboSoftwareSelect' }
                        }
                        $null = Wait-ControlReady $litHwnd $readyId 2500
                        Start-Sleep -Milliseconds 450
                    } elseif ($sc -ne 'Lighting') {
                        throw "BLOCKED: '$tabId' is unavailable for the active lighting device."
                    } else {
                        Start-Sleep -Milliseconds 350
                    }
                    $capArgs = @{ Hwnd = [long]$litWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'Lighting') $activePid
                }
                { $_ -in 'LightingTurboKey', 'LightingCoverLogo' } {
                    Start-IsolatedSession 'CustomSoftware'
                    $litWin = Invoke-UiaTool @('-OpenWindow', 'Lighting') $activePid | ConvertFrom-Json
                    $litHwnd = [IntPtr]$litWin.Hwnd
                    $targetName = if ($sc -eq 'LightingTurboKey') { 'Turbo Key' } else { 'Cover Logo' }
                    $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($litHwnd)
                    $all = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Subtree, [System.Windows.Automation.Condition]::TrueCondition)
                    $devBtn = $null
                    foreach ($el in $all) {
                        $aid = $el.Current.AutomationId
                        $nm = $el.Current.Name
                        if ($aid -and $aid.StartsWith('Lighting.Device.', [StringComparison]::Ordinal) -and $nm -and $nm.IndexOf($targetName, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                            $devBtn = $el
                            break
                        }
                    }
                    if (-not $devBtn) {
                        $null = Invoke-UiaTool @('-CloseWindow', 'Lighting') $activePid
                        throw "BLOCKED: Secondary lighting device tab '$targetName' was not found on this machine."
                    }
                    Invoke-Element $devBtn
                    $null = Wait-ControlReady $litHwnd 'Lighting.ComboSecondaryMode' 2500
                    $null = Invoke-UiaTool @('-Select', 'Lighting.ComboSecondaryMode', '-Option', 'Static', '-Window', 'Lighting') $activePid
                    Start-Sleep -Milliseconds 450
                    $capArgs = @{ Hwnd = [long]$litWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'Lighting') $activePid
                }
                'GameLauncher' {
                    throw 'BLOCKED: GameLauncher (QuickGaming) requires global Predator Key + G hotkey in an interactive desktop session.'
                }
                'GameConfig' {
                    Start-IsolatedSession 'CustomSoftware'
                    $null = Invoke-UiaTool @('-OpenWindow', 'Games') $activePid | ConvertFrom-Json
                    $gcWin = Invoke-UiaTool @('-OpenWindow', 'GameConfiguration', '-NavigationId', 'Games.Configure.dev-game-profile') $activePid | ConvertFrom-Json
                    Start-Sleep -Milliseconds 300
                    $capArgs = @{ Hwnd = [long]$gcWin.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', 'GameConfiguration') $activePid
                    $null = Invoke-UiaTool @('-CloseWindow', 'Games') $activePid
                }
                default {
                    $navName = switch ($sc) {
                        'AppSettings' { 'Settings' }
                        'OverlaySettings' { 'Overlay' }
                        default { $sc }
                    }
                    Start-IsolatedSession 'CustomSoftware'
                    $win = Invoke-UiaTool @('-OpenWindow', $navName) $activePid | ConvertFrom-Json
                    Start-Sleep -Milliseconds 300
                    $capArgs = @{ Hwnd = [long]$win.Hwnd; ProcessId = $activePid; OutputPath = $outPath; Retries = 3 }
                    if ($AllowForegroundFallback) { $capArgs.AllowForegroundFallback = $true }
                    $capInfo = (& "$PSScriptRoot\Capture-Window.ps1" @capArgs) | Select-Object -First 1
                    $null = Invoke-UiaTool @('-CloseWindow', $navName) $activePid
                }
            }

            if ($capInfo -and (Test-Path -LiteralPath $outPath -PathType Leaf)) {
                $status = 'PASS'
                $detail = "$($capInfo.Width)x$($capInfo.Height) via $($capInfo.Method)"
            } else {
                $status = 'FAIL'
                $detail = 'Capture did not produce an output file.'
            }
        } catch {
            $msg = $_.Exception.Message
            $status = if ($msg -match 'BLOCKED:') { 'BLOCKED' } else { 'FAIL' }
            $detail = $msg
        }

        $results.Add([PSCustomObject]@{
            Scenario   = $sc
            Status     = $status
            OutputPath = if ($status -eq 'PASS') { $outPath } else { $null }
            Width      = if ($capInfo) { $capInfo.Width } else { 0 }
            Height     = if ($capInfo) { $capInfo.Height } else { 0 }
            Method     = if ($capInfo) { $capInfo.Method } else { $null }
            DurationMs = [int]$sw.ElapsedMilliseconds
            Detail     = $detail
        })
    }
} finally {
    if (-not $KeepRunning -and $activePid -ne 0) {
        Stop-PreySenseGracefully
    }
}

$reportPath = Join-Path $OutputDir 'capture-report.json'
[pscustomobject]@{
    GeneratedUtc   = [DateTime]::UtcNow.ToString('o')
    ExecutablePath = $exePath
    Theme          = $Theme
    Results        = @($results)
} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $reportPath -Encoding UTF8

$results | Select-Object Scenario, Status, Width, Height, Method, DurationMs, OutputPath | Format-Table -AutoSize

if (@($results | Where-Object Status -eq 'FAIL').Count -gt 0) {
    exit 1
}
if (@($results | Where-Object Status -eq 'BLOCKED').Count -gt 0 -and @($results | Where-Object Status -eq 'PASS').Count -eq 0) {
    exit 2
}
