[CmdletBinding()]
param(
    [string]$ExePath = '',
    [string]$OutputDirectory = '',
    [int]$ColdTrials = 5,
    [int]$RapidCycles = 8,
    [int]$BurstMs = 1100,
    [int]$TargetIntervalMs = 8
)

$ErrorActionPreference = 'Stop'
$toolRoot = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$repoRoot = [IO.Path]::GetFullPath((Join-Path $toolRoot '..'))
if (-not $ExePath) {
    $ExePath = Join-Path $repoRoot 'dist\PreySense.exe'
}
$ExePath = [IO.Path]::GetFullPath($ExePath)
if (-not (Test-Path $ExePath)) {
    throw "PreySense executable not found at $ExePath"
}

if (-not $OutputDirectory) {
    $OutputDirectory = Join-Path $toolRoot '..\.artifacts\dev\captures\whiteflash'
}
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null

$uia = Join-Path $toolRoot 'UiAutomation.ps1'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

$csharp = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;

namespace PreySense.WhiteFlash
{
    public sealed class CapturedFrame
    {
        public int Index;
        public DateTime TimestampLocal;
        public double ElapsedMs;
        public long ForegroundHwnd;
        public byte[] Bgra;
    }

    public sealed class FrameMetric
    {
        public int Index;
        public string Timestamp;
        public double ElapsedMs;
        public double WhitePct;
        public double MeanLuma;
        public double DiffFromBaselinePct;
        public long ForegroundHwnd;
    }

    public static class DesktopCapture
    {
        private const int SRCCOPY = 0x00CC0020;
        private const int BI_RGB = 0;
        private const int DIB_RGB_COLORS = 0;
        private const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
        private const uint SPI_GETCLIENTAREAANIMATION = 0x1042;
        private const uint SPI_SETCLIENTAREAANIMATION = 0x1043;
        private const uint SPIF_SENDCHANGE = 0x0002;

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAPINFOHEADER
        {
            public uint biSize;
            public int biWidth;
            public int biHeight;
            public ushort biPlanes;
            public ushort biBitCount;
            public uint biCompression;
            public uint biSizeImage;
            public int biXPelsPerMeter;
            public int biYPelsPerMeter;
            public uint biClrUsed;
            public uint biClrImportant;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAPINFO
        {
            public BITMAPINFOHEADER bmiHeader;
            public uint bmiColors;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct RECT
        {
            public int Left, Top, Right, Bottom;
        }

        [DllImport("user32.dll")] private static extern IntPtr GetDC(IntPtr hWnd);
        [DllImport("user32.dll")] private static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);
        [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleDC(IntPtr hdc);
        [DllImport("gdi32.dll")] private static extern bool DeleteDC(IntPtr hdc);
        [DllImport("gdi32.dll")] private static extern IntPtr SelectObject(IntPtr hdc, IntPtr hgdiobj);
        [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr hObject);
        [DllImport("gdi32.dll")] private static extern IntPtr CreateDIBSection(IntPtr hdc, ref BITMAPINFO pbmi, uint iUsage, out IntPtr ppvBits, IntPtr hSection, uint dwOffset);
        [DllImport("gdi32.dll")] private static extern bool BitBlt(IntPtr hdcDest, int nXDest, int nYDest, int nWidth, int nHeight, IntPtr hdcSrc, int nXSrc, int nYSrc, int dwRop);
        [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
        [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref int pvParam, uint fWinIni);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool SystemParametersInfo(uint uiAction, uint uiParam, IntPtr pvParam, uint fWinIni);
        [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

        public static void SendClose(long hwndVal)
        {
            if (hwndVal != 0) PostMessage(new IntPtr(hwndVal), 0x0010, IntPtr.Zero, IntPtr.Zero);
        }

        public static bool GetClientAreaAnimation()
        {
            int val = 1;
            SystemParametersInfo(SPI_GETCLIENTAREAANIMATION, 0, ref val, 0);
            return val != 0;
        }

        public static void SetClientAreaAnimation(bool enabled)
        {
            SystemParametersInfo(SPI_SETCLIENTAREAANIMATION, 0, enabled ? new IntPtr(1) : IntPtr.Zero, SPIF_SENDCHANGE);
        }

        public static RECT GetWindowBounds(long hwndVal)
        {
            IntPtr hwnd = new IntPtr(hwndVal);
            RECT r;
            if (DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, out r, Marshal.SizeOf<RECT>()) == 0
                && r.Right > r.Left && r.Bottom > r.Top)
            {
                return r;
            }
            GetWindowRect(hwnd, out r);
            return r;
        }

        public static Task<List<CapturedFrame>> StartCaptureBurst(int x, int y, int width, int height, int durationMs, int targetIntervalMs)
        {
            return Task.Run(() => CaptureBurst(x, y, width, height, durationMs, targetIntervalMs));
        }

        public static List<CapturedFrame> CaptureBurst(int x, int y, int width, int height, int durationMs, int targetIntervalMs)
        {
            var frames = new List<CapturedFrame>(Math.Max(16, durationMs / Math.Max(1, targetIntervalMs) + 8));
            IntPtr screenDc = GetDC(IntPtr.Zero);
            IntPtr memDc = CreateCompatibleDC(screenDc);
            var bmi = new BITMAPINFO();
            bmi.bmiHeader.biSize = (uint)Marshal.SizeOf<BITMAPINFOHEADER>();
            bmi.bmiHeader.biWidth = width;
            bmi.bmiHeader.biHeight = -height; // top-down
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            IntPtr bits;
            IntPtr hDib = CreateDIBSection(screenDc, ref bmi, DIB_RGB_COLORS, out bits, IntPtr.Zero, 0);
            IntPtr oldObj = SelectObject(memDc, hDib);
            int byteCount = width * height * 4;
            var sw = Stopwatch.StartNew();

            try
            {
                int idx = 0;
                while (sw.ElapsedMilliseconds < durationMs)
                {
                    long iterStart = sw.ElapsedMilliseconds;
                    DateTime ts = DateTime.Now;
                    BitBlt(memDc, 0, 0, width, height, screenDc, x, y, SRCCOPY);
                    byte[] buf = new byte[byteCount];
                    Marshal.Copy(bits, buf, 0, byteCount);
                    frames.Add(new CapturedFrame
                    {
                        Index = idx++,
                        TimestampLocal = ts,
                        ElapsedMs = sw.Elapsed.TotalMilliseconds,
                        ForegroundHwnd = GetForegroundWindow().ToInt64(),
                        Bgra = buf
                    });
                    long elapsed = sw.ElapsedMilliseconds - iterStart;
                    int sleep = targetIntervalMs - (int)elapsed;
                    if (sleep > 1) Thread.Sleep(sleep);
                }
            }
            finally
            {
                SelectObject(memDc, oldObj);
                DeleteObject(hDib);
                DeleteDC(memDc);
                ReleaseDC(IntPtr.Zero, screenDc);
            }
            return frames;
        }

        public static List<FrameMetric> AnalyzeRegion(
            List<CapturedFrame> frames,
            int capX, int capY, int capW, int capH,
            RECT winRect)
        {
            var metrics = new List<FrameMetric>(frames.Count);
            if (frames.Count == 0) return metrics;

            int rx0 = Math.Max(0, (winRect.Left + 8) - capX);
            int ry0 = Math.Max(0, (winRect.Top + 8) - capY);
            int rx1 = Math.Min(capW - 1, (winRect.Right - 8) - capX);
            int ry1 = Math.Min(capH - 1, (winRect.Bottom - 8) - capY);
            if (rx1 <= rx0 || ry1 <= ry0)
            {
                rx0 = 0; ry0 = 0; rx1 = capW - 1; ry1 = capH - 1;
            }

            byte[] baseline = frames[0].Bgra;
            int stride = capW * 4;

            foreach (var f in frames)
            {
                int total = 0;
                int white = 0;
                int diff = 0;
                double lumaSum = 0;
                byte[] buf = f.Bgra;

                for (int py = ry0; py <= ry1; py += 4)
                {
                    int rowOffset = py * stride;
                    for (int px = rx0; px <= rx1; px += 4)
                    {
                        int off = rowOffset + px * 4;
                        byte b = buf[off];
                        byte g = buf[off + 1];
                        byte r = buf[off + 2];
                        total++;
                        if (r > 235 && g > 235 && b > 235) white++;
                        lumaSum += 0.299 * r + 0.587 * g + 0.114 * b;

                        if (Math.Abs(b - baseline[off]) > 12 ||
                            Math.Abs(g - baseline[off + 1]) > 12 ||
                            Math.Abs(r - baseline[off + 2]) > 12)
                        {
                            diff++;
                        }
                    }
                }

                metrics.Add(new FrameMetric
                {
                    Index = f.Index,
                    Timestamp = f.TimestampLocal.ToString("yyyy-MM-dd HH:mm:ss.fff"),
                    ElapsedMs = Math.Round(f.ElapsedMs, 1),
                    WhitePct = total > 0 ? Math.Round(100.0 * white / total, 2) : 0,
                    MeanLuma = total > 0 ? Math.Round(lumaSum / total, 1) : 0,
                    DiffFromBaselinePct = total > 0 ? Math.Round(100.0 * diff / total, 2) : 0,
                    ForegroundHwnd = f.ForegroundHwnd
                });
            }
            return metrics;
        }

        public static void SaveFramePng(CapturedFrame frame, int capX, int capY, int capW, int capH, RECT winRect, string path)
        {
            int rx0 = Math.Max(0, winRect.Left - capX);
            int ry0 = Math.Max(0, winRect.Top - capY);
            int rw = Math.Min(capW - rx0, winRect.Right - winRect.Left);
            int rh = Math.Min(capH - ry0, winRect.Bottom - winRect.Top);
            if (rw <= 0 || rh <= 0) { rx0 = 0; ry0 = 0; rw = capW; rh = capH; }

            using (var bmp = new Bitmap(rw, rh, PixelFormat.Format32bppRgb))
            {
                var data = bmp.LockBits(new Rectangle(0, 0, rw, rh), ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb);
                try
                {
                    int srcStride = capW * 4;
                    int copyBytes = rw * 4;
                    for (int row = 0; row < rh; row++)
                    {
                        int srcOff = (ry0 + row) * srcStride + rx0 * 4;
                        Marshal.Copy(frame.Bgra, srcOff, IntPtr.Add(data.Scan0, row * data.Stride), copyBytes);
                    }
                }
                finally
                {
                    bmp.UnlockBits(data);
                }
                bmp.Save(path, ImageFormat.Png);
            }
        }
    }
}
'@

Add-Type -TypeDefinition $csharp -ReferencedAssemblies System.Drawing, System.Windows.Forms

$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$capX = $screen.X
$capY = $screen.Y
$capW = $screen.Width
$capH = $screen.Height

$exeDir = Split-Path -Parent $ExePath
$logPath = Join-Path $exeDir 'debug.log'

function Stop-PreySense {
    Get-Process PreySense -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 350
}

function Get-DiagWindows([uint32]$AppProcessId) {
    $json = & powershell -NoProfile -File $uia -Diagnostic -ProcessId $AppProcessId 2>$null | Out-String
    if (-not $json) { return @() }
    $parsed = $json | ConvertFrom-Json
    return @($parsed.Windows)
}

function Invoke-Ui([string[]]$Arguments) {
    $out = & powershell -NoProfile -File $uia @Arguments 2>&1
    if ($LASTEXITCODE) { throw ($out | Out-String) }
    $out | Out-String
}

function Close-WindowSafe([string]$WinName, [uint32]$AppPid, [long]$Hwnd = 0) {
    try {
        Invoke-Ui @('-CloseWindow', $WinName, '-ProcessId', "$AppPid") | Out-Null
    } catch {
        if ($Hwnd -ne 0) {
            [PreySense.WhiteFlash.DesktopCapture]::SendClose($Hwnd)
            Start-Sleep -Milliseconds 350
        } else {
            Start-Sleep -Milliseconds 350
            Invoke-Ui @('-CloseWindow', $WinName, '-ProcessId', "$AppPid") | Out-Null
        }
    }
}

function Get-WindowDiagSince([string]$Path, [datetime]$SinceLocal) {
    if (-not (Test-Path $Path)) { return @() }
    $lines = Get-Content -Path $Path -ErrorAction SilentlyContinue | Where-Object { $_ -match '\[WindowDiag\]' }
    $matched = @()
    foreach ($line in $lines) {
        if ($line -match '^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3})\]') {
            $ts = [datetime]::ParseExact($Matches[1], 'yyyy-MM-dd HH:mm:ss.fff', [System.Globalization.CultureInfo]::InvariantCulture)
            if ($ts -ge $SinceLocal.AddMilliseconds(-250)) {
                $matched += "$line"
            }
        }
    }
    return $matched
}

function Start-BurstTask([int]$DurationMs, [int]$IntervalMs) {
    return [PreySense.WhiteFlash.DesktopCapture]::StartCaptureBurst($capX, $capY, $capW, $capH, $DurationMs, $IntervalMs)
}

function Complete-BurstAnalysis(
    [string]$TrialName,
    $BurstTask,
    [long]$TargetHwnd,
    [datetime]$WindowStart,
    [bool]$IsLightTheme = $false
) {
    $frames = $BurstTask.GetAwaiter().GetResult()
    $bounds = [PreySense.WhiteFlash.DesktopCapture]::GetWindowBounds($TargetHwnd)
    $metrics = [PreySense.WhiteFlash.DesktopCapture]::AnalyzeRegion($frames, $capX, $capY, $capW, $capH, $bounds)
    $diagLines = Get-WindowDiagSince $logPath $WindowStart

    $firstAppeared = $metrics | Where-Object { $_.DiffFromBaselinePct -ge 8.0 } | Select-Object -First 1
    $suspects = if ($IsLightTheme) {
        @($metrics | Where-Object { $_.DiffFromBaselinePct -ge 8.0 -and $_.WhitePct -ge 97.0 })
    } else {
        @($metrics | Where-Object { $_.DiffFromBaselinePct -ge 8.0 -and ($_.WhitePct -ge 25.0 -or $_.MeanLuma -ge 195.0) })
    }

    $trialDir = Join-Path $OutputDirectory $TrialName
    New-Item -ItemType Directory -Path $trialDir -Force | Out-Null

    $toSave = [System.Collections.Generic.HashSet[int]]::new()
    if ($firstAppeared) {
        for ($k = [math]::Max(0, $firstAppeared.Index - 1); $k -le [math]::Min($frames.Count - 1, $firstAppeared.Index + 3); $k++) {
            [void]$toSave.Add($k)
        }
    }
    foreach ($s in ($suspects | Select-Object -First 5)) { [void]$toSave.Add($s.Index) }
    if ($frames.Count -gt 0) { [void]$toSave.Add($frames.Count - 1) }

    foreach ($idx in $toSave) {
        $png = Join-Path $trialDir ("frame_{0:D3}.png" -f $idx)
        [PreySense.WhiteFlash.DesktopCapture]::SaveFramePng($frames[$idx], $capX, $capY, $capW, $capH, $bounds, $png)
    }

    $actualFps = if ($frames.Count -gt 1) {
        [math]::Round(($frames.Count - 1) / ($frames[$frames.Count - 1].ElapsedMs / 1000.0), 1)
    } else { 0 }

    $frames.Clear()
    [GC]::Collect()

    return [pscustomobject]@{
        Trial = $TrialName
        FrameCount = $metrics.Count
        ActualFps = $actualFps
        Bounds = "$($bounds.Left),$($bounds.Top) $($bounds.Right - $bounds.Left)x$($bounds.Bottom - $bounds.Top)"
        FirstAppearedIdx = if ($firstAppeared) { $firstAppeared.Index } else { -1 }
        FirstAppearedMs = if ($firstAppeared) { $firstAppeared.ElapsedMs } else { -1 }
        FirstAppearedWhitePct = if ($firstAppeared) { $firstAppeared.WhitePct } else { -1 }
        FirstAppearedLuma = if ($firstAppeared) { $firstAppeared.MeanLuma } else { -1 }
        MaxWhitePctAfterAppear = ($metrics | Where-Object { $_.DiffFromBaselinePct -ge 8.0 } | Measure-Object WhitePct -Maximum).Maximum
        SuspectFrames = $suspects.Count
        WindowDiagCount = $diagLines.Count
        WindowDiagSample = ($diagLines | Select-Object -First 4)
        ArtifactDir = $trialDir
    }
}

$env:PREYSENSE_WINDOW_DIAG = '1'
if (Test-Path $logPath) { Clear-Content -Path $logPath -ErrorAction SilentlyContinue }

$results = [ordered]@{
    Started = (Get-Date).ToString('o')
    Executable = $ExePath
    Screen = "${capW}x${capH}"
    TargetIntervalMs = $TargetIntervalMs
    ColdLaunches = @()
    TrayToRestore = $null
    SecondInstance = $null
    RapidShowHide = @()
    SecondaryWindows = @()
    ThemeSwitches = @()
    ReducedMotion = @()
}

$origAnimation = [PreySense.WhiteFlash.DesktopCapture]::GetClientAreaAnimation()
try {
    # 1. Cold launches
    for ($i = 1; $i -le $ColdTrials; $i++) {
        Stop-PreySense
        $t0 = Get-Date
        $task = Start-BurstTask ($BurstMs + 400) $TargetIntervalMs
        Start-Sleep -Milliseconds 80
        $proc = Start-Process -FilePath $ExePath -PassThru -WorkingDirectory $exeDir
        $dash = $null
        $deadline = (Get-Date).AddSeconds(6)
        while ((Get-Date) -lt $deadline) {
            try {
                $dash = Get-DiagWindows $proc.Id | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible } | Select-Object -First 1
                if ($dash) { break }
            } catch { }
            Start-Sleep -Milliseconds 30
        }
        $hwnd = if ($dash) { [long]$dash.Hwnd } else { 0L }
        $results.ColdLaunches += Complete-BurstAnalysis "cold-$i" $task $hwnd $t0 $false
    }

    # 2. Tray-only startup -> Dashboard restore (via second instance)
    Stop-PreySense
    $trayProc = Start-Process -FilePath $ExePath -ArgumentList '--minimized' -PassThru -WorkingDirectory $exeDir
    Start-Sleep -Milliseconds 2200
    $t0 = Get-Date
    $task = Start-BurstTask $BurstMs $TargetIntervalMs
    Start-Sleep -Milliseconds 80
    Start-Process -FilePath $ExePath -WorkingDirectory $exeDir | Out-Null
    $dash = $null
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
        try {
            $dash = Get-DiagWindows $trayProc.Id | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible } | Select-Object -First 1
            if ($dash) { break }
        } catch { }
        Start-Sleep -Milliseconds 25
    }
    $hwnd = if ($dash) { [long]$dash.Hwnd } else { 0L }
    $results.TrayToRestore = Complete-BurstAnalysis "tray-restore" $task $hwnd $t0 $false

    # 3. Manual second-instance activation after hide
    Close-WindowSafe 'Dashboard' $trayProc.Id
    Start-Sleep -Milliseconds 400
    $t0 = Get-Date
    $task = Start-BurstTask $BurstMs $TargetIntervalMs
    Start-Sleep -Milliseconds 80
    Start-Process -FilePath $ExePath -WorkingDirectory $exeDir | Out-Null
    $dash = $null
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
        try {
            $dash = Get-DiagWindows $trayProc.Id | Where-Object { $_.Id -eq 'Dashboard.Window' -and $_.Visible } | Select-Object -First 1
            if ($dash) { break }
        } catch { }
        Start-Sleep -Milliseconds 25
    }
    $results.SecondInstance = Complete-BurstAnalysis "second-instance" $task ([long]$dash.Hwnd) $t0 $false

    # 4. Rapid Dashboard show/hide
    for ($c = 1; $c -le $RapidCycles; $c++) {
        Close-WindowSafe 'Dashboard' $trayProc.Id
        Start-Sleep -Milliseconds 120
        $t0 = Get-Date
        $task = Start-BurstTask 700 $TargetIntervalMs
        Start-Sleep -Milliseconds 40
        Start-Process -FilePath $ExePath -WorkingDirectory $exeDir | Out-Null
        Start-Sleep -Milliseconds 220
        $results.RapidShowHide += Complete-BurstAnalysis "rapid-$c" $task ([long]$dash.Hwnd) $t0 $false
    }

    # 5. Secondary window openings
    foreach ($winName in @('Settings', 'Tuning', 'Fans', 'Lighting', 'Overlay', 'Games')) {
        $t0 = Get-Date
        $task = Start-BurstTask $BurstMs $TargetIntervalMs
        Start-Sleep -Milliseconds 60
        Invoke-Ui @('-OpenWindow', $winName, '-ProcessId', "$($trayProc.Id)") | Out-Null
        $w = Get-DiagWindows $trayProc.Id | Where-Object { $_.Id -eq "$winName.Window" -and $_.Visible } | Select-Object -First 1
        $results.SecondaryWindows += Complete-BurstAnalysis "secondary-$winName" $task ([long]$w.Hwnd) $t0 $false
        Close-WindowSafe $winName $trayProc.Id
        Start-Sleep -Milliseconds 200
    }

    # 6. Theme switches (Dark -> Light -> Glass -> Dark)
    Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$($trayProc.Id)") | Out-Null
    $settingsWin = Get-DiagWindows $trayProc.Id | Where-Object { $_.Id -eq 'Settings.Window' -and $_.Visible } | Select-Object -First 1
    foreach ($theme in @('Light', 'Glass', 'Dark')) {
        $t0 = Get-Date
        $task = Start-BurstTask 900 $TargetIntervalMs
        Start-Sleep -Milliseconds 60
        Invoke-Ui @('-Select', 'Settings.Theme', '-Option', $theme, '-Window', 'Settings', '-ProcessId', "$($trayProc.Id)") | Out-Null
        $results.ThemeSwitches += Complete-BurstAnalysis "theme-$theme" $task ([long]$settingsWin.Hwnd) $t0 ($theme -eq 'Light')
        Start-Sleep -Milliseconds 250
    }
    Close-WindowSafe 'Settings' $trayProc.Id ([long]$settingsWin.Hwnd)

    # 7. Windows reduced-motion (ClientAreaAnimation = false vs true)
    foreach ($anim in @($false, $true)) {
        [PreySense.WhiteFlash.DesktopCapture]::SetClientAreaAnimation($anim)
        Start-Sleep -Milliseconds 150
        $label = if ($anim) { 'motion-on' } else { 'motion-off' }
        $t0 = Get-Date
        $task = Start-BurstTask $BurstMs $TargetIntervalMs
        Start-Sleep -Milliseconds 60
        Invoke-Ui @('-OpenWindow', 'Settings', '-ProcessId', "$($trayProc.Id)") | Out-Null
        $w = Get-DiagWindows $trayProc.Id | Where-Object { $_.Id -eq 'Settings.Window' -and $_.Visible } | Select-Object -First 1
        $results.ReducedMotion += Complete-BurstAnalysis $label $task ([long]$w.Hwnd) $t0 $false
        Close-WindowSafe 'Settings' $trayProc.Id ([long]$settingsWin.Hwnd)
        Start-Sleep -Milliseconds 200
    }
}
finally {
    [PreySense.WhiteFlash.DesktopCapture]::SetClientAreaAnimation($origAnimation)
    Stop-PreySense
    $reportPath = Join-Path $OutputDirectory 'whiteflash-results.json'
    $results | ConvertTo-Json -Depth 6 | Set-Content -Path $reportPath -Encoding UTF8
    Write-Host "White-flash validation complete. Results: $reportPath"
}
