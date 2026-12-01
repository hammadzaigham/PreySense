using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameProfileSerializationTests
{
    [TestMethod]
    public void LegacyPreySenseJsonDeserializesWithSafeDefaults()
    {
        string dir = Path.Combine(Path.GetTempPath(), "preysense-compat-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string configPath = Path.Combine(dir, "preysense.json");
            const string legacyJson = """
            {
              "SchemaVersion": 2,
              "Games": {
                "Enabled": false,
                "ShowPerformanceModeControl": false,
                "Profiles": [
                  {
                    "ExecutablePath": "C:\\Games\\OldGame\\old.exe",
                    "DisplayName": "Old Game",
                    "PowerMode": 4,
                    "Enabled": true,
                    "ApplyCpuLimits": true,
                    "CpuPl1Watts": 45,
                    "CpuPl2Watts": 65
                  }
                ]
              }
            }
            """;
            File.WriteAllText(configPath, legacyJson);

            var service = new ConfigurationService(configPath);
            var cfg = service.GetCurrent();

            Assert.IsFalse(cfg.Games.ShowPerformanceModeControl);
            Assert.IsTrue(cfg.Games.ArtworkCacheEnabled);
            Assert.IsNotNull(cfg.Games.ScanDirectories);
            Assert.HasCount(0, cfg.Games.ScanDirectories);
            Assert.IsNull(cfg.Games.SteamGridDbApiKey);

            Assert.HasCount(1, cfg.Games.Profiles);
            var profile = cfg.Games.Profiles[0];
            Assert.IsTrue(profile.Enabled);
            Assert.IsFalse(profile.IsFavorite);
            Assert.AreEqual(@"C:\Games\OldGame\old.exe", profile.ExecutablePath);
            Assert.AreEqual("Old Game", profile.DisplayName);
            Assert.AreEqual((byte)4, profile.PowerMode);
            Assert.IsFalse(string.IsNullOrWhiteSpace(profile.Id));
            Assert.IsTrue(Guid.TryParse(profile.Id, out _));
            Assert.IsNotNull(profile.RuntimeExecutables);
            Assert.HasCount(0, profile.RuntimeExecutables);
            Assert.IsFalse(profile.RunAsAdministrator);
            Assert.IsNull(profile.SteamAppId);
        }
        finally
        {
            Directory.Delete(dir, recursive: true);
        }
    }

    [TestMethod]
    public void ObsoleteEnableGameBarIpc_IsIgnoredWithoutSchemaBump()
    {
        string dir = Path.Combine(Path.GetTempPath(), "preysense-gamebar-compat-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string configPath = Path.Combine(dir, "preysense.json");
            File.WriteAllText(configPath, """
                {"SchemaVersion":2,"Games":{"EnableGameBarIpc":false,"Profiles":[]}}
                """);
            var cfg = new ConfigurationService(configPath).GetCurrent();
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, cfg.SchemaVersion);
            Assert.IsTrue(cfg.Games.Enabled);
            Assert.IsNotNull(cfg.Games.Profiles);
        }
        finally
        {
            Directory.Delete(dir, recursive: true);
        }
    }

    [TestMethod]
    public void ExtendedGameProfileAndGamesConfigRoundTripAndDeepCopy()
    {
        string dir = Path.Combine(Path.GetTempPath(), "preysense-roundtrip-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string configPath = Path.Combine(dir, "preysense.json");
            var service = new ConfigurationService(configPath);
            string profileId = Guid.NewGuid().ToString("D");

            service.Update(cfg =>
            {
                cfg.Games.Enabled = false;
                cfg.Games.ArtworkCacheEnabled = false;
                cfg.Games.SteamGridDbApiKey = "secret-key";
                cfg.Games.ScanDirectories.Add(@"D:\SteamLibrary\steamapps\common");
                cfg.Games.Profiles.Add(new GameProfile
                {
                    Id = profileId,
                    IsFavorite = true,
                    ExecutablePath = @"D:\Games\Cyber\cyber.exe",
                    DisplayName = "Cyber",
                    PowerMode = 5,
                    RuntimeExecutables = [@"D:\Games\Cyber\bin\x64\cyber-win64.exe"],
                    LaunchTarget = "steam://rungameid/1091500",
                    LaunchArguments = "-dx12",
                    WorkingDirectory = @"D:\Games\Cyber",
                    RunAsAdministrator = true,
                    SteamAppId = 1091500,
                    InstallDirectory = @"D:\Games\Cyber",
                    CustomArtworkPath = @"C:\art\cyber.png",
                    CachedArtworkPath = @"C:\cache\steam_1091500.jpg"
                });
            });

            var reloaded = new ConfigurationService(configPath).GetCurrent();
            Assert.IsTrue(reloaded.Games.Enabled);
            Assert.IsTrue(reloaded.Games.ArtworkCacheEnabled);
            Assert.AreEqual("secret-key", reloaded.Games.SteamGridDbApiKey);
            Assert.IsFalse(string.IsNullOrWhiteSpace(reloaded.Games.SteamGridDbApiKeyProtected));
            Assert.DoesNotContain("secret-key", File.ReadAllText(configPath));
            CollectionAssert.AreEqual(new[] { @"D:\SteamLibrary\steamapps\common" }, reloaded.Games.ScanDirectories);

            var p = reloaded.Games.Profiles[0];
            Assert.AreEqual(profileId, p.Id);
            Assert.IsTrue(p.IsFavorite);
            CollectionAssert.AreEqual(new[] { @"D:\Games\Cyber\bin\x64\cyber-win64.exe" }, p.RuntimeExecutables);
            Assert.AreEqual("steam://rungameid/1091500", p.LaunchTarget);
            Assert.AreEqual("-dx12", p.LaunchArguments);
            Assert.AreEqual(@"D:\Games\Cyber", p.WorkingDirectory);
            Assert.IsTrue(p.RunAsAdministrator);
            Assert.AreEqual(1091500, p.SteamAppId);
            Assert.AreEqual(@"C:\art\cyber.png", p.CustomArtworkPath);
            Assert.AreEqual(@"C:\cache\steam_1091500.jpg", p.CachedArtworkPath);
            string json = File.ReadAllText(configPath);
            Assert.DoesNotContain("ApplyFanSettings", json);
            Assert.AreEqual(FanControlMode.Auto, p.FanMode);
            Assert.DoesNotContain("ManualCpuFanPercent", json);
            Assert.DoesNotContain("ManualGpuFanPercent", json);

            // Verify deep copy independence
            var copy = p.Copy();
            copy.RuntimeExecutables.Add("extra.exe");
            Assert.HasCount(1, p.RuntimeExecutables);
        }
        finally
        {
            Directory.Delete(dir, recursive: true);
        }
    }

    [TestMethod]
    public void LegacyGameProfilePreservesFanModeAndDropsRemovedOverridesWhenResaved()
    {
        string dir = Path.Combine(Path.GetTempPath(), "preysense-legacy-fan-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string configPath = Path.Combine(dir, "preysense.json");
            File.WriteAllText(configPath, """
            {
              "SchemaVersion": 2,
              "Games": {
                "Profiles": [
                  {
                    "ExecutablePath": "D:\\Games\\Legacy\\game.exe",
                    "DisplayName": "Legacy Game",
                    "PowerMode": 5,
                    "ApplyFanSettings": true,
                    "FanMode": 2,
                    "ManualCpuFanPercent": 80,
                    "ManualGpuFanPercent": 85
                  }
                ]
              }
            }
            """);

            var service = new ConfigurationService(configPath);
            var cfg = service.GetCurrent();
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, cfg.SchemaVersion);
            Assert.HasCount(1, cfg.Games.Profiles);
            Assert.AreEqual("Legacy Game", cfg.Games.Profiles[0].DisplayName);

            service.Update(c => c.Games.Profiles[0].DisplayName = "Legacy Game Updated");
            string savedJson = File.ReadAllText(configPath);
            Assert.DoesNotContain("ApplyFanSettings", savedJson);
            Assert.AreEqual(FanControlMode.Custom, new ConfigurationService(configPath).GetCurrent().Games.Profiles[0].FanMode);
            Assert.DoesNotContain("ManualCpuFanPercent", savedJson);
            Assert.DoesNotContain("ManualGpuFanPercent", savedJson);
        }
        finally
        {
            Directory.Delete(dir, recursive: true);
        }
    }
}
