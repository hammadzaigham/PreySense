using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Xml.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class LightingSettingsLayoutTests
{
    [TestMethod]
    public void DeviceBrightnessSlidersRemainVisibleInModeAndLightingSettingsIsCollapsible()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var views = Path.Combine(root.FullName, "PreySense.Frontend", "Views");
        var lighting = XDocument.Load(Path.Combine(views, "KeyboardWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        foreach (var binding in new[] { "RgbBrightness", "CoverBrightness", "DeviceLightingBrightness" })
        {
            var slider = lighting.Descendants().Single(e =>
                (e.Name.LocalName == "SettingSliderRow" || e.Name.LocalName == "Slider")
                && ((string?)e.Attribute("Value"))?.StartsWith("{Binding " + binding) == true);
            var border = slider.Ancestors().First(e => e.Name.LocalName == "Border");
            Assert.IsFalse(border.Descendants().Any(e => e.Name.LocalName == "DataTrigger"
                && ((string?)e.Attribute("Binding") is "{Binding LightingEffectTag}" or "{Binding CoverLightingMode}" or "{Binding IsModeKeyFollowMode}")
                && e.Descendants().Any(setter => (string?)setter.Attribute("Property") == "Visibility" && (string?)setter.Attribute("Value") == "Collapsed")));
        }

        // Unified editor: NO Simple/Advanced mode toggle anywhere in KeyboardWindow.xaml
        Assert.IsFalse(lighting.Descendants().Any(e =>
            ((string?)e.Attribute(x + "Name"))?.Contains("SimpleMode", StringComparison.OrdinalIgnoreCase) == true
            || ((string?)e.Attribute(x + "Name"))?.Contains("AdvancedMode", StringComparison.OrdinalIgnoreCase) == true));

        var expander = lighting.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "ExpanderLightingSettings");
        Assert.AreEqual("{loc:Translate Lighting_Settings}", (string?)expander.Attribute("Header"));
        Assert.AreEqual("False", (string?)expander.Attribute("IsExpanded"));
    }

    [TestMethod]
    public void DeviceLightingModesHaveConsistentLabelsAndPrecedeBrightness()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "KeyboardWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        foreach (string name in new[] { "ComboLightingMode", "ComboCoverMode", "ComboDynamicSelect", "ComboSoftwareSelect" })
        {
            var combo = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == name);
            Assert.IsTrue(combo.Parent!.Elements().Any(e => (string?)e.Attribute("Text") == (name is "ComboDynamicSelect" or "ComboSoftwareSelect"
                ? "{loc:Translate Effect}"
                : "{loc:Translate Lighting_Mode}")));
        }
        var deviceModesCombo = document.Descendants().Single(e => (string?)e.Attribute("ItemsSource") == "{Binding LightingDeviceModes}");
        Assert.IsTrue(deviceModesCombo.Parent!.Elements().Any(e => (string?)e.Attribute("Text") == "{loc:Translate Lighting_Mode}"));
        foreach (string sectionName in new[] { "SectionKeyboard", "SectionCover" })
        {
            var section = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == sectionName);
            var labels = section.Descendants().Select(e => (string?)(e.Attribute("Text") ?? e.Attribute("Title")))
                .Where(t => t is "{loc:Translate Lighting_Mode}" or "{loc:Translate Brightness}").ToArray();
            Assert.AreEqual("{loc:Translate Lighting_Mode}", labels[0]);
            Assert.AreEqual("{loc:Translate Brightness}", labels[1]);
        }
    }

    [TestMethod]
    public void ModeColorEditorsLiveOnlyInSharedLightingSettings()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var folder = Path.Combine(root.FullName, "PreySense.Frontend", "Views");
        var lighting = XDocument.Load(Path.Combine(folder, "KeyboardWindow.xaml"));
        var settings = XDocument.Load(Path.Combine(folder, "LightingSettingsWindow.xaml"));
        Assert.IsTrue(lighting.Descendants().Any(e => (string?)e.Attribute("Name") == "PanelSharedModeLighting" || (string?)e.Attribute("ItemsSource") == "{Binding KeyboardModeColorEditors}"));
        Assert.IsTrue(lighting.Descendants().Any(e => e.Name.LocalName == "Button" && (string?)e.Attribute("Command") == "{Binding ResetModeColorsCommand}"));
        Assert.IsTrue(settings.Descendants().Any(e => (string?)e.Attribute("ItemsSource") == "{Binding KeyboardModeColorEditors}"));
        Assert.IsTrue(settings.Descendants().Any(e => e.Name.LocalName == "Button" && (string?)e.Attribute("Command") == "{Binding ResetModeColorsCommand}"));
        Assert.IsFalse(settings.Descendants().Any(e => (string?)e.Attribute("Content") == "Close"));
        Assert.HasCount(1, settings.Descendants().Where(e => e.Name.LocalName == "ColorWheelControl").ToArray());
    }

    [TestMethod]
    [TestCategory("UI")]
    public void SharedModeLightingSectionRendersSwatchesWheelHexInputResetButtonAndBrightness()
    {
        void Run()
        {
            MainViewModel? vm = null;
            KeyboardWindow? window = null;
            try
            {
                if (Application.Current is null)
                {
                    var app = new PreySense.Frontend.App { SuppressStartupForTests = true };
                    app.InitializeComponent();
                    app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                }
                else if (Application.Current.TryFindResource("AppFontFamily") is null)
                {
                    foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
                    {
                        Application.Current.Resources.MergedDictionaries.Add(new ResourceDictionary
                        {
                            Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
                        });
                    }
                }
                LocalizationService.SetLanguage("en-US", persist: false);
                ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                vm = new MainViewModel(new MockHardwareService());
                window = new KeyboardWindow
                {
                    DataContext = vm,
                    Left = -20000,
                    Top = -20000,
                    ShowActivated = false,
                    ShowInTaskbar = false
                };
                window.Show();
                window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                var root = (FrameworkElement)window.Content;
                root.Measure(new Size(500, double.PositiveInfinity));
                double height = Math.Min(820, Math.Ceiling(root.DesiredSize.Height));
                var size = new Size(500, height);
                root.Measure(size);
                root.Arrange(new Rect(size));
                root.UpdateLayout();

                var staticPanel = (FrameworkElement)window.FindName("PanelStaticControls");
                var panel = (FrameworkElement)window.FindName("PanelSharedModeLighting");
                var expander = (Expander)window.FindName("ExpanderLightingSettings");
                var reset = (Button)window.FindName("BtnResetModeColors");
                var hex = (TextBox)window.FindName("TextModeHexColor");
                Assert.AreEqual(Visibility.Collapsed, staticPanel.Visibility);
                Assert.AreEqual(Visibility.Visible, panel.Visibility);
                Assert.IsFalse(expander.IsExpanded);
                expander.IsExpanded = true;
                window.UpdateLayout();
                Assert.AreEqual(Visibility.Visible, reset.Visibility);
                Assert.IsFalse(string.IsNullOrWhiteSpace(hex.Text));
                Assert.IsGreaterThan(20, reset.ActualHeight);

                if (Environment.GetEnvironmentVariable("PREYSENSE_LIGHTING_CAPTURE") is { Length: > 0 } path)
                {
                    root.Measure(new Size(500, double.PositiveInfinity));
                    double expandedHeight = Math.Min(820, Math.Ceiling(root.DesiredSize.Height));
                    var expandedSize = new Size(500, expandedHeight);
                    root.Measure(expandedSize);
                    root.Arrange(new Rect(expandedSize));
                    root.UpdateLayout();
                    var bitmap = new RenderTargetBitmap(500, (int)expandedHeight, 96, 96, PixelFormats.Pbgra32);
                    bitmap.Render(root);
                    var encoder = new PngBitmapEncoder();
                    encoder.Frames.Add(BitmapFrame.Create(bitmap));
                    using var output = File.Create(path);
                    encoder.Save(output);
                }
            }
            finally
            {
                window?.Close();
                vm?.Dispose();
            }
        }

        if (Application.Current is not null)
        {
            WpfTestApplication.Invoke(Run);
            return;
        }

        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try { Run(); }
            catch (Exception ex) { failure = ex; }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (failure is not null)
            ExceptionDispatchInfo.Capture(failure).Throw();
    }
}
