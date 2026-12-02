using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class FanMaxRpmTests
{
    [TestMethod]
    public void CalibrationProvenance_ValidatesMatchingIdentityAndRejectsMismatchedModelOrEc()
    {
        var cal = new FanCalibrationConfig
        {
            CpuMeasuredMaxRpm = 6700,
            GpuMeasuredMaxRpm = 6300,
            Model = "Predator PHN16S-71",
            BiosVersion = "V1.28",
            EcVersion = "1.08",
            MeasuredAtUtc = DateTimeOffset.UtcNow
        };
        Assert.IsTrue(cal.IsCompatibleWith(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08")));
        Assert.IsFalse(cal.IsCompatibleWith(new FanReferenceIdentity("Predator PHN16S-71", "V1.29", "1.08")));
        Assert.IsFalse(cal.IsCompatibleWith(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.09")));
        Assert.IsFalse(cal.IsCompatibleWith(new FanReferenceIdentity("Nitro AN515-57", "V1.28", "1.08")));
    }

    [TestMethod]
    public void CalibrationRoundTripsInFanConfigWithoutInjectingFakeDefaults()
    {
        var defaults = JsonSerializer.Deserialize<FanConfig>("{}")!;
        Assert.IsNull(defaults.Calibration);
        Assert.IsNull(defaults.CoolBoostEnabled);

        var custom = new FanConfig
        {
            CustomMethod = (int)CustomFanControlMethod.NativeEc,
            CoolBoostEnabled = true,
            Calibration = new FanCalibrationConfig
            {
                CpuMeasuredMaxRpm = 4850,
                GpuMeasuredMaxRpm = 4900,
                Model = "Predator PHN16S-71",
                EcVersion = "1.08"
            }
        };
        var restored = JsonSerializer.Deserialize<FanConfig>(JsonSerializer.Serialize(custom))!;
        Assert.AreEqual((int)CustomFanControlMethod.NativeEc, restored.CustomMethod);
        Assert.IsTrue(restored.CoolBoostEnabled);
        Assert.IsNotNull(restored.Calibration);
        Assert.AreEqual(4850, restored.Calibration.CpuMeasuredMaxRpm);
        Assert.AreEqual(4900, restored.Calibration.GpuMeasuredMaxRpm);
    }

    [TestMethod]
    [DataRow(0, 6400)]
    [DataRow(6400, 0)]
    [DataRow(65536, 6400)]
    [DataRow(6400, -1)]
    public void InvalidMeasuredMaximumsAreRejected(int cpu, int gpu)
    {
        var config = new PreySenseConfig();
        config.Fans.Calibration = new FanCalibrationConfig
        {
            CpuMeasuredMaxRpm = cpu,
            GpuMeasuredMaxRpm = gpu
        };
        Assert.Throws<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(config));
    }

    [TestMethod]
    public void HeadroomConversion_RoundTripsBetweenRpmAndBoostPercent_AndHandlesZeroHeadroom()
    {
        var table = FactoryFanReference.GetTable(1, variantBit: 0);
        // Stage 2 Balanced variant 0: CPU factory 1970, max 6800
        int rpm50 = table.EstimateCustomTargetRpm(2, 50, gpu: false);
        Assert.AreEqual(4385, rpm50);
        Assert.AreEqual(50, table.EstimateBoostPercent(2, rpm50, gpu: false));
        Assert.AreEqual(0, table.EstimateBoostPercent(2, 1000, gpu: false));
        Assert.AreEqual(100, table.EstimateBoostPercent(2, 9000, gpu: false));

        // Slot 11 has zero headroom (factory == max) -> returns 0 without division by zero
        Assert.AreEqual(0, table.EstimateBoostPercent(11, 6800, gpu: false));
        Assert.AreEqual(0, table.EstimateBoostPercent(11, 6400, gpu: true));
    }
}
