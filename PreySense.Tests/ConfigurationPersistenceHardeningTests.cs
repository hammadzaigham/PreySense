using System.Text.Json;
using PreySense.Core.Configuration;

namespace PreySense.Tests;

[TestClass]
public class ConfigurationPersistenceHardeningTests
{
    private string _dir = null!;
    private string _path = null!;

    [TestInitialize]
    public void Setup()
    {
        _dir = Path.Combine(Path.GetTempPath(), "PreySensePersist-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_dir);
        _path = Path.Combine(_dir, ConfigurationService.ConfigFileName);
    }

    [TestCleanup]
    public void Cleanup()
    {
        try { Directory.Delete(_dir, recursive: true); } catch { }
    }

    [TestMethod]
    public void ReadSnapshots_PreserveValuesAndIsolateNestedCollections()
    {
        using var service = new ConfigurationService(_path);
        service.Update(c =>
        {
            c.General.Language = "fr-FR";
            c.Games.Profiles.Add(new() { DisplayName = "Sample", ExecutablePath = @"D:\Game.exe", RuntimeExecutables = ["game.exe"] });
            c.Lighting.Keyboard.ZoneBrightness = [10, 20, 30, 40];
            c.Lighting.Keyboard.PaintedKeys = new() { ["A"] = "#112233", ["a"] = "#445566" };
            c.Lighting.Devices["test"] = new() { LedColors = new() { [0] = "#123456" } };
            c.Tuning.Performance.GpuPowerCapWatts = 150;
            c.Tuning.Turbo.AdditionalSettings = new() { ["Extra"] = JsonSerializer.SerializeToElement(17) };
            c.Fans.Quiet.UnifiedNativePoints = [new() { TempC = 60, BoostPercent = 50 }];
        });
        var snapshot = service.GetCurrent();
        var persisted = JsonSerializer.Deserialize<PreySenseConfig>(File.ReadAllText(_path))!;
        var expected = JsonSerializer.Serialize(persisted);
        Assert.AreEqual(expected, JsonSerializer.Serialize(snapshot));
        Assert.AreEqual("fr-FR", service.GetGeneralSettings().Language);
        Assert.AreEqual(150, service.GetTuningSettings().Performance.GpuPowerCapWatts);
        Assert.HasCount(2, service.GetLightingSettings().Keyboard.PaintedKeys!);
        service.GetGeneralSettings().Language = "de-DE";
        service.GetBatterySettings().CalibrationInProgress = !snapshot.Battery.CalibrationInProgress;
        service.GetTuningSettings().Performance.GpuPowerCapWatts = 110;
        service.GetTuningSettings().Turbo.AdditionalSettings!.Clear();
        service.GetLightingSettings().Keyboard.ZoneBrightness![0] = 100;
        service.GetLightingSettings().Devices["test"].LedColors.Clear();
        service.GetOverlaySettings().Slots.Clear();
        service.GetGameProfiles()[0].RuntimeExecutables.Clear();
        snapshot.Games.Profiles[0].RuntimeExecutables.Clear();
        snapshot.Lighting.Keyboard.PaintedKeys!.Clear();
        snapshot.Fans.Quiet.UnifiedNativePoints![0].TempC = 85;
        snapshot.Overlay.Slots.Clear();
        Assert.AreEqual(expected, JsonSerializer.Serialize(service.GetCurrent()));
    }

    [TestMethod]
    [DataRow(330, 330)]
    [DataRow(230, null)]
    [DataRow(null, null)]
    public void FirstLaunch_OnlyKeepsExplicitlyConfirmed330WAfterRestart(int? confirmed, int? expected)
    {
        using (var service = new ConfigurationService(_path))
        {
            service.Update(c =>
            {
                c.Tuning.AdapterPowerLimitWatts = 330;
                c.Tuning.AdapterPowerLimitConfirmedWatts = confirmed;
            });
        }
        using var reopened = new ConfigurationService(_path);
        var tuning = reopened.GetCurrent().Tuning;
        Assert.AreEqual(expected, tuning.AdapterPowerLimitWatts);
        Assert.AreEqual(1, tuning.AdapterPowerPresetVersion);
        Assert.AreEqual(confirmed, tuning.AdapterPowerLimitConfirmedWatts);
    }

    [TestMethod]
    public void Reload_WithPendingEdit_DoesNotRecreateDeletedConfiguration()
    {
        using var service = new ConfigurationService(_path, coalesceDelay: TimeSpan.FromSeconds(30));
        service.Update(c => c.General.Language = "es-ES");
        service.ScheduleUpdate(c => c.General.Language = "fr-FR");
        File.Delete(_path);
        Assert.AreEqual("en-US", service.Reload().General.Language);
        Assert.IsTrue(service.Flush().SkippedUnchanged);
        Assert.IsFalse(File.Exists(_path));
    }

    [TestMethod]
    public void AmbiguousSchemaVersion_IsRejectedWithoutRewritingFile()
    {
        const string json = """{"SchemaVersion":4,"schemaVersion":5,"futureSetting":true}""";
        File.WriteAllText(_path, json);
        Assert.Throws<InvalidOperationException>(() => new ConfigurationService(_path));
        Assert.AreEqual(json, File.ReadAllText(_path));
    }

    [TestMethod]
    public void ArtworkSettings_TrackCredentialChangesWithoutIncludingProfilesOrProtectedData()
    {
        using var service = new ConfigurationService(_path);
        service.Update(c => c.Games.Profiles.Add(new() { DisplayName = "Fixture" }));
        service.SetSteamGridDbApiKey("fixture-key");
        var artwork = service.GetArtworkSettings();
        Assert.AreEqual("fixture-key", artwork.SteamGridDbApiKey);
        Assert.IsNull(artwork.SteamGridDbApiKeyProtected);
        Assert.IsEmpty(artwork.Profiles);
        service.SetSteamGridDbApiKey(null);
        Assert.IsNull(service.GetArtworkSettings().SteamGridDbApiKey);
        Assert.HasCount(1, service.GetCurrent().Games.Profiles);
    }

    [TestMethod]
    public void ScheduleUpdate_CoalescesThenFlushPersists()
    {
        var service = new ConfigurationService(_path, coalesceDelay: TimeSpan.FromMilliseconds(50));
        service.ScheduleUpdate(c => c.General.Language = "es-ES");
        service.ScheduleUpdate(c => c.General.Language = "fr-FR");
        Assert.AreEqual("fr-FR", service.GetCurrent().General.Language);
        var result = service.Flush();
        Assert.IsTrue(result.Succeeded);
        Assert.AreEqual("fr-FR", new ConfigurationService(_path).GetCurrent().General.Language);
    }

    [TestMethod]
    public void FailedPersist_LeavesExistingFileIntact()
    {
        var service = new ConfigurationService(_path);
        service.Update(c => c.General.Language = "zh-CN");
        string before = File.ReadAllText(_path);
        Assert.Throws<ArgumentOutOfRangeException>(() => service.Update(c => c.Session.ActivePowerMode = 99));
        Assert.AreEqual(before, File.ReadAllText(_path));
    }

    [TestMethod]
    public void DurableUpdate_ThrowsOnLockedFileWithoutAcceptingInMemory()
    {
        var service = new ConfigurationService(_path);
        service.Update(c => c.General.Language = "en-US");
        using var locked = File.Open(_path, FileMode.Open, FileAccess.Read, FileShare.Read);
        Assert.Throws<IOException>(() => service.Update(c => c.General.Language = "zh-CN"));
        Assert.AreEqual("en-US", service.GetCurrent().General.Language);
    }

    [TestMethod]
    public void SessionAcAndBatteryModes_AreValidated()
    {
        var service = new ConfigurationService(_path);
        Assert.Throws<ArgumentOutOfRangeException>(() => service.Update(c => c.Session.AcPowerMode = 2));
        Assert.Throws<ArgumentOutOfRangeException>(() => service.Update(c => c.Session.BatteryPowerMode = 3));
    }

    [TestMethod]
    public void CloneRoundTrip_PreservesGeneralTheme()
    {
        var service = new ConfigurationService(_path);
        service.Update(c => c.General.Theme = ApplicationTheme.Charcoal);
        var loaded = service.Reload();
        Assert.AreEqual(ApplicationTheme.Charcoal, loaded.General.Theme);
    }

    [TestMethod]
    public void SteamGridDbKey_IsStoredDpapiProtectedInJson()
    {
        var service = new ConfigurationService(_path);
        service.SetSteamGridDbApiKey("secret-test-key");
        string json = File.ReadAllText(_path);
        Assert.DoesNotContain("secret-test-key", json);
        using var doc = JsonDocument.Parse(json);
        string? protectedValue = doc.RootElement.GetProperty("Games").GetProperty("SteamGridDbApiKeyProtected").GetString();
        Assert.IsFalse(string.IsNullOrWhiteSpace(protectedValue));
        Assert.AreEqual("secret-test-key", service.GetCurrent().Games.SteamGridDbApiKey);
        Assert.IsFalse(Directory.Exists(Path.Combine(_dir, "Secrets")));
        Assert.AreEqual("secret-test-key", new ConfigurationService(_path).GetCurrent().Games.SteamGridDbApiKey);
    }

    [TestMethod]
    public void OrphanTempFiles_AreRemovedOnConstruct()
    {
        File.WriteAllText(Path.Combine(_dir, ConfigurationService.ConfigFileName + ".deadbeef.tmp"), "{}");
        File.WriteAllText(_path, """{"SchemaVersion":4}""");
        _ = new ConfigurationService(_path);
        Assert.IsEmpty(Directory.GetFiles(_dir, ConfigurationService.ConfigFileName + ".*.tmp"));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public async Task ConfigurationChanged_FiresForAcceptAndPersist(bool unchanged)
    {
        using var service = new ConfigurationService(_path);
        service.Update(c => c.Overlay.ScalePercent = 100);
        long previous = service.PersistedRevision;
        var changes = new List<ConfigurationChangeEventArgs>();
        var persisted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        service.ConfigurationChanged += (_, e) =>
        {
            changes.Add(e);
            if (e.Kind == ConfigurationPersistKind.Persisted) persisted.SetResult();
        };
        service.Update(c => c.Overlay.ScalePercent = unchanged ? 100 : 110);
        await persisted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        Assert.HasCount(2, changes);
        Assert.AreEqual(ConfigurationPersistKind.AcceptedInMemory, changes[0].Kind);
        Assert.AreEqual(ConfigurationPersistKind.Persisted, changes[1].Kind);
        Assert.AreEqual(previous, changes[0].PersistedRevision);
        Assert.AreEqual(service.Revision, changes[0].Revision);
        Assert.AreEqual(service.Revision, changes[1].PersistedRevision);
        Assert.AreNotSame(changes[0].Snapshot, changes[1].Snapshot);
    }

    [TestMethod]
    public void FailedCoalescedSave_StaysPendingAndReportsPersistFailed()
    {
        var service = new ConfigurationService(_path, coalesceDelay: TimeSpan.FromMilliseconds(30));
        service.Update(c => c.General.Language = "en-US");
        int failed = 0;
        service.ConfigurationChanged += (_, e) =>
        {
            if (e.Kind == ConfigurationPersistKind.PersistFailed) Interlocked.Increment(ref failed);
        };

        // Exclusive lock so File.Replace cannot succeed (FileShare.Read is insufficient on some CI runners).
        using (var locked = File.Open(_path, FileMode.Open, FileAccess.Read, FileShare.None))
        {
            service.ScheduleUpdate(c => c.General.Language = "zh-CN");
            var start = DateTime.UtcNow;
            while (DateTime.UtcNow - start < TimeSpan.FromSeconds(5) && Volatile.Read(ref failed) < 1)
                Thread.Sleep(20);
            Assert.IsGreaterThanOrEqualTo(1, Volatile.Read(ref failed));
            Assert.AreEqual("zh-CN", service.GetCurrent().General.Language);
            Assert.IsGreaterThan(0, service.PersistedRevision);
            Assert.IsGreaterThan(service.PersistedRevision, service.Revision);
        }

        var flushed = service.Flush();
        Assert.IsTrue(flushed.Succeeded);
        Assert.AreEqual("zh-CN", new ConfigurationService(_path).GetCurrent().General.Language);
    }

    [TestMethod]
    public void Shutdown_FlushesPendingCoalescedUpdates()
    {
        var service = new ConfigurationService(_path, coalesceDelay: TimeSpan.FromSeconds(30));
        service.ScheduleUpdate(c => c.Battery.ChargeLimitEnabled = false);
        var result = service.Shutdown();
        Assert.IsTrue(result.Succeeded);
        Assert.IsFalse(new ConfigurationService(_path).GetCurrent().Battery.ChargeLimitEnabled);
    }

    [TestMethod]
    public void Shutdown_IsIdempotent_BlocksLateWrites_AndAllowsSafeFlush()
    {
        var service = new ConfigurationService(_path, coalesceDelay: TimeSpan.FromSeconds(30));
        service.ScheduleUpdate(c => c.General.Language = "es-ES");

        var first = service.Shutdown();
        Assert.IsTrue(first.Succeeded);
        Assert.IsFalse(first.SkippedUnchanged);

        var second = service.Shutdown();
        Assert.IsTrue(second.Succeeded);
        Assert.IsTrue(second.SkippedUnchanged);

        var lateFlush = service.Flush();
        Assert.IsTrue(lateFlush.Succeeded);
        Assert.IsTrue(lateFlush.SkippedUnchanged);

        Assert.ThrowsExactly<ObjectDisposedException>(() =>
            service.ScheduleUpdate(c => c.General.Language = "fr-FR"));
        Assert.ThrowsExactly<ObjectDisposedException>(() =>
            service.Commit(c => c.General.Language = "fr-FR"));

        Assert.AreEqual("es-ES", new ConfigurationService(_path).GetCurrent().General.Language);
    }

    [TestMethod]
    public void ConcurrentUpdates_DoNotDropUnrelatedChanges()
    {
        var service = new ConfigurationService(_path);
        Exception? error = null;
        var language = Task.Run(() =>
        {
            try { for (int i = 0; i < 40; i++) service.Update(c => c.General.Language = "fr-FR"); }
            catch (Exception ex) { Interlocked.CompareExchange(ref error, ex, null); }
        });
        var theme = Task.Run(() =>
        {
            try { for (int i = 0; i < 40; i++) service.Update(c => c.General.Theme = ApplicationTheme.Nord); }
            catch (Exception ex) { Interlocked.CompareExchange(ref error, ex, null); }
        });
        Task.WaitAll(language, theme);
        Assert.IsNull(error);
        var current = service.GetCurrent();
        Assert.AreEqual("fr-FR", current.General.Language);
        Assert.AreEqual(ApplicationTheme.Nord, current.General.Theme);
    }

    [TestMethod]
    public void NewConfiguration_DefaultsToGraphiteAndRetainsTrueBlackDark()
    {
        var service = new ConfigurationService(_path);
        Assert.AreEqual(ApplicationTheme.Graphite, service.GetCurrent().General.Theme);
        Assert.AreEqual("#000000", ThemePalettes.Application(ApplicationTheme.Dark).Background);
        Assert.AreEqual("#0C0D10", ThemePalettes.Application(ApplicationTheme.Charcoal).Background);
    }

    [TestMethod]
    public void SteamGridDbKey_CacheInvalidatesOnChangeClearResetAndReload()
    {
        var service = new ConfigurationService(_path);
        service.SetSteamGridDbApiKey("key-alpha");
        Assert.AreEqual("key-alpha", service.GetCurrent().Games.SteamGridDbApiKey);

        service.SetSteamGridDbApiKey("key-beta");
        Assert.AreEqual("key-beta", service.GetCurrent().Games.SteamGridDbApiKey);

        service.SetSteamGridDbApiKey(null);
        Assert.IsNull(service.GetCurrent().Games.SteamGridDbApiKey);
        Assert.IsNull(service.GetCurrent().Games.SteamGridDbApiKeyProtected);

        service.SetSteamGridDbApiKey("key-gamma");
        Assert.AreEqual("key-gamma", service.GetCurrent().Games.SteamGridDbApiKey);

        service.ResetToDefaults();
        Assert.IsNull(service.GetCurrent().Games.SteamGridDbApiKey);

        // External file replacement followed by Reload() must return the new key, not a stale cached one.
        var external = new ConfigurationService(_path);
        external.SetSteamGridDbApiKey("key-delta");
        Assert.AreEqual("key-delta", service.Reload().Games.SteamGridDbApiKey);
    }

    [TestMethod]
    public void UpdateCore_IsolatesSnapshotsAndRecoversOnFailedDurableWrite()
    {
        var service = new ConfigurationService(_path);
        service.SetSteamGridDbApiKey("initial-key");

        PreySenseConfig? capturedDraft = null;
        service.Update(c =>
        {
            c.General.Language = "fr-FR";
            capturedDraft = c;
        });

        // Mutating the captured draft after Update() returns must not affect the stored snapshot.
        capturedDraft!.General.Language = "es-ES";
        capturedDraft.Games.ScanDirectories.Add(@"C:\MutatedAfterReturn");
        var current = service.GetCurrent();
        Assert.AreEqual("fr-FR", current.General.Language);
        Assert.IsEmpty(current.Games.ScanDirectories);

        // Failed durable write while file is locked must leave both Language and DPAPI key intact.
        using (File.Open(_path, FileMode.Open, FileAccess.Read, FileShare.Read))
        {
            Assert.Throws<IOException>(() => service.Update(c =>
            {
                c.General.Language = "zh-CN";
                c.Games.SteamGridDbApiKey = "failed-write-key";
            }));
        }

        var recovered = service.GetCurrent();
        Assert.AreEqual("fr-FR", recovered.General.Language);
        Assert.AreEqual("initial-key", recovered.Games.SteamGridDbApiKey);
    }
}
