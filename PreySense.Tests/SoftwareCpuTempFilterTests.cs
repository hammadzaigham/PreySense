using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class SoftwareCpuTempFilterTests
{
    [TestMethod]
    public void BriefHighTempSpikeWithoutLoadPower_DoesNotSnapThroughUnconditional85Override()
    {
        var filter = new SoftwareCpuTempFilter();
        Assert.AreEqual(60, filter.Update(60, packagePowerWatts: 12f, nowMs: 1000));

        // Brief package spike that formerly defeated the 3s EMA via the unconditional 85°C snap.
        int spiked = filter.Update(88, packagePowerWatts: 14f, nowMs: 1250);
        Assert.IsLessThan(88, spiked, "Quiet package power must not snap Software demand to the raw spike.");
        Assert.IsLessThanOrEqualTo(70, spiked);
    }

    [TestMethod]
    public void SustainedSingleCorePower_TracksPackageRisePromptly()
    {
        var filter = new SoftwareCpuTempFilter();
        Assert.AreEqual(55, filter.Update(55, packagePowerWatts: 40f, nowMs: 1000));

        int tracked = filter.Update(72, packagePowerWatts: 48f, nowMs: 2000);
        var quietFilter = new SoftwareCpuTempFilter();
        quietFilter.Update(55, 12f, 1000);
        int quietTracked = quietFilter.Update(72, 12f, 2000);
        Assert.IsGreaterThan(quietTracked, tracked,
            "Elevated RAPL package power must track sustained heat faster than quiet power.");
        Assert.IsGreaterThanOrEqualTo(62, tracked);
    }

    [TestMethod]
    public void CriticalPackageTemperature_AppliesImmediateRawTracking()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, packagePowerWatts: 20f, nowMs: 1000);
        Assert.AreEqual(96, filter.Update(96, packagePowerWatts: 20f, nowMs: 1200));
    }

    [TestMethod]
    public void ActiveThermalStatus_BypassesSmoothingWithoutRaisingDemandArtificially()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, packagePowerWatts: 20f, nowMs: 1000);
        int tracked = filter.Update(
            82,
            packagePowerWatts: 20f,
            nowMs: 1200,
            new SoftwareCpuThermalHints(ActiveThermalStatus: true));
        Assert.AreEqual(82, tracked, "Active thermal status must deliver raw package °C to the user curve.");
    }

    [TestMethod]
    public void LowerVerifiedTjMax_LowersImmediateRawCeilingWithoutRaisingAbove95()
    {
        Assert.AreEqual(90, IntelCpuTemperature.ResolveImmediateRawTempC(95));
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(105),
            "Higher TjMax must not raise the Software immediate ceiling above 95°C.");
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(null));

        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, packagePowerWatts: 18f, nowMs: 1000);
        int immediate = filter.Update(
            91,
            packagePowerWatts: 18f,
            nowMs: 1200,
            new SoftwareCpuThermalHints(EffectiveThermalLimitC: 95));
        Assert.AreEqual(91, immediate);
    }

    [TestMethod]
    public void AccelerateBand_TracksFasterThanQuietPowerWithoutForcingRaw()
    {
        // Default accelerate ceiling is 88°C; a 70→85 rise stays on quiet tau without TjMax hints.
        var quiet = new SoftwareCpuTempFilter();
        quiet.Update(70, packagePowerWatts: 12f, nowMs: 1000);
        int quietRise = quiet.Update(85, packagePowerWatts: 12f, nowMs: 2000);

        // TjMax 95 → accelerate at 83°C, immediate at 90°C.
        var accelerated = new SoftwareCpuTempFilter();
        accelerated.Update(70, packagePowerWatts: 12f, nowMs: 1000);
        int accelRise = accelerated.Update(
            85,
            packagePowerWatts: 12f,
            nowMs: 2000,
            new SoftwareCpuThermalHints(EffectiveThermalLimitC: 95));

        Assert.IsGreaterThan(quietRise, accelRise, "Near-TCC accelerate band must track faster than quiet power.");
        Assert.IsLessThan(85, accelRise, "Accelerate band must not jump to raw below the immediate ceiling.");
    }

    [TestMethod]
    public void MissingPackagePower_UsesModerateRiseWithout85Snap()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(60, packagePowerWatts: null, nowMs: 1000);
        int spiked = filter.Update(90, packagePowerWatts: null, nowMs: 1200);
        Assert.IsLessThan(90, spiked);
        Assert.AreNotEqual(90, spiked);
    }

    [TestMethod]
    public void FallingTemperature_UsesLongerTauThanLoadedRise()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(80, packagePowerWatts: 50f, nowMs: 1000);
        // Force smoothed near 80.
        filter.Update(80, packagePowerWatts: 50f, nowMs: 2000);
        int falling = filter.Update(60, packagePowerWatts: 20f, nowMs: 3000);
        Assert.IsGreaterThan(60, falling, "Falling edge should retain heat briefly for stable fan demand.");
    }

    [TestMethod]
    public void ActiveThermalStatusMask_ExcludesPowerLimitOnlyEvents()
    {
        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusThermalBit));
        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusProchotBit));
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusPowerLimitBit));
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(0UL));
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(null));
    }
}
