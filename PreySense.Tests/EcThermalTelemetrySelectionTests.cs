using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class EcThermalTelemetrySelectionTests
{
    [TestMethod]
    public void PreferCpuTemperature_PrefersPackageTemperatureBeforeEcCtmpFallback()
    {
        var ec = new EcThermalTelemetry(62, null, 2100, 2000, 2, false);
        Assert.AreEqual(55, EcThermalTelemetrySelection.PreferCpuTemperature(ec, 55));
        Assert.AreEqual(62, EcThermalTelemetrySelection.PreferCpuTemperature(ec, null));
        Assert.AreEqual(55, EcThermalTelemetrySelection.PreferCpuTemperature(null, 55));
        Assert.IsNull(EcThermalTelemetrySelection.PreferCpuTemperature(null, null));
    }

    [TestMethod]
    public void PreferGpuTemperature_UsesNvidiaThenVgafGatedEcGtmp()
    {
        var awake = new EcThermalTelemetry(60, 71, 2100, 2000, 2, true);
        var asleep = new EcThermalTelemetry(60, null, 2100, 2000, 2, false);

        Assert.AreEqual(80, EcThermalTelemetrySelection.PreferGpuTemperature(80, awake));
        Assert.AreEqual(71, EcThermalTelemetrySelection.PreferGpuTemperature(null, awake));
        Assert.AreEqual(71, EcThermalTelemetrySelection.PreferGpuTemperature(0, awake));
        Assert.IsNull(EcThermalTelemetrySelection.PreferGpuTemperature(null, asleep));
    }

    [TestMethod]
    public void PreferFanRpms_SkipsWmiWhenEcSuppliesRequestedChannels()
    {
        var ec = new EcThermalTelemetry(60, 70, 2500, 2400, 3, true);
        int wmiCalls = 0;
        var result = EcThermalTelemetrySelection.PreferFanRpms(
            ec, wantCpu: true, wantGpu: true,
            (_, _) =>
            {
                wmiCalls++;
                return (1111, 2222);
            });

        Assert.AreEqual(2500, result.CpuRpm);
        Assert.AreEqual(2400, result.GpuRpm);
        Assert.IsTrue(result.UsedEc);
        Assert.IsFalse(result.UsedWmi);
        Assert.AreEqual(0, wmiCalls);
    }

    [TestMethod]
    public void PreferFanRpms_CallsWmiOnlyForMissingChannels()
    {
        var ecCpuOnly = new EcThermalTelemetry(60, null, 2500, null, 3, false);
        bool sawNeedCpu = false, sawNeedGpu = false;
        var result = EcThermalTelemetrySelection.PreferFanRpms(
            ecCpuOnly, wantCpu: true, wantGpu: true,
            (needCpu, needGpu) =>
            {
                sawNeedCpu = needCpu;
                sawNeedGpu = needGpu;
                return (needCpu ? 1111 : null, needGpu ? 2222 : null);
            });

        Assert.AreEqual(2500, result.CpuRpm);
        Assert.AreEqual(2222, result.GpuRpm);
        Assert.IsTrue(result.UsedEc);
        Assert.IsTrue(result.UsedWmi);
        Assert.IsFalse(sawNeedCpu);
        Assert.IsTrue(sawNeedGpu);
    }

    [TestMethod]
    public void PreferFanRpms_UsesFullWmiWhenEcUnavailable()
    {
        var result = EcThermalTelemetrySelection.PreferFanRpms(
            null, wantCpu: true, wantGpu: false,
            (needCpu, needGpu) =>
            {
                Assert.IsTrue(needCpu);
                Assert.IsFalse(needGpu);
                return (1800, null);
            });

        Assert.AreEqual(1800, result.CpuRpm);
        Assert.IsNull(result.GpuRpm);
        Assert.IsFalse(result.UsedEc);
        Assert.IsTrue(result.UsedWmi);
    }
}
