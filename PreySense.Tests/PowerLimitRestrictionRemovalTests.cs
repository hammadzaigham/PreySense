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
    public void CpuPl1AndPl2_ClampIndependentlyWithoutCoupling()
    {
        Assert.AreEqual(90, CpuPowerLimitConfiguration.ClampPl1Watts(90));
        Assert.AreEqual(60, CpuPowerLimitConfiguration.ClampPl2Watts(60));
        // Independent values where PL2 < PL1 remain valid at the Core boundary.
        Assert.AreEqual(90, CpuPowerLimitConfiguration.ClampPl1Watts(90));
        Assert.AreEqual(60, CpuPowerLimitConfiguration.ClampPl2Watts(60));
        Assert.AreEqual(5, CpuPowerLimitConfiguration.ClampPl2Watts(1));
        Assert.AreEqual(300, CpuPowerLimitConfiguration.ClampPl1Watts(400));
    }

    [TestMethod]
    public void ConfigurationService_AllowsPl2BelowPl1InModeTuningAndGameProfiles()
    {
        var cfg = new PreySenseConfig();
        cfg.Tuning.Balanced.CpuPl1Watts = 100;
        cfg.Tuning.Balanced.CpuPl2Watts = 55; // intentionally below PL1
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
    }

    [TestMethod]
    public void GpuPowerCap_ClampRequestedWatts_DoesNotSnapToFive()
    {
        Assert.AreEqual(93, GpuPowerCap.ClampRequestedWatts(93, 5, 140));
        Assert.AreEqual(97, GpuPowerCap.ClampRequestedWatts(97, 5, 140));
        Assert.AreEqual(5, GpuPowerCap.ClampRequestedWatts(2, 5, 140));
        Assert.AreEqual(140, GpuPowerCap.ClampRequestedWatts(142, 5, 140));
    }
}
