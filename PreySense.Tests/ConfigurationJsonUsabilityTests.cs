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
            {"SchemaVersion":3,"Tuning":{"Balanced":{
              "CpuTurboTimeLimitSeconds":null,"GpuPowerCapWatts":140,
              "GpuRuntimeLimitWatts":120,"GpuDeltaWatts":20,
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
        Assert.IsFalse(profile.TryGetProperty("GpuRuntimeLimitWatts", out _));
        Assert.IsFalse(profile.TryGetProperty("GpuDeltaWatts", out _));
    }

    [TestMethod]
    public void Save_UsesStableGroupedLayoutAndPreservesExtraTuningFields()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":3,"ExtraRoot":{"Keep":true},"Tuning":{"ExtraTuning":[1,2],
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
    [DataRow("{\"SchemaVersion\":999,\"FutureSection\":{\"Important\":true}}")]
    [DataRow("{\"Tuning\":{\"TauSeconds\":56}}")]
    public void UnsupportedOrMissingVersion_IsRejectedWithoutChangingTheFile(string json)
    {
        File.WriteAllText(_path, json);
        Assert.Throws<InvalidOperationException>(() => new ConfigurationService(_path));
        Assert.AreEqual(json, File.ReadAllText(_path));
    }

    [TestMethod]
    public void SchemaVersion2_MigratesToCurrentWithoutLosingKnownFields()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":2,"General":{"Language":"fr-FR","Theme":"Graphite"},
             "Games":{"SteamGridDbApiKey":"legacy-key","Profiles":[]}}
            """);
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, config.SchemaVersion);
        Assert.AreEqual("fr-FR", config.General.Language);
        Assert.AreEqual(ApplicationTheme.Graphite, config.General.Theme);
        Assert.AreEqual("legacy-key", config.Games.SteamGridDbApiKey);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, saved.RootElement.GetProperty("SchemaVersion").GetInt32());
        Assert.AreEqual(JsonValueKind.Null, saved.RootElement.GetProperty("Games").GetProperty("SteamGridDbApiKey").ValueKind);
        Assert.IsFalse(string.IsNullOrWhiteSpace(
            saved.RootElement.GetProperty("Games").GetProperty("SteamGridDbApiKeyProtected").GetString()));
        Assert.AreEqual("Graphite", saved.RootElement.GetProperty("General").GetProperty("Theme").GetString());
    }

    [TestMethod]
    public void SchemaVersion2_To3_KeepsDarkThemeAndDropsCustomThemePayload()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":2,"General":{"Theme":"Dark","CustomTheme":{"Background":"#111111"}},
             "Overlay":{"Theme":"Custom","CustomTheme":{"Background":"#222222"},"ScalePercent":120}}
            """);
        var config = new ConfigurationService(_path).GetCurrent();
        Assert.AreEqual(ApplicationTheme.Dark, config.General.Theme);
        Assert.AreEqual(OverlayTheme.Dark, config.Overlay.Theme);
        Assert.AreEqual(120, config.Overlay.ScalePercent);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, saved.RootElement.GetProperty("SchemaVersion").GetInt32());
        Assert.AreEqual("Dark", saved.RootElement.GetProperty("General").GetProperty("Theme").GetString());
        Assert.IsFalse(saved.RootElement.GetProperty("General").TryGetProperty("CustomTheme", out _));
        Assert.IsFalse(saved.RootElement.GetProperty("Overlay").TryGetProperty("CustomTheme", out _));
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
    }

    [TestMethod]
    public void RetiredAutoCheckUpdates_IsIgnoredOnLoadAndOmittedOnSave()
    {
        File.WriteAllText(_path, """
            {"SchemaVersion":3,"General":{"Language":"en-US","AutoCheckUpdates":false}}
            """);
        var service = new ConfigurationService(_path);
        var config = service.GetCurrent();
        Assert.AreEqual("en-US", config.General.Language);
        service.Save(config);
        using var saved = JsonDocument.Parse(File.ReadAllText(_path));
        Assert.IsFalse(saved.RootElement.GetProperty("General").TryGetProperty("AutoCheckUpdates", out _));
    }
}
