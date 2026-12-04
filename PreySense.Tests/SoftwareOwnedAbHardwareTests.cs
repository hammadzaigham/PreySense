using System.Diagnostics;
using System.Globalization;
using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Software-owned closed-loop A/B on PHN16S-71: production two-zone filter vs v3.3.4.3-style
/// EMA3+85 while Custom fan ownership is active (real EC writes). Distinct from Auto-correlated
/// demand lag and from CSV trace replay.
/// Opt-in: PREYSENSE_RUN_HARDWARE_TESTS=1.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class SoftwareOwnedAbHardwareTests
{
    public TestContext TestContext { get; set; } = null!;

    private readonly record struct Sample(
        long Ms, string Phase, int? PackageC, float? PowerW, int? EffectiveLimitC,
        int? CpuRpm, int? GpuRpm, ulong? Throttle, int ProdDemand, int LegDemand,
        int CpuDuty, int GpuDuty);

    [TestMethod]
    public async Task Hardware_SoftwareOwned_ProductionVsLegacyUnderCustomOwnership()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 for Software-owned A/B.");

        var backend = CpuDriverRuntime.Backend;
        var cpu = CpuDriverRuntime.Telemetry;
        if (backend is not { IsInitialized: true } || cpu is null)
            Assert.Inconclusive(CpuDriverRuntime.Status);
        if (backend is not IPhysicalMemoryByteAccess)
            Assert.Inconclusive("Physical EC memory access is required for tach correlation.");

        using var wmi = new WmiController();
        Assert.IsTrue(wmi.SetFanControl(0), "Could not enter Auto before Software-owned A/B.");
        Assert.IsTrue(wmi.SetFanControl(2, 30, 30), "Could not enter Custom ownership.");

        var production = new SoftwareCpuTempFilter();
        var legacy = new LegacyEma3Raw85Filter();
        var followerProd = new FanCurveFollower();
        var followerLeg = new FanCurveFollower();
        var profile = FanCurveProfile.CreateDefault(1);
        profile.ControlMode = FanControlMode.Custom;
        profile.CustomMethod = CustomFanControlMethod.Software;
        profile.DecreaseDelaySeconds = 3;
        var samples = new List<Sample>(512);
        var clock = Stopwatch.StartNew();
        int writes = 0;
        int writeFails = 0;
        int? lastCpuDuty = null, lastGpuDuty = null;

        async Task CaptureAsync(string phase, TimeSpan duration, bool load, bool gaming = false)
        {
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(TestContext.CancellationToken);
            Task? burn = null;
            if (load)
            {
                burn = gaming
                    ? Task.Run(() => GamingLoad(duration, cts.Token), CancellationToken.None)
                    : Task.Run(() => Burn(duration, cts.Token), CancellationToken.None);
            }
            var until = clock.Elapsed + duration;
            while (clock.Elapsed < until && !TestContext.CancellationToken.IsCancellationRequested)
            {
                var (pkg, throttle, _, effective) = cpu.ReadPackageThermalStatus();
                float? power = cpu.ReadPackagePowerWatts();
                long ms = clock.ElapsedMilliseconds;
                int prodCtrl = production.Update(pkg, power, ms, new SoftwareCpuThermalHints(EffectiveThermalLimitC: effective));
                int legCtrl = legacy.Update(pkg, ms);

                var (prodCpu, prodGpu, _) = followerProd.EvaluateProfile(prodCtrl, pkg ?? 0, profile, null, ms);
                var (legCpu, legGpu, _) = followerLeg.EvaluateProfile(legCtrl, pkg ?? 0, profile, null, ms);
                // Own with production demand; still score legacy demand on the same temps.
                if (lastCpuDuty != prodCpu || lastGpuDuty != prodGpu)
                {
                    if (wmi.SetFanControl(2, prodCpu, prodGpu))
                    {
                        writes++;
                        lastCpuDuty = prodCpu;
                        lastGpuDuty = prodGpu;
                    }
                    else writeFails++;
                }

                int? cpuRpm = null, gpuRpm = null;
                if (EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, "Predator PHN16S-71", out var thermal))
                {
                    cpuRpm = thermal.CpuRpm;
                    gpuRpm = thermal.GpuRpm;
                }

                samples.Add(new(ms, phase, pkg, power, effective, cpuRpm, gpuRpm, throttle,
                    prodCtrl, legCtrl, prodCpu, prodGpu));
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
            await CaptureAsync("quiet", TimeSpan.FromSeconds(45), load: false);
            await CaptureAsync("multi-thread", TimeSpan.FromSeconds(45), load: true);
            // Gaming proxy: all-core CPU burn with periodic nvidia-smi queries for scenario C.
            await CaptureAsync("gaming", TimeSpan.FromSeconds(45), load: true, gaming: true);
            await CaptureAsync("cooldown", TimeSpan.FromSeconds(30), load: false);
        }
        finally
        {
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to restore Auto after Software-owned A/B.");
        }

        Assert.IsGreaterThan(80, samples.Count);
        Assert.AreEqual(0, writeFails, "Software ownership must not accumulate EC/WMI write failures.");

        double quietProdChurn = CountTempChurn(samples, "quiet", s => s.ProdDemand);
        double quietLegChurn = CountTempChurn(samples, "quiet", s => s.LegDemand);
        int quietRpmChurn = CountRpmChurn(samples, "quiet");
        double loadProdLag = SumLag(samples, "multi-thread", s => s.ProdDemand);
        double loadLegLag = SumLag(samples, "multi-thread", s => s.LegDemand);
        int loadRpmChurn = CountRpmChurn(samples, "multi-thread");
        double gamingProdLag = SumLag(samples, "gaming", s => s.ProdDemand);
        double gamingLegLag = SumLag(samples, "gaming", s => s.LegDemand);
        int gamingRpmChurn = CountRpmChurn(samples, "gaming");
        var loadHalf = samples.Where(s => s.Phase == "multi-thread" && s.PackageC is int).ToList();
        double steadyTemp = loadHalf.Count > 0
            ? loadHalf.Skip(loadHalf.Count / 2).Average(s => s.PackageC!.Value)
            : double.NaN;
        double steadyPower = loadHalf.Where(s => s.PowerW is float).Select(s => (double)s.PowerW!).DefaultIfEmpty(double.NaN).Average();
        int throttleMs = 0;
        long? lastMs = null;
        foreach (var s in samples)
        {
            if (lastMs is long lm && CpuTelemetryReader.HasActiveThermalStatus(s.Throttle))
                throttleMs += (int)Math.Max(0, s.Ms - lm);
            lastMs = s.Ms;
        }

        string dir = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", ".artifacts", "dev", "thermal-demand"));
        Directory.CreateDirectory(dir);
        string stamp = DateTime.UtcNow.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
        string csv = Path.Combine(dir, $"software-owned-ab-{stamp}.csv");
        var sb = new StringBuilder();
        sb.AppendLine("ms,phase,package_c,power_w,effective_limit_c,cpu_rpm,gpu_rpm,throttle,prod_ctrl,leg_ctrl,cpu_duty,gpu_duty");
        foreach (var s in samples)
        {
            sb.AppendLine(string.Create(CultureInfo.InvariantCulture,
                $"{s.Ms},{s.Phase},{s.PackageC},{s.PowerW},{s.EffectiveLimitC},{s.CpuRpm},{s.GpuRpm},{s.Throttle},{s.ProdDemand},{s.LegDemand},{s.CpuDuty},{s.GpuDuty}"));
        }
        File.WriteAllText(csv, sb.ToString());

        string report = Path.Combine(dir, $"software-owned-ab-{stamp}.md");
        File.WriteAllText(report, string.Create(CultureInfo.InvariantCulture,
            $"""
            # Software-owned A/B — {stamp}

            Host: Predator PHN16S-71 (live). **Custom fan ownership** with production writes.
            Baseline portable identity: PreySense v3.3.4.3 SHA-256
            `0d791e50b5f5c64aea995279da71e59d015592d3fc9f8e3e81c26aee434f20d7`.
            This session scores production vs in-process legacy demand under the same ownership;
            dual-binary UI runs remain complementary when a second executable session is used.

            ## Results

            | Metric | Legacy demand | Production | Notes |
            | --- | ---: | ---: | --- |
            | Quiet demand churn (|Δ|≥3°C) | {quietLegChurn:F0} | {quietProdChurn:F0} | lower is quieter |
            | Quiet CPU tach churn (|Δ|≥150) | — | {quietRpmChurn} | measured under production ownership |
            | Heavy-load temp lag (sum °C) | {loadLegLag:F0} | {loadProdLag:F0} | |
            | Load CPU tach churn (|Δ|≥150) | — | {loadRpmChurn} | |
            | Gaming temp lag (sum °C) | {gamingLegLag:F0} | {gamingProdLag:F0} | all-core + dGPU wake proxy |
            | Gaming CPU tach churn (|Δ|≥150) | — | {gamingRpmChurn} | |
            | Steady package °C (2nd half load) | — | {steadyTemp:F1} | |
            | Steady package W | — | {steadyPower:F1} | |
            | Thermal/critical ms | — | {throttleMs} | |
            | EC duty target writes | — | {writes} | failures={writeFails} |

            Factory restore: WMI Auto (`SetFanControl(0)`) in `finally`.
            CSV: `{Path.GetFileName(csv)}`
            """));

        TestContext.WriteLine(File.ReadAllText(report));
        Assert.IsLessThanOrEqualTo(loadLegLag, loadProdLag,
            "Under Software ownership, production must not lag raw package worse than legacy EMA3+85.");
        Assert.IsLessThanOrEqualTo(gamingLegLag, gamingProdLag,
            "Under Software ownership, gaming-phase production must not lag raw package worse than legacy EMA3+85.");
        Assert.IsLessThanOrEqualTo(quietLegChurn, quietProdChurn,
            "Quiet-phase production demand churn should not exceed legacy on this capture.");
    }

    private static double SumLag(IEnumerable<Sample> samples, string phase, Func<Sample, int> ctrl) =>
        samples.Where(s => s.Phase == phase && s.PackageC is int && s.PowerW is >= 35f)
            .Sum(s => Math.Max(0, s.PackageC!.Value - ctrl(s)));

    private static double CountTempChurn(IEnumerable<Sample> samples, string phase, Func<Sample, int> ctrl)
    {
        int churn = 0;
        int? prev = null;
        foreach (var s in samples.Where(s => s.Phase == phase))
        {
            int v = ctrl(s);
            if (prev is int p && Math.Abs(v - p) >= 3) churn++;
            prev = v;
        }
        return churn;
    }

    private static int CountRpmChurn(IEnumerable<Sample> samples, string phase)
    {
        int churn = 0;
        int? prev = null;
        foreach (var s in samples.Where(s => s.Phase == phase && s.CpuRpm is int))
        {
            int rpm = s.CpuRpm!.Value;
            if (prev is int p && Math.Abs(rpm - p) >= 150) churn++;
            prev = rpm;
        }
        return churn;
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

    /// <summary>
    /// Scenario C proxy: all-core CPU burn plus periodic nvidia-smi queries.
    /// Not a title launch; records ownership/RPM/thermal under combined CPU+GPU activity.
    /// </summary>
    private static void GamingLoad(TimeSpan duration, CancellationToken ct)
    {
        // Leave thread-pool headroom for the sampling loop (prior all-core Task.Run starved it).
        int workers = Math.Clamp(Environment.ProcessorCount - 2, 2, 6);
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        var threads = new Thread[workers + 1];
        for (int w = 0; w < workers; w++)
        {
            threads[w] = new Thread(() => Burn(duration, cts.Token))
            {
                IsBackground = true,
                Name = $"SoftwareOwnedAb-Burn-{w}"
            };
            threads[w].Start();
        }
        threads[workers] = new Thread(() => WakeDiscreteGpu(duration, cts.Token))
        {
            IsBackground = true,
            Name = "SoftwareOwnedAb-GpuWake"
        };
        threads[workers].Start();
        var until = Stopwatch.StartNew();
        while (until.Elapsed < duration + TimeSpan.FromSeconds(2) && !ct.IsCancellationRequested)
            Thread.Sleep(50);
        cts.Cancel();
        foreach (var t in threads)
            t.Join(TimeSpan.FromSeconds(2));
    }

    private static void WakeDiscreteGpu(TimeSpan duration, CancellationToken ct)
    {
        var until = Stopwatch.StartNew();
        while (until.Elapsed < duration && !ct.IsCancellationRequested)
        {
            // Best-effort dGPU wake without adding dependencies: query adapters via nvidia-smi.
            try
            {
                using var p = Process.Start(new ProcessStartInfo
                {
                    FileName = "nvidia-smi.exe",
                    Arguments = "--query-gpu=utilization.gpu,temperature.gpu --format=csv,noheader,nounits",
                    CreateNoWindow = true,
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true
                });
                p?.WaitForExit(2000);
            }
            catch
            {
                // Optional on systems without nvidia-smi on PATH.
            }

            Thread.Sleep(500);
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
