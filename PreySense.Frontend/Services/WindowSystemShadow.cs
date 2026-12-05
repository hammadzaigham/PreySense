using System;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Shell;
using System.Windows.Threading;

namespace PreySense.Frontend.Services;

/// <summary>
/// Enables the Windows DWM drop shadow (and Win11 rounded corners) for borderless
/// opaque windows. Replaces WPF <see cref="System.Windows.Media.Effects.DropShadowEffect"/>,
/// which cannot match system chrome when <c>AllowsTransparency</c> is true.
/// </summary>
public static class WindowSystemShadow
{
    private sealed record AppliedSurfaceState(IntPtr Hwnd, bool Glass, bool LightTheme, Color SolidBg, double DpiX, double DpiY);
    private static readonly DependencyProperty AppliedSurfaceProperty = DependencyProperty.RegisterAttached(
        "AppliedSurface", typeof(AppliedSurfaceState), typeof(WindowSystemShadow));
    private static readonly DependencyProperty PendingRefreshProperty = DependencyProperty.RegisterAttached(
        "PendingRefresh", typeof(DispatcherOperation), typeof(WindowSystemShadow));
    private static readonly DependencyProperty NativeHookProperty = DependencyProperty.RegisterAttached(
        "NativeHook", typeof(NativeHook), typeof(WindowSystemShadow));
    private sealed record NativeHook(HwndSource Source, HwndSourceHook Callback);
    public static readonly DependencyProperty EnableProperty = DependencyProperty.RegisterAttached(
        "Enable",
        typeof(bool),
        typeof(WindowSystemShadow),
        new PropertyMetadata(false, OnEnableChanged));

    public static void SetEnable(DependencyObject element, bool value) =>
        element.SetValue(EnableProperty, value);

    public static bool GetEnable(DependencyObject element) =>
        (bool)element.GetValue(EnableProperty);

    private static void OnEnableChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not Window window)
            return;

        if (e.NewValue is not true)
        {
            window.SourceInitialized -= Window_SourceInitialized;
            window.Loaded -= Window_Loaded;
            window.IsVisibleChanged -= Window_IsVisibleChanged;
            window.Closed -= Window_Closed;
            CancelRefresh(window);
            DetachNativeHook(window);
            WindowChrome.SetWindowChrome(window, null!);
            return;
        }

        window.Loaded -= Window_Loaded;
        window.IsVisibleChanged -= Window_IsVisibleChanged;
        window.Closed -= Window_Closed;
        window.SourceInitialized -= Window_SourceInitialized;

        window.Loaded += Window_Loaded;
        window.IsVisibleChanged += Window_IsVisibleChanged;
        window.Closed += Window_Closed;
        window.SourceInitialized += Window_SourceInitialized;

        if (new WindowInteropHelper(window).Handle != IntPtr.Zero)
            EnsureSurface(window);
    }

    private static void Window_SourceInitialized(object? sender, EventArgs e)
    {
        if (sender is not Window window)
            return;
        ApplyWorkAreaBounds(window);
        EnsureSurface(window);
    }

    public static void RefreshTheme(Window window)
    {
        if (!GetEnable(window) || new WindowInteropHelper(window).Handle == IntPtr.Zero) return;
        window.ClearValue(AppliedSurfaceProperty);
        // A visible theme change applies once, after WPF has updated its themed surface.
        if (ThemeManager.IsGlassTheme && window.IsVisible) QueueGlassRefresh(window);
        else { CancelRefresh(window); EnsureSurface(window); }
    }

    /// <summary>
    /// Re-applies the themed HWND clear color after ShowInTaskbar / restore / Show.
    /// Must run for every theme: entrance fades blend against CompositionTarget.
    /// </summary>
    public static void RefreshAfterRestore(Window window) => EnsureSurface(window);

    private static void Window_Loaded(object sender, RoutedEventArgs e)
    {
        var window = (Window)sender;
        EnsureSurface(window);
    }

    private static void Window_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        var window = (Window)sender;
        if (e.NewValue is true)
            EnsureSurface(window);
        else CancelRefresh(window);
    }

    private static void Window_Closed(object? sender, EventArgs e)
    {
        var window = (Window)sender!;
        CancelRefresh(window);
        DetachNativeHook(window);
        window.ClearValue(AppliedSurfaceProperty);
        window.Loaded -= Window_Loaded;
        window.IsVisibleChanged -= Window_IsVisibleChanged;
        window.Closed -= Window_Closed;
        window.SourceInitialized -= Window_SourceInitialized;
    }

    private static void DetachNativeHook(Window window)
    {
        if (window.GetValue(NativeHookProperty) is NativeHook hook && !hook.Source.IsDisposed)
            hook.Source.RemoveHook(hook.Callback);
        window.ClearValue(NativeHookProperty);
    }

    private static void AttachNativeHook(Window window, HwndSource source)
    {
        if (window.GetValue(NativeHookProperty) is NativeHook existing && existing.Source == source) return;
        DetachNativeHook(window);
        IntPtr OnMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
        {
            if (message == WmEraseBkgnd && wParam != IntPtr.Zero && !ThemeManager.IsGlassTheme)
            {
                // Paint the themed clear color before WPF's first composition frame.
                Color color = NativeWindowBackdrop.SolidBackground;
                if (GetClientRect(hwnd, out RectNative client))
                {
                    uint colorRef = (uint)(color.R | (color.G << 8) | (color.B << 16));
                    IntPtr brush = CreateSolidBrush(colorRef);
                    if (brush != IntPtr.Zero)
                    {
                        _ = FillRect(wParam, ref client, brush);
                        _ = DeleteObject(brush);
                    }
                }
                handled = true;
                return (IntPtr)1;
            }

            if (message == WmWindowPosChanging && lParam != IntPtr.Zero && window.WindowState == WindowState.Normal)
                ClampWindowPosition(hwnd, lParam);

            // ShowInTaskbar uses SetWindowPos to hide/show the HWND; WPF IsVisible
            // need not change. Composition/theme/DPI changes also invalidate its frame.
            bool nativeShow = message == WmShowWindow && wParam != IntPtr.Zero
                || message == WmWindowPosChanged && lParam != IntPtr.Zero
                    && (Marshal.PtrToStructure<WindowPosition>(lParam).Flags & SwpShowWindow) != 0;
            if (nativeShow || message is WmDwmCompositionChanged or WmThemeChanged or WmDpiChanged)
            {
                if (message is WmDwmCompositionChanged or WmThemeChanged or WmDpiChanged)
                    window.ClearValue(AppliedSurfaceProperty);
                if (message == WmDpiChanged)
                    window.Dispatcher.InvokeAsync(() => ApplyWorkAreaBounds(window));
                EnsureSurface(window);
            }
            return IntPtr.Zero;
        }
        HwndSourceHook callback = OnMessage;
        source.AddHook(callback);
        window.SetValue(NativeHookProperty, new NativeHook(source, callback));
    }

    private static void CancelRefresh(Window window)
    {
        (window.GetValue(PendingRefreshProperty) as DispatcherOperation)?.Abort();
        window.ClearValue(PendingRefreshProperty);
    }

    /// <summary>
    /// Synchronously stamps the themed window + composition background, then optionally
    /// queues a Glass-only acrylic renew after WPF finishes Show/taskbar work.
    /// </summary>
    private static void EnsureSurface(Window window)
    {
        if (!GetEnable(window) || window.AllowsTransparency) return;
        Apply(window);
        if (ThemeManager.IsGlassTheme && window.IsVisible)
            QueueGlassRefresh(window);
    }

    private static void QueueGlassRefresh(Window window)
    {
        if (!GetEnable(window) || !ThemeManager.IsGlassTheme || !window.IsVisible || window.AllowsTransparency
            || window.GetValue(PendingRefreshProperty) is DispatcherOperation { Status: DispatcherOperationStatus.Pending }) return;
        // WPF and taskbar/owner changes can update the native frame during Show. Renew
        // the material after that work, once per activation/show burst, without a timer.
        window.SetValue(PendingRefreshProperty, window.Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
        {
            window.ClearValue(PendingRefreshProperty);
            if (GetEnable(window) && window.IsVisible && ThemeManager.IsGlassTheme)
                Apply(window);
        })));
    }

    private static void Apply(Window window)
    {
        // AllowsTransparency disables DWM shadows; leave those windows alone.
        if (window.AllowsTransparency)
            return;

        bool glass = ThemeManager.IsGlassTheme;
        // Attach WindowChrome after Loaded so SizeToContent=Height windows do not collapse width during initial layout.
        if (window.IsLoaded)
        {
            var chrome = WindowChrome.GetWindowChrome(window);
            if (chrome is null)
            {
                chrome = new WindowChrome
                {
                    CaptionHeight = 0, ResizeBorderThickness = new Thickness(0),
                    CornerRadius = new CornerRadius(0), UseAeroCaptionButtons = false
                };
                WindowChrome.SetWindowChrome(window, chrome);
            }
            chrome.GlassFrameThickness = glass ? new Thickness(-1) : new Thickness(0, 0, 0, 1);
        }

        IntPtr hwnd = new WindowInteropHelper(window).Handle;
        if (hwnd == IntPtr.Zero)
            return;
        if (HwndSource.FromHwnd(hwnd) is not { } source) return;
        AttachNativeHook(window, source);
        Color solidBg = NativeWindowBackdrop.SolidBackground;
        DpiScale dpi = VisualTreeHelper.GetDpi(window);
        var nextState = new AppliedSurfaceState(hwnd, glass, ThemeManager.IsLightTheme, solidBg, dpi.DpiScaleX, dpi.DpiScaleY);
        if (!glass && Equals(window.GetValue(AppliedSurfaceProperty), nextState) &&
            source.CompositionTarget?.BackgroundColor == solidBg)
            return;
        // Never ClearValue to SystemColors.WindowBrush (white): entrance opacity would flash it.
        window.SetCurrentValue(Window.BackgroundProperty, glass ? Brushes.Transparent : ResolveHostBackground());
        if (!NativeWindowBackdrop.Apply(source, glass))
            window.SetCurrentValue(Window.BackgroundProperty, CreateSolidBrush(solidBg));
        window.SetValue(AppliedSurfaceProperty, nextState);
    }

    private static Brush ResolveHostBackground()
    {
        if (Application.Current?.TryFindResource("WindowHostBgBrush") is Brush brush)
            return brush;
        return CreateSolidBrush(NativeWindowBackdrop.SolidBackground);
    }

    private static SolidColorBrush CreateSolidBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private sealed record WindowSizeLimits(double MinWidth, double MaxWidth, double MaxHeight);

    private static readonly DependencyProperty OriginalSizeLimitsProperty = DependencyProperty.RegisterAttached(
        "OriginalSizeLimits", typeof(WindowSizeLimits), typeof(WindowSystemShadow));

    internal static void ApplyWorkAreaBounds(Window window)
    {
        if (window.WindowState != WindowState.Normal ||
            window.SizeToContent is not (SizeToContent.Height or SizeToContent.WidthAndHeight))
            return;
        if (!TryGetMonitorWorkArea(window, out RectNative work))
            return;

        var monitorWindow = new WindowInteropHelper(window).Handle == IntPtr.Zero ? window.Owner ?? window : window;
        DpiScale dpi = VisualTreeHelper.GetDpi(monitorWindow);
        double maxWorkWidth = Math.Max(1, (work.Right - work.Left) / dpi.DpiScaleX - 16);
        double maxWorkHeight = Math.Max(1, (work.Bottom - work.Top) / dpi.DpiScaleY - 16);

        var limits = window.GetValue(OriginalSizeLimitsProperty) as WindowSizeLimits;
        if (limits is null)
        {
            limits = new WindowSizeLimits(window.MinWidth, window.MaxWidth, window.MaxHeight);
            window.SetValue(OriginalSizeLimitsProperty, limits);
        }

        window.SetCurrentValue(FrameworkElement.MinWidthProperty, Math.Min(limits.MinWidth, maxWorkWidth));
        window.SetCurrentValue(FrameworkElement.MaxWidthProperty, Math.Min(limits.MaxWidth, maxWorkWidth));
        window.SetCurrentValue(FrameworkElement.MaxHeightProperty, Math.Min(limits.MaxHeight, maxWorkHeight));
    }

    private static void ClampWindowPosition(IntPtr hwnd, IntPtr data)
    {
        var position = Marshal.PtrToStructure<WindowPosition>(data);
        bool showing = (position.Flags & SwpShowWindow) != 0;
        bool sizing = (position.Flags & SwpNoSize) == 0;
        if ((!showing && (!sizing || !IsWindowVisible(hwnd))) || !GetWindowRect(hwnd, out RectNative current))
            return;

        bool moving = (position.Flags & SwpNoMove) == 0;
        int left = moving ? position.X : current.Left;
        int top = moving ? position.Y : current.Top;
        int width = sizing ? position.Width : current.Right - current.Left;
        int height = sizing ? position.Height : current.Bottom - current.Top;
        if (width <= 0 || height <= 0)
            return;

        var proposed = new RectNative { Left = left, Top = top, Right = left + width, Bottom = top + height };
        IntPtr monitor = MonitorFromRect(ref proposed, MonitorDefaultToNearest);
        if (!TryGetWorkArea(monitor, out RectNative work))
            return;

        int clampedLeft = Math.Clamp(left, work.Left, Math.Max(work.Left, work.Right - width));
        int clampedTop = Math.Clamp(top, work.Top, Math.Max(work.Top, work.Bottom - height));
        if (clampedLeft == left && clampedTop == top)
            return;

        position.X = clampedLeft;
        position.Y = clampedTop;
        position.Flags &= ~SwpNoMove;
        Marshal.StructureToPtr(position, data, false);
    }

    private static bool TryGetMonitorWorkArea(Window window, out RectNative work)
    {
        work = default;
        IntPtr hwnd = new WindowInteropHelper(window).Handle;
        if (hwnd == IntPtr.Zero && window.Owner is { } owner)
            hwnd = new WindowInteropHelper(owner).Handle;
        if (hwnd == IntPtr.Zero)
            return false;

        return TryGetWorkArea(MonitorFromWindow(hwnd, MonitorDefaultToNearest), out work);
    }

    internal static Size GetMonitorWorkAreaSize(Window window)
    {
        if (!TryGetMonitorWorkArea(window, out RectNative work))
            return SystemParameters.WorkArea.Size;
        var monitorWindow = new WindowInteropHelper(window).Handle == IntPtr.Zero ? window.Owner ?? window : window;
        var dpi = VisualTreeHelper.GetDpi(monitorWindow);
        return new Size((work.Right - work.Left) / dpi.DpiScaleX, (work.Bottom - work.Top) / dpi.DpiScaleY);
    }

    private static bool TryGetWorkArea(IntPtr monitor, out RectNative work)
    {
        work = default;
        var info = new MonitorInfo { cbSize = Marshal.SizeOf<MonitorInfo>() };
        if (monitor == IntPtr.Zero || !GetMonitorInfo(monitor, ref info))
            return false;

        work = info.rcWork;
        return true;
    }

    private const int WmShowWindow = 0x0018;
    private const int WmWindowPosChanging = 0x0046;
    private const int WmWindowPosChanged = 0x0047;
    private const int WmEraseBkgnd = 0x0014;
    private const int WmDwmCompositionChanged = 0x031E;
    private const int WmThemeChanged = 0x031A;
    private const int WmDpiChanged = 0x02E0;
    private const uint SwpShowWindow = 0x0040;
    private const uint SwpNoSize = 0x0001;
    private const uint SwpNoMove = 0x0002;
    private const uint MonitorDefaultToNearest = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct WindowPosition
    {
        public IntPtr Hwnd, InsertAfter;
        public int X, Y, Width, Height;
        public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RectNative
    {
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int cbSize;
        public RectNative rcMonitor;
        public RectNative rcWork;
        public uint dwFlags;
    }

    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr hWnd, out RectNative lpRect);
    [DllImport("user32.dll")] private static extern int FillRect(IntPtr hDC, ref RectNative lprc, IntPtr hbr);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateSolidBrush(uint color);
    [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr hObject);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint dwFlags);
    [DllImport("user32.dll", CharSet = CharSet.Auto)] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MonitorInfo lpmi);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RectNative lpRect);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromRect(ref RectNative rect, uint flags);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool IsWindowVisible(IntPtr hwnd);
}
