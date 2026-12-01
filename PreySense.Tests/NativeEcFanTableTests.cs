using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class NativeEcFanTableTests
{
    [TestMethod]
    public void CanRepresentNatively_RequiresSteppedMatchingBreakpoints_AndRejectsLinearOrIndependent()
    {
        var steppedMatched = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanPointConfig { TempC = 50, BoostPercent = 20 }, new FanPointConfig { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanPointConfig { TempC = 50, BoostPercent = 25 }, new FanPointConfig { TempC = 75, BoostPercent = 65 }]
        };
        Assert.IsTrue(NativeEcFanTableController.CanRepresentNatively(steppedMatched));

        var linear = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            UseSlider = false,
            CpuPoints = steppedMatched.CpuPoints,
            GpuPoints = steppedMatched.GpuPoints
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(linear));

        var independent = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanPointConfig { TempC = 50, BoostPercent = 20 }, new FanPointConfig { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanPointConfig { TempC = 55, BoostPercent = 25 }, new FanPointConfig { TempC = 80, BoostPercent = 65 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(independent));
    }

    [TestMethod]
    public void TryCompile_PreservesImmutableFactoryMaxSlot_AndEncodesMonotonicStages()
    {
        var factory = FactoryFanReference.GetTable(1, 0); // Balanced, variant 0
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            HysteresisCelsius = 4,
            DecreaseDelaySeconds = 5,
            CpuPoints = [new FanPointConfig { TempC = 50, BoostPercent = 20 }, new FanPointConfig { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanPointConfig { TempC = 50, BoostPercent = 20 }, new FanPointConfig { TempC = 75, BoostPercent = 60 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));
        Assert.HasCount(NativeEcFanTableController.TableSizeBytes, compiled);

        // Stage 11 max-speed slot must remain identical to immutable factory reference.
        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(
            factoryBytes[(11 * 11)..],
            compiled[(11 * 11)..]);

        // Stage 1 CPU target RPM = 20% of 6800 = 1360 RPM.
        int stage1CpuRpm = (compiled[11 + 6] << 8) | compiled[11 + 7];
        Assert.AreEqual(1360, stage1CpuRpm);
        Assert.AreEqual(46, compiled[11 + 3]); // fall = 50 - 4
        Assert.AreEqual(5, compiled[11 + 1]);  // transition counter = 5
    }
}
