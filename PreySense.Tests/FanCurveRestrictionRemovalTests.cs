using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanCurveRestrictionRemovalTests
{
    [TestMethod]
    public void SoftwareNormalize_PreservesAllPoints_AndLinearInterpolation()
    {
        var points = new List<SoftwareCoolingPoint>();
        for (int t = 40; t <= 100; t += 2)
            points.Add(new SoftwareCoolingPoint { CpuTempC = t, GpuTempC = t, CoolingPercent = t - 30, CpuTargetRpm = t * 40, GpuTargetRpm = t * 40 });

        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            SoftwareCoolingPoints = points.Select(p => p.Copy()).ToList(),
            HysteresisCelsius = 18,
            DecreaseDelaySeconds = 12
        };

        profile.Normalize();

        Assert.HasCount(points.Count, profile.SoftwareCoolingPoints!);
        Assert.AreEqual(FanCurveProfile.SoftwareInterpolationMode, profile.InterpolationMode);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);
        // Absolute clamps preserve legacy values above the normal 0–5 UI ceilings.
        Assert.AreEqual(18, profile.HysteresisCelsius);
        Assert.AreEqual(12, profile.DecreaseDelaySeconds);
        Assert.AreEqual(40, profile.SoftwareCoolingPoints![0].CpuTempC);
        Assert.AreEqual(1600, profile.SoftwareCoolingPoints[0].CpuTargetRpm);
        Assert.AreEqual(10, profile.SoftwareCoolingPoints[0].CoolingPercent);
        Assert.AreEqual(100, profile.SoftwareCoolingPoints[^1].CpuTempC);
    }

    [TestMethod]
    public void SoftwareFollower_UsesLinearAcrossMoreThanTenPoints()
    {
        var profile = new FanCurveProfile
        {
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 0,
            SoftwareCoolingPoints = Enumerable.Range(0, 15)
                .Select(i => new SoftwareCoolingPoint { CpuTempC = 40 + i * 3, GpuTempC = 40 + i * 3, CoolingPercent = i * 6 })
                .ToList()
        };
        profile.Normalize();
        Assert.HasCount(15, profile.SoftwareCoolingPoints!);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);

        int mid = FanCurveFollower.EvaluateBoostAtTemperature(profile, profile.SoftwareCoolingPoints![5].CpuTempC, gpu: false, factoryTable: null);
        Assert.AreEqual(30, mid);
    }

    [TestMethod]
    public void NormalApplicationCeilings_AreFiveForHysteresisAndDelay()
    {
        var defaults = FanCurveProfile.CreateDefault(1);
        Assert.AreEqual(3, defaults.HysteresisCelsius);
        Assert.AreEqual(0, defaults.DecreaseDelaySeconds);
        Assert.IsLessThanOrEqualTo(5, FanCurveProfile.UiMaxHysteresisCelsius);
        Assert.IsLessThanOrEqualTo(5, FanCurveProfile.UiMaxDecreaseDelaySeconds);
        Assert.IsLessThanOrEqualTo(10, defaults.SoftwareCoolingPoints!.Count);

        var clamped = new FanCurveProfile
        {
            HysteresisCelsius = 999,
            DecreaseDelaySeconds = 999,
            NativeTransitionCounter = 999
        };
        clamped.Normalize(1);
        Assert.AreEqual(FanCurveProfile.MaxHysteresisCelsius, clamped.HysteresisCelsius);
        Assert.AreEqual(FanCurveProfile.MaxDecreaseDelaySeconds, clamped.DecreaseDelaySeconds);
        Assert.AreEqual(FanCurveProfile.MaxNativeTransitionCounter, clamped.NativeTransitionCounter);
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
