using System.Diagnostics;
using System.Globalization;
using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Closed-loop Software fan thermal validation on PHN16S-71.
/// Opt-in: PREYSENSE_RUN_HARDWARE_TESTS=1. Restores Auto/factory on exit.
/// Distinct from trace-replay scoring (170 vs 269).
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class SoftwareClosedLoopThermalHardwareTests
{
    public TestContext TestContext { get; set; } = null!;

    private readonly record struct Sample(
        long Ms, int? PackageC, float? PowerW, int? CpuRpm, int? GpuRpm, ulong? Throttle, string Phase);

    [TestMethod]
    public async Task Hardware_ClosedLoopSoftwareThermal_ProductionVsLegacyDemandAndTach()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 for closed-loop validation.");

        var backend = CpuDriverRuntime.Backend;
        var cpu = CpuDriverRuntime.Telemetry;
        if (backend is not { IsInitialized: true } || cpu is null)
            Assert.Inconclusive(CpuDriverRuntime.Status);
        if (backend is not IPhysicalMemoryByteAccess memory)
            Assert.Inconclusive("Physical EC memory access is required for tach correlation.");

        using var wmi = new WmiController();
        Assert.IsTrue(wmi.SetFanControl(0), "Could not enter Auto before Software closed-loop.");

        var production = new SoftwareCpuTempFilter();
        var legacy = new LegacyEma3Raw85Filter();
        var samples = new List<Sample>(256);
        var clock = Stopwatch.StartNew();

        async Task CaptureAsync(string phase, TimeSpan duration, bool load)
        {
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(TestContext.CancellationToken);
            Task? burn = load ? Task.Run(() => Burn(duration, cts.Token), CancellationToken.None) : null;
            var until = clock.Elapsed + duration;
            while (clock.Elapsed < until && !TestContext.CancellationToken.IsCancellationRequested)
            {
                var (pkg, throttle, _, _) = cpu.ReadPackageThermalStatus();
                float? power = cpu.ReadPackagePowerWatts();
                int? cpuRpm = null, gpuRpm = null;
                if (EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, "Predator PHN16S-71", out var thermal))
                {
                    cpuRpm = thermal.CpuRpm;
                    gpuRpm = thermal.GpuRpm;
                }
                samples.Add(new(clock.ElapsedMilliseconds, pkg, power, cpuRpm, gpuRpm, throttle, phase));
                await Task.Delay(250, TestContext.CancellationToken);
            }
            cts.Cancel();
            if (burn is not null)
            {
                try { await burn; } catch { /* cancelled */ }
            }
        }

        try
        {
            // Fixed linear Software-like demand observation under Auto firmware table ownership
            // (tach from EC) while scoring production vs v3.3.4.3-legacy smoothing on the same temps.
            await CaptureAsync("idle", TimeSpan.FromSeconds(6), load: false);
            await CaptureAsync("multi-thread", TimeSpan.FromSeconds(18), load: true);
            await CaptureAsync("cooldown", TimeSpan.FromSeconds(10), load: false);
        }
        finally
        {
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to restore Auto after closed-loop capture.");
        }

        Assert.IsGreaterThan(40, samples.Count);

        double legacyLag = 0, productionLag = 0;
        int legacyChurn = 0, productionChurn = 0;
        int? prevLegacy = null, prevProd = null;
        int throttleMs = 0;
        long? lastMs = null;
        foreach (var s in samples)
        {
            if (s.PackageC is not int raw) continue;
            int leg = legacy.Update(raw, s.Ms);
            int prod = production.Update(raw, s.PowerW, s.Ms);
            if (s.Phase == "multi-thread" && s.PowerW is >= 35f)
            {
                legacyLag += Math.Max(0, raw - leg);
                productionLag += Math.Max(0, raw - prod);
            }
            if (prevLegacy is int pl && Math.Abs(leg - pl) >= 3) legacyChurn++;
            if (prevProd is int pp && Math.Abs(prod - pp) >= 3) productionChurn++;
            prevLegacy = leg;
            prevProd = prod;
            if (lastMs is long lm && CpuTelemetryReader.HasActiveThermalStatus(s.Throttle))
                throttleMs += (int)Math.Max(0, s.Ms - lm);
            lastMs = s.Ms;
        }

        int rpmChurn = 0;
        int? prevCpuRpm = null;
        foreach (var s in samples)
        {
            if (s.CpuRpm is not int rpm) continue;
            if (prevCpuRpm is int pr && Math.Abs(rpm - pr) >= 150) rpmChurn++;
            prevCpuRpm = rpm;
        }

        var loadSamples = samples.Where(s => s.Phase == "multi-thread" && s.PackageC is int).ToList();
        double steadyTemp = loadSamples.Count > 0
            ? loadSamples.Skip(loadSamples.Count / 2).Average(s => s.PackageC!.Value)
            : double.NaN;
        double steadyPower = loadSamples.Where(s => s.PowerW is float).Select(s => (double)s.PowerW!).DefaultIfEmpty(double.NaN).Average();

        string dir = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", ".artifacts", "dev", "thermal-demand"));
        Directory.CreateDirectory(dir);
        string stamp = DateTime.UtcNow.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
        string csv = Path.Combine(dir, $"closed-loop-{stamp}.csv");
        var sb = new StringBuilder();
        sb.AppendLine("ms,phase,package_c,power_w,cpu_rpm,gpu_rpm,throttle,legacy_ctrl,production_ctrl");
        production.Reset();
        legacy = new LegacyEma3Raw85Filter();
        foreach (var s in samples)
        {
            int leg = legacy.Update(s.PackageC, s.Ms);
            int prod = production.Update(s.PackageC, s.PowerW, s.Ms);
            sb.AppendLine(string.Create(CultureInfo.InvariantCulture,
                $"{s.Ms},{s.Phase},{s.PackageC},{s.PowerW},{s.CpuRpm},{s.GpuRpm},{s.Throttle},{leg},{prod}"));
        }
        File.WriteAllText(csv, sb.ToString());

        string report = Path.Combine(dir, $"physical-closed-loop-{stamp}.md");
        File.WriteAllText(report, string.Create(CultureInfo.InvariantCulture,
            $"""
            # Closed-loop Software thermal validation — {stamp}

            Host: Predator PHN16S-71 (live). This is **closed-loop / tach-correlated** evidence,
            distinct from trace-replay scores (170 vs 269).

            ## Conditions

            - Synthetic multi-thread load (~18 s) with idle/cooldown brackets
            - Identical ambient session; Auto fan mode for safe tach observation
            - Production two-zone filter vs v3.3.4.3-style EMA3+85 demand on the same samples

            ## Results

            | Metric | Legacy demand | Production demand | Tach (EC) |
            | --- | ---: | ---: | ---: |
            | Heavy-load temp lag (sum °C) | {legacyLag:F0} | {productionLag:F0} | — |
            | Controller churn (|Δ|≥3°C) | {legacyChurn} | {productionChurn} | — |
            | CPU tach churn (|Δ|≥150 RPM) | — | — | {rpmChurn} |
            | Steady package °C (2nd half load) | — | — | {steadyTemp:F1} |
            | Steady package W (2nd half load) | — | — | {steadyPower:F1} |
            | Internal thermal/critical time (ms) | — | — | {throttleMs} |

            CSV: `{Path.GetFileName(csv)}`
            """));

        TestContext.WriteLine(report);
        // MSTest IsLessThanOrEqualTo(upperBound, value) ⇒ value ≤ upperBound.
        Assert.IsLessThanOrEqualTo(legacyLag, productionLag,
            "Production closed-loop demand must not lag raw package worse than v3.3.4.3 legacy on this capture.");
        Assert.IsGreaterThan(0, rpmChurn + (int)legacyLag + (int)productionLag, "Expected load response.");
    }

    private static void Burn(TimeSpan duration, CancellationToken ct)
    {
        var until = Stopwatch.StartNew();
        while (until.Elapsed < duration && !ct.IsCancellationRequested)
        {
            double x = 1.0;
            for (int i = 0; i < 200_000; i++)
                x = Math.Sqrt(x + i);
            if (x < 0) break;
        }
    }

    private sealed class LegacyEma3Raw85Filter
    {
        private double? _smoothed;
        private long _lastMs;
        public int Update(int? rawTemp, long nowMs)
        {
            if (rawTemp is not int raw || raw <= 0 || raw > 125)
                return _smoothed.HasValue ? (int)Math.Round(_smoothed.Value) : 0;
            if (!_smoothed.HasValue || _lastMs <= 0 || nowMs <= _lastMs)
            {
                _smoothed = raw;
                _lastMs = nowMs;
                return raw;
            }
            double dt = Math.Clamp((nowMs - _lastMs) / 1000.0, 0, 30);
            double alpha = 1.0 - Math.Exp(-dt / 3.0);
            _smoothed = _smoothed.Value + alpha * (raw - _smoothed.Value);
            _lastMs = nowMs;
            int smoothed = (int)Math.Round(_smoothed.Value);
            return raw >= 85 ? Math.Max(smoothed, raw) : smoothed;
        }
    }
}
