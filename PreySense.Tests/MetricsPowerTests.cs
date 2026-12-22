using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
public class MetricsPowerTests
{
    [TestMethod]
    public void FormatsPowerAgainstLiveCpuAndGpuLimits()
    {
        var values = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            CpuPkgPowerWatts = 70,
            CpuPl1Watts = 63,
            CpuPl2Watts = 140,
            CpuThrottleReasons = 0x404,
            GpuPowerWatts = 60,
            GpuPowerLimitWatts = 80,
            GpuThrottleReasons = 0x84
        });

        Assert.AreEqual(70.0.ToString("0.0") + " W", values.CpuPower);
        Assert.AreEqual(60.0.ToString("0.0") + " W", values.GpuPower);
        Assert.AreEqual("PL1 63 W · PL2 140 W", values.CpuLimits);
        Assert.AreEqual(0.5, values.CpuFraction);
        Assert.AreEqual(0.45, values.Pl1Fraction);
        Assert.Contains("PROCHOT", values.CpuReason);
        Assert.AreEqual(0.75, values.GpuFraction);
        Assert.Contains(LocalizationService.Get("Metrics_Power_Brake"), values.GpuReason);
    }

    [TestMethod]
    public void LivePowerAlwaysShowsOneDecimalPlace()
    {
        var values = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            CpuPkgPowerWatts = 0,
            GpuPowerWatts = 45.25f
        });
        Assert.AreEqual(0.0.ToString("0.0") + " W", values.CpuPower);
        Assert.AreEqual(45.25f.ToString("0.0") + " W", values.GpuPower);
    }

    [TestMethod]
    public void MissingGpuReadingsAreUnavailableAndOnlyKnownSleepIsLabeledAsleep()
    {
        var empty = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty);
        Assert.AreEqual("—", empty.GpuPower);
        Assert.AreEqual("—", empty.GpuReason);

        var asleep = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            GpuSensorSupply = GpuSensorSupply.ConfirmedAsleep,
            GpuPowerWatts = 50,
            GpuPowerLimitWatts = 70
        });
        Assert.AreEqual("—", asleep.GpuPower);
        Assert.AreEqual(LocalizationService.Get("Diag_GpuAsleep"), asleep.GpuLimit);
        Assert.AreEqual(string.Empty, asleep.GpuReason);
        Assert.AreEqual(0d, asleep.GpuFraction);
    }

    [TestMethod]
    public void LiveCpuThresholdsUseTighterEnabledValuesAndFallBackToMsr()
    {
        var msr = default(CpuPowerLimitController.PowerLimitsSnapshot) with
        {
            Success = true, Pl1Watts = 85, Pl2Watts = 140, Pl1Enabled = true, Pl2Enabled = true
        };
        var mmio = default(CpuPowerLimitController.MmioPowerLimitsSnapshot) with
        {
            Success = true, Pl1Watts = 65, Pl2Watts = 105, Pl1Enabled = true, Pl2Enabled = false
        };
        Assert.AreEqual(((int?)65, (int?)140), ProductionHardwareService.ResolveObservedCpuPowerLimits(msr, mmio));
        Assert.AreEqual(((int?)85, (int?)140), ProductionHardwareService.ResolveObservedCpuPowerLimits(msr, default));
        Assert.AreEqual(((int?)65, (int?)null), ProductionHardwareService.ResolveObservedCpuPowerLimits(default, mmio));
    }

    [TestMethod]
    public void UnknownActiveThrottleFlagsNeverShowNoActiveLimitOrOther()
    {
        var values = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            CpuThrottleReasons = 0x8000,
            GpuThrottleReasons = 0x8000
        });

        Assert.AreEqual("—", values.CpuReason);
        Assert.AreEqual("—", values.GpuReason);

        var none = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            CpuThrottleReasons = 0,
            GpuThrottleReasons = 0
        });
        Assert.AreEqual(LocalizationService.Get("None"), none.CpuReason);
        Assert.AreEqual(LocalizationService.Get("None"), none.GpuReason);

        var gpuIdle = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
        {
            GpuThrottleReasons = 1
        });
        Assert.AreEqual("Idle", gpuIdle.GpuReason);
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void MetricsWindow_CollapsesUnknownThrottleReasonsAndUsesSubtlePl1Marker()
    {
        WpfTestApplication.Invoke(() =>
        {
            var app = System.Windows.Application.Current!;
            string assemblyName = typeof(PreySense.Frontend.App).Assembly.GetName().Name!;
            var added = new List<System.Windows.ResourceDictionary>();
            foreach (string path in new[]
            {
                "Styles/Colors.xaml",
                "Styles/Typography.xaml",
                "Styles/Spacing.xaml",
                "Styles/LucideIcons.xaml",
                "Styles/Controls.xaml"
            })
            {
                var dict = (System.Windows.ResourceDictionary)System.Windows.Application.LoadComponent(
                    new Uri($"/{assemblyName};component/{path}", UriKind.Relative));
                app.Resources.MergedDictionaries.Add(dict);
                added.Add(dict);
            }

            MetricsWindow? window = null;
            var previousTheme = ThemeManager.CurrentTheme;
            var previousLanguage = LocalizationService.CurrentLanguage;
            try
            {
                window = new MetricsWindow();
                window.RenderLivePower(MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
                {
                    CpuPkgPowerWatts = 45,
                    CpuPl1Watts = 55,
                    CpuPl2Watts = 110,
                    CpuThrottleReasons = 0x8000,
                    GpuPowerWatts = 30,
                    GpuPowerLimitWatts = 80,
                    GpuThrottleReasons = 0x8000
                }));

                Assert.AreEqual(System.Windows.Visibility.Visible, window.LiveCpuReason.Visibility);
                Assert.AreEqual("—", window.LiveCpuReason.Text);
                Assert.AreEqual(System.Windows.Visibility.Visible, window.LiveGpuReason.Visibility);
                Assert.AreEqual("—", window.LiveGpuReason.Text);
                Assert.AreEqual(0.65, window.LiveCpuPl1Marker.Opacity, 0.001);
                Assert.AreSame(
                    window.TryFindResource("TextMutedBrush"),
                    window.LiveCpuPl1Marker.Background);

                var surface = (System.Windows.FrameworkElement)window.Content;
                foreach (var theme in Enum.GetValues<PreySense.Core.Configuration.ApplicationTheme>())
                {
                    ThemeManager.Apply(theme, persist: false);
                    foreach (string language in LocalizationService.Languages)
                    {
                        LocalizationService.SetLanguage(language, persist: false);
                        var values = MetricsWindow.FormatLivePower(TelemetrySnapshot.Empty with
                        {
                            CpuPkgPowerWatts = 85.4f, CpuPl1Watts = 120, CpuPl2Watts = 180,
                            GpuPowerWatts = 126.8f, GpuPowerLimitWatts = 130,
                            CpuThrottleReasons = 0x7ff, GpuThrottleReasons = 0x1ff
                        });
                        window.RenderLivePower(values);
                        foreach (double scale in new[] { 1.0, 1.25, 1.5, 2.0 })
                        {
                            System.Windows.Media.VisualTreeHelper.SetRootDpi(window, new(scale, scale));
                            var size = new System.Windows.Size(window.MinWidth, 600);
                            surface.Measure(size);
                            surface.Arrange(new System.Windows.Rect(size));
                            Assert.AreEqual(window.LiveCpuTrack.ActualWidth, window.LiveGpuBar.ActualWidth, 1.0);
                            foreach (var reason in new[] { window.LiveCpuReason, window.LiveGpuReason })
                            {
                                Assert.AreEqual(System.Windows.Visibility.Visible, reason.Visibility);
                                Assert.AreEqual(System.Windows.TextAlignment.Right, reason.TextAlignment);
                                Assert.AreEqual(System.Windows.TextTrimming.CharacterEllipsis, reason.TextTrimming);
                                Assert.AreEqual(System.Windows.TextWrapping.NoWrap, reason.TextWrapping);
                                Assert.AreEqual(reason.Text, reason.ToolTip);
                                Assert.AreSame(window.TryFindResource("TextSecondaryBrush"), reason.Foreground);
                                Assert.IsGreaterThan(0.0, reason.ActualWidth);
                            }
                        }
                    }
                }
            }
            finally
            {
                window?.Close();
                LocalizationService.SetLanguage(previousLanguage, persist: false);
                ThemeManager.Apply(previousTheme, persist: false);
                foreach (var dict in added)
                    app.Resources.MergedDictionaries.Remove(dict);
            }
        });
    }
}
