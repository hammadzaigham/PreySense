using PreySense.Core.Configuration;
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Text;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

namespace PreySense.Overlay
{
    public partial class HardwareOverlay : OSDNativeForm
    {
        private const int MinScalePercent  = 50;
        private const int MaxScalePercent  = 200;
        private const int ScaleStepPercent = 5;
        private int _scalePercent = 100;

        // Fixed base scale, deliberately independent of Windows DPI. 2.0 reproduces
        // the size the overlay had at 200% display scaling Ã¢â‚¬â€ the desired default.
        private const float BaseScale = 2.0f;

        private bool _dragging;
        private Point _dragCursorStart;
        private Point _dragWindowStart;
        private bool _dragModeActive;

        // Ã¢â€â‚¬Ã¢â€â‚¬ Layout constants (base = 96 dpi) Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬Ã¢â€â‚¬
        private const float BaseFontSize = 9.0f;
        private const float BaseRpmFontSize = 6.0f;
        private const int BaseLineHeight = 15;
        private const int BaseLineSpacing = 1;
        private const int BasePadX = 3;
        private const int BasePadY = 2;
        private const int BaseFpsColWidth = 52;
        private int _cornerRadius = 6;
        private bool _showBackgroundShading;
        private const int MarginFromEdge = 10;
        private const int BaseInnerPadX = 3;
        private const int BaseInnerPadY = 2;
        private static readonly Color DefaultGpuColor = Color.White;
        private static readonly Color DefaultCpuColor = Color.White;
        private static readonly Color OverlayTopGlowColor = Color.FromArgb(8, 255, 255, 255);
        private static readonly Color OverlayBottomGlowColor = Color.FromArgb(20, 0, 0, 0);

        private const int DragMinAlpha = 110;
        private readonly SolidBrush _dragBgBrush = new(Color.FromArgb(DragMinAlpha, 0, 0, 0));
        private static readonly SolidBrush _topGlowBrush = new(OverlayTopGlowColor);
        private static readonly SolidBrush _bottomGlowBrush = new(OverlayBottomGlowColor);
        private int _bgAlpha = 100;

        private SolidBrush _bgBrush = new(Color.FromArgb(100, 0, 0, 0));
        private SolidBrush _gpuBrush = new(DefaultGpuColor);
        private SolidBrush _cpuBrush = new(DefaultCpuColor);
        private readonly Pen _graphCpuPen = new(Color.FromArgb(44, 124, 180), 1.5f);
        private readonly Pen _graphGpuPen = new(Color.FromArgb(58, 170, 84), 1.5f);
        private readonly SolidBrush _graphCpuBrush = new(Color.FromArgb(24, 44, 124, 180));
        private readonly SolidBrush _graphGpuBrush = new(Color.FromArgb(34, 58, 170, 84));
        private readonly GraphicsPath _clipPath = new();

        private float _lastScale = 0f;
        private Font? _font;
        private Font? _rpmFont;
        private Font? _unitFont;
        private Font? _fpsBold;

        private readonly PointF[] _basePts = new PointF[HistoryLength];
        private readonly PointF[] _cpuPts  = new PointF[HistoryLength];
        private readonly PointF[] _gpuPts  = new PointF[HistoryLength];

        private const int HistoryLength = 60;
        private int _historyHead = 0;
        private readonly float[] _cpuUsageHistory = new float[HistoryLength];
        private readonly float[] _gpuUsageHistory = new float[HistoryLength];
        private readonly float[] _cpuTempHistory = new float[HistoryLength];
        private readonly float[] _gpuTempHistory = new float[HistoryLength];
        private readonly float[] _gpuActiveClockHistory = new float[HistoryLength];
        private readonly float[] _cpuActiveClockHistory = new float[HistoryLength];
        private readonly float[] _cpuEffectiveClockHistory = new float[HistoryLength];
        private readonly float[] _cpuPowerHistory = new float[HistoryLength];
        private readonly float[] _gpuPowerHistory = new float[HistoryLength];
        private readonly float[] _ramHistory = new float[HistoryLength];
        private readonly float[] _vramHistory = new float[HistoryLength];
        private readonly float[] _cpuFanHistory = new float[HistoryLength];
        private readonly float[] _gpuFanHistory = new float[HistoryLength];
        private readonly float[] _gpuVoltageHistory = new float[HistoryLength];
        private readonly float[] _cpuVoltageHistory = new float[HistoryLength];
        private readonly float[] _ramSpeedHistory = new float[HistoryLength];
        private readonly float[] _vramSpeedHistory = new float[HistoryLength];
        private readonly float[] _gpuHotspotHistory = new float[HistoryLength];
        private readonly float[] _gpuMemoryTempHistory = new float[HistoryLength];
        private readonly float[] _cpuPowerLimitHistory = new float[HistoryLength];
        private readonly float[] _gpuPowerLimitHistory = new float[HistoryLength];
        private static readonly float[] EmptyHistory = new float[HistoryLength];

        private const int FpsShowDelayMs = 3000;
        private const int FpsPositiveShowDelayMs = 3000;
        private int _tickRunning;
        private EtwFpsMonitor? _fps;
        private volatile int _currentFps = -1;
        private long _fpsZeroSinceTick;
        private long _fpsPositiveSinceTick;
        private bool _fpsWasVisible;
        private int _lastFgPid;
        private volatile bool _active;
        public bool IsActive => _active;
        public bool IsShowing => _active && !_hidden && !_screenshotHidden;
        private volatile bool _hidden;
        private volatile bool _screenshotHidden;
        private int _shownPid;
        private int _classifiedPid;
        private string? _classifiedProcessName;
        private bool _fgDesktop;
        private bool _wasOwnWindow;
        private bool _keepOverlayAfterUiHide;
        private readonly object _telemetryLock = new();
        private string[] _columnCpu = [];
        private readonly List<(string Metric, bool Gpu)> _graphMetrics = new();
        private string[] _columnGpu = [];
        private bool[] _columnGraphs = [];
        private bool _showFps = true;
        private PreySense.Core.Services.TelemetryMetrics _selectedMetrics;

        private static readonly HashSet<string> DesktopApps = new(StringComparer.OrdinalIgnoreCase)
        {
            "chrome", "msedge", "firefox", "opera", "brave", "vivaldi", "iexplore", "chromium", "librewolf",
            "WindowsTerminal", "conhost", "cmd", "powershell", "pwsh", "alacritty", "wezterm-gui", "mintty",
            "discord", "slack", "Teams", "ms-teams", "Spotify", "WhatsApp", "Signal", "Telegram", "Code", "Notion", "obsidian", "zoom", "Skype",
            "steam", "steamwebhelper", "EpicGamesLauncher", "Battle.net", "GalaxyClient", "EADesktop", "UbisoftConnect",
            "vlc", "mpv", "mpc-hc64", "mpc-be64", "PotPlayerMini64", "wmplayer", "smplayer",
            "WINWORD", "EXCEL", "POWERPNT", "OUTLOOK", "Acrobat", "AcroRd32", "SumatraPDF",
            "explorer", "ShellExperienceHost", "SearchHost", "StartMenuExperienceHost", "ApplicationFrameHost", "SystemSettings", "Taskmgr",
        };

        private static readonly HashSet<string> ScreenshotApps = new(StringComparer.OrdinalIgnoreCase)
        {
            "SnippingTool", "ScreenSketch", "SnipSketch", "SnipAndSketch", "Photos", "Microsoft.Photos",
            "PhotosApp", "mspaint", "ShareX", "Greenshot", "Lightshot", "PicPick", "Snagit32", "SnagitEditor",
            "SnagitCapture", "ScreenClippingHost"
        };

        private static readonly IntPtr HWND_TOPMOST = new(-1);
        private const uint SWP_NOMOVE = 0x0002;
        private const uint SWP_NOSIZE = 0x0001;
        private const uint SWP_NOACTIVATE = 0x0010;

        public HardwareOverlay()
        {
            Alpha = 255;
        }

        private const int WM_NCDESTROY = 0x0082;
        private const int WM_SETCURSOR  = 0x0020;
        private const int OverlayRepaintMessage = 0x8000 + 92;
        private const int OverlayTickMessage = 0x8000 + 93;
        private int _repaintQueued;
        private int _tickQueued;
        protected override void WndProc(ref Message m)
        {
            if (m.Msg == OverlayRepaintMessage)
            {
                Interlocked.Exchange(ref _repaintQueued, 0);
                if (_active && IsShowing && !IsDisposed)
                    Invalidate();
                return;
            }
            if (m.Msg == OverlayTickMessage)
            {
                Interlocked.Exchange(ref _tickQueued, 0);
                if (_active && !IsDisposed) TickCore();
                return;
            }
            if (m.Msg == ForegroundChangedMessage)
            {
                Interlocked.Exchange(ref _foregroundUpdateQueued, 0);
                if (_active && _foregroundEvents != null)
                    lock (_foregroundGate) UpdateForegroundState(_foregroundEvents.CurrentWindow);
                return;
            }
            if (m.Msg == WM_NCDESTROY)
            {
                Interlocked.Exchange(ref _foregroundUpdateQueued, 0);
                base.WndProc(ref m);
                if (_active)
                {
                    RestorePosition();
                    base.Show();
                    QueueForegroundUpdate();
                }
                return;
            }

            if (m.Msg == WM_SETCURSOR)
            {
                Cursor.Current = _dragging ? Cursors.SizeAll : Cursors.Hand;
                m.Result = (IntPtr)1;
                return;
            }

            if (m.Msg == NativeMethods.WM_MOUSEWHEEL && AreDragKeysDown())
            {
                int delta = (short)((m.WParam.ToInt64() >> 16) & 0xFFFF);
                ApplyScale(_scalePercent + (delta > 0 ? ScaleStepPercent : -ScaleStepPercent));
                m.Result = IntPtr.Zero;
                return;
            }

            if (m.Msg == NativeMethods.WM_MBUTTONDOWN && AreDragKeysDown())
            {
                ApplyScale(100);
                m.Result = IntPtr.Zero;
                return;
            }

            if (m.Msg == NativeMethods.WM_LBUTTONDOWN && _dragModeActive)
            {
                _dragging = true;
                _dragCursorStart = Cursor.Position;
                _dragWindowStart = Location;
                NativeMethods.SetCapture(Handle);
                m.Result = IntPtr.Zero;
                return;
            }

            if (m.Msg == NativeMethods.WM_MOUSEMOVE && _dragging)
            {
                Point cursor = Cursor.Position;
                int newX = _dragWindowStart.X + cursor.X - _dragCursorStart.X;
                int newY = _dragWindowStart.Y + cursor.Y - _dragCursorStart.Y;
                Screen screen = Screen.FromPoint(cursor);

                newX = ClampToDisplay(newX, screen.Bounds.Left, screen.Bounds.Right, Width);
                newY = ClampToDisplay(newY, screen.Bounds.Top, screen.Bounds.Bottom, Height);
                Location = new Point(newX, newY);
                m.Result = IntPtr.Zero;
                return;
            }

            if (m.Msg == NativeMethods.WM_LBUTTONUP && _dragging)
            {
                _dragging = false;
                NativeMethods.ReleaseCapture();

                Point upCursor = Cursor.Position;
                bool wasClick = Math.Abs(upCursor.X - _dragCursorStart.X) <= 5 &&
                                Math.Abs(upCursor.Y - _dragCursorStart.Y) <= 5;
                if (wasClick)
                {
                    Point center = new Point(Location.X + Width / 2, Location.Y + Height / 2);
                    Screen screen = Screen.FromPoint(center);
                    bool isRight = center.X > screen.Bounds.X + screen.Bounds.Width / 2;
                    int rightEdge = Location.X + Width;

                    Invalidate();

                    if (isRight)
                    {
                        Location = new Point(rightEdge - Width, Location.Y);
                        SavePosition();
                    }
                }
                else
                {
                    SavePosition();
                }

                if (!AreDragKeysDown())
                {
                    _dragModeActive = false;
                    SetTransparentStyle(true);
                }
                m.Result = IntPtr.Zero;
                return;
            }

            base.WndProc(ref m);
        }

        private void Tick()
        {
            if (!_active || IsDisposed) return;
            if (Handle != IntPtr.Zero)
            {
                if (Interlocked.Exchange(ref _tickQueued, 1) == 0 && !PostMessage(Handle, OverlayTickMessage, 0, 0))
                    Interlocked.Exchange(ref _tickQueued, 0);
                return;
            }
            if (System.Threading.Interlocked.Exchange(ref _tickRunning, 1) != 0)
                return;

            try
            {
                TickCore();
            }
            finally
            {
                System.Threading.Volatile.Write(ref _tickRunning, 0);
            }
        }

        private void TickCore()
        {
            // A shared heartbeat may already be queued when the overlay stops.
            if (!_active)
                return;

            bool mouseOver = new Rectangle(Location, Size).Contains(Cursor.Position);
            bool keysDown = mouseOver && AreDragKeysDown();
            if (keysDown != _dragModeActive && !_dragging)
            {
                _dragModeActive = keysDown;
                SetTransparentStyle(!keysDown);
                Cursor.Current = keysDown ? Cursors.Hand : Cursors.Default;
                if (_bgAlpha < DragMinAlpha) Invalidate();
            }

            if (Handle != nint.Zero && NativeMethods.GetWindow(Handle, NativeMethods.GW_HWNDPREV) != IntPtr.Zero)
                NativeMethods.SetWindowPos(Handle, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);

            lock (_foregroundGate)
            {
                if (_foregroundEvents?.IsAvailable != true)
                    UpdateForegroundState(NativeMethods.GetForegroundWindow());
                if (_screenshotHidden || _hidden) return;
            }
        }

        private PreySense.Core.Services.FrameTelemetry SampleFrameTelemetry()
        {
            lock (_foregroundGate)
            {
                if (!IsShowing || !_showFps || _fps is not { } fps) return default;
                if (_ownForeground || (_keepOverlayAfterUiHide && _desktopForeground))
                    return new(_currentFps >= 0 ? _currentFps : null,
                        _currentFps > 0 ? 1000d / _currentFps : null, _shownPid > 0 ? _shownPid : null);
                fps.FlushPendingFrames();
                double sample = fps.SampleFps();
                double? value = double.IsFinite(sample) && sample >= 0 ? sample : null;
                return new(value, value > 0 ? 1000d / value : null, fps.TargetPid > 0 ? fps.TargetPid : null);
            }
        }

        private void OnTelemetrySnapshot(PreySense.Core.Services.TelemetrySnapshot snapshot)
        {
            if (IsDisposed || !_active || !IsShowing || snapshot.IsFanOnly) return;

            lock (_telemetryLock)
            {
                if (IsDisposed || !_active || !IsShowing ||
                    (_selectedMetrics == PreySense.Core.Services.TelemetryMetrics.None && !_showFps)) return;

                if (_showFps) UpdateCurrentFps(snapshot.FramesPerSecond ?? double.NaN);
                if (_selectedMetrics != PreySense.Core.Services.TelemetryMetrics.None) HardwareControl.ApplySnapshot(snapshot);

                if (_graphMetrics.Count > 0)
                {
                    foreach (var (metric, gpu) in _graphMetrics)
                    {
                        var history = HistoryFor(metric, gpu);
                        if (!ReferenceEquals(history, EmptyHistory))
                            history[_historyHead] = TelemetryGraphValue.Read(snapshot, metric, gpu);
                    }
                    _historyHead = (_historyHead + 1) % HistoryLength;
                }
            }

            RequestRepaint();
        }

        private void RequestRepaint()
        {
            if (Handle != IntPtr.Zero)
            {
                if (Interlocked.Exchange(ref _repaintQueued, 1) == 0 && !PostMessage(Handle, OverlayRepaintMessage, 0, 0))
                    Interlocked.Exchange(ref _repaintQueued, 0);
                return;
            }
            Invalidate();
        }

        protected override void BeforeUpdateLayeredWindow()
        {
            SyncDynamicWidthBeforePaint();
        }

        private void SyncDynamicWidthBeforePaint()
        {
            Size targetSize;
            lock (_telemetryLock) targetSize = CalculateOverlaySize(_scalePercent);
            if (Size == targetSize) return;
            if (Handle != IntPtr.Zero)
            {
                Point center = new Point(Location.X + Width / 2, Location.Y + Height / 2);
                Screen screen = Screen.FromPoint(center);
                bool isRight = center.X > screen.Bounds.X + screen.Bounds.Width / 2;
                int newX = isRight ? Location.X + Width - targetSize.Width : Location.X;
                newX = ClampToDisplay(newX, screen.Bounds.Left, screen.Bounds.Right, targetSize.Width);
                SetBoundsCore(newX, Location.Y, targetSize.Width, targetSize.Height);
            }
            else
            {
                _size = targetSize;
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                StopOverlay();
                _bgBrush.Dispose(); _cpuBrush.Dispose(); _gpuBrush.Dispose(); _dragBgBrush.Dispose();
                _graphCpuPen.Dispose(); _graphGpuPen.Dispose();
                _graphCpuBrush.Dispose(); _graphGpuBrush.Dispose();
                _clipPath.Dispose();
            }
            base.Dispose(disposing);
        }

        private bool UpdateScreenshotVisibility(bool screenshotActive)
        {
            if (Handle == nint.Zero)
                return screenshotActive;

            if (screenshotActive)
            {
                if (!_screenshotHidden)
                {
                    _screenshotHidden = true;
                    NativeMethods.ShowWindow(Handle, NativeMethods.SW_HIDE);
                    SyncOverlayTelemetryDemand();
                }
                return true;
            }

            if (_screenshotHidden)
            {
                _screenshotHidden = false;
                if (!_hidden)
                    NativeMethods.ShowWindow(Handle, NativeMethods.SW_SHOWNOACTIVATE);
                SyncOverlayTelemetryDemand();
            }

            return false;
        }

        private string? GetForegroundProcessName(int pid)
        {
            if (pid == _classifiedPid)
                return _classifiedProcessName;

            _classifiedPid = pid;
            _classifiedProcessName = null;
            try
            {
                using var p = Process.GetProcessById(pid);
                _classifiedProcessName = p.ProcessName;
            }
            catch { }
            return _classifiedProcessName;
        }

    }
}
