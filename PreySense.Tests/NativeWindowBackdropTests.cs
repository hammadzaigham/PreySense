using System.Diagnostics;
using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class NativeWindowBackdropTests
{
    [TestMethod]
    public void OpaqueThemes_NativeSurfaceMatchesTheme_BeforeEntranceFade()
    {
        const string childFlag = "PREYSENSE_BACKDROP_SMOKE_CHILD";
        if (Environment.GetEnvironmentVariable(childFlag) != "1")
        {
            // WPF allows one Application per process. Keep this HWND test from
            // leaving an STA-owned Application behind for subsequent tests.
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            };
            start.ArgumentList.Add("vstest");
            start.ArgumentList.Add(typeof(NativeWindowBackdropTests).Assembly.Location);
            start.ArgumentList.Add(
                $"/TestCaseFilter:FullyQualifiedName={typeof(NativeWindowBackdropTests).FullName}.{nameof(OpaqueThemes_NativeSurfaceMatchesTheme_BeforeEntranceFade)}");
            start.Environment[childFlag] = "1";
            using var process = Process.Start(start)!;
            var output = process.StandardOutput.ReadToEndAsync();
            var error = process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(60000))
            {
                process.Kill(entireProcessTree: true);
                Assert.Fail("The isolated backdrop test timed out.");
            }
            Assert.AreEqual(0, process.ExitCode, output.GetAwaiter().GetResult() + error.GetAwaiter().GetResult());
            return;
        }

        WpfTestApplication.Invoke(() =>
        {
            ApplicationTheme previous = ThemeManager.CurrentTheme;
            try
            {
                ThemeManager.Apply(ApplicationTheme.Dark, persist: false);
                Assert.AreEqual(Color.FromRgb(0, 0, 0), NativeWindowBackdrop.SolidBackground);

                ThemeManager.Apply(ApplicationTheme.Light, persist: false);
                Assert.AreEqual(Color.FromRgb(243, 244, 246), NativeWindowBackdrop.SolidBackground);

                ThemeManager.Apply(ApplicationTheme.Charcoal, persist: false);
                Assert.AreEqual(Color.FromRgb(0x0C, 0x0D, 0x10), NativeWindowBackdrop.SolidBackground);
                Assert.IsFalse(NativeWindowBackdrop.SolidBackground == Colors.White);

                foreach (var theme in new[]
                {
                    ApplicationTheme.Dark,
                    ApplicationTheme.Light,
                    ApplicationTheme.Charcoal
                })
                {
                    ThemeManager.Apply(theme, persist: false);
                    Color expected = NativeWindowBackdrop.SolidBackground;
                    Assert.IsFalse(expected == Colors.White, theme.ToString());

                    var window = new Window
                    {
                        AllowsTransparency = false,
                        WindowStyle = WindowStyle.None,
                        Background = Brushes.Magenta, // sentinel: Apply must replace this
                        Content = new Border { Background = Brushes.Black },
                        ShowInTaskbar = false,
                        ShowActivated = false,
                        Width = 200,
                        Height = 120,
                        WindowStartupLocation = WindowStartupLocation.Manual,
                        Left = -10000,
                        Top = -10000
                    };
                    WindowSystemShadow.SetEnable(window, true);

                    try
                    {
                        _ = new WindowInteropHelper(window).EnsureHandle();
                        WindowSystemShadow.RefreshAfterRestore(window);

                        // Mirrors second-instance Dashboard show: taskbar style then show + entrance prep.
                        window.ShowInTaskbar = true;
                        WindowSystemShadow.RefreshAfterRestore(window);
                        WindowTransition.PrepareEnter(window);
                        window.Show();
                        WindowSystemShadow.RefreshAfterRestore(window);
                        window.UpdateLayout();

                        var source = HwndSource.FromHwnd(new WindowInteropHelper(window).Handle);
                        Assert.IsNotNull(source?.CompositionTarget);
                        Assert.AreEqual(expected, source!.CompositionTarget!.BackgroundColor, theme.ToString());

                        Assert.IsInstanceOfType<SolidColorBrush>(window.Background);
                        var hostColor = ((SolidColorBrush)window.Background).Color;
                        Assert.AreEqual(expected.R, hostColor.R, theme.ToString());
                        Assert.AreEqual(expected.G, hostColor.G, theme.ToString());
                        Assert.AreEqual(expected.B, hostColor.B, theme.ToString());
                        Assert.IsFalse(hostColor == Colors.White, theme.ToString());
                        Assert.IsFalse(hostColor == Colors.Magenta, theme.ToString());
                    }
                    finally
                    {
                        window.Close();
                    }
                }
            }
            finally
            {
                try { ThemeManager.Apply(previous, persist: false); } catch { /* best effort */ }
            }
        });
    }
}
