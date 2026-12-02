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
    public void CpuPl2ConfigurationPolicy_RequiresAtLeastPl1()
    {
        Assert.AreEqual(90, CpuPowerLimitConfiguration.ClampPl1Watts(90));
        Assert.AreEqual(90, CpuPowerLimitConfiguration.ClampPl2ForConfiguration(90, 60));
        Assert.AreEqual(120, CpuPowerLimitConfiguration.ClampPl2ForConfiguration(90, 120));
        Assert.AreEqual(5, CpuPowerLimitConfiguration.ClampPl2Watts(1));
        Assert.AreEqual(300, CpuPowerLimitConfiguration.ClampPl1Watts(400));
    }

    [TestMethod]
    public void ConfigurationService_RejectsPl2BelowPl1()
    {
        var cfg = new PreySenseConfig();
        cfg.Tuning.Balanced.CpuPl1Watts = 100;
        cfg.Tuning.Balanced.CpuPl2Watts = 55;
        cfg.Tuning.Balanced.TauSeconds = 56;
        cfg.Tuning.Balanced.CpuBoostMode = 2;
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(cfg));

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
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.ValidateGameProfile(game));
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
