using System.Text.Json;
using PreySense.Core.Configuration;

namespace PreySense.Tests;

[TestClass]
public class OverlayThemeTests
{
    [TestMethod]
    public void DefaultTheme_IsMatchApplicationAndResolvesToActiveApplicationTheme()
    {
        var overlay = new OverlayConfig();
        Assert.AreEqual(OverlayTheme.MatchApplication, overlay.Theme);

        var deserialized = JsonSerializer.Deserialize<OverlayConfig>("{}")!;
        Assert.AreEqual(OverlayTheme.MatchApplication, deserialized.Theme);

        var general = new GeneralConfig { Theme = ApplicationTheme.Nord };
        var palette = ThemePalettes.Overlay(deserialized.Theme, general);
        Assert.IsNotNull(palette);
        Assert.AreEqual(ThemePalettes.Application(ApplicationTheme.Nord).Background, palette.Background);
        Assert.AreEqual(ThemePalettes.Application(ApplicationTheme.Nord).Accent, palette.Accent);
    }

    [TestMethod]
    [DataRow("\"unknown\"")]
    [DataRow("\"99\"")]
    [DataRow("\"Dark, Light\"")]
    [DataRow("99")]
    [DataRow("2147483648")]
    [DataRow("null")]
    [DataRow("{}")]
    public void UnsupportedTheme_FallsBackWithoutDroppingOtherSettings(string theme)
    {
        var overlay = JsonSerializer.Deserialize<OverlayConfig>($"{{\"Theme\":{theme},\"ScalePercent\":125}}")!;
        Assert.AreEqual(OverlayTheme.MatchApplication, overlay.Theme);
        Assert.AreEqual(125, overlay.ScalePercent);
    }

    [TestMethod]
    public void SupportedThemes_RoundTripByNameAndNumericValue()
    {
        foreach (var theme in Enum.GetValues<OverlayTheme>())
        {
            Assert.AreEqual(theme, JsonSerializer.Deserialize<OverlayTheme>(JsonSerializer.Serialize(theme)));
            Assert.AreEqual(theme, JsonSerializer.Deserialize<OverlayTheme>(((int)theme).ToString()));
        }
    }

    [TestMethod]
    public void Minimal_IsTransparentWithoutChangingSavedOpacity()
    {
        var overlay = new OverlayConfig { BackgroundAlphaPercent = 63, TextAlphaPercent = 78 };
        overlay.ApplyTheme(OverlayTheme.Minimal);
        Assert.AreEqual(0, overlay.EffectiveBackgroundAlphaPercent);
        Assert.AreEqual(78, overlay.TextAlphaPercent);
        overlay.ApplyTheme(OverlayTheme.Dark);
        Assert.AreEqual(63, overlay.EffectiveBackgroundAlphaPercent);
    }

    [TestMethod]
    public void MatchApplication_UsesTheSelectedApplicationPaletteWithoutChangingEitherPreference()
    {
        var general = new GeneralConfig { Theme = ApplicationTheme.Predator };
        var overlay = new OverlayConfig { Theme = OverlayTheme.MatchApplication };
        Assert.AreEqual(ThemePalettes.Application(ApplicationTheme.Predator).Accent,
            ThemePalettes.Overlay(overlay.Theme, general)!.Accent);
        general.Theme = ApplicationTheme.Light;
        Assert.AreEqual(ThemePalettes.Application(ApplicationTheme.Light).Background,
            ThemePalettes.Overlay(overlay.Theme, general)!.Background);
        Assert.AreEqual(OverlayTheme.MatchApplication, overlay.Theme);
    }

    [TestMethod]
    [DataRow(OverlayTheme.Dark, 100, "#F5F5F7", "#000000")]
    [DataRow(OverlayTheme.Light, 100, "#17191C", "#F5F5F7")]
    [DataRow(OverlayTheme.Grey, 100, "#F5F5F7", "#161616")]
    public void Theme_ChangesAppearanceWithoutChangingMetricsOrLayout(OverlayTheme theme, int opacity, string text, string background)
    {
        var overlay = new OverlayConfig { Enabled = true, ShowFps = false, ScalePercent = 125,
            PositionHorizontal = "Right", CornerRadiusPixels = 8 };
        var slots = overlay.Slots;
        overlay.ApplyTheme(theme);
        Assert.AreEqual(theme, overlay.Theme);
        Assert.AreEqual(opacity, overlay.BackgroundAlphaPercent);
        Assert.AreEqual(text, overlay.CpuTextColorHex);
        Assert.AreEqual(text, overlay.GpuTextColorHex);
        Assert.AreEqual(background, overlay.BackgroundColorHex);
        Assert.AreEqual(100, overlay.TextAlphaPercent);
        Assert.AreSame(slots, overlay.Slots);
        Assert.AreEqual(125, overlay.ScalePercent);
        Assert.AreEqual("Right", overlay.PositionHorizontal);
        Assert.AreEqual(8, overlay.CornerRadiusPixels);
        Assert.IsTrue(overlay.Enabled);
        Assert.IsFalse(overlay.ShowFps);
    }

    [TestMethod]
    public void SavedTheme_PreservesSubsequentOpacityAndJsonColorEdits()
    {
        var overlay = new OverlayConfig();
        overlay.ApplyTheme(OverlayTheme.Light);
        overlay.BackgroundAlphaPercent = 80;
        overlay.CpuTextColorHex = "#123456";
        string json = JsonSerializer.Serialize(overlay);
        StringAssert.Contains(json, "\"Theme\":\"Light\"");
        var loaded = JsonSerializer.Deserialize<OverlayConfig>(json)!;
        Assert.AreEqual(OverlayTheme.Light, loaded.Theme);
        Assert.AreEqual(80, loaded.BackgroundAlphaPercent);
        Assert.AreEqual("#123456", loaded.CpuTextColorHex);
    }

    [TestMethod]
    public void ExistingAppearance_IsNotOverwrittenWhenThemeFieldIsAbsent()
    {
        var overlay = JsonSerializer.Deserialize<OverlayConfig>("""{"BackgroundColorHex":"#123456","BackgroundOpacityPercent":70} """)!;
        Assert.AreEqual("#123456", overlay.BackgroundColorHex);
        Assert.AreEqual(70, overlay.BackgroundAlphaPercent);
    }

}
