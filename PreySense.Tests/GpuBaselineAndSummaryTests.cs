using PreySense.Core.Driver;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class GpuBaselineAndSummaryTests
{
    [TestMethod]
    public void NvmlDefaultUnitsAreConvertedWithoutAssumingEightyFiveWatts()
    {
        Assert.AreEqual(85, GpuPowerBaseline.FromMilliwatts(85000));
        Assert.AreEqual(115, GpuPowerBaseline.FromMilliwatts(115000));
        Assert.AreEqual(175, GpuPowerBaseline.FromMilliwatts(175000));
        Assert.IsNull(GpuPowerBaseline.FromMilliwatts(0));
        Assert.IsNull(GpuPowerBaseline.FromMilliwatts(uint.MaxValue));
        Assert.IsNull(GpuPowerBaseline.VerifiedSavedWatts(null));
        Assert.IsNull(GpuPowerBaseline.VerifiedSavedWatts(0));
        Assert.AreEqual(85, GpuPowerBaseline.VerifiedSavedWatts(85));
        Assert.AreEqual(115, GpuPowerBaseline.VerifiedSavedWatts(115));
    }

    [TestMethod]
    public void NvidiaGpuControl_ConstructionDoesNotDiscoverAdapters()
    {
        // Construction must stay NVAPI-free so tray startup / Shared lazy init cannot wake D3.
        using var gpu = new NvidiaGpuControl();
        Assert.IsFalse(gpu.IsValid);
    }

    [TestMethod]
    public void ConfirmedAsleepSupply_ExcludesGpuWithoutRequiringTemperature()
    {
        var asleep = new NvidiaGpuControl.Metrics(
            false, null, null, null, null, null, null, null, null,
            SensorSupply: GpuSensorSupply.ConfirmedAsleep);
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.ExcludeAsleep,
            SoftwareGpuThermalPolicyResolver.Resolve(asleep.Temperature, nvidiaDisplayInD0: null, asleep.SensorSupply));
    }

}
