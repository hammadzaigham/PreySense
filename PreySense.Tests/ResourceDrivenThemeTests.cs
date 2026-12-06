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
}
