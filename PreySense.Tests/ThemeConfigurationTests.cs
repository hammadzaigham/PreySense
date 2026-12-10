using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class ThemeConfigurationTests
{
    [TestMethod]
    public void LegacyThemeNames_FallBackSafelyOnDeserialization()
    {
        var amoled = JsonSerializer.Deserialize<GeneralConfig>("""{"Theme":"AMOLED"}""")!;
        var customApp = JsonSerializer.Deserialize<GeneralConfig>("""{"Theme":"Custom","CustomTheme":{"Background":"#111111"}}""")!;
        var customOverlay = JsonSerializer.Deserialize<OverlayConfig>("""{"Theme":"Custom","CustomTheme":{"Background":"#111111"}}""")!;
        var amoledOverlay = JsonSerializer.Deserialize<OverlayConfig>("""{"Theme":"AMOLED"}""")!;
        Assert.AreEqual(ApplicationTheme.Dark, amoled.Theme);
        Assert.AreEqual(ApplicationTheme.Custom, customApp.Theme);
        Assert.IsFalse(customApp.CustomTheme!.IsValid());
        Assert.AreEqual(OverlayTheme.MatchApplication, customOverlay.Theme);
        Assert.AreEqual(OverlayTheme.MatchApplication, amoledOverlay.Theme);
        Assert.AreEqual("#000000", ThemePalettes.Overlay(OverlayTheme.Dark)!.Background);
        Assert.IsNotNull(typeof(GeneralConfig).GetProperty("CustomTheme"));
        Assert.IsNull(typeof(OverlayConfig).GetProperty("CustomTheme"));
    }

    [TestMethod]
    public void CustomPaletteRoundTripsAndIsUsedByMatchingOverlay()
    {
        var palette = ThemePalettes.Application(ApplicationTheme.Graphite) with { Accent = "#FFAA66" };
        var general = new GeneralConfig { Theme = ApplicationTheme.Custom, CustomTheme = palette };
        var restored = JsonSerializer.Deserialize<GeneralConfig>(JsonSerializer.Serialize(general))!;
        Assert.AreEqual(palette, ThemePalettes.Application(ApplicationTheme.Custom, restored));
        Assert.AreEqual(palette.Accent, ThemePalettes.Overlay(OverlayTheme.MatchApplication, restored)!.Accent);
        Assert.IsTrue(ThemePalettes.IsReadable(palette));
        Assert.IsFalse(ThemePalettes.IsReadable(palette with { Text = palette.Background }));
    }

    [TestMethod]
    public void IncompleteCustomPaletteFallsBackWithoutDiscardingOtherPreferences()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseTheme-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{"SchemaVersion":4,"General":{"Theme":"Custom","CustomTheme":{"Background":"#111111"},"Language":"fr-FR"}}""");
            using var service = new ConfigurationService(path);
            var general = service.GetCurrent().General;
            Assert.AreEqual(ApplicationTheme.Graphite, general.Theme);
            Assert.IsNull(general.CustomTheme);
            Assert.AreEqual("fr-FR", general.Language);
        }
        finally { File.Delete(path); }
    }

    [TestMethod]
    public void UnknownSystemThemePreferenceLoadsAndIsSavedAsDark()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseTheme-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{"SchemaVersion":4,"General":{"Theme":"System"},"Overlay":{"Theme":"MatchApplication"}}""");
            var loaded = new ConfigurationService(path).GetCurrent();
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, loaded.SchemaVersion);
            Assert.AreEqual(ApplicationTheme.Dark, loaded.General.Theme);
            Assert.AreEqual(OverlayTheme.MatchApplication, loaded.Overlay.Theme);
            using var document = JsonDocument.Parse(File.ReadAllText(path));
            Assert.AreEqual("Dark", document.RootElement.GetProperty("General").GetProperty("Theme").GetString());
            Assert.AreEqual("#000000", ThemePalettes.Overlay(OverlayTheme.MatchApplication, loaded.General)!.Background);
        }
        finally { File.Delete(path); }
    }

    [TestMethod]
    public void ApplicationPresets_HaveReadableTextOnSemanticSurfaces()
    {
        foreach (var theme in Enum.GetValues<ApplicationTheme>())
        {
            var palette = ThemePalettes.Application(theme);
            Assert.IsTrue(palette.IsValid(), theme.ToString());
            foreach (string background in new[] { palette.Background, palette.Surface, palette.Control })
            foreach (string foreground in new[] { palette.Text, palette.Secondary })
                Assert.IsGreaterThanOrEqualTo(4.5, Contrast(background, foreground), $"{theme}: {foreground} over {background}");
        }
    }

    [TestMethod]
    public void OverlayPresets_HaveReadableTextOnTheirOpaqueBackground()
    {
        foreach (var theme in Enum.GetValues<OverlayTheme>())
        {
            var palette = ThemePalettes.Overlay(theme, new GeneralConfig());
            if (palette is null) continue;
            Assert.IsTrue(palette.IsValid(), theme.ToString());
            foreach (string foreground in new[] { palette.Text, palette.Label, palette.Accent })
                Assert.IsGreaterThanOrEqualTo(4.5, Contrast(palette.Background, foreground), $"{theme}: {foreground}");
        }
    }

    private static double Contrast(string first, string second)
    {
        static double Luminance(string hex)
        {
            double Linear(int index)
            {
                double value = Convert.ToByte(hex.Substring(index, 2), 16) / 255d;
                return value <= 0.04045 ? value / 12.92 : Math.Pow((value + 0.055) / 1.055, 2.4);
            }
            return 0.2126 * Linear(1) + 0.7152 * Linear(3) + 0.0722 * Linear(5);
        }
        double a = Luminance(first), b = Luminance(second);
        return (Math.Max(a, b) + 0.05) / (Math.Min(a, b) + 0.05);
    }

    [TestMethod]
    public void ResetToDefaults_UsesGraphiteAndPreservesStoredDarkUntilReset()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseTheme-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, JsonSerializer.Serialize(new
            {
                SchemaVersion = PreySenseConfig.CurrentSchemaVersion,
                General = new { Theme = "Dark" },
                Overlay = new { Theme = "Light" }
            }));
            using var service = new ConfigurationService(path);
            Assert.AreEqual(ApplicationTheme.Dark, service.GetCurrent().General.Theme);
            Assert.AreEqual(OverlayTheme.Light, service.GetCurrent().Overlay.Theme);
            var reset = service.ResetToDefaults();
            Assert.AreEqual(ApplicationTheme.Graphite, reset.General.Theme);
            Assert.AreEqual(OverlayTheme.MatchApplication, reset.Overlay.Theme);
            using var readBack = new ConfigurationService(path);
            Assert.AreEqual(ApplicationTheme.Graphite, readBack.GetCurrent().General.Theme);
            Assert.AreEqual(OverlayTheme.MatchApplication, readBack.GetCurrent().Overlay.Theme);
        }
        finally { File.Delete(path); }
    }

    [TestMethod]
    public void Glass_RoundTripsByName()
    {
        var json = JsonSerializer.Serialize(new GeneralConfig { Theme = ApplicationTheme.Glass });
        StringAssert.Contains(json, "\"Theme\":\"Glass\"");
        Assert.AreEqual(ApplicationTheme.Glass, ThemeManager.ResolveTheme(JsonSerializer.Deserialize<GeneralConfig>(json)!));
    }

    [TestMethod]
    public void IndependentAccentPreferenceRoundTripsAndResolvesWindowsOrCustom()
    {
        var general = new GeneralConfig { Theme = ApplicationTheme.Glass,
            AccentMode = AccentColorMode.Custom, CustomAccentColor = "#FFA500" };
        var restored = JsonSerializer.Deserialize<GeneralConfig>(JsonSerializer.Serialize(general))!;
        Assert.AreEqual(ApplicationTheme.Glass, restored.Theme);
        Assert.AreEqual(AccentColorMode.Custom, restored.AccentMode);
        var windows = System.Windows.Media.Color.FromArgb(100, 12, 34, 56);
        Assert.AreEqual<System.Windows.Media.Color?>(System.Windows.Media.Color.FromRgb(255, 165, 0),
            ThemeManager.ResolveAccentOverride(restored, windows));
        restored.AccentMode = AccentColorMode.Windows;
        Assert.AreEqual<System.Windows.Media.Color?>(System.Windows.Media.Color.FromRgb(12, 34, 56),
            ThemeManager.ResolveAccentOverride(restored, windows));
        restored.AccentMode = AccentColorMode.ThemeDefault;
        Assert.IsNull(ThemeManager.ResolveAccentOverride(restored, windows));
        restored.AccentMode = AccentColorMode.Custom;
        restored.CustomAccentColor = "invalid";
        Assert.IsNull(ThemeManager.ResolveAccentOverride(restored, windows));
        Assert.AreEqual(AccentColorMode.ThemeDefault, JsonSerializer.Deserialize<GeneralConfig>("{}")!.AccentMode);
    }

    [TestMethod]
    public void ResolveTheme_DefaultsToGraphiteWhenThemeIsNull()
    {
        Assert.AreEqual(ApplicationTheme.Graphite, ThemeManager.ResolveTheme(new() { Theme = null }));
        Assert.AreEqual(ApplicationTheme.Dark, ThemeManager.ResolveTheme(new() { Theme = ApplicationTheme.Dark }));
        Assert.AreEqual(ApplicationTheme.Light, ThemeManager.ResolveTheme(new() { Theme = ApplicationTheme.Light }));
        Assert.AreEqual(ApplicationTheme.Glass, ThemeManager.ResolveTheme(new() { Theme = ApplicationTheme.Glass }));
    }
}
