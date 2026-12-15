using PreySense.Core.Hardware;
using PreySense.Mode;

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

    [TestMethod]
    public void TrySelectQualifiedEcGpuTemperature_RequiresQualifiedFirmwareAndTempOnlyAndActiveVgaf()
    {
        var active = new EcThermalTelemetry(60, 68, 2100, 2000, 2, true);
        var vgafFalse = new EcThermalTelemetry(60, 68, 2100, 2000, 2, false);
        var activeMissingTemp = new EcThermalTelemetry(60, null, 2100, 2000, 2, true);

        Assert.IsTrue(EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
            ecGpuTempQualified: true, gpuTemperatureOnly: true, active, out int temp));
        Assert.AreEqual(68, temp);

        // VGAF=false must NOT short-circuit; caller must fall through to CM_POWER_DATA / NVIDIA.
        Assert.IsFalse(EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
            ecGpuTempQualified: true, gpuTemperatureOnly: true, vgafFalse, out _));

        // Active without valid GTMP must fall through to preserve ActiveMissingTemperature / IdleSuppressed.
        Assert.IsFalse(EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
            ecGpuTempQualified: true, gpuTemperatureOnly: true, activeMissingTemp, out _));

        // This VGAF-dependent route is independently qualified from Macan's raw GTMP path.
        Assert.IsFalse(EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
            ecGpuTempQualified: false, gpuTemperatureOnly: true, active, out _));

        // Requests needing other GPU metrics (usage/power/clocks) must fall through to native NVIDIA.
        Assert.IsFalse(EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
            ecGpuTempQualified: true, gpuTemperatureOnly: false, active, out _));
    }

    [TestMethod]
    public void FanHardwareCapabilities_EcGpuTempTelemetryQualified_OnlyEnabledForVerifiedPhn16s71()
    {
        var phn16s71 = FanHardwareCapabilities.TryGetVerified(
            new FanReferenceIdentity("Predator PHN16S-71", null, "1.08"));
        var macan = FanHardwareCapabilities.TryGetVerified(
            new FanReferenceIdentity("Predator PHN16-73", "V1.28", "1.08") { BoardProduct = "Macan_ARX" });

        Assert.IsNotNull(phn16s71);
        Assert.IsTrue(phn16s71.EcGpuTempTelemetryQualified);

        Assert.IsNotNull(macan);
        Assert.IsFalse(macan.EcGpuTempTelemetryQualified);
    }

    [TestMethod]
    public void PreferCpuTemperature_UsesWmiFallbackOnlyWhenMsrAndEcUnavailable()
    {
        int wmiCalls = 0;
        var ecValid = new EcThermalTelemetry(62, null, 2100, 2000, 2, false);

        int? fromMsr = EcThermalTelemetrySelection.PreferCpuTemperature(
            ecValid,
            packageTemperatureC: 71,
            () => { wmiCalls++; return 55; });
        Assert.AreEqual(71, fromMsr);
        Assert.AreEqual(0, wmiCalls);

        int? fromEc = EcThermalTelemetrySelection.PreferCpuTemperature(
            ecValid,
            packageTemperatureC: null,
            () => { wmiCalls++; return 55; });
        Assert.AreEqual(62, fromEc);
        Assert.AreEqual(0, wmiCalls);

        int? fromWmi = EcThermalTelemetrySelection.PreferCpuTemperature(
            null,
            packageTemperatureC: null,
            () => { wmiCalls++; return 58; });
        Assert.AreEqual(58, fromWmi);
        Assert.AreEqual(1, wmiCalls);
    }

    [TestMethod]
    public void PreferCpuTemperature_RejectsOutOfRangeWmiTemperature()
    {
        Assert.IsNull(EcThermalTelemetrySelection.PreferCpuTemperature(null, null, () => 0));
        Assert.IsNull(EcThermalTelemetrySelection.PreferCpuTemperature(null, null, () => -1));
        Assert.IsNull(EcThermalTelemetrySelection.PreferCpuTemperature(null, null, () => 126));
        Assert.AreEqual(95, EcThermalTelemetrySelection.PreferCpuTemperature(null, null, () => 95));
    }
}
