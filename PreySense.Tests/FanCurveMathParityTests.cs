using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanCurveMathParityTests
{
    [TestMethod]
    [DataRow(FanCurveInterpolationMode.Linear)]
    [DataRow(FanCurveInterpolationMode.Stepped)]
    public void GraphBoostAndRpmEstimatesAgreeWithIndependentRuntimeCurves(FanCurveInterpolationMode mode)
    {
        var profile = new FanCurveProfile
        {
            InterpolationMode = mode,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 50, GpuTempC = 55, CoolingPercent = 20 },
                new SoftwareCoolingPoint { CpuTempC = 80, GpuTempC = 90, CoolingPercent = 60 }
            ]
        };
        var follower = new FanCurveFollower();
        var reference = FactoryFanReference.GetTable(1, 0);
        for (int cpu = 35; cpu <= 105; cpu++)
        {
            int gpu = 135 - cpu;
            var result = follower.EvaluateProfile(cpu, gpu, profile, reference, nowMs: cpu);
            int expected = Math.Max(
                FanCurveFollower.EvaluateBoostAtTemperature(profile, cpu, false, reference),
                FanCurveFollower.EvaluateBoostAtTemperature(profile, gpu, true, reference));
            Assert.AreEqual(expected, result.CpuPercent, $"CPU at {cpu}");
            Assert.AreEqual(expected, result.GpuPercent, $"GPU at {gpu}");
            Assert.AreEqual(reference.EstimateTargetRpmAtTemperature(cpu, result.CpuPercent),
                reference.EstimateTargetRpmAtTemperature(cpu, expected));
        }
    }
}
