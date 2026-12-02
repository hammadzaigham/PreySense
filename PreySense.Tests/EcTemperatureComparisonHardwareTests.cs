using System.Diagnostics;
using System.Globalization;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Gpu;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[TestCategory("Hardware")]
[DoNotParallelize]
public class EcTemperatureComparisonHardwareTests
{
    public TestContext TestContext { get; set; } = null!;

    [TestMethod]
    public async Task Hardware_CapturePairedEcAndNativeTemperatures()
    {
        if (Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS") != "1")
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to collect physical samples.");

        using var wmi = new WmiController();
        var identity = wmi.GetSystemIdentity();
        if (!string.Equals(identity.Model, "Predator PHN16S-71", StringComparison.OrdinalIgnoreCase))
            Assert.Inconclusive("This comparison uses the verified PHN16S-71 EC thermal source.");

        var backend = CpuDriverRuntime.Backend;
        var cpu = CpuDriverRuntime.Telemetry;
        if (backend is not { IsInitialized: true } || cpu is null)
            Assert.Inconclusive(CpuDriverRuntime.Status);

        TestContext.WriteLine("ec_ms,ec_cpu_c,ec_gpu_c,native_cpu_ms,package_c,native_gpu_ms,nvidia_c");
        var clock = Stopwatch.StartNew();
        int cpuPairs = 0;
        int gpuPairs = 0;
        for (int i = 0; i < 12; i++)
        {
            long ecMs = clock.ElapsedMilliseconds;
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, identity.Model, out var ec);
            long cpuMs = clock.ElapsedMilliseconds;
            int? package = cpu.ReadPackageTemperature();
            long? gpuMs = null;
            int? nvidia = null;
            if (ec.DgpuActive && DeviceHelper.GetDisplayDevicePowerState("VEN_10DE") == 1)
            {
                gpuMs = clock.ElapsedMilliseconds;
                nvidia = NvidiaGpuControl.Shared.ReadMetrics(TelemetryMetrics.GpuTemperature).Temperature;
            }

            if (ec.CpuTempC.HasValue && package.HasValue) cpuPairs++;
            if (ec.GpuTempC.HasValue && nvidia.HasValue) gpuPairs++;
            TestContext.WriteLine(FormattableString.Invariant(
                $"{ecMs},{ec.CpuTempC},{ec.GpuTempC},{cpuMs},{package},{gpuMs},{nvidia}"));
            if (i < 11)
                await Task.Delay(TimeSpan.FromSeconds(1), TestContext.CancellationToken);
        }

        TestContext.WriteLine(string.Create(CultureInfo.InvariantCulture, $"CPU pairs={cpuPairs}; GPU pairs={gpuPairs}"));
        if (cpuPairs == 0)
            Assert.Inconclusive("No paired CPU readings were available.");
    }
}
