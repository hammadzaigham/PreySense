using System.Diagnostics;
using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using PreySense.Core.Configuration;
using PreySense.Core.Diagnostics;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
[DoNotParallelize]
public sealed class HardwareDiagnosticsLayoutTests
{
    private const string ChildFlag = "PREYSENSE_DIAGNOSTIC_LAYOUT_CHILD";

    [TestMethod]
    public void PowerTablesRenderWithSelectableValuesAndFixedActions()
    {
        if (Environment.GetEnvironmentVariable(ChildFlag) != "1")
        {
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardOutput = true, RedirectStandardError = true
            };
            start.ArgumentList.Add("vstest");
            start.ArgumentList.Add(typeof(HardwareDiagnosticsLayoutTests).Assembly.Location);
            start.ArgumentList.Add($"/TestCaseFilter:FullyQualifiedName={typeof(HardwareDiagnosticsLayoutTests).FullName}.{nameof(PowerTablesRenderWithSelectableValuesAndFixedActions)}");
            start.Environment[ChildFlag] = "1";
            using var process = Process.Start(start)!;
            var output = process.StandardOutput.ReadToEndAsync();
            var error = process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(30000))
            {
                process.Kill(entireProcessTree: true);
                Assert.Fail("The isolated WPF diagnostics test timed out.");
            }
            Assert.AreEqual(0, process.ExitCode, output.GetAwaiter().GetResult() + error.GetAwaiter().GetResult());
            return;
        }

        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try
            {
                var app = new PreySense.Frontend.App { SuppressStartupForTests = true };
                app.InitializeComponent();
                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                LocalizationService.SetLanguage("en-US", persist: false);
                ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                var window = new DiagnosticsWindow();
                try
                {
                    if (Environment.GetEnvironmentVariable("PREYSENSE_DIAGNOSTICS_CAPTURE") is { Length: > 0 })
                    {
                        window.ShowActivated = false;
                        window.Show();
                    }
                    var report = new HardwareDiagnosticsReport("Acer", "Fixture", "1.0", "Windows", "3.2.1", "fixture",
                        "CPU", ["NVIDIA"], "Ready", ["Balanced"], [], [], DateTimeOffset.Now,
                        ActivePerformanceMode: "Balanced",
                        PowerSource: "Battery",
                        CpuPower: new CpuPowerDiagnosticsSection(ConfiguredPl1Watts: 65, ConfiguredPl2Watts: 140, ConfiguredTauSeconds: 0,
                            EcRequestedPl1Watts: 90, EcRequestedPl2Watts: 160, MsrPl1Watts: 45, MsrPl2Watts: 80,
                            MsrLocked: false, MmioPl1Watts: 65, MmioPl2Watts: 140, MmioLocked: false,
                            FactoryModeLimits: [new("Eco", 25, 25), new("Quiet", 40, 50), new("Balanced", 55, 55),
                                new("Performance", 70, 90), new("Turbo", 90, 160)],
                            FactoryModeLimitSource: "ERM4"),
                        GpuDisplay: new GpuDisplayDiagnosticsSection(CurrentGpuMode: "iGPU Only", FactoryGpuPowerLimitWatts: 70, EnforcedGpuPowerLimitWatts: 59,
                            GpuPowerRangeStatus: "dGPU asleep", VbiosDefaultPowerLimitWatts: 115,
                            EcVgafDgpuActive: false,
                            DisplayPanel: "SDC41AB", CurrentRefreshRate: "240 Hz", SupportedRefreshRates: "60 Hz, 240 Hz"),
                        FansThermal: new FansThermalDiagnosticsSection(LiveTableSourceStatus: "Live EC XRAM",
                            NativeFanControlStatus: "Disabled", CoolingVariantBit: 0,
                            CoolingVariantSource: PreySense.Mode.FanVariantSource.DirectEcXramSelector),
                        BatteryAc: new BatteryAcDiagnosticsSection(),
                        LightingEc: new LightingEcDiagnosticsSection(BacklightTimeoutSeconds: 45, EcTimeoutSeconds: 60,
                            ConfiguredRgbBrightness: 50, EcPwmBrightness: 75));
                    window.ApplyReport(report);
                    ((Expander)window.FindName("ExpSystem")).IsExpanded = false;
                    ((Expander)window.FindName("ExpCpuPower")).IsExpanded = true;
                    var root = (FrameworkElement)window.Content;
                    var size = new Size(620, 735);
                    root.Measure(size);
                    root.Arrange(new Rect(size));
                    root.UpdateLayout();
                    var limits = (HeaderedItemsControl)window.FindName("CpuLimitsTable");
                    var factory = (HeaderedItemsControl)window.FindName("FactoryLimitsTable");
                    Assert.AreEqual(4, limits.Items.Count);
                    Assert.AreEqual(5, factory.Items.Count);
                    var mismatch = Descendants<TextBox>(limits).First(value => value.Text == "45 W");
                    Assert.AreEqual(TextAlignment.Right, mismatch.TextAlignment);

                    Assert.IsNull(window.FindName("TextLoading"));
                    var statusText = (TextBlock)window.FindName("TextLastCollected");
                    var refreshBtn = (Button)window.FindName("BtnRefresh");
                    var diagScroll = (ScrollViewer)window.FindName("DiagnosticsScroll");

                    double completedScrollTop = diagScroll.TranslatePoint(new Point(0, 0), root).Y;
                    double completedRefreshLeft = refreshBtn.TranslatePoint(new Point(0, 0), root).X;
                    Assert.IsTrue(refreshBtn.IsEnabled);
                    Assert.StartsWith("Last collected:", statusText.Text);

                    window.SetCollectionStatus(isCollecting: true);
                    root.UpdateLayout();
                    Assert.AreEqual(LocalizationService.Get("Collecting_Diagnostics"), statusText.Text);
                    Assert.IsFalse(refreshBtn.IsEnabled);
                    Assert.AreEqual(completedScrollTop, diagScroll.TranslatePoint(new Point(0, 0), root).Y, 0.5);
                    Assert.AreEqual(completedRefreshLeft, refreshBtn.TranslatePoint(new Point(0, 0), root).X, 0.5);

                    var narrow = new Size(360, 735);
                    root.Measure(narrow);
                    root.Arrange(new Rect(narrow));
                    root.UpdateLayout();
                    double narrowStatusRight = statusText.TranslatePoint(new Point(statusText.ActualWidth, 0), root).X;
                    double narrowRefreshLeft = refreshBtn.TranslatePoint(new Point(0, 0), root).X;
                    Assert.IsLessThanOrEqualTo(narrowRefreshLeft, narrowStatusRight);

                    root.Measure(size);
                    root.Arrange(new Rect(size));
                    root.UpdateLayout();

                    window.SetCollectionStatus(isCollecting: false, DateTimeOffset.UtcNow);
                    Assert.IsTrue(refreshBtn.IsEnabled);
                    Assert.StartsWith("Last collected:", statusText.Text);
                    Assert.AreEqual(FontWeights.SemiBold, mismatch.FontWeight);
                    Assert.AreEqual("Configured: 65 W", mismatch.ToolTip);
                    var activeMode = Descendants<TextBlock>(factory).Single(label => label.Text == "Balanced");
                    Assert.AreEqual(FontWeights.SemiBold, activeMode.FontWeight);
                    Assert.IsTrue(Descendants<TextBlock>(limits).Any(label => label.Text == "Sustained"));
                    Assert.IsTrue(Descendants<TextBlock>(limits).Any(label => label.Text == "Peak"));
                    Assert.IsTrue(Descendants<TextBox>(limits).Any(value => value.IsReadOnly && value.Text == "65 W"));
                    Assert.AreEqual("Initialization Failures (0)", ((TextBlock)window.FindName("TextFailureCount")).Text);
                    Assert.IsNull(window.FindName("BtnCopyReport"));
                    var generate = (Button)window.FindName("BtnGenerateReport");
                    Assert.IsGreaterThan(530, generate.ActualWidth);
                    var cpuRows = (ItemsControl)window.FindName("CpuPowerRowsList");
                    var tauValue = Descendants<TextBox>(cpuRows).Single(value => value.Text == "Off");
                    var statusValue = Descendants<TextBox>(cpuRows).Single(value => value.Text == "Unlocked / Unlocked");
                    var statusLabel = Descendants<TextBlock>(cpuRows).Single(label => label.Text == "MSR / MMIO Status");
                    var pl2 = Descendants<TextBox>(limits).First(value => value.Text == "140 W");
                    Assert.AreEqual(TextAlignment.Left, tauValue.TextAlignment);
                    Assert.AreEqual(TextAlignment.Right, statusLabel.TextAlignment);
                    Assert.AreEqual(TextAlignment.Right, statusValue.TextAlignment);
                    Assert.AreEqual(pl2.TranslatePoint(new Point(pl2.ActualWidth, 0), root).X,
                        statusValue.TranslatePoint(new Point(statusValue.ActualWidth, 0), root).X, 1);
                    Assert.AreEqual(tauValue.TranslatePoint(new Point(), root).Y,
                        statusValue.TranslatePoint(new Point(), root).Y, 1);
                    var scroll = (ScrollViewer)window.FindName("DiagnosticsScroll");
                    Assert.IsFalse(Descendants<Button>(scroll).Contains((Button)window.FindName("BtnRefresh")));
                    Assert.IsFalse(Descendants<Button>(scroll).Contains(generate));

                    ((Expander)window.FindName("ExpCpuPower")).IsExpanded = false;
                    ((Expander)window.FindName("ExpGpuDisplay")).IsExpanded = true;
                    ((Expander)window.FindName("ExpLightingEc")).IsExpanded = true;
                    root.Measure(size);
                    root.Arrange(new Rect(size));
                    root.UpdateLayout();
                    var gpuRows = (ItemsControl)window.FindName("GpuDisplayRowsList");
                    var lightingRows = (ItemsControl)window.FindName("LightingEcRowsList");
                    Assert.IsTrue(Descendants<TextBox>(gpuRows).Any(value => value.Text == "60 Hz, 240 Hz"));
                    Assert.IsTrue(Descendants<TextBox>(lightingRows).Any(value => value.Text == "75% (Configured: 50%)"));
                    Assert.IsTrue(Descendants<TextBox>(lightingRows).Any(value => value.Text == "60 s (Configured: 45 s)"));

                    if (Environment.GetEnvironmentVariable("PREYSENSE_DIAGNOSTICS_CAPTURE") is { Length: > 0 } path)
                    {
                        ((Expander)window.FindName("ExpGpuDisplay")).IsExpanded = false;
                        ((Expander)window.FindName("ExpLightingEc")).IsExpanded = false;
                        ((Expander)window.FindName("ExpCpuPower")).IsExpanded = true;
                        root.Measure(size);
                        root.Arrange(new Rect(size));
                        root.UpdateLayout();
                        var bitmap = new RenderTargetBitmap(620, 735, 96, 96, PixelFormats.Pbgra32);
                        bitmap.Render(root);
                        var encoder = new PngBitmapEncoder();
                        encoder.Frames.Add(BitmapFrame.Create(bitmap));
                        using var output = File.Create(path);
                        encoder.Save(output);
                    }

                    VerifyTraditionalChineseLayout(window, report);
                }
                finally { window.Close(); }
            }
            catch (Exception ex) { failure = ex; }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (failure is not null)
            ExceptionDispatchInfo.Capture(failure).Throw();
    }

    private static void VerifyTraditionalChineseLayout(DiagnosticsWindow diagnostics, HardwareDiagnosticsReport report)
    {
        var configuration = ConfigurationService.Instance;
        string previousPreference = configuration.GetCurrent().General.Language;
        string previousLanguage = LocalizationService.CurrentLanguage;
        var personalization = new PersonalizationWindow();
        try
        {
            var selector = (SettingDropdownRow)personalization.FindName("LanguageSelector");
            var combo = selector.ComboBox;
            var languages = combo.Items.Cast<ComboBoxItem>().ToArray();
            CollectionAssert.AreEqual(LocalizationService.Languages, languages.Select(language => (string)language.Tag).ToArray());
            var option = languages.Single(language => (string)language.Tag == "zh-TW");
            const string nativeName = "繁體中文（台灣）";
            Assert.AreEqual(nativeName, option.Content);

            var failures = (Expander)diagnostics.FindName("ExpFailures");
            diagnostics.ApplyReport(report with { Failures = ["Engineering fixture message."] });
            failures.IsExpanded = false;
            combo.SelectedItem = option;

            var personalizationRoot = (FrameworkElement)personalization.Content;
            var personalizationSize = new Size(460, 260);
            personalizationRoot.Measure(personalizationSize);
            personalizationRoot.Arrange(new Rect(personalizationSize));
            personalizationRoot.UpdateLayout();
            Assert.AreEqual("zh-TW", LocalizationService.CurrentLanguage);
            Assert.AreEqual("個人化", personalization.Title);
            Assert.AreEqual("語言", selector.Title);
            Assert.AreEqual(nativeName, combo.SelectionBoxItem);
            var label = Descendants<TextBlock>(combo).Single(text => text.Text == nativeName);
            var unboundedLabel = new TextBlock { Text = nativeName, FontFamily = label.FontFamily, FontSize = label.FontSize };
            unboundedLabel.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            Assert.IsGreaterThanOrEqualTo(unboundedLabel.DesiredSize.Width, label.ActualWidth, "The selected language label must fit.");
            option.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            Assert.IsLessThanOrEqualTo(combo.ActualWidth, option.DesiredSize.Width, "The language item must fit the dropdown.");

            Assert.IsFalse(failures.IsExpanded);
            Assert.AreEqual("初始化失敗項目（1）", ((TextBlock)diagnostics.FindName("TextFailureCount")).Text);
            Assert.StartsWith("上次收集時間：", ((TextBlock)diagnostics.FindName("TextLastCollected")).Text);

            var root = (FrameworkElement)diagnostics.Content;
            var narrowSize = new Size(360, 735);
            root.Measure(narrowSize);
            root.Arrange(new Rect(narrowSize));
            root.UpdateLayout();

            var status = (TextBlock)diagnostics.FindName("TextLastCollected");
            var refresh = (Button)diagnostics.FindName("BtnRefresh");
            Assert.IsLessThanOrEqualTo(refresh.TranslatePoint(new Point(), root).X,
                status.TranslatePoint(new Point(status.ActualWidth, 0), root).X);
            var gpuRows = (ItemsControl)diagnostics.FindName("GpuDisplayRowsList");
            Assert.IsTrue(Descendants<TextBlock>(gpuRows).Any(value => value.Text == "dGPU 電源狀態"));
            Assert.IsTrue(Descendants<TextBox>(gpuRows).Any(value => value.Text == "僅使用內顯"));

            string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
            Assert.Contains("| Active Mode / Power Source | Balanced / Battery |", markdown);
        }
        finally
        {
            personalization.Close();
            LocalizationService.SetLanguage(previousLanguage, persist: false);
            configuration.Update(config => config.General.Language = previousPreference);
        }
    }

    private static IEnumerable<T> Descendants<T>(DependencyObject root) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T match) yield return match;
            foreach (var matchInSubtree in Descendants<T>(child)) yield return matchInSubtree;
        }
    }
}
