using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class NativeEcFanTableTests
{
    [TestMethod]
    public void CanRepresentNatively_RequiresSteppedMonotonicMatchingCurves_AndRejectsLinearOrIndependent()
    {
        var steppedMatched = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }]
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
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 55, BoostPercent = 25 }, new FanControlPoint { TempC = 80, BoostPercent = 65 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(independent));

        var nonMonotonic = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(nonMonotonic));
    }

    [TestMethod]
    public void TryCompile_UsesFactoryHeadroomSemantics_PreservesZeroBoostAndZeroHysteresisAndMaxSlot()
    {
        var factory = FactoryFanReference.GetTable(5, 0); // Turbo, variant 0 (Max=6800/6400)
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 5,
            CpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));
        Assert.HasCount(NativeEcFanTableController.TableSizeBytes, compiled);

        // Stage 0 preserves factory lead-in, NOT forced 0 RPM if factory has lead-in.
        int stage0Cpu = (compiled[6] << 8) | compiled[7];
        Assert.AreEqual(factory.Stages[0].CpuTargetRpm, stage0Cpu);

        // Stage 1 (70°C, 0% boost): must preserve factory RPM (> 0), NOT 0 RPM!
        int stage1Cpu = (compiled[11 + 6] << 8) | compiled[11 + 7];
        Assert.IsGreaterThan(0, stage1Cpu);
        Assert.AreEqual(70, compiled[11 + 3]); // 0°C hysteresis preserved (fall == rise)
        Assert.AreEqual(5, compiled[11 + 1]);  // 5s transition counter

        // Stage 11 max-speed slot must remain identical to immutable factory reference.
        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(
            factoryBytes[(11 * 11)..],
            compiled[(11 * 11)..]);
    }
}
