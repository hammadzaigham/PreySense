using System;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.Services;

namespace PreySense.Frontend;

public partial class MainWindow
{
    private DateTime _lastAutoDismissUtc = DateTime.MinValue;
    private bool _absorbNextTrayToggle;
    private bool _visibilityHooksAttached;
    private const int TrayToggleAbsorbMs = 280;

    public enum DashboardShowReason
    {
        TrayToggle,
        TrayMenuOpen,
        TrayDoubleClick,
        Hotkey,
        ManualLaunch,
        SecondInstance
    }

    /// <summary>Explicitly show or activate the Dashboard flyout (never toggles).</summary>
    public void ShowDashboard(DashboardShowReason reason = DashboardShowReason.ManualLaunch)
    {
        RunOnUi(() => ShowDashboardCore(reason));
    }

    public void ToggleDashboard()
    {
        RunOnUi(() =>
        {
            if (_isExplicitExit) return;
            if (_absorbNextTrayToggle &&
                (DateTime.UtcNow - _lastAutoDismissUtc).TotalMilliseconds < TrayToggleAbsorbMs)
            {
                _absorbNextTrayToggle = false;
                return;
            }
            _absorbNextTrayToggle = false;

            if (!_visibilitySession.IsHidden && IsVisible && !AutoHideScope.IsSuppressed
                && IsDashboardForeground())
            {
                HideDashboard();
                return;
            }

            ShowDashboardCore(DashboardShowReason.TrayToggle);
        });
    }

    public void ToggleAppVisibility() =>
        RunOnUi(() =>
        {
            if (_isExplicitExit) return;
            if (!_visibilitySession.IsHidden && IsVisible && !AutoHideScope.IsSuppressed
                && IsDashboardForeground())
                HideDashboard();
            else
                ShowDashboardCore(DashboardShowReason.Hotkey);
        });

    private bool _hasShownDashboard;

    private void ShowDashboardCore(DashboardShowReason reason)
    {
        if (_isExplicitExit) return;
        _flyoutCoordinator.PrepareShowGroupA(() => DismissQuickGaming(instant: true, restoreFocus: false));

        // Already visible and idle — activate only; do not replay entrance animation.
        if (!_visibilitySession.IsHidden && IsVisible && !_visibilitySession.IsOpening
            && !_visibilitySession.IsClosing)
        {
            Topmost = true;
            if (reason is DashboardShowReason.Hotkey or DashboardShowReason.SecondInstance)
                RequestForegroundFromHotkey(this);
            else
                RequestForeground(this);
            _visibilitySession.RecordForeground(IsDashboardForeground());
            RestoreHiddenToolWindowWithDashboard();
            return;
        }

        long revision = _visibilitySession.BeginShow();
        try
        {
            // Keep ShowInTaskbar=True (XAML) so visible Dashboard appears in taskbar without HWND recreation.
            Topmost = true;
            bool nearTray = reason is DashboardShowReason.TrayToggle or DashboardShowReason.TrayMenuOpen
                or DashboardShowReason.TrayDoubleClick;
            IntPtr trayHwnd = new WindowInteropHelper(this).Handle;
            bool wasMinimized = WindowState == WindowState.Minimized;
            if (wasMinimized) WindowState = WindowState.Normal;

            bool needsEnter = !IsVisible || wasMinimized || _visibilitySession.IsOpening;
            if (!IsVisible)
            {
                PlaceDashboard(nearTray, trayHwnd, Services.TrayIconManager.TrayIconId);
                WindowSystemShadow.RefreshAfterRestore(this);
                WindowSurfaceDiagnostics.Record(this, "dashboard-pre-show");
                WindowTransition.PrepareEnter(this);
                Show();
                _hasShownDashboard = true;
                WindowSystemShadow.RefreshAfterRestore(this);
                WindowSurfaceDiagnostics.Record(this, "dashboard-post-show");
            }

            if (needsEnter)
                WindowTransition.PlayEnter(this, wasMinimized);

            if (reason is DashboardShowReason.Hotkey or DashboardShowReason.SecondInstance)
                RequestForegroundFromHotkey(this);
            else
                RequestForeground(this);
            _visibilitySession.RecordForeground(IsDashboardForeground());
            RestoreHiddenToolWindowWithDashboard();
        }
        finally
        {
            // Shell activation and first-frame work can still be queued during a launch.
            var settlePriority = reason is DashboardShowReason.ManualLaunch or DashboardShowReason.SecondInstance
                ? DispatcherPriority.ContextIdle : DispatcherPriority.Input;
            Dispatcher.BeginInvoke(settlePriority, () =>
            {
                if (_visibilitySession.Revision != revision || _isExplicitExit) return;
                if (IsVisible) WindowSystemShadow.RefreshAfterRestore(this);
                _visibilitySession.CompleteShow(revision);
                QueueAutoHide();
            });
        }
    }

    public void HideDashboard(bool instant = false)
    {
        RunOnUi(() =>
        {
            if (AutoHideScope.IsSuppressed && !instant) return;
            if (!_visibilitySession.BeginHide()) return;
            long hideRevision = _visibilitySession.Revision;
            Topmost = false;
            HideDashboardWithTransition(hideRevision, instant || WindowState == WindowState.Minimized);
        });
    }

    /// <summary>Click-away / focus-loss hide of the Dashboard only.</summary>
    public void HideApplicationWindowsForAutoHide() => HideDashboard();

    private void HideDashboardWithTransition(long hideRevision, bool instant)
    {
        void CommitHide()
        {
            try
            {
                if (WindowState == WindowState.Minimized)
                    WindowState = WindowState.Normal;
                Topmost = false;
                HideActiveToolWindowWithDashboard();
                Hide();
                _visibilitySession.CompleteHide(hideRevision);
            }
            catch (InvalidOperationException) { /* closed during hide */ }
        }

        if (instant)
        {
            WindowTransition.Cancel(this);
            CommitHide();
            return;
        }

        WindowTransition.PlayExit(
            this,
            shouldCommit: () => !_isExplicitExit && _visibilitySession.IsHidden
                && _visibilitySession.Revision == hideRevision,
            commitHide: CommitHide);
    }

    internal void UpdateForegroundActivityTracking()
    {
        bool shouldTrack = !_isExplicitExit && !_sessionResourcesDisposed && (IsVisible || _quickGamingWindow is not null);
        if (shouldTrack)
        {
            AttachVisibilityHooks();
            _windowActivityEvents ??= new PreySense.Core.Services.ForegroundWindowEvents(window =>
            {
                bool? appForeground = IsApplicationForeground(window);
                _quickGamingVisibilitySession.RecordForeground(appForeground);
                // A queued notification can describe an HWND that already lost foreground.
                // QueueAutoHide samples the current foreground before arming the dashboard.
                QueueAutoHide();
            });
        }
        else
        {
            DetachVisibilityHooks();
            _windowActivityEvents?.Dispose();
            _windowActivityEvents = null;
        }
    }

    private void AttachVisibilityHooks()
    {
        if (_visibilityHooksAttached) return;
        _visibilityHooksAttached = true;
        Deactivated += OnDashboardDeactivated;
        StateChanged += OnDashboardStateChanged;
        AutoHideScope.ScopeExited += OnAutoHideScopeExited;
    }

    private void DetachVisibilityHooks()
    {
        if (!_visibilityHooksAttached) return;
        _visibilityHooksAttached = false;
        Deactivated -= OnDashboardDeactivated;
        StateChanged -= OnDashboardStateChanged;
        AutoHideScope.ScopeExited -= OnAutoHideScopeExited;
    }

    private void OnDashboardStateChanged(object? sender, EventArgs e)
    {
        if (_isExplicitExit) return;
        if (WindowState == WindowState.Minimized)
            HideActiveToolWindowWithDashboard();
        else if (WindowState == WindowState.Normal && IsVisible)
            RestoreHiddenToolWindowWithDashboard();
    }

    private void HideActiveToolWindowWithDashboard()
    {
        foreach (Window window in _toolWindows.Values)
        {
            if (!window.IsVisible) continue;
            _hiddenToolWindowWithDashboard = window;
            foreach (Window child in window.OwnedWindows)
            {
                if (child.IsVisible)
                    child.Hide();
            }
            if (window.WindowState == WindowState.Minimized)
                window.WindowState = WindowState.Normal;
            window.Hide();
            break;
        }
    }

    private void RestoreHiddenToolWindowWithDashboard()
    {
        if (_hiddenToolWindowWithDashboard is not { } window) return;
        _hiddenToolWindowWithDashboard = null;
        if (!_toolWindows.ContainsValue(window)) return;

        try
        {
            Topmost = false;
            if (window.WindowState == WindowState.Minimized)
                window.WindowState = WindowState.Normal;
            if (!window.IsVisible)
                window.Show();
            foreach (Window child in window.OwnedWindows)
            {
                if (!child.IsVisible)
                    child.Show();
            }
            RequestForeground(window);
        }
        catch (InvalidOperationException)
        {
            // Window closed before restoration.
        }
    }

    private void OnDashboardDeactivated(object? sender, EventArgs e)
    {
        if (_visibilitySession.IsOpening) return;
        Topmost = false;
        QueueAutoHide();
    }

    private void OnAutoHideScopeExited()
    {
        if (_isExplicitExit || _sessionResourcesDisposed || Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished)
            return;
        if (Dispatcher.CheckAccess())
            QueueAutoHide();
        else
            _ = Dispatcher.BeginInvoke(DispatcherPriority.Input, QueueAutoHide);
    }

    internal void QueueAutoHide()
    {
        if (_isExplicitExit || AutoHideScope.IsSuppressed || Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished)
            return;
        long dashboardRevision = _visibilitySession.Revision;
        long quickGamingRevision = _quickGamingVisibilitySession.Revision;
        Dispatcher.BeginInvoke(DispatcherPriority.Input, () =>
        {
            if (_isExplicitExit || AutoHideScope.IsSuppressed)
                return;

            IntPtr foreground = GetForegroundWindow();
            // Internal focus (Settings, Tuning, dialogs, popups) must not dismiss flyouts.
            // Only an unrelated external foreground window triggers auto-hide.
            bool? preySenseForeground = IsApplicationForeground(foreground);

            if (_quickGamingWindow is { } quickWindow && quickWindow.IsVisible
                && _quickGamingVisibilitySession.CanAutoHide(quickGamingRevision))
            {
                if (preySenseForeground == true)
                    _quickGamingVisibilitySession.RecordForeground(true);
                else if (_quickGamingVisibilitySession.ShouldAutoHide(quickGamingRevision, preySenseForeground))
                    DismissQuickGaming();
            }

            if (!IsVisible || !_visibilitySession.CanAutoHide(dashboardRevision))
                return;
            if (preySenseForeground == true)
            {
                _visibilitySession.RecordForeground(true);
                return;
            }
            if (!_visibilitySession.ShouldAutoHide(dashboardRevision, preySenseForeground))
                return;
            _lastAutoDismissUtc = DateTime.UtcNow;
            _absorbNextTrayToggle = true;
            HideDashboard();
        });
    }

    private void OnDashboardPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || e.Handled) return;
        if (AutoHideScope.IsSuppressed) return;
        if (HasOpenPopup()) return;
        e.Handled = true;
        HideDashboard();
    }

    internal static bool HasOpenPopup()
    {
        if (Keyboard.FocusedElement is System.Windows.Controls.ContextMenu { IsOpen: true }
            or System.Windows.Controls.MenuItem { IsSubmenuOpen: true })
            return true;
        if (Application.Current is null) return false;
        foreach (Window window in Application.Current.Windows)
        {
            if (window is Views.ModeToastWindow) continue;
            if (FindOpenPopup(window)) return true;
        }
        return false;
    }

    private static bool FindOpenPopup(DependencyObject root)
    {
        if (root is System.Windows.Controls.Primitives.Popup { IsOpen: true })
            return true;
        int count = System.Windows.Media.VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            if (FindOpenPopup(System.Windows.Media.VisualTreeHelper.GetChild(root, i)))
                return true;
        }
        return false;
    }

    private bool IsDashboardForeground()
    {
        IntPtr foreground = GetForegroundWindow();
        if (foreground == IntPtr.Zero) return false;
        IntPtr hwnd = new WindowInteropHelper(this).Handle;
        if (foreground == hwnd) return true;
        // In-process popups (ComboBox, etc.) still count as Dashboard interaction.
        return IsApplicationForeground(foreground) == true
            && (_quickGamingWindow is null || new WindowInteropHelper(_quickGamingWindow).Handle != foreground)
            && !_toolWindows.Values.Any(w => w.IsVisible
                && new WindowInteropHelper(w).Handle == foreground);
    }

    private static bool? IsApplicationForeground(IntPtr foreground)
    {
        if (foreground == IntPtr.Zero) return null;
        if (GetWindowThreadProcessId(foreground, out uint processId) == 0 || processId == 0) return null;
        return processId == (uint)Environment.ProcessId;
    }

    private static void RequestForeground(Window window)
    {
        if (!window.Dispatcher.CheckAccess())
        {
            _ = window.Dispatcher.BeginInvoke(() => RequestForeground(window));
            return;
        }
        if (!window.IsVisible) window.Show();
        if (window.WindowState == WindowState.Minimized) window.WindowState = WindowState.Normal;
        IntPtr hwnd = new WindowInteropHelper(window).EnsureHandle();
        ShowWindow(hwnd, SwRestore);
        window.Activate();
        if (GetForegroundWindow() == hwnd) return;
        // Soft request only — do not merge input queues as a routine hammer.
        SetForegroundWindow(hwnd);
        window.Activate();
    }

    private static void RequestForegroundFromHotkey(Window window)
    {
        RequestForeground(window);
        IntPtr hwnd = new WindowInteropHelper(window).Handle;
        if (hwnd == IntPtr.Zero) return;
        IntPtr fg = GetForegroundWindow();
        if (fg == hwnd) return;

        // Global hotkeys invoked while hidden in the tray must bypass Windows' background
        // foreground-lock so QuickGamingWindow receives keyboard/controller focus immediately.
        uint fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out _) : 0;
        uint currentThread = GetCurrentThreadId();
        bool attached = fgThread != 0 && fgThread != currentThread && AttachThreadInput(fgThread, currentThread, true);
        try
        {
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
        }
        finally
        {
            if (attached)
                AttachThreadInput(fgThread, currentThread, false);
        }
        window.Activate();
    }

    private void PlaceDashboard(bool nearTray, IntPtr trayHwnd, int trayIconId)
    {
        if (nearTray &&
            TryGetNotifyIconRect(trayHwnd, trayIconId, out Rect iconRect) &&
            iconRect.Width > 0 && iconRect.Height > 0)
        {
            PlaceNearTray(iconRect);
            return;
        }

        if (!_hasShownDashboard)
        {
            // EnsureHandle was called for the tray icon. WPF still centers the first show
            // after SizeToContent layout, when the real Dashboard height is known.
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            return;
        }

        PlaceCenteredOnMonitor(GetCursorMonitorWorkArea());
    }

    private void PlaceNearTray(Rect iconRectPx)
    {
        Rect work = GetWorkAreaForPoint(iconRectPx.TopLeft);
        var (hwnd, dpi) = PrepareDashboardPlacement(work);
        var (widthDip, heightDip) = MeasureDashboardDip(work, dpi);
        double width = widthDip * dpi.DpiScaleX;
        double height = heightDip * dpi.DpiScaleY;
        double left = iconRectPx.Left + (iconRectPx.Width - width) / 2;
        double top = iconRectPx.Top + (iconRectPx.Height - height) / 2;

        // Place inward from the nearest tray edge, including vertical taskbars.
        double gapX = 8 * dpi.DpiScaleX;
        double gapY = 8 * dpi.DpiScaleY;
        if (iconRectPx.Bottom <= work.Top)
            top = work.Top + gapY;
        else if (iconRectPx.Top >= work.Bottom)
            top = work.Bottom - height - gapY;
        else if (iconRectPx.Right <= work.Left)
            left = work.Left + gapX;
        else if (iconRectPx.Left >= work.Right)
            left = work.Right - width - gapX;
        else
            top = iconRectPx.Top - height - gapY;

        MoveWindowWithinWorkArea(hwnd, work, left, top, width, height);
    }

    private void PlaceCenteredOnMonitor(Rect work)
    {
        var (hwnd, dpi) = PrepareDashboardPlacement(work);
        var (widthDip, heightDip) = MeasureDashboardDip(work, dpi);
        double width = widthDip * dpi.DpiScaleX;
        double height = heightDip * dpi.DpiScaleY;
        MoveWindowWithinWorkArea(hwnd, work, work.Left + (work.Width - width) / 2,
            work.Top + (work.Height - height) / 2, width, height);
    }

    private (IntPtr Hwnd, DpiScale Dpi) PrepareDashboardPlacement(Rect work)
    {
        WindowStartupLocation = WindowStartupLocation.Manual;
        IntPtr hwnd = new WindowInteropHelper(this).EnsureHandle();
        // Move the hidden HWND first so its layout uses the destination monitor's DPI.
        SetWindowPos(hwnd, IntPtr.Zero, (int)work.Left, (int)work.Top, 0, 0, MoveWindowOnly);
        WindowSystemShadow.ApplyWorkAreaBounds(this);
        return (hwnd, VisualTreeHelper.GetDpi(this));
    }

    private const uint MoveWindowOnly = 0x0015; // NOSIZE | NOZORDER | NOACTIVATE

    private static void MoveWindowWithinWorkArea(IntPtr hwnd, Rect work, double left, double top, double width, double height)
    {
        left = Math.Clamp(left, work.Left, Math.Max(work.Left, work.Right - width));
        top = Math.Clamp(top, work.Top, Math.Max(work.Top, work.Bottom - height));
        SetWindowPos(hwnd, IntPtr.Zero, (int)Math.Round(left), (int)Math.Round(top), 0, 0, MoveWindowOnly);
    }

    private (double Width, double Height) MeasureDashboardDip(Rect workPx, DpiScale dpi)
    {
        double width = Math.Min(double.IsNaN(Width) ? 500 : Width, MaxWidth);
        double maxHeight = Math.Max(1, workPx.Height / dpi.DpiScaleY - 16);

        double height;
        if (Height > 0 && !double.IsNaN(Height))
        {
            height = Height;
        }
        else if (Content is FrameworkElement content)
        {
            content.Measure(new Size(width, maxHeight));
            height = content.DesiredSize.Height > 0 ? content.DesiredSize.Height : 509;
        }
        else
        {
            height = 509;
        }

        return (width, Math.Min(height, maxHeight));
    }

    private static Rect GetCursorMonitorWorkArea()
    {
        GetCursorPos(out PlacementPoint pt);
        return GetWorkAreaForPoint(new Point(pt.X, pt.Y));
    }

    private static Rect GetWorkAreaForPoint(Point point)
    {
        IntPtr monitor = MonitorFromPoint(new PlacementPoint { X = (int)point.X, Y = (int)point.Y }, MonitorDefaultToNearest);
        var info = new PlacementMonitorInfo { cbSize = Marshal.SizeOf<PlacementMonitorInfo>() };
        if (monitor != IntPtr.Zero && GetMonitorInfo(monitor, ref info))
        {
            return new Rect(
                info.rcWork.Left,
                info.rcWork.Top,
                info.rcWork.Right - info.rcWork.Left,
                info.rcWork.Bottom - info.rcWork.Top);
        }
        return SystemParameters.WorkArea;
    }

    private static bool TryGetNotifyIconRect(IntPtr hwnd, int id, out Rect rect)
    {
        rect = default;
        var idStruct = new NotifyIconIdentifier
        {
            cbSize = (uint)Marshal.SizeOf<NotifyIconIdentifier>(),
            hWnd = hwnd,
            uID = (uint)id,
            guidItem = Guid.Empty
        };
        int hr = Shell_NotifyIconGetRect(ref idStruct, out PlacementRect rc);
        if (hr != 0) return false;
        rect = new Rect(rc.Left, rc.Top, Math.Max(0, rc.Right - rc.Left), Math.Max(0, rc.Bottom - rc.Top));
        return true;
    }

    private const int SwRestore = 9;
    private const uint MonitorDefaultToNearest = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct PlacementPoint { public int X, Y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct PlacementRect { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct PlacementMonitorInfo
    {
        public int cbSize;
        public PlacementRect rcMonitor;
        public PlacementRect rcWork;
        public uint dwFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NotifyIconIdentifier
    {
        public uint cbSize;
        public IntPtr hWnd;
        public uint uID;
        public Guid guidItem;
    }

    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
    [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] private static extern bool GetCursorPos(out PlacementPoint lpPoint);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(PlacementPoint pt, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Auto)] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref PlacementMonitorInfo lpmi);
    [DllImport("shell32.dll", SetLastError = true)] private static extern int Shell_NotifyIconGetRect(ref NotifyIconIdentifier identifier, out PlacementRect iconLocation);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
}
