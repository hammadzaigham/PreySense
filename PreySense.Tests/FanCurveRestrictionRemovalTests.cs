using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanCurveRestrictionRemovalTests
{
    [TestMethod]
    public void SoftwareNormalize_EnforcesTenPoints_AndLinearInterpolation()
    {
        var points = new List<FanControlPoint>();
        for (int t = 40; t <= 100; t += 2)
            points.Add(new FanControlPoint { TempC = t, BoostPercent = t - 30, TargetRpm = t * 40 });

        Assert.IsGreaterThan(FanCurveProfile.MaxSoftwareControlPointsPerFan, points.Count);

        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            CpuPoints = points.Select(p => p.Copy()).ToList(),
            GpuPoints = points.Select(p => p.Copy()).ToList(),
            HysteresisCelsius = 18,
            DecreaseDelaySeconds = 12
        };

        profile.Normalize();

        Assert.HasCount(FanCurveProfile.MaxSoftwareControlPointsPerFan, profile.CpuPoints);
        Assert.HasCount(FanCurveProfile.MaxSoftwareControlPointsPerFan, profile.GpuPoints);
        Assert.AreEqual(FanCurveProfile.SoftwareInterpolationMode, profile.InterpolationMode);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);
        // Absolute clamps preserve legacy values above the normal 0–5 UI ceilings.
        Assert.AreEqual(18, profile.HysteresisCelsius);
        Assert.AreEqual(12, profile.DecreaseDelaySeconds);
        Assert.AreEqual(39, profile.CpuPoints[0].TempC);
        Assert.AreEqual(0, profile.CpuPoints[0].TargetRpm);
        Assert.AreEqual(0, profile.CpuPoints[0].BoostPercent);
        Assert.AreEqual(100, profile.CpuPoints[^1].TempC);
    }

    [TestMethod]
    public void SoftwareFollower_UsesLinearAcrossNormalizedTenPoints()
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
        Assert.HasCount(10, profile.CpuPoints);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);

        int mid = FanCurveFollower.EvaluateBoostAtTemperature(profile, profile.CpuPoints[5].TempC, gpu: false, factoryTable: null);
        Assert.IsGreaterThanOrEqualTo(0, mid);
    }

    [TestMethod]
    public void NormalApplicationCeilings_AreFiveForHysteresisAndDelay()
    {
        Assert.AreEqual(5, FanCurveProfile.MaxSoftwareHysteresisCelsius);
        Assert.AreEqual(5, FanCurveProfile.UiMaxHysteresisCelsius);
        Assert.AreEqual(5, FanCurveProfile.MaxSoftwareDecreaseDelaySeconds);
        Assert.AreEqual(5, FanCurveProfile.UiMaxDecreaseDelaySeconds);
        Assert.AreEqual(10, FanCurveProfile.MaxSoftwareControlPointsPerFan);
        Assert.AreEqual(10, FanCurveProfile.MaxFirmwareUserStages);
        Assert.AreEqual(10, FanCurveProfile.MaxControlPointsPerFan);
        Assert.AreEqual(0xFF, FanCurveProfile.MaxNativeTransitionCounter);
        Assert.IsGreaterThan(FanCurveProfile.MaxSoftwareHysteresisCelsius, FanCurveProfile.MaxHysteresisCelsius);
        Assert.IsGreaterThan(FanCurveProfile.MaxSoftwareDecreaseDelaySeconds, FanCurveProfile.MaxDecreaseDelaySeconds);
    }

    [TestMethod]
    public void FirmwareUnifiedNormalize_CapsAtTenUserStages()
    {
        var many = Enumerable.Range(0, 20)
            .Select(i => new FanControlPoint { TempC = 40 + i, BoostPercent = 20 + i })
            .ToList();
        var normalized = FanCurveProfile.NormalizePoints(many, FanCurveProfile.MaxFirmwareUserStages);
        Assert.HasCount(FanCurveProfile.MaxFirmwareUserStages, normalized);
        Assert.AreEqual(40, normalized[0].TempC);
        Assert.AreEqual(59, normalized[^1].TempC);
    }
}
