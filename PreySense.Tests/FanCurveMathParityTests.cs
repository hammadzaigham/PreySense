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
            LeadInCpuBoostPercent = 8,
            LeadInGpuBoostPercent = 16,
            CpuPoints = [new() { TempC = 50, BoostPercent = 20 }, new() { TempC = 80, BoostPercent = 60 }],
            GpuPoints = [new() { TempC = 55, BoostPercent = 34 }, new() { TempC = 90, BoostPercent = 85 }]
        };
        var follower = new FanCurveFollower();
        var reference = FactoryFanReference.GetTable(1, 0);
        for (int cpu = 35; cpu <= 105; cpu++)
        {
            int gpu = 135 - cpu;
            var result = follower.EvaluateProfile(cpu, gpu, profile, reference, nowMs: cpu);
            Assert.AreEqual(result.CpuPercent, FanCurveFollower.EvaluateBoostAtTemperature(profile, cpu, false, reference), $"CPU at {cpu}");
            Assert.AreEqual(result.GpuPercent, FanCurveFollower.EvaluateBoostAtTemperature(profile, gpu, true, reference), $"GPU at {gpu}");
            Assert.AreEqual(reference.EstimateTargetRpmAtTemperature(cpu, result.CpuPercent),
                FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, cpu, false, reference));
            Assert.AreEqual(reference.EstimateTargetRpmAtTemperature(gpu, result.GpuPercent, gpu: true),
                FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, gpu, true, reference));
        }
    }
}
