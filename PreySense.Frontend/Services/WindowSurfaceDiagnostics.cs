using System;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;

namespace PreySense.Frontend.Services;

/// <summary>
/// Opt-in first-frame diagnostics for white-flash investigation.
/// Enable with environment variable PREYSENSE_WINDOW_DIAG=1.
/// </summary>
internal static class WindowSurfaceDiagnostics
{
    private static readonly bool Enabled =
        string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_WINDOW_DIAG"), "1", StringComparison.Ordinal);

    public static void Record(Window window, string phase)
    {
        if (!Enabled || window is null) return;
        try
        {
            IntPtr hwnd = new WindowInteropHelper(window).Handle;
            HwndSource? source = hwnd != IntPtr.Zero ? HwndSource.FromHwnd(hwnd) : null;
            Color? clear = source?.CompositionTarget?.BackgroundColor;
            FrameworkElement? root = window.Content as FrameworkElement;
            double opacity = root?.Opacity ?? double.NaN;
            string bg = DescribeBackground(window.Background);
            AppLogger.Diagnostic(
                $"[WindowDiag] {phase} name={window.GetType().Name} hwnd=0x{hwnd.ToInt64():X} visible={window.IsVisible} " +
                $"loaded={window.IsLoaded} opacity={opacity:0.###} clear={(clear.HasValue ? FormatColor(clear.Value) : "n/a")} " +
                $"windowBg={bg} size={window.ActualWidth:0}x{window.ActualHeight:0} topmost={window.Topmost}");
        }
        catch (Exception ex)
        {
            AppLogger.Error($"[WindowDiag] {phase} failed: {ex.Message}");
        }
    }

    private static string DescribeBackground(Brush? brush) =>
        brush switch
        {
            SolidColorBrush solid => FormatColor(solid.Color),
            null => "null",
            _ => brush.GetType().Name
        };

    private static string FormatColor(Color color) =>
        $"#{color.A:X2}{color.R:X2}{color.G:X2}{color.B:X2}";
}
