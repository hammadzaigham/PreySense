using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class SoftwareCpuTempFilterTests
{
    [TestMethod]
    public void BriefHighTempSpikeWithoutLoadPower_UsesConservativeThreeSecondRise()
    {
        var filter = new SoftwareCpuTempFilter();
        Assert.AreEqual(60, filter.Update(60, packagePowerWatts: null, nowMs: 1000));
        int spiked = filter.Update(88, packagePowerWatts: null, nowMs: 1250);
        Assert.IsLessThan(88, spiked);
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
    public void EffectiveLimit97_ImmediateThresholdIs92()
    {
        Assert.AreEqual(92, IntelCpuTemperature.ResolveImmediateRawTempC(97));
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(105),
            "Higher limits must not raise the Software immediate ceiling above 95°C.");
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(null));

        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, packagePowerWatts: 18f, nowMs: 1000);
        Assert.AreEqual(92, filter.Update(
            92, 18f, 1200, new SoftwareCpuThermalHints(EffectiveThermalLimitC: 97)));
    }

    [TestMethod]
    public void ConfirmedLowLimit_TracksRawDemandFiveDegreesBelowActivation()
    {
        var filter = new SoftwareCpuTempFilter();
        var hints = new SoftwareCpuThermalHints(EffectiveThermalLimitC: 65);
        filter.Update(50, 18f, 1000, hints);
        Assert.IsLessThan(59, filter.Update(59, 18f, 1200, hints));
        Assert.AreEqual(60, filter.Update(60, 18f, 1400, hints));
    }

    [TestMethod]
    public void DuplicateTimestamp_PreservesEmaInsteadOfReseeding()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        filter.Update(80, 20f, 2000);
        double? before = filter.SmoothedTempC;
        Assert.IsNotNull(before);
        int sameTick = filter.Update(60, 20f, 2000);
        Assert.AreEqual((int)Math.Round(before!.Value), sameTick);
        Assert.AreEqual(before, filter.SmoothedTempC);
    }

    [TestMethod]
    public void FreezeFalling_HoldsSmoothedDuringCpuGrace()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(80, 40f, 1000);
        int held = filter.Update(60, 40f, 2000, default, freezeFalling: true);
        Assert.AreEqual(80, held);
        Assert.AreEqual(80.0, filter.SmoothedTempC!.Value);
    }

    [TestMethod]
    public void ImmediateBypass_TracksUpwardButDecaysOnFall()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        Assert.AreEqual(96, filter.Update(96, 20f, 1200));
        Assert.IsGreaterThan(90.0, filter.SmoothedTempC!.Value);

        // Falling while still above the default 95°C ceiling must not snap EMA to raw.
        int falling = filter.Update(90, 20f, 2200);
        Assert.IsGreaterThan(90, falling);
        Assert.IsLessThan(96, falling);
    }

    [TestMethod]
    public void InternalThermalStatus_BypassesRisingSmoothing_ExternalProchotDoesNot()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        Assert.AreEqual(82, filter.Update(
            82, 20f, 1200, new SoftwareCpuThermalHints(ActiveThermalStatus: true)));

        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusThermalBit));
        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusCriticalBit));
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusProchotBit),
            "External PROCHOT must not force Software smoothing bypass.");
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusPowerLimitBit));
    }

    [TestMethod]
    public void InvalidPackagePower_UsesThreeSecondRiseNotQuietTau()
    {
        var withPower = new SoftwareCpuTempFilter();
        withPower.Update(60, 12f, 1000);
        int quiet = withPower.Update(80, 12f, 2000);

        var missing = new SoftwareCpuTempFilter();
        missing.Update(60, null, 1000);
        int conservative = missing.Update(80, null, 2000);

        var zero = new SoftwareCpuTempFilter();
        zero.Update(60, 0f, 1000);
        int zeroTracked = zero.Update(80, 0f, 2000);

        Assert.IsGreaterThan(quiet, conservative, "Missing RAPL must not use the quiet 5.5 s rise.");
        Assert.AreEqual(conservative, zeroTracked);
    }

    [TestMethod]
    public void FallingTemperature_UsesLongerTauThanLoadedRise()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(80, packagePowerWatts: 50f, nowMs: 1000);
        filter.Update(80, packagePowerWatts: 50f, nowMs: 2000);
        int falling = filter.Update(60, packagePowerWatts: 20f, nowMs: 3000);
        Assert.IsGreaterThan(60, falling, "Falling edge should retain heat briefly for stable fan demand.");
    }

    [TestMethod]
    public void NoAccelerationBandConstant()
    {
        Assert.IsNull(
            typeof(SoftwareCpuTempFilter).GetField("AcceleratedRiseTauSeconds"),
            "The 0.75 s near-TCC acceleration band must be removed.");
    }
}
