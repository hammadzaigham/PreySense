using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;

namespace PreySense.Frontend;

public partial class MainWindow
{
    private QuickGamingWindow? _quickGamingWindow;
    private WindowVisibilitySession _quickGamingVisibilitySession => _flyoutCoordinator.QuickGaming;

    private void ToggleQuickGaming()
    {
        if (_isExplicitExit || _sessionResourcesDisposed || DataContext is not MainViewModel vm)
            return;
        if (_quickGamingWindow is not null)
        {
            if (!_quickGamingVisibilitySession.IsHidden)
            {
                DismissQuickGaming();
                return;
            }
            DismissQuickGaming(instant: true, restoreFocus: false);
        }

        var foreground = GetForegroundWindow();
        _flyoutCoordinator.PrepareShowGroupB(HideGroupAForQuickGaming);
        var window = new QuickGamingWindow(vm, () => ShowToolWindow<GamesWindow>());
        _quickGamingWindow = window;
        long showRevision = _quickGamingVisibilitySession.BeginShow();
        UpdateForegroundActivityTracking();

        // Keep QuickGaming above other apps when invoked from tray or over a fullscreen/borderless game;
        // Deactivated clears Topmost once the user moves away.
        window.Topmost = true;
        _ = new WindowInteropHelper(window).EnsureHandle();
        window.DismissStarted += () => _quickGamingVisibilitySession.BeginHide();
        window.Activated += (_, _) => _quickGamingVisibilitySession.RecordForeground(true);
        window.Deactivated += (_, _) =>
        {
            window.Topmost = false;
            QueueAutoHide();
        };
        window.Closed += (_, _) =>
        {
            if (!_quickGamingVisibilitySession.IsHidden)
                _quickGamingVisibilitySession.BeginHide();
            _quickGamingVisibilitySession.CompleteHide(_quickGamingVisibilitySession.Revision);
            _quickGamingWindow = null;
            UpdateForegroundActivityTracking();
            if (!_isExplicitExit && !_sessionResourcesDisposed && window.ShouldRestoreFocus &&
                foreground != IntPtr.Zero && IsWindow(foreground) &&
                (window.IsCurrentGameWindow(foreground) || IsApplicationForeground(foreground) != true))
                SetForegroundWindow(foreground);
        };
        Topmost = false;
        PlaceQuickGaming(window, foreground);
        WindowSystemShadow.RefreshAfterRestore(window);
        WindowTransition.PrepareEnter(window);
        window.Show();
        WindowTransition.PlayEnter(window);
        RequestForegroundFromHotkey(window);
        window.FocusSearchOnOpen();

        _ = Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Input, () =>
        {
            _quickGamingVisibilitySession.CompleteShow(showRevision);
            _quickGamingVisibilitySession.RecordForeground(IsApplicationForeground(GetForegroundWindow()));
            if (window.IsVisible)
                QueueAutoHide();
        });
    }

    internal void DismissQuickGaming(bool instant = false, bool restoreFocus = true)
    {
        if (_quickGamingWindow is not { } window)
            return;

        if (!restoreFocus)
        {
            window.SuppressFocusRestore = true;
            window.ShouldRestoreFocus = false;
        }

        if (instant)
        {
            _quickGamingVisibilitySession.BeginHide();
            window.CloseImmediately(suppressFocusRestore: !restoreFocus);
            _quickGamingVisibilitySession.CompleteHide(_quickGamingVisibilitySession.Revision);
            return;
        }

        if (!_quickGamingVisibilitySession.BeginHide())
            return;
        window.Close();
    }

    private void HideGroupAForQuickGaming()
    {
        HideDashboard(instant: true);
        if (Application.Current is null)
            return;

        foreach (Window window in Application.Current.Windows)
        {
            if (ReferenceEquals(window, this) || ReferenceEquals(window, _quickGamingWindow))
                continue;
            if (window is ModeToastWindow || !window.IsVisible)
                continue;

            WindowTransition.Cancel(window);
            window.Hide();
        }
    }

    private static void PlaceQuickGaming(Window window, IntPtr foreground)
    {
        var hwnd = new WindowInteropHelper(window).Handle;
        var monitor = MonitorFromWindow(foreground, MonitorDefaultToNearest);
        var info = new PlacementMonitorInfo { cbSize = Marshal.SizeOf<PlacementMonitorInfo>() };
        if (monitor == IntPtr.Zero || !GetMonitorInfo(monitor, ref info))
            return;

        var work = info.rcWork;
        // Move the hidden HWND first so WPF uses the destination monitor's DPI.
        const uint moveOnly = 0x0015; // NOSIZE | NOZORDER | NOACTIVATE
        SetWindowPos(hwnd, IntPtr.Zero, work.Left, work.Top, 0, 0, moveOnly);
        var dpi = VisualTreeHelper.GetDpi(window);
        double workWidth = (work.Right - work.Left) / dpi.DpiScaleX;
        if (window.MinWidth > workWidth)
            window.MinWidth = workWidth;
        window.MaxWidth = workWidth;
        window.MaxHeight = (work.Bottom - work.Top) / dpi.DpiScaleY;
        int width = (int)(Math.Min(window.Width, window.MaxWidth) * dpi.DpiScaleX);
        double desiredHeight = window.Height;
        if (double.IsNaN(desiredHeight) && window.Content is FrameworkElement content)
        {
            content.Measure(new Size(width / dpi.DpiScaleX, window.MaxHeight));
            desiredHeight = content.DesiredSize.Height;
        }
        int height = (int)(Math.Min(desiredHeight, window.MaxHeight) * dpi.DpiScaleY);
        SetWindowPos(hwnd, IntPtr.Zero, work.Left + (work.Right - work.Left - width) / 2,
            work.Top + (work.Bottom - work.Top - height) / 2, 0, 0, moveOnly);
    }
}
