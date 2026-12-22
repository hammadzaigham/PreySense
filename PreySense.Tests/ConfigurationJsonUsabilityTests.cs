using System.Text.Json;
using PreySense.Core.Configuration;

namespace PreySense.Tests;

[TestClass]
public class ConfigurationJsonUsabilityTests
{
    private string _directory = null!;
    private string _path = null!;

    [TestInitialize]
    public void Setup()
    {
        _directory = Path.Combine(Path.GetTempPath(), "PreySenseJson-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_directory);
        _path = Path.Combine(_directory, "preysense.json");
    }

    [TestCleanup]
    public void Cleanup() => Directory.Delete(_directory, recursive: true);

    [TestMethod]
    public void CanonicalNames_PreserveNullAndZeroWithoutInventingValues()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":4,"Tuning":{"Balanced":{
              "CpuTurboTimeLimitSeconds":null,"GpuPowerCapWatts":140,
              "GpuNominalPowerWatts":null}},
             "Overlay":{"BackgroundOpacityPercent":0,"TextOpacityPercent":0}}
            """);
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        Assert.IsNull(config.Tuning.Balanced.TauSeconds);
        Assert.AreEqual(140, config.Tuning.Balanced.GpuPowerCapWatts);
        Assert.IsNull(config.Tuning.Balanced.GpuWatts);
        Assert.AreEqual(0, config.Overlay.BackgroundAlphaPercent);
        Assert.AreEqual(0, config.Overlay.TextAlphaPercent);
        service.Save(config);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        var profile = saved.RootElement.GetProperty("Tuning").GetProperty("Balanced");
        Assert.AreEqual(JsonValueKind.Null, profile.GetProperty("CpuTurboTimeLimitSeconds").ValueKind);
        Assert.AreEqual(140, profile.GetProperty("GpuPowerCapWatts").GetInt32());
        Assert.AreEqual(JsonValueKind.Null, profile.GetProperty("GpuNominalPowerWatts").ValueKind);
        Assert.IsFalse(profile.TryGetProperty("TauSeconds", out _));
    }

    [TestMethod]
    public void Save_UsesStableGroupedLayoutAndPreservesExtraTuningFields()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":4,"ExtraRoot":{"Keep":true},"Tuning":{"ExtraTuning":[1,2],
              "Balanced":{"ExtraProfile":"keep","GpuPowerCapWatts":120},
              "FactoryDefaults":{
                "Turbo":{"CpuPl1Watts":85,"CpuPl2Watts":140,"CpuTurboTimeLimitSeconds":56},
                "Performance":{"CpuPl1Watts":75,"CpuPl2Watts":140,"CpuTurboTimeLimitSeconds":56},
                "Balanced":{"CpuPl1Watts":65,"CpuPl2Watts":140,"CpuTurboTimeLimitSeconds":56},
                "Eco":{"CpuPl1Watts":35,"CpuPl2Watts":65,"CpuTurboTimeLimitSeconds":56},
                "Quiet":{"CpuPl1Watts":45,"CpuPl2Watts":65,"CpuTurboTimeLimitSeconds":56}}}}
            """);
        var service = new ConfigurationService(_path);
        service.Update(config => config.General.Theme = ApplicationTheme.Light);
        string text = File.ReadAllText(_path);
        Assert.Contains("\n  \"SchemaVersion\": 4", text);
        using var saved = JsonDocument.Parse(text);
        Assert.IsTrue(saved.RootElement.GetProperty("ExtraRoot").GetProperty("Keep").GetBoolean());
        var tuning = saved.RootElement.GetProperty("Tuning");
        Assert.AreEqual(2, tuning.GetProperty("ExtraTuning").GetArrayLength());
        Assert.AreEqual("keep", tuning.GetProperty("Balanced").GetProperty("ExtraProfile").GetString());
        Assert.AreEqual(120, tuning.GetProperty("Balanced").GetProperty("GpuPowerCapWatts").GetInt32());
        CollectionAssert.AreEqual(new[] { "Quiet", "Eco", "Balanced", "Performance", "Turbo" },
            tuning.GetProperty("FactoryDefaults").EnumerateObject().Select(p => p.Name).ToArray());
        var fields = tuning.GetProperty("Balanced").EnumerateObject().Select(p => p.Name).ToList();
        Assert.Contains("CpuPl1Watts", fields);
        service.Save(service.GetCurrent());
        Assert.AreEqual(text, File.ReadAllText(_path), "Repeated saves must not reorder or rewrite values.");
    }

    [TestMethod]
    public void NullFactoryMap_SavesAsAnEmptyMap()
    {
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        config.Tuning.FactoryDefaults = null!;
        service.Save(config);
        Assert.IsEmpty(service.Reload().Tuning.FactoryDefaults);
    }

    [TestMethod]
    [DataRow("{\"SchemaVersion\":1,\"General\":{\"Theme\":\"Dark\"}}")]
    [DataRow("{\"SchemaVersion\":2,\"General\":{\"Theme\":\"Dark\"}}")]
    [DataRow("{\"SchemaVersion\":3,\"General\":{\"Theme\":\"Dark\"}}")]
    [DataRow("{\"SchemaVersion\":999,\"FutureSection\":{\"Important\":true}}")]
    [DataRow("{\"Tuning\":{\"CpuTurboTimeLimitSeconds\":56}}")]
    public void UnsupportedOrMissingVersion_IsRejectedWithoutChangingTheFile(string json)
    {
        File.WriteAllText(_path, json);
        var ex = Assert.Throws<InvalidOperationException>(() => new ConfigurationService(_path));
        Assert.AreEqual(json, File.ReadAllText(_path));
        if (json.Contains("\"SchemaVersion\":1") || json.Contains("\"SchemaVersion\":2") || json.Contains("\"SchemaVersion\":3"))
            Assert.Contains("v3.3.3", ex.Message);
    }

    [TestMethod]
    public void PublicV333Configuration_RetainsAllPreferencesCurvesLightingGamesAndCredentials()
    {
        string protectedKey = DpapiStringProtector.ProtectToBase64("v333-secret-key");
        File.WriteAllText(_path, JsonSerializer.Serialize(new
        {
            SchemaVersion = 4,
            General = new { Language = "tr-TR", Theme = "Dark", HardwareTuningEnabled = true },
            Tuning = new
            {
                AdapterPowerPresetVersion = 1,
                Balanced = new { CpuTurboTimeLimitSeconds = 0, CpuPl1Watts = 55, CpuPl2Watts = 80, CpuBoostMode = 2, ApplyCpuLimits = true }
            },
            Fans = new
            {
                CustomMethod = 0,
                InterpolationMode = 1,
                HysteresisCelsius = 3,
                DecreaseDelaySeconds = 2,
                CoolBoostEnabled = true,
                Balanced = new
                {
                    ControlMode = 2,
                    CpuPoints = new[] { new { TempC = 50, BoostPercent = 30 }, new { TempC = 80, BoostPercent = 75 } },
                    GpuPoints = new[] { new { TempC = 55, BoostPercent = 35 }, new { TempC = 85, BoostPercent = 80 } }
                }
            },
            Lighting = new
            {
                ModeBrightness = 65,
                PowerModeColors = new Dictionary<string, string> { ["05"] = "#AA11BB" },
                Keyboard = new { Brightness = 45, BacklightTimeoutSeconds = 60, EffectTag = "MODE" }
            },
            Games = new
            {
                SteamGridDbApiKeyProtected = protectedKey,
                Profiles = new[]
                {
                    new
                    {
                        Id = "v333-fixture",
                        DisplayName = "Fixture Game",
                        ExecutablePath = @"C:\Games\fixture.exe",
                        IsFavorite = true,
                        Enabled = false,
                        PowerMode = 4,
                        ApplyFanOverride = true,
                        FanMode = 2
                    }
                }
            },
            HardwareProfiles = new { FixtureDevice = new { Capabilities = new[] { "FanTableRead" } } }
        }));
        using var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, config.SchemaVersion);
        Assert.AreEqual(ApplicationTheme.Dark, config.General.Theme);
        Assert.AreEqual("tr-TR", config.General.Language);
        Assert.AreEqual(0, config.Tuning.Balanced.TauSeconds);
        Assert.AreEqual(55, config.Tuning.Balanced.CpuPl1Watts);
        Assert.AreEqual(2, config.Tuning.Balanced.CpuBoostMode);
        var fan = config.Fans.Balanced;
        Assert.AreEqual((int)PreySense.Mode.FanControlMode.Custom, fan.ControlMode);
        Assert.AreEqual(0, config.Fans.DecreaseDelaySeconds, "Saved Software decrease delay must migrate to 0.");
        Assert.AreEqual((int)PreySense.Mode.SoftwareFanResponseMode.Balanced, config.Fans.SoftwareResponseMode);
        Assert.IsNull(fan.SoftwareCoolingPoints);
        Assert.AreEqual(65, config.Lighting.ModeBrightness);
        Assert.AreEqual("#AA11BB", config.Lighting.PowerModeColors["05"]);
        Assert.AreEqual(45, config.Lighting.Keyboard.Brightness);
        Assert.AreEqual(60, config.Lighting.Keyboard.BacklightTimeoutSeconds);
        Assert.AreEqual("v333-secret-key", config.Games.SteamGridDbApiKey);
        var game = config.Games.Profiles.Single();
        Assert.AreEqual("Fixture Game", game.DisplayName);
        Assert.IsTrue(game.IsFavorite);
        Assert.IsFalse(game.Enabled);
        Assert.AreEqual((byte)4, game.PowerMode);
        Assert.IsTrue(game.ApplyFanOverride);
        service.Save(config);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.AreEqual("FanTableRead", saved.RootElement.GetProperty("HardwareProfiles")
            .GetProperty("FixtureDevice").GetProperty("Capabilities")[0].GetString());
    }

    [TestMethod]
    public void Save_StampsCurrentSchemaVersion()
    {
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        config.SchemaVersion = 1;
        config.General.Language = "es-ES";
        service.Save(config);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, saved.RootElement.GetProperty("SchemaVersion").GetInt32());
        Assert.AreEqual("es-ES", saved.RootElement.GetProperty("General").GetProperty("Language").GetString());
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, service.GetCurrent().SchemaVersion);
    }

    [TestMethod]
    public void Schema_DescribesTheCanonicalNamesAndNominalPower()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        using var schema = JsonDocument.Parse(File.ReadAllText(Path.Combine(root, "preysense.schema.json")));
        var mode = schema.RootElement.GetProperty("definitions").GetProperty("ModeTuning").GetProperty("properties");
        Assert.IsTrue(mode.TryGetProperty("CpuTurboTimeLimitSeconds", out _));
        Assert.IsTrue(mode.TryGetProperty("GpuPowerCapWatts", out _));
        Assert.Contains("not an enforced", mode.GetProperty("GpuNominalPowerWatts").GetProperty("description").GetString()!);
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion,
            schema.RootElement.GetProperty("properties").GetProperty("SchemaVersion").GetProperty("const").GetInt32());

        var generalProps = schema.RootElement.GetProperty("properties").GetProperty("General").GetProperty("properties");
        Assert.IsTrue(generalProps.TryGetProperty("TemperatureUnit", out _));
        Assert.IsTrue(generalProps.TryGetProperty("UpdateCheckFrequency", out _));
        Assert.IsTrue(generalProps.TryGetProperty("CustomTheme", out _));
        var hotkeys = generalProps.GetProperty("Hotkeys").GetProperty("properties");
        foreach (string action in Enum.GetNames<HotkeyAction>())
            Assert.IsTrue(hotkeys.TryGetProperty(action, out _), action);
        Assert.IsTrue(generalProps.TryGetProperty("ModeKeyBehavior", out _));
        var themeEnum = generalProps.GetProperty("Theme").GetProperty("enum").EnumerateArray().Select(v => v.GetString()).ToHashSet();
        foreach (string theme in Enum.GetNames<ApplicationTheme>())
            Assert.Contains(theme, themeEnum, $"Missing theme '{theme}' in preysense.schema.json.");

        var tuningProps = schema.RootElement.GetProperty("properties").GetProperty("Tuning").GetProperty("properties");
        Assert.IsTrue(tuningProps.TryGetProperty("ProcessorPolicySnapshot", out _));
        Assert.IsTrue(tuningProps.TryGetProperty("IntelEpoOverride", out _));
        var advancedCpuProps = schema.RootElement.GetProperty("properties").GetProperty("AdvancedCpuTuning").GetProperty("properties");
        Assert.IsTrue(advancedCpuProps.TryGetProperty("PCores", out _));
    }

    [TestMethod]
    public void RetiredAutoCheckUpdates_IsIgnoredOnLoadAndOmittedOnSave()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":4,"General":{"Language":"en-US","AutoCheckUpdates":false}}
            """);
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        Assert.AreEqual("en-US", config.General.Language);
        service.Save(config);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.IsFalse(saved.RootElement.GetProperty("General").TryGetProperty("AutoCheckUpdates", out _));
    }

    [TestMethod]
    public void Schema4Normalization_NormalizesPlBoundsLegacyActpAndThemesTogether()
    {
        File.WriteAllText(_path, """
            {
              "SchemaVersion": 4,
              "General": {
                "Theme": "Dark"
              },
              "Overlay": {
                "Theme": "NonExistentOverlayTheme"
              },
              "Tuning": {
                "AdapterPowerLimitWatts": 330,
                "Balanced": {
                  "CpuPl1Watts": 400,
                  "CpuPl2Watts": 350
                }
              },
              "Games": {
                "Profiles": [
                  {
                    "DisplayName": "Override Game",
                    "ExecutablePath": "C:\\Games\\Override\\game.exe",
                    "ApplyFanOverride": true,
                    "FanMode": 2
                  }
                ]
              }
            }
            """);

        using var service = new ConfigurationService(_path);
        var config = service.GetCurrent();

        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, config.SchemaVersion);
        Assert.AreEqual(ApplicationTheme.Dark, config.General.Theme);
        Assert.AreEqual(OverlayTheme.MatchApplication, config.Overlay.Theme);
        Assert.IsNull(config.Tuning.AdapterPowerLimitWatts);
        Assert.AreEqual(1, config.Tuning.AdapterPowerPresetVersion);
        Assert.AreEqual(250, config.Tuning.Balanced.CpuPl1Watts!.Value);
        Assert.AreEqual(250, config.Tuning.Balanced.CpuPl2Watts!.Value);
        var profile = config.Games.Profiles.Single();
        Assert.IsTrue(profile.ApplyFanOverride);
        Assert.AreEqual(Mode.FanControlMode.Custom, profile.FanMode);
    }
}
