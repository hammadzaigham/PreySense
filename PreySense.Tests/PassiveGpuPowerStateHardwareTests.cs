using System.Diagnostics;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[TestCategory("Hardware")]
[DoNotParallelize]
public class PassiveGpuPowerStateHardwareTests
{
    public TestContext TestContext { get; set; } = null!;

    [TestMethod]
    public void Hardware_MeasureWindowsGpuPowerStateReadLatency()
    {
        if (Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS") != "1")
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to collect physical samples.");

        const string nvidia = "VEN_10DE";
        var uncached = new double[64];
        var cached = new double[64];
        int observedStates = 0;
        try
        {
            for (int i = 0; i < uncached.Length; i++)
            {
                DeviceHelper.InvalidateDisplayDevicePowerStateCache();
                long start = Stopwatch.GetTimestamp();
                int? state = DeviceHelper.GetDisplayDevicePowerState(nvidia);
                uncached[i] = Stopwatch.GetElapsedTime(start).TotalMilliseconds;

                start = Stopwatch.GetTimestamp();
                int? repeated = DeviceHelper.GetDisplayDevicePowerState(nvidia);
                cached[i] = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
                if (state.HasValue && state == repeated)
                    observedStates++;
            }
        }
        finally
        {
            DeviceHelper.InvalidateDisplayDevicePowerStateCache();
        }

        Report("Windows property read", uncached);
        Report("Cached read", cached);
        TestContext.WriteLine($"Known matching pairs: {observedStates}/{uncached.Length}");
        if (observedStates == 0)
            Assert.Inconclusive("Windows returned no matching known NVIDIA power states.");
    }

    private void Report(string label, double[] samples)
    {
        Array.Sort(samples);
        double p95 = samples[(int)Math.Ceiling(samples.Length * 0.95) - 1];
        TestContext.WriteLine(FormattableString.Invariant(
            $"{label}: average={samples.Average():F4} ms, P95={p95:F4} ms"));
    }
}
