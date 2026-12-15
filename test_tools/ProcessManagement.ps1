<#
.SYNOPSIS
    Shared process-management and interactive-desktop lifecycle helpers for test_tools.
#>

function Invoke-OnInteractiveDesktopIfNeeded {
    param(
        [Parameter(Mandatory)][string]$ScriptPath,
        [hashtable]$BoundParameters,
        [int]$TimeoutMs = 180000
    )

    $desk = [PreySense.TestTools.WindowHelper]::GetCurrentDesktopName()
    if ($desk -eq 'Default' -or $env:PREYSENSE_ON_INTERACTIVE_DESKTOP -eq '1') {
        return $null
    }

    $logFile = [IO.Path]::Combine([IO.Path]::GetTempPath(), "preysense_desk_$([Guid]::NewGuid().ToString('N')).log")
    $paramParts = [System.Collections.Generic.List[string]]::new()
    if ($BoundParameters) {
        foreach ($kvp in $BoundParameters.GetEnumerator()) {
            $k = $kvp.Key
            $v = $kvp.Value
            if ($v -is [switch] -or $v -is [bool]) {
                if ($v) { $paramParts.Add("-$k") }
            } elseif ($v -is [System.Array]) {
                $joined = ($v | ForEach-Object { "'" + ($_ -replace "'", "''") + "'" }) -join ','
                $paramParts.Add("-$k @($joined)")
            } elseif ($null -ne $v -and "$v" -ne '') {
                $escapedVal = "$v" -replace "'", "''"
                $paramParts.Add("-$k '$escapedVal'")
            }
        }
    }

    $escapedScript = $ScriptPath -replace "'", "''"
    $escapedLog = $logFile -replace "'", "''"
    $inner = @"
`$ErrorActionPreference = 'Stop'
`$exitCode = 0
try {
    & '$escapedScript' $($paramParts -join ' ') *>&1 | Out-File -FilePath '$escapedLog' -Encoding utf8
    if (`$null -ne `$LASTEXITCODE -and `$LASTEXITCODE -ne 0) { `$exitCode = `$LASTEXITCODE }
} catch {
    `$_ | Out-String | Out-File -FilePath '$escapedLog' -Append -Encoding utf8
    `$exitCode = 1
}
exit `$exitCode
"@
    $encodedCmd = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($inner))
    $psArgs = "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $encodedCmd"

    $shell = (Get-Process -Id $PID).Path
    $prevFlag = $env:PREYSENSE_ON_INTERACTIVE_DESKTOP
    try {
        $env:PREYSENSE_ON_INTERACTIVE_DESKTOP = '1'
        $code = [PreySense.TestTools.WindowHelper]::RunOnInteractiveDesktopAndWait(
            $shell,
            $psArgs,
            (Split-Path -Parent $ScriptPath),
            $TimeoutMs)
        if (Test-Path -LiteralPath $logFile -PathType Leaf) {
            Get-Content -LiteralPath $logFile | ForEach-Object { Write-Host $_ }
        }
        return [int]$code
    } finally {
        if ($null -eq $prevFlag) {
            Remove-Item Env:PREYSENSE_ON_INTERACTIVE_DESKTOP -ErrorAction SilentlyContinue
        } else {
            $env:PREYSENSE_ON_INTERACTIVE_DESKTOP = $prevFlag
        }
        Remove-Item -LiteralPath $logFile -Force -ErrorAction SilentlyContinue
    }
}

function Stop-PreySenseGracefully {
    param(
        [int]$GracefulTimeoutSeconds = 2,
        [switch]$RequireGracefulExit
    )

    $procs = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
    if ($procs.Count -eq 0) { return }

    Write-Host "[*] Closing $($procs.Count) running PreySense instance(s) gracefully..." -ForegroundColor Gray

    # MainWindow.OnClosing cancels non-explicit closes and only hides to tray, so CloseMainWindow()
    # never shuts the process down. Prefer Settings -> Quit PreySense (sets _isExplicitExit).
    $quitInvoked = $false
    try {
        Add-Type -AssemblyName UIAutomationClient -ErrorAction Stop
        Add-Type -AssemblyName UIAutomationTypes -ErrorAction Stop
        $root = [System.Windows.Automation.AutomationElement]::RootElement
        $pidCondition = New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$procs[0].Id)
        $procRoot = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $pidCondition)
        if ($null -eq $procRoot) {
            $procRoot = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $pidCondition)
        }
        if ($null -ne $procRoot) {
            function Find-ByAutomationId([System.Windows.Automation.AutomationElement]$scope, [string]$id) {
                $cond = New-Object System.Windows.Automation.PropertyCondition(
                    [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $id)
                $ownedControl = [System.Windows.Automation.AndCondition]::new($pidCondition, $cond)
                return $scope.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $ownedControl)
            }
            # Restore/show dashboard if needed, open Settings, then Quit.
            $settingsBtn = Find-ByAutomationId $procRoot 'BtnSettings'
            if ($null -ne $settingsBtn) {
                $inv = $settingsBtn.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
                $inv.Invoke()
                Start-Sleep -Milliseconds 400
                $quitBtn = Find-ByAutomationId $root 'BtnSettingsQuit'
                if ($null -eq $quitBtn) { $quitBtn = Find-ByAutomationId $procRoot 'BtnSettingsQuit' }
                if ($null -ne $quitBtn) {
                    $qinv = $quitBtn.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
                    $qinv.Invoke()
                    $quitInvoked = $true
                    Write-Host "[*] Invoked Settings Quit (explicit exit)." -ForegroundColor Gray
                }
            }
        }
    } catch {
        Write-Host "[!] Settings Quit automation failed: $($_.Exception.Message)" -ForegroundColor Yellow
    }

    if (-not $quitInvoked) {
        foreach ($p in $procs) {
            try {
                if (-not $p.HasExited) {
                    $null = $p.CloseMainWindow()
                }
            } catch { }
        }
    }

    $deadline = [DateTime]::UtcNow.AddSeconds($GracefulTimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        $remaining = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
        if ($remaining.Count -eq 0) {
            Write-Host "[OK] Running PreySense instance(s) exited cleanly." -ForegroundColor Yellow
            return
        }
        Start-Sleep -Milliseconds 150
    }

    $remaining = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
    if ($remaining.Count -gt 0) {
        if ($RequireGracefulExit) {
            throw "PreySense did not exit gracefully within ${GracefulTimeoutSeconds}s."
        }
        Write-Host "[!] Graceful exit timed out after ${GracefulTimeoutSeconds}s; stopping remaining process(es)..." -ForegroundColor Yellow
        $remaining | Stop-Process -Force -ErrorAction SilentlyContinue
        $killDeadline = [DateTime]::UtcNow.AddSeconds(3)
        while ([DateTime]::UtcNow -lt $killDeadline) {
            if (@(Get-Process -Name PreySense -ErrorAction SilentlyContinue).Count -eq 0) { break }
            Start-Sleep -Milliseconds 100
        }
    }
}

function Resolve-PreySenseExecutable {
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [string]$ExplicitPath,
        [ValidateSet('Release', 'Debug')][string]$BuildConfig = 'Release',
        [switch]$ForceBuild
    )

    if ($ExplicitPath) {
        $full = [IO.Path]::GetFullPath($ExplicitPath)
        if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
            throw "ExecutablePath not found: '$full'"
        }
        return $full
    }

    $candidates = @(
        (Join-Path $RepoRoot "PreySense.Frontend\bin\$BuildConfig\net10.0-windows\PreySense.exe"),
        (Join-Path $RepoRoot 'PreySense.Frontend\bin\Release\net10.0-windows\PreySense.exe'),
        (Join-Path $RepoRoot 'PreySense.Frontend\bin\Debug\net10.0-windows\PreySense.exe')
    )

    if (-not $ForceBuild) {
        foreach ($c in $candidates) {
            if (Test-Path -LiteralPath $c -PathType Leaf) {
                return [IO.Path]::GetFullPath($c)
            }
        }
    }

    Write-Host "[*] Building PreySense.Frontend ($BuildConfig)..." -ForegroundColor Gray
    & dotnet build (Join-Path $RepoRoot 'PreySense.slnx') -c $BuildConfig --nologo | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "Build failed with exit code $LASTEXITCODE."
    }

    $built = Join-Path $RepoRoot "PreySense.Frontend\bin\$BuildConfig\net10.0-windows\PreySense.exe"
    if (-not (Test-Path -LiteralPath $built -PathType Leaf)) {
        throw "Build succeeded but executable not found at '$built'."
    }
    return [IO.Path]::GetFullPath($built)
}

function Start-OrReusePreySense {
    param(
        [Parameter(Mandatory)][string]$ExecutablePath,
        [switch]$ReuseExisting,
        [switch]$CaptureSession,
        [int]$TimeoutSeconds = 12
    )

    $exePath = [IO.Path]::GetFullPath($ExecutablePath)
    $binDir = Split-Path -Parent $exePath
    if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
        throw "Executable not found at: $exePath"
    }

    $running = @(Get-Process -Name PreySense -ErrorAction SilentlyContinue)
    if ($ReuseExisting -and $running.Count -eq 1) {
        $existingPath = $null
        try { $existingPath = [IO.Path]::GetFullPath($running[0].MainModule.FileName) } catch { }
        if ($existingPath -and [string]::Equals($existingPath, $exePath, [StringComparison]::OrdinalIgnoreCase)) {
            $existingWins = @([PreySense.TestTools.WindowHelper]::FindWindows([uint32]$running[0].Id, '*') | Where-Object {
                $_.Title -eq 'PreySense' -and -not $_.IsHung
            })
            if ($existingWins.Count -gt 0) {
                $w = $existingWins[0]
                Write-Host "[OK] Reusing running PreySense instance (PID $($w.ProcessId), HWND $($w.HWnd))." -ForegroundColor Green
                return [PSCustomObject]@{
                    ProcessId      = $w.ProcessId
                    HWnd           = $w.HWnd
                    Title          = $w.Title
                    Width          = $w.Width
                    Height         = $w.Height
                    Left           = $w.Left
                    Top            = $w.Top
                    ClassName      = $w.ClassName
                    ExecutablePath = $exePath
                    Reused         = $true
                }
            }
        }
    }

    if ($running.Count -gt 0) {
        Stop-PreySenseGracefully
    }

    if (Test-Path -LiteralPath $binDir) {
        Get-ChildItem -Path $binDir -Filter 'crash*.log' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    }

    Write-Host "[*] Launching $exePath on interactive desktop..." -ForegroundColor Gray
    $prevCaptureSession = $env:PREYSENSE_CAPTURE_SESSION
    try {
        if ($CaptureSession) { $env:PREYSENSE_CAPTURE_SESSION = '1' }
        $launchedPid = [PreySense.TestTools.WindowHelper]::LaunchOnInteractiveDesktop($exePath, '')
    } finally {
        if ($CaptureSession) {
            if ($null -eq $prevCaptureSession) {
                Remove-Item Env:PREYSENSE_CAPTURE_SESSION -ErrorAction SilentlyContinue
            } else {
                $env:PREYSENSE_CAPTURE_SESSION = $prevCaptureSession
            }
        }
    }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $foundWindow = $null
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        $proc = Get-Process -Id $launchedPid -ErrorAction SilentlyContinue
        if (-not $proc -or $proc.HasExited) {
            $crashText = ''
            if (Test-Path "$binDir\crash.log") {
                $crashText = "`n--- crash.log ---`n" + (Get-Content "$binDir\crash.log" -Raw)
            }
            throw "Process exited unexpectedly!$crashText"
        }

        $wins = @([PreySense.TestTools.WindowHelper]::FindWindows($launchedPid, '*') | Where-Object {
            $_.Title -eq 'PreySense' -and $_.Width -gt 100 -and $_.Height -gt 100
        })
        if ($wins.Count -gt 0) {
            $foundWindow = $wins[0]
            break
        }
        Start-Sleep -Milliseconds 200
    }

    if (-not $foundWindow) {
        throw "Process started (PID: $launchedPid) but Dashboard window was not found within $TimeoutSeconds seconds."
    }

    $automationReady = $false
    $settingsCondition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'BtnSettings')
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        try {
            $mainElement = [System.Windows.Automation.AutomationElement]::FromHandle($foundWindow.HWnd)
            if ($mainElement -and $mainElement.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $settingsCondition)) {
                $automationReady = $true
                break
            }
        } catch { }
        Start-Sleep -Milliseconds 100
    }

    if (-not $automationReady) {
        Stop-Process -Id $launchedPid -Force -ErrorAction SilentlyContinue
        throw "PreySense created a window but its UI did not become automation-ready within $TimeoutSeconds seconds."
    }

    $foundWindow = ([PreySense.TestTools.WindowHelper]::FindWindows($launchedPid, '*') | Where-Object { $_.Title -eq 'PreySense' } | Select-Object -First 1)
    Write-Host "[OK] PreySense is LIVE (PID $($foundWindow.ProcessId), HWND $($foundWindow.HWnd), $($foundWindow.Width)x$($foundWindow.Height))." -ForegroundColor Green

    return [PSCustomObject]@{
        ProcessId      = $foundWindow.ProcessId
        HWnd           = $foundWindow.HWnd
        Title          = $foundWindow.Title
        Width          = $foundWindow.Width
        Height         = $foundWindow.Height
        Left           = $foundWindow.Left
        Top            = $foundWindow.Top
        ClassName      = $foundWindow.ClassName
        ExecutablePath = $exePath
        Reused         = $false
    }
}
