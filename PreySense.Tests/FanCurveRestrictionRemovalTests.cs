using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanCurveRestrictionRemovalTests
{
    [TestMethod]
    public void SoftwareNormalize_PreservesMoreThanTenUniqueTemperaturePoints()
    {
        var points = new List<FanControlPoint>();
        for (int t = 40; t <= 100; t += 2)
            points.Add(new FanControlPoint { TempC = t, BoostPercent = t - 30, TargetRpm = t * 40 });

        Assert.IsTrue(points.Count > FanCurveProfile.MaxFirmwareUserStages);

        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            CpuPoints = points.Select(p => p.Copy()).ToList(),
            GpuPoints = points.Select(p => p.Copy()).ToList(),
            HysteresisCelsius = 18,
            DecreaseDelaySeconds = 12
        };

        profile.Normalize();

        Assert.AreEqual(points.Count, profile.CpuPoints.Count);
        Assert.AreEqual(points.Count, profile.GpuPoints.Count);
        Assert.AreEqual(40, profile.CpuPoints[0].TempC);
        Assert.AreEqual(100, profile.CpuPoints[^1].TempC);
        Assert.AreEqual(18, profile.HysteresisCelsius);
        CollectionAssert.AreEqual(
            points.Select(p => p.TempC).ToList(),
            profile.CpuPoints.Select(p => p.TempC).ToList());
    }

    [TestMethod]
    public void SoftwareFollower_UsesAllPointsBeyondTen()
    {
        var profile = new FanCurveProfile
        {
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 0,
            CpuPoints = Enumerable.Range(0, 15)
                .Select(i => new FanControlPoint { TempC = 40 + i * 3, BoostPercent = i * 6 })
                .ToList(),
            GpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 10 }
            ]
        };
        profile.Normalize();
        Assert.AreEqual(15, profile.CpuPoints.Count);

        int mid = FanCurveFollower.EvaluateBoostAtTemperature(profile, 40 + 12 * 3, gpu: false, factoryTable: null);
        int last = FanCurveFollower.EvaluateBoostAtTemperature(profile, 40 + 14 * 3, gpu: false, factoryTable: null);
        Assert.AreEqual(12 * 6, mid);
        Assert.AreEqual(14 * 6, last);
    }

    [TestMethod]
    public void Hysteresis_AllowsValuesAboveLegacyTenCelsiusCap()
    {
        var profile = new FanCurveProfile { HysteresisCelsius = 25, NativeHysteresisCelsius = 22 };
        profile.Normalize();
        Assert.AreEqual(25, profile.HysteresisCelsius);
        Assert.AreEqual(22, profile.NativeHysteresisCelsius);

        var follower = new FanCurveFollower();
        var result = follower.EvaluateProfile(80, 70, profile, factoryTable: null, nowMs: 1_000);
        Assert.IsTrue(result.CpuPercent >= 0);
    }

    [TestMethod]
    public void FirmwareUnifiedNormalize_StillCapsAtTenUserStages()
    {
        var many = Enumerable.Range(0, 20)
            .Select(i => new FanControlPoint { TempC = 40 + i, BoostPercent = 20 + i })
            .ToList();
        var normalized = FanCurveProfile.NormalizePoints(many, FanCurveProfile.MaxFirmwareUserStages);
        Assert.AreEqual(FanCurveProfile.MaxFirmwareUserStages, normalized.Count);
        Assert.AreEqual(40, normalized[0].TempC);
        Assert.AreEqual(59, normalized[^1].TempC);
    }

    [TestMethod]
    public void CapabilityConstants_SeparateSoftwareAndFirmware()
    {
        Assert.AreEqual(10, FanCurveProfile.MaxFirmwareUserStages);
        Assert.AreEqual(10, FanCurveProfile.MaxControlPointsPerFan);
        Assert.AreEqual(126, FanCurveProfile.MaxSoftwareControlPointsPerFan);
        Assert.AreEqual(126, FanCurveProfile.MaxHysteresisCelsius);
        Assert.AreEqual(0xFF, FanCurveProfile.MaxNativeTransitionCounter);
    }
}
