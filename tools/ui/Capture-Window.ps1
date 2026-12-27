<#
.SYNOPSIS
    Captures high-resolution PNG screenshot of PreySense windows using native GDI and PrintWindow.
.PARAMETER Hwnd
    Exact HWND to capture.
.PARAMETER WindowTitle
    Filter for specific window (default: 'PreySense', or '*' for all).
.PARAMETER ProcessId
    Optional PID to scope window discovery.
.PARAMETER OutputPath
    Custom path to save the screenshot.
.PARAMETER Retries
    Bounded PrintWindow retries when waiting for surface render (default: 3).
.PARAMETER AllowForegroundFallback
    If PrintWindow returns a uniform image after retries, temporarily raise/focus the target window for CopyFromScreen and restore focus/topmost afterward.
.PARAMETER Open
    Open the image in default image viewer after capturing.
#>
[CmdletBinding()]
param(
    [long]$Hwnd = 0,
    [string]$WindowTitle = "PreySense",
    [uint32]$ProcessId = 0,
    [string]$OutputPath,
    [ValidateRange(1, 10)][int]$Retries = 3,
    [switch]$AllowForegroundFallback,
    [switch]$Open
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Init-Tools.ps1"
[PreySense.TestTools.WindowHelper]::EnsureDpiAware()

$capturesDir = [IO.Path]::GetFullPath("$PSScriptRoot\..\..\.artifacts\dev\captures")
if (-not (Test-Path -LiteralPath $capturesDir)) {
    New-Item -ItemType Directory -Path $capturesDir -Force | Out-Null
}

function Test-BitmapHasVisiblePixels([System.Drawing.Bitmap]$image) {
    if ($image.Width -le 0 -or $image.Height -le 0) { return $false }
    $first = $image.GetPixel(0, 0).ToArgb()
    $stepY = [Math]::Max(1, [int]($image.Height / 40))
    $stepX = [Math]::Max(1, [int]($image.Width / 40))
    for ($y = 0; $y -lt $image.Height; $y += $stepY) {
        for ($x = 0; $x -lt $image.Width; $x += $stepX) {
            if ($image.GetPixel($x, $y).ToArgb() -ne $first) { return $true }
        }
    }
    return $false
}

$wins = [System.Collections.Generic.List[PreySense.TestTools.WindowInfo]]::new()
if ($Hwnd -ne 0) {
    $info = [PreySense.TestTools.WindowHelper]::GetWindowInfo([IntPtr]$Hwnd)
    if ($info -and ($ProcessId -eq 0 -or $info.ProcessId -eq $ProcessId)) {
        $wins.Add($info)
    }
} else {
    $found = if ($ProcessId -ne 0) {
        [PreySense.TestTools.WindowHelper]::FindWindows($ProcessId, $WindowTitle)
    } else {
        [PreySense.TestTools.WindowHelper]::FindPreySenseWindows($WindowTitle)
    }
    foreach ($w in $found) {
        if ($w.IsVisible -and -not $w.IsMinimized -and -not $w.IsOffScreen -and $w.Width -gt 50 -and $w.Height -gt 50) {
            $wins.Add($w)
        }
    }
}

if ($wins.Count -eq 0) {
    $scope = if ($Hwnd -ne 0) { "HWND $Hwnd" } else { "title '$WindowTitle'" }
    throw "No capture-ready PreySense windows found for $scope."
}

if ($OutputPath -and $wins.Count -gt 1) {
    throw "OutputPath '$OutputPath' cannot be used when $($wins.Count) windows matched. Narrow by -Hwnd or -ProcessId."
}

$results = [System.Collections.Generic.List[PSCustomObject]]::new()
$seenPaths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)

foreach ($w in $wins) {
    if ($w.IsHung) {
        throw "Target window '$($w.Title)' (HWND $($w.HWnd)) is unresponsive."
    }

    $cleanTitle = if ($w.Title) { ($w.Title -replace '[^a-zA-Z0-9_\-]', '_') } else { "PreySense_Window" }
    $timestamp = (Get-Date).ToString("yyyyMMdd_HHmmss_fff")
    $targetFile = if ($OutputPath) {
        [IO.Path]::GetFullPath($OutputPath)
    } else {
        Join-Path $capturesDir "${cleanTitle}_${timestamp}_$($w.HWnd.ToInt64()).png"
    }
    if (-not $seenPaths.Add($targetFile)) {
        throw "Duplicate capture output path detected: '$targetFile'."
    }
    $targetDir = Split-Path -Parent $targetFile
    if (-not (Test-Path -LiteralPath $targetDir)) {
        New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    }
    $latestFile = Join-Path $capturesDir "latest.png"

    Write-Host "[*] Capturing HWND $($w.HWnd) ('$($w.Title)')..." -ForegroundColor Gray
    $capWidth = 0
    $capHeight = 0
    $shadow = New-Object 'PreySense.TestTools.WindowHelper+ShadowInsets'
    $capturedOk = $false
    $captureMethod = 'PrintWindow'

    for ($attempt = 1; $attempt -le $Retries; $attempt++) {
        $hBmp = [PreySense.TestTools.WindowHelper]::CaptureHBitmap($w.HWnd, [ref]$capWidth, [ref]$capHeight, [ref]$shadow)
        if ($hBmp -eq [IntPtr]::Zero) {
            if ($attempt -lt $Retries) { Start-Sleep -Milliseconds 150 }
            continue
        }

        try {
            $bmp = [System.Drawing.Image]::FromHbitmap($hBmp)
            try {
                if (Test-BitmapHasVisiblePixels $bmp) {
                    $bmp.Save($targetFile, [System.Drawing.Imaging.ImageFormat]::Png)
                    $capturedOk = $true
                    break
                }

                if ($attempt -eq $Retries -and $AllowForegroundFallback) {
                    $prevFg = [PreySense.TestTools.WindowHelper]::GetForegroundWindow()
                    $wasTopmost = [PreySense.TestTools.WindowHelper]::IsTopmost($w.HWnd)
                    try {
                        if (-not $wasTopmost) {
                            [void][PreySense.TestTools.WindowHelper]::SetTestTopmost($w.HWnd, $true)
                        }
                        [void][PreySense.TestTools.WindowHelper]::FocusWindow($w.HWnd)
                        Start-Sleep -Milliseconds 120
                        $refreshed = [PreySense.TestTools.WindowHelper]::GetWindowInfo($w.HWnd)
                        if (-not $refreshed -or -not $refreshed.IsVisible -or $refreshed.IsMinimized -or $refreshed.IsOffScreen -or
                            [PreySense.TestTools.WindowHelper]::GetForegroundWindow() -ne $w.HWnd) {
                            throw 'Foreground fallback failed: target window could not become visible and foreground.'
                        }
                        $graphics = [System.Drawing.Graphics]::FromImage($bmp)
                        try {
                            $graphics.CopyFromScreen($refreshed.Left + $shadow.Left, $refreshed.Top + $shadow.Top, 0, 0, $bmp.Size)
                        } finally {
                            $graphics.Dispose()
                        }
                        if ([PreySense.TestTools.WindowHelper]::GetForegroundWindow() -ne $w.HWnd -or -not (Test-BitmapHasVisiblePixels $bmp)) {
                            throw 'Foreground capture did not produce usable window pixels.'
                        }
                        $bmp.Save($targetFile, [System.Drawing.Imaging.ImageFormat]::Png)
                        $captureMethod = 'ForegroundScreen'
                        $capturedOk = $true
                        break
                    } finally {
                        if (-not $wasTopmost) {
                            [void][PreySense.TestTools.WindowHelper]::SetTestTopmost($w.HWnd, $false)
                        }
                        if ($prevFg -ne [IntPtr]::Zero -and $prevFg -ne $w.HWnd) {
                            [void][PreySense.TestTools.WindowHelper]::SetForegroundWindow($prevFg)
                        }
                    }
                }
            } finally {
                $bmp.Dispose()
            }
        } finally {
            [PreySense.TestTools.WindowHelper]::DeleteObject($hBmp) | Out-Null
        }

        if (-not $capturedOk -and $attempt -lt $Retries) {
            Start-Sleep -Milliseconds 150
        }
    }

    if (-not $capturedOk) {
        throw "PrintWindow returned a uniform/blank image for '$($w.Title)' (HWND $($w.HWnd)) after $Retries attempt(s).$(if (-not $AllowForegroundFallback) { ' Re-run with -AllowForegroundFallback if needed.' })"
    }

    Copy-Item -Path $targetFile -Destination $latestFile -Force
    $fileUri = (Resolve-Path -LiteralPath $targetFile).Path -replace '\\', '/'
    Write-Host "[OK] Screenshot saved ($captureMethod): file:///$fileUri (${capWidth}x${capHeight})" -ForegroundColor Green

    if ($Open) {
        Invoke-Item $targetFile
    }

    $results.Add([PSCustomObject]@{
        HWnd         = $w.HWnd
        Title        = $w.Title
        FilePath     = $targetFile
        FileUri      = "file:///$fileUri"
        Width        = $capWidth
        Height       = $capHeight
        Method       = $captureMethod
        ShadowLeft   = $shadow.Left
        ShadowTop    = $shadow.Top
        ShadowRight  = $shadow.Right
        ShadowBottom = $shadow.Bottom
    })
}

return $results
