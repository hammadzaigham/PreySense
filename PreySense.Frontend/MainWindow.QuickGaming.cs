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
        Rect work = PrepareQuickGamingPlacement(window, foreground);
        WindowSystemShadow.RefreshAfterRestore(window);
        // Keep the search, caption, and cover titles at their native scale during the entrance.
        WindowTransition.PrepareEnter(window, scaleContent: false);
        ShowQuickGamingCentered(window, work);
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

    private static Rect PrepareQuickGamingPlacement(Window window, IntPtr foreground)
    {
        var hwnd = new WindowInteropHelper(window).Handle;
        Rect work = GetCursorMonitorWorkArea();
        var monitor = MonitorFromWindow(foreground, MonitorDefaultToNearest);
        var info = new PlacementMonitorInfo { cbSize = Marshal.SizeOf<PlacementMonitorInfo>() };
        if (foreground != IntPtr.Zero && monitor != IntPtr.Zero && GetMonitorInfo(monitor, ref info))
        {
            var rect = info.rcWork;
            work = new Rect(rect.Left, rect.Top, rect.Right - rect.Left, rect.Bottom - rect.Top);
        }

        // Move the hidden HWND first so WPF uses the destination monitor's DPI.
        SetWindowPos(hwnd, IntPtr.Zero, (int)work.Left, (int)work.Top, 0, 0, MoveWindowOnly);
        WindowSystemShadow.ApplyWorkAreaBounds(window);
        return work;
    }

    internal static void ShowQuickGamingCentered(Window window, Rect work)
    {
        window.Show();
        // Show applies SizeToContent and can replace a pre-show HWND position.
        // Center the final window bounds before playing the entrance animation.
        var hwnd = new WindowInteropHelper(window).Handle;
        var dpi = VisualTreeHelper.GetDpi(window);
        double widthPx = window.ActualWidth * dpi.DpiScaleX;
        double heightPx = window.ActualHeight * dpi.DpiScaleY;
        MoveWindowWithinWorkArea(hwnd, work, work.Left + (work.Width - widthPx) / 2,
            work.Top + (work.Height - heightPx) / 2, widthPx, heightPx);
    }
}
