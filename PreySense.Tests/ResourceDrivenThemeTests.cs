using System;
using System.Windows;
using System.Windows.Media;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public sealed class ResourceDrivenThemeTests
{
    public static IEnumerable<object[]> ResourceDictionaryThemes()
    {
        yield return ["Graphite"];
        yield return ["OledBlack"];
        yield return ["Midnight"];
        yield return ["Obsidian"];
        yield return ["Ember"];
        yield return ["Forest"];
        yield return ["Paper"];
    }

    [TestMethod]
    [TestCategory("UI")]
    [DynamicData(nameof(ResourceDictionaryThemes))]
    public void ThemeResourceDictionary_ExposesCompleteSemanticContract(string themeName)
    {
        WpfTestApplication.Invoke(() =>
        {
            var dict = new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Themes/{themeName}.xaml", UriKind.Absolute)
            };

            string[] requiredColors =
            [
                "WindowBgColor", "CardBgColor", "ElevatedCardBgColor", "ButtonMainColor",
                "BorderMainColor", "TextPrimaryColor", "TextSecondaryColor", "TextMutedColor",
                "AccentColor", "ChartCpuColor", "ChartGpuColor"
            ];
            foreach (string key in requiredColors)
                Assert.IsInstanceOfType<Color>(dict[key], $"Missing Color '{key}' in Themes/{themeName}.xaml");

            Assert.IsInstanceOfType<SolidColorBrush>(dict["ChartCpuBrush"]);
            Assert.IsInstanceOfType<SolidColorBrush>(dict["ChartGpuBrush"]);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void ThemeManager_SwitchesAllThemes_PreservingGraphiteDefaultAndPaperLightState()
    {
        Assert.AreEqual(ApplicationTheme.Graphite, ThemeManager.ResolveTheme(new GeneralConfig()));

        WpfTestApplication.Invoke(() =>
        {
            var previous = ThemeManager.CurrentTheme;
            try
            {
                foreach (var theme in Enum.GetValues<ApplicationTheme>())
                {
                    ThemeManager.Apply(theme, persist: false);
                    Assert.AreEqual(theme, ThemeManager.CurrentTheme);
                    Assert.AreEqual(theme is ApplicationTheme.Light or ApplicationTheme.Paper, ThemeManager.IsLightTheme);
                    Assert.IsNotNull(Application.Current.Resources["WindowShellBgBrush"]);
                    Assert.IsNotNull(Application.Current.Resources["CardBgBrush"]);
                    Assert.IsNotNull(Application.Current.Resources["TextPrimaryBrush"]);
                    Assert.IsNotNull(Application.Current.Resources["AccentBrush"]);
                }
            }
            finally
            {
                ThemeManager.Apply(previous, persist: false);
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void IndependentAccentChangesResourcesWithoutChangingBaseTheme()
    {
        WpfTestApplication.Invoke(() =>
        {
            var service = ConfigurationService.Instance;
            var original = service.GetCurrent().General.Clone();
            var previous = ThemeManager.CurrentTheme;
            try
            {
                service.Update(cfg => cfg.General.AccentMode = AccentColorMode.ThemeDefault);
                ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                var background = (Color)Application.Current.Resources["WindowBgColor"];
                var defaultAccent = (Color)Application.Current.Resources["AccentColor"];
                service.Update(cfg =>
                {
                    cfg.General.AccentMode = AccentColorMode.Custom;
                    cfg.General.CustomAccentColor = "#FFA500";
                });
                ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                var accent = Color.FromRgb(255, 165, 0);
                Assert.AreEqual(background, (Color)Application.Current.Resources["WindowBgColor"]);
                Assert.AreEqual(ApplicationTheme.Graphite, ThemeManager.CurrentTheme);
                foreach (string key in new[] { "AccentBrush", "ControlTrackFillBrush", "ControlActiveBrush", "ControlFocusedBorderBrush" })
                    Assert.AreEqual(accent, ((SolidColorBrush)Application.Current.Resources[key]).Color, key);
                Assert.AreEqual(Colors.Black, ((SolidColorBrush)Application.Current.Resources["TextOnAccentBrush"]).Color);
                service.Update(cfg => cfg.General.AccentMode = AccentColorMode.ThemeDefault);
                ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                Assert.AreEqual(defaultAccent, (Color)Application.Current.Resources["AccentColor"]);
            }
            finally
            {
                service.Update(cfg => cfg.General = original);
                ThemeManager.Apply(previous, persist: false);
            }
        });
    }

    [TestMethod]
    public void ThemeChoices_FollowsRequestedVisualOrderWithoutOledBlack()
    {
        ApplicationTheme[] expected =
        [
            ApplicationTheme.Graphite,
            ApplicationTheme.Dark,
            ApplicationTheme.Charcoal,
            ApplicationTheme.Obsidian,
            ApplicationTheme.Light,
            ApplicationTheme.Paper,
            ApplicationTheme.Glass,
            ApplicationTheme.Ember,
            ApplicationTheme.Forest,
            ApplicationTheme.Midnight,
            ApplicationTheme.Mocha,
            ApplicationTheme.Nord,
            ApplicationTheme.Predator,
            ApplicationTheme.Custom
        ];

        CollectionAssert.AreEqual(expected, PreySense.Frontend.Controls.ThemeChoices.ApplicationThemeOrder);
        Assert.AreEqual(0, PreySense.Frontend.Controls.ThemeChoices.IndexOfApplicationTheme(ApplicationTheme.OledBlack));
        for (int i = 0; i < expected.Length; i++)
        {
            Assert.AreEqual(i, PreySense.Frontend.Controls.ThemeChoices.IndexOfApplicationTheme(expected[i]));
            Assert.AreEqual(expected[i], PreySense.Frontend.Controls.ThemeChoices.ApplicationThemeAt(i));
            Assert.IsFalse(string.IsNullOrWhiteSpace(LocalizationService.Get(expected[i].ToString())));
        }
    }
}
