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
                "Enabled": true,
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

            Assert.IsTrue(cfg.Games.Enabled);
            Assert.IsFalse(cfg.Games.ShowPerformanceModeControl);
            Assert.IsTrue(cfg.Games.ArtworkCacheEnabled);
            Assert.IsTrue(cfg.Games.EnableGameBarIpc);
            Assert.IsNotNull(cfg.Games.ScanDirectories);
            Assert.HasCount(0, cfg.Games.ScanDirectories);
            Assert.IsNull(cfg.Games.SteamGridDbApiKey);

            Assert.HasCount(1, cfg.Games.Profiles);
            var profile = cfg.Games.Profiles[0];
            Assert.AreEqual(@"C:\Games\OldGame\old.exe", profile.ExecutablePath);
            Assert.AreEqual("Old Game", profile.DisplayName);
            Assert.AreEqual((byte)4, profile.PowerMode);
            Assert.IsFalse(string.IsNullOrWhiteSpace(profile.Id));
            Assert.IsTrue(Guid.TryParse(profile.Id, out _));
            Assert.IsNotNull(profile.RuntimeExecutables);
            Assert.HasCount(0, profile.RuntimeExecutables);
            Assert.IsFalse(profile.RunAsAdministrator);
            Assert.IsFalse(profile.ApplyFanSettings);
            Assert.AreEqual((byte)0, profile.FanMode);
            Assert.AreEqual(0, profile.ManualCpuFanPercent);
            Assert.AreEqual(0, profile.ManualGpuFanPercent);
            Assert.IsNull(profile.SteamAppId);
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
                cfg.Games.Enabled = true;
                cfg.Games.ArtworkCacheEnabled = false;
                cfg.Games.EnableGameBarIpc = false;
                cfg.Games.SteamGridDbApiKey = "secret-key";
                cfg.Games.ScanDirectories.Add(@"D:\SteamLibrary\steamapps\common");
                cfg.Games.Profiles.Add(new GameProfile
                {
                    Id = profileId,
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
                    CachedArtworkPath = @"C:\cache\steam_1091500.jpg",
                    ApplyFanSettings = true,
                    FanMode = 2,
                    ManualCpuFanPercent = 75,
                    ManualGpuFanPercent = 80
                });
            });

            var reloaded = new ConfigurationService(configPath).GetCurrent();
            Assert.IsFalse(reloaded.Games.ArtworkCacheEnabled);
            Assert.IsFalse(reloaded.Games.EnableGameBarIpc);
            Assert.AreEqual("secret-key", reloaded.Games.SteamGridDbApiKey);
            CollectionAssert.AreEqual(new[] { @"D:\SteamLibrary\steamapps\common" }, reloaded.Games.ScanDirectories);

            var p = reloaded.Games.Profiles[0];
            Assert.AreEqual(profileId, p.Id);
            CollectionAssert.AreEqual(new[] { @"D:\Games\Cyber\bin\x64\cyber-win64.exe" }, p.RuntimeExecutables);
            Assert.AreEqual("steam://rungameid/1091500", p.LaunchTarget);
            Assert.AreEqual("-dx12", p.LaunchArguments);
            Assert.AreEqual(@"D:\Games\Cyber", p.WorkingDirectory);
            Assert.IsTrue(p.RunAsAdministrator);
            Assert.AreEqual(1091500, p.SteamAppId);
            Assert.AreEqual(@"C:\art\cyber.png", p.CustomArtworkPath);
            Assert.AreEqual(@"C:\cache\steam_1091500.jpg", p.CachedArtworkPath);
            Assert.IsTrue(p.ApplyFanSettings);
            Assert.AreEqual((byte)2, p.FanMode);
            Assert.AreEqual(75, p.ManualCpuFanPercent);
            Assert.AreEqual(80, p.ManualGpuFanPercent);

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
}
