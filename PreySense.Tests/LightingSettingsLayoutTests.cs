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
        var settings = XDocument.Load(Path.Combine(views, "LightingSettingsWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        foreach (var binding in new[] { "RgbBrightness", "ModeLightingBrightness", "SecondaryBrightness" })
        {
            var slider = lighting.Descendants().Single(e =>
                (e.Name.LocalName == "SettingSliderRow" || e.Name.LocalName == "Slider")
                && ((string?)e.Attribute("Value"))?.StartsWith("{Binding " + binding) == true);
            var border = slider.Ancestors().First(e => e.Name.LocalName == "Border");
            Assert.IsFalse(border.Descendants().Any(e => e.Name.LocalName == "DataTrigger"
                && ((string?)e.Attribute("Binding") is "{Binding LightingEffectTag}" or "{Binding CoverLightingMode}" or "{Binding IsModeKeyFollowMode}")
                && e.Descendants().Any(setter => (string?)setter.Attribute("Property") == "Visibility" && (string?)setter.Attribute("Value") == "Collapsed")));
        }

        // Unified editor: NO Simple/Advanced split, NO repeated bottom Lighting Settings expander, NO Profiles card, NO legacy SectionCover/SectionGenericDevice split
        Assert.IsFalse(lighting.Descendants().Any(e =>
            ((string?)e.Attribute(x + "Name"))?.Contains("SimpleMode", StringComparison.OrdinalIgnoreCase) == true
            || ((string?)e.Attribute(x + "Name"))?.Contains("AdvancedMode", StringComparison.OrdinalIgnoreCase) == true
            || (string?)e.Attribute(x + "Name") is "ExpanderLightingSettings" or "ProfilesPanel" or "SectionCover" or "SectionGenericDevice"));

        // Shared Lighting Settings lives behind header gear button -> LightingSettingsWindow (including Backlight Timeout)
        Assert.IsTrue(lighting.Descendants().Any(e =>
            (string?)e.Attribute("Click") == "BtnLightingSettings_Click"));
        Assert.IsTrue(settings.Descendants().Any(e =>
            (string?)e.Attribute(x + "Name") == "SliderKbdTimeout"));
    }

    [TestMethod]
    public void DeviceLightingModesHaveConsistentLabelsAndPrecedeBrightness()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "KeyboardWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";

        var unifiedEffectCombo = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "ComboSoftwareSelect");
        var effectCard = unifiedEffectCombo.Ancestors().First(e => (string?)e.Attribute(x + "Name") == "CardEffectEditor");
        Assert.IsTrue(effectCard.Descendants().Any(e => (string?)e.Attribute("Text") == "{loc:Translate Effect}"));

        var secondaryCombo = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "ComboSecondaryMode");
        var secondaryCard = secondaryCombo.Ancestors().First(e => (string?)e.Attribute(x + "Name") == "CardSecondaryModeEditor");
        Assert.IsTrue(secondaryCard.Descendants().Any(e => (string?)e.Attribute("Text") == "{loc:Translate Lighting_Mode}"));

        var sectionKeyboard = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "SectionKeyboard");
        var kbdLabels = sectionKeyboard.Descendants().Select(e => (string?)(e.Attribute("Text") ?? e.Attribute("Title")))
            .Where(t => t is "{loc:Translate Effect}" or "{loc:Translate Brightness}").ToArray();
        Assert.AreEqual("{loc:Translate Effect}", kbdLabels[0]);
        Assert.AreEqual("{loc:Translate Brightness}", kbdLabels[1]);

        var sectionSecondary = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "SectionSecondaryDevice");
        var secondaryLabels = sectionSecondary.Descendants().Select(e => (string?)(e.Attribute("Text") ?? e.Attribute("Title")))
            .Where(t => t is "{loc:Translate Lighting_Mode}" or "{loc:Translate Brightness}").ToArray();
        Assert.AreEqual("{loc:Translate Lighting_Mode}", secondaryLabels[0]);
        Assert.AreEqual("{loc:Translate Brightness}", secondaryLabels[1]);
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
        Assert.IsFalse(lighting.Descendants().Any(e => (string?)e.Attribute("Name") == "PanelSharedModeLighting" || (string?)e.Attribute("ItemsSource") == "{Binding KeyboardModeColorEditors}"));
        Assert.IsFalse(lighting.Descendants().Any(e => e.Name.LocalName == "Button" && (string?)e.Attribute("Command") == "{Binding ResetModeColorsCommand}"));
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
            LightingSettingsWindow? settingsWindow = null;
            KeyboardWindow? window = null;
            try
            {
                WpfTestApplication.EnsureFrontendResources();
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

                settingsWindow = new LightingSettingsWindow
                {
                    DataContext = vm,
                    Left = -20000,
                    Top = -20000,
                    ShowActivated = false,
                    ShowInTaskbar = false
                };
                settingsWindow.Show();
                settingsWindow.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

                var root = (FrameworkElement)settingsWindow.Content;
                root.Measure(new Size(500, double.PositiveInfinity));
                double height = Math.Min(820, Math.Ceiling(root.DesiredSize.Height));
                var size = new Size(500, height);
                root.Measure(size);
                root.Arrange(new Rect(size));
                root.UpdateLayout();

                var brightness = (FrameworkElement)settingsWindow.FindName("SliderModeBrightness");
                var reset = (Button)settingsWindow.FindName("BtnResetModeColors");
                var hex = (TextBox)settingsWindow.FindName("TextModeHexColor");
                Assert.AreEqual(Visibility.Visible, brightness.Visibility);
                Assert.AreEqual(Visibility.Visible, reset.Visibility);
                Assert.IsFalse(string.IsNullOrWhiteSpace(hex.Text));
                Assert.IsGreaterThan(20, reset.ActualHeight);

                if (Environment.GetEnvironmentVariable("PREYSENSE_LIGHTING_CAPTURE") is { Length: > 0 } path)
                {
                    var bitmap = new RenderTargetBitmap(500, (int)height, 96, 96, PixelFormats.Pbgra32);
                    bitmap.Render(root);
                    var encoder = new PngBitmapEncoder();
                    encoder.Frames.Add(BitmapFrame.Create(bitmap));
                    using var output = File.Create(path);
                    encoder.Save(output);
                }
            }
            finally
            {
                settingsWindow?.Close();
                window?.Close();
                vm?.Dispose();
            }
        }

        WpfTestApplication.Invoke(Run);
    }
}
