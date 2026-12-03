using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class PowerLimitRestrictionRemovalTests
{
    [TestMethod]
    public void CpuPowerLimits_AllowIndependentPl1AndPl2Within5To250W()
    {
        Assert.AreEqual(90, CpuPowerLimitConfiguration.ClampPl1Watts(90));
        Assert.AreEqual(60, CpuPowerLimitConfiguration.ClampPl2ForConfiguration(90, 60));
        Assert.AreEqual(120, CpuPowerLimitConfiguration.ClampPl2ForConfiguration(90, 120));
        Assert.AreEqual(5, CpuPowerLimitConfiguration.ClampPl2Watts(1));
        Assert.AreEqual(250, CpuPowerLimitConfiguration.ClampPl1Watts(400));
        Assert.AreEqual(250, CpuPowerLimitConfiguration.ClampPl2Watts(300));
    }

    [TestMethod]
    public void ConfigurationService_AllowsIndependentPl2BelowPl1_AndRejectsAbove250W()
    {
        var cfg = new PreySenseConfig();
        cfg.Tuning.Balanced.CpuPl1Watts = 100;
        cfg.Tuning.Balanced.CpuPl2Watts = 55;
        cfg.Tuning.Balanced.TauSeconds = 56;
        cfg.Tuning.Balanced.CpuBoostMode = 2;
        ConfigurationService.Validate(cfg);

        var game = new GameProfile
        {
            Id = Guid.NewGuid().ToString("D"),
            DisplayName = "PL2-below-PL1",
            PowerMode = 1,
            CpuPl1Watts = 120,
            CpuPl2Watts = 80,
            TauSeconds = 56,
            CpuBoostMode = 1
        };
        ConfigurationService.ValidateGameProfile(game);

        cfg.Tuning.Balanced.CpuPl1Watts = 251;
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(cfg));

        game.CpuPl2Watts = 251;
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.ValidateGameProfile(game));
    }

    [TestMethod]
    public void ConfigurationService_NormalizesSavedRequestsAbove250W_WhilePreservingFactoryCalibration()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), "PreySense_PlNorm_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempDir);
        string path = Path.Combine(tempDir, "preysense.json");
        try
        {
            string legacyJson = """
            {
              "SchemaVersion": 4,
              "General": { "Language": "en-US", "Theme": "Charcoal" },
              "Tuning": {
                "FactoryStaticCpuPl1Watts": 140,
                "FactoryStaticCpuPl2Watts": 280,
                "Balanced": { "ApplyCpuLimits": true, "CpuPl1Watts": 275, "CpuPl2Watts": 300, "CpuTurboTimeLimitSeconds": 56 },
                "FactoryDefaults": {
                  "Eco": { "CpuPl1Watts": 35, "CpuPl2Watts": 50, "CpuTurboTimeLimitSeconds": 28 },
                  "Quiet": { "CpuPl1Watts": 45, "CpuPl2Watts": 80, "CpuTurboTimeLimitSeconds": 28 },
                  "Balanced": { "CpuPl1Watts": 65, "CpuPl2Watts": 140, "CpuTurboTimeLimitSeconds": 28 },
                  "Performance": { "CpuPl1Watts": 75, "CpuPl2Watts": 260, "CpuTurboTimeLimitSeconds": 28 },
                  "Turbo": { "CpuPl1Watts": 85, "CpuPl2Watts": 280, "CpuTurboTimeLimitSeconds": 28 }
                }
              },
              "Games": {
                "Profiles": [
                  {
                    "Id": "11111111-1111-1111-1111-111111111111",
                    "DisplayName": "Legacy High PL",
                    "ExecutablePath": "C:\\Games\\Test\\test.exe",
                    "PowerMode": 4,
                    "ApplyCpuLimits": true,
                    "CpuPl1Watts": 260,
                    "CpuPl2Watts": 295,
                    "TauSeconds": 56
                  }
                ]
              }
            }
            """;
            File.WriteAllText(path, legacyJson);

            var service = new ConfigurationService(path);
            var loaded = service.GetCurrent();

            Assert.AreEqual(250, loaded.Tuning.Balanced.CpuPl1Watts);
            Assert.AreEqual(250, loaded.Tuning.Balanced.CpuPl2Watts);
            Assert.AreEqual(250, loaded.Games.Profiles[0].CpuPl1Watts);
            Assert.AreEqual(250, loaded.Games.Profiles[0].CpuPl2Watts);
            Assert.AreEqual(ApplicationTheme.Charcoal, loaded.General.Theme, "Unrelated settings must be preserved.");
            Assert.AreEqual(280, loaded.Tuning.FactoryStaticCpuPl2Watts, "Factory static calibration must not be clamped.");
            Assert.AreEqual(280, loaded.Tuning.FactoryDefaults["Turbo"].CpuPl2Watts, "Factory calibration must not be clamped.");
        }
        finally
        {
            try { Directory.Delete(tempDir, true); } catch { }
        }
    }

    [TestMethod]
    public void ConfigurationService_AllowsPl2EqualOrAbovePl1()
    {
        var cfg = new PreySenseConfig();
        cfg.Tuning.Balanced.CpuPl1Watts = 65;
        cfg.Tuning.Balanced.CpuPl2Watts = 65;
        cfg.Tuning.Balanced.TauSeconds = 56;
        cfg.Tuning.Balanced.CpuBoostMode = 2;
        ConfigurationService.Validate(cfg);

        cfg.Tuning.Balanced.CpuPl2Watts = 140;
        ConfigurationService.Validate(cfg);
    }

    [TestMethod]
    public void GpuPowerCap_ClampRequestedWatts_RetainsOneWattPrecision()
    {
        Assert.AreEqual(93, GpuPowerCap.ClampRequestedWatts(93, 5, 140));
        Assert.AreEqual(97, GpuPowerCap.ClampRequestedWatts(97, 5, 140));
        Assert.AreEqual(5, GpuPowerCap.ClampRequestedWatts(2, 5, 140));
        Assert.AreEqual(140, GpuPowerCap.ClampRequestedWatts(142, 5, 140));
    }
}
