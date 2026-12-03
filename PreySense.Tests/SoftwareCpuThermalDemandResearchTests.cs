using System.Diagnostics;
using System.Globalization;
using System.Text;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Captures package temperature, RAPL package power, fan RPM and optional per-core DTS under
/// controlled workloads, then scores Software thermal-demand filter candidates offline.
/// Opt-in: PREYSENSE_RUN_HARDWARE_TESTS=1.
/// </summary>
[TestClass]
[TestCategory("Hardware")]
[DoNotParallelize]
public class SoftwareCpuThermalDemandResearchTests
{
    public TestContext TestContext { get; set; } = null!;

    private readonly record struct Sample(
        long Ms,
        int? PackageC,
        float? PowerW,
        int? CpuRpm,
        int? GpuRpm,
        int? CoreMaxC,
        int? CoreAvgC,
        string Workload);

    [TestMethod]
    public async Task Hardware_CompareSoftwareCpuThermalDemandCandidates()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to collect physical samples.");

        var backend = CpuDriverRuntime.Backend;
        var cpu = CpuDriverRuntime.Telemetry;
        if (backend is not { IsInitialized: true } || cpu is null)
            Assert.Inconclusive(CpuDriverRuntime.Status);
        var memory = backend as IPhysicalMemoryByteAccess;
        if (memory is null)
            Assert.Inconclusive("Physical EC memory access is required for fan RPM correlation.");

        if (!IntelCpuTemperature.IsSupportedCpu())
            Assert.Inconclusive("Intel package/DTS thermal MSRs are required for this comparison.");

        // Warm RAPL baseline.
        _ = cpu.ReadPackagePowerWatts();
        await Task.Delay(80, TestContext.CancellationToken);

        var samples = new List<Sample>(256);
        var clock = Stopwatch.StartNew();

        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "idle", TimeSpan.FromSeconds(8), load: null, TestContext.CancellationToken);
        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "browse-sim", TimeSpan.FromSeconds(8), load: LoadKind.BurstyLight, TestContext.CancellationToken);
        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "single-thread", TimeSpan.FromSeconds(12), load: LoadKind.SingleThread, TestContext.CancellationToken);
        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "multi-thread", TimeSpan.FromSeconds(12), load: LoadKind.MultiThread, TestContext.CancellationToken);
        // Gaming proxy: sustained mixed load without requiring a title launch.
        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "gaming-proxy", TimeSpan.FromSeconds(12), load: LoadKind.MixedSustain, TestContext.CancellationToken);
        await CaptureWorkloadAsync(cpu, backend, memory, clock, samples, "cooldown", TimeSpan.FromSeconds(8), load: null, TestContext.CancellationToken);

        string dir = Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", ".artifacts", "dev", "thermal-demand");
        Directory.CreateDirectory(dir);
        string stamp = DateTime.UtcNow.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
        string csvPath = Path.GetFullPath(Path.Combine(dir, $"software-cpu-demand-{stamp}.csv"));

        var csv = new StringBuilder();
        csv.AppendLine("ms,workload,package_c,power_w,cpu_rpm,gpu_rpm,core_max_c,core_avg_c,legacy_ema3_raw85,ema6,adaptive_power,asymmetric_adaptive,production");
        var legacy = new LegacyEma3Raw85Filter();
        var longEma = new FixedTauFilter(6.0);
        var researchAdaptive = new ResearchPowerAwareFilter();
        var researchAsym = new ResearchAsymmetricAdaptiveFilter();
        var production = new SoftwareCpuTempFilter();

        foreach (var s in samples)
        {
            int legacyOut = legacy.Update(s.PackageC, s.Ms);
            int longOut = longEma.Update(s.PackageC, s.Ms);
            int adaptiveOut = researchAdaptive.Update(s.PackageC, s.PowerW, s.Ms);
            int asymOut = researchAsym.Update(s.PackageC, s.PowerW, s.Ms);
            int prodOut = production.Update(s.PackageC, s.PowerW, s.Ms);
            csv.AppendLine(string.Create(CultureInfo.InvariantCulture,
                $"{s.Ms},{s.Workload},{s.PackageC},{s.PowerW},{s.CpuRpm},{s.GpuRpm},{s.CoreMaxC},{s.CoreAvgC},{legacyOut},{longOut},{adaptiveOut},{asymOut},{prodOut}"));
        }
        File.WriteAllText(csvPath, csv.ToString());

        var score = ScoreCandidates(samples);
        TestContext.WriteLine($"Wrote {csvPath}");
        TestContext.WriteLine(score.Summary);
        Assert.IsGreaterThan(20, samples.Count, "Expected a useful multi-workload trace.");
        Assert.IsTrue(samples.Any(s => s.PackageC is > 0), "Package temperature samples required.");
        // MSTest IsLessThanOrEqualTo(upperBound, value) asserts value <= upperBound (lower score wins).
        Assert.IsLessThanOrEqualTo(score.LegacyScore, score.ProductionScore,
            "Production power-aware filter must not score worse than legacy 3s EMA + 85°C snap on this capture.");
    }

    private enum LoadKind { BurstyLight, SingleThread, MultiThread, MixedSustain }

    private static async Task CaptureWorkloadAsync(
        CpuTelemetryReader cpu,
        ICpuDriverBackend backend,
        IPhysicalMemoryByteAccess memory,
        Stopwatch clock,
        List<Sample> samples,
        string name,
        TimeSpan duration,
        LoadKind? load,
        CancellationToken ct)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        Task? worker = load is null ? null : RunLoadAsync(load.Value, cts.Token);
        try
        {
            long end = clock.ElapsedMilliseconds + (long)duration.TotalMilliseconds;
            while (clock.ElapsedMilliseconds < end)
            {
                ct.ThrowIfCancellationRequested();
                int? package = cpu.ReadPackageTemperature();
                float? power = cpu.ReadPackagePowerWatts();
                var (coreMax, coreAvg) = TryReadCoreAggregate(cpu, backend);
                EcDiagnosticsReader.TryReadThermalTelemetryEram(memory, "Predator PHN16S-71", out var ec);
                samples.Add(new Sample(
                    clock.ElapsedMilliseconds,
                    package,
                    power,
                    ec.CpuRpm,
                    ec.GpuRpm,
                    coreMax,
                    coreAvg,
                    name));
                await Task.Delay(250, ct);
            }
        }
        finally
        {
            cts.Cancel();
            if (worker is not null)
            {
                try { await worker; }
                catch (OperationCanceledException) { }
            }
        }
    }

    private static Task RunLoadAsync(LoadKind kind, CancellationToken ct) => kind switch
    {
        LoadKind.BurstyLight => Task.Run(async () =>
        {
            while (!ct.IsCancellationRequested)
            {
                Spin(ct, TimeSpan.FromMilliseconds(40));
                try { await Task.Delay(160, ct); }
                catch (OperationCanceledException) { return; }
            }
        }, ct),
        LoadKind.SingleThread => Task.Run(() => Spin(ct, Timeout.InfiniteTimeSpan), ct),
        LoadKind.MultiThread => Task.WhenAll(
            Enumerable.Range(0, Math.Max(2, Environment.ProcessorCount - 2))
                .Select(_ => Task.Run(() => Spin(ct, Timeout.InfiniteTimeSpan), ct))),
        LoadKind.MixedSustain => Task.WhenAll(
            Task.Run(() => Spin(ct, Timeout.InfiniteTimeSpan), ct),
            Task.Run(() => Spin(ct, Timeout.InfiniteTimeSpan), ct),
            Task.Run(async () =>
            {
                while (!ct.IsCancellationRequested)
                {
                    Spin(ct, TimeSpan.FromMilliseconds(80));
                    try { await Task.Delay(40, ct); }
                    catch (OperationCanceledException) { return; }
                }
            }, ct)),
        _ => Task.CompletedTask
    };

    private static void Spin(CancellationToken ct, TimeSpan duration)
    {
        long end = duration == Timeout.InfiniteTimeSpan
            ? long.MaxValue
            : Stopwatch.GetTimestamp() + (long)(duration.TotalSeconds * Stopwatch.Frequency);
        while (!ct.IsCancellationRequested && Stopwatch.GetTimestamp() < end)
        {
            // Keep the core in C0 without allocating.
            _ = Environment.TickCount64;
        }
    }

    /// <summary>
    /// Research-only per-physical-core DTS sample (affinity + MSR 0x19C bit31). Not used for production control.
    /// </summary>
    private static (int? Max, int? Avg) TryReadCoreAggregate(CpuTelemetryReader cpu, ICpuDriverBackend backend)
    {
        if (!backend.ReadMsr(CpuTelemetryReader.MSR_TEMPERATURE_TARGET, out ulong targetRaw))
            return (null, null);

        int count = Math.Min(cpu.ProcessorCount, Environment.ProcessorCount);
        if (count <= 0) return (null, null);

        int sum = 0;
        int valid = 0;
        int max = int.MinValue;
        // Sample every other logical processor to approximate physical cores without full topology walk.
        for (int i = 0; i < count; i += 2)
        {
            using (new ThreadAffinityScope(i))
            {
                if (!backend.ReadMsr(CpuTelemetryReader.MSR_IA32_THERM_STATUS, out ulong therm))
                    continue;
                int? temp = IntelCpuTemperature.DecodePackageTemperature(targetRaw, therm);
                if (temp is not int t) continue;
                valid++;
                sum += t;
                if (t > max) max = t;
            }
        }

        if (valid == 0) return (null, null);
        return (max, (int)Math.Round(sum / (double)valid));
    }

    private static (string Summary, double LegacyScore, double ProductionScore) ScoreCandidates(List<Sample> samples)
    {
        var legacy = new LegacyEma3Raw85Filter();
        var adaptive = new ResearchPowerAwareFilter();
        var asymmetric = new ResearchAsymmetricAdaptiveFilter();
        var production = new SoftwareCpuTempFilter();

        var light = new HashSet<string>(StringComparer.Ordinal) { "idle", "browse-sim", "cooldown" };
        var heavy = new HashSet<string>(StringComparer.Ordinal) { "single-thread", "multi-thread", "gaming-proxy" };
        double Score(Func<Sample, int> run)
        {
            double up = 0, lag = 0;
            int? prevRaw = null;
            int? prevCtrl = null;
            foreach (var s in samples)
            {
                if (s.PackageC is not int raw || raw <= 0) continue;
                int ctrl = run(s);
                if (light.Contains(s.Workload) && prevRaw is int pr && prevCtrl is int pc)
                {
                    int draw = raw - pr;
                    int dctrl = ctrl - pc;
                    if (draw > 2) up += Math.Max(0, dctrl);
                }
                if (heavy.Contains(s.Workload) && s.PowerW is >= 35f)
                    lag += Math.Max(0, raw - ctrl);
                prevRaw = raw;
                prevCtrl = ctrl;
            }
            return up * 2 + lag;
        }

        double legacyScore = Score(s => legacy.Update(s.PackageC, s.Ms));
        double adaptiveScore = Score(s => adaptive.Update(s.PackageC, s.PowerW, s.Ms));
        double asymScore = Score(s => asymmetric.Update(s.PackageC, s.PowerW, s.Ms));
        double productionScore = Score(s => production.Update(s.PackageC, s.PowerW, s.Ms));

        string winner = new (string Name, double Score)[]
        {
            ("legacy_ema3_raw85", legacyScore),
            ("adaptive_power", adaptiveScore),
            ("asymmetric_adaptive", asymScore),
            ("production", productionScore)
        }.OrderBy(x => x.Score).First().Name;

        string summary = string.Create(CultureInfo.InvariantCulture,
            $"legacy={legacyScore:F0}; adaptive={adaptiveScore:F0}; asymmetric={asymScore:F0}; production={productionScore:F0}; winner={winner}");
        return (summary, legacyScore, productionScore);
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
                _smoothed = raw; _lastMs = nowMs; return raw;
            }
            double dt = Math.Clamp((nowMs - _lastMs) / 1000.0, 0, 30);
            double alpha = 1.0 - Math.Exp(-dt / 3.0);
            _smoothed = _smoothed.Value + alpha * (raw - _smoothed.Value);
            _lastMs = nowMs;
            int smoothed = (int)Math.Round(_smoothed.Value);
            return raw >= 85 ? Math.Max(smoothed, raw) : smoothed;
        }
    }

    private sealed class FixedTauFilter
    {
        private readonly double _tau;
        private double? _smoothed;
        private long _lastMs;
        public FixedTauFilter(double tau) => _tau = tau;
        public int Update(int? rawTemp, long nowMs)
        {
            if (rawTemp is not int raw || raw <= 0 || raw > 125)
                return _smoothed.HasValue ? (int)Math.Round(_smoothed.Value) : 0;
            if (!_smoothed.HasValue || _lastMs <= 0 || nowMs <= _lastMs)
            {
                _smoothed = raw; _lastMs = nowMs; return raw;
            }
            double dt = Math.Clamp((nowMs - _lastMs) / 1000.0, 0, 30);
            double alpha = 1.0 - Math.Exp(-dt / _tau);
            _smoothed = _smoothed.Value + alpha * (raw - _smoothed.Value);
            _lastMs = nowMs;
            return (int)Math.Round(_smoothed.Value);
        }
    }

    /// <summary>Research mirror: power-scaled EMA tau with critical-only hard override.</summary>
    private sealed class ResearchPowerAwareFilter
    {
        private double? _smoothed;
        private long _lastMs;
        public int Update(int? rawTemp, float? powerW, long nowMs)
        {
            if (rawTemp is not int raw || raw <= 0 || raw > 125)
                return _smoothed.HasValue ? (int)Math.Round(_smoothed.Value) : 0;
            if (!_smoothed.HasValue || _lastMs <= 0 || nowMs <= _lastMs)
            {
                _smoothed = raw; _lastMs = nowMs; return raw;
            }
            double dt = Math.Clamp((nowMs - _lastMs) / 1000.0, 0, 30);
            double tau = ResolveTau(powerW);
            if (raw < _smoothed.Value) tau *= 1.25;
            if (raw >= 95) tau = Math.Min(tau, 0.75);
            else if (raw >= 85 && powerW is >= 35f) tau = Math.Min(tau, 1.5);
            double alpha = 1.0 - Math.Exp(-dt / tau);
            _smoothed = _smoothed.Value + alpha * (raw - _smoothed.Value);
            _lastMs = nowMs;
            int smoothed = (int)Math.Round(_smoothed.Value);
            return raw >= 95 ? Math.Max(smoothed, raw) : smoothed;
        }
        private static double ResolveTau(float? powerW)
        {
            if (powerW is not float p) return 3.0;
            double t = Math.Clamp((p - 12.0) / (55.0 - 12.0), 0, 1);
            return 6.0 + (2.0 - 6.0) * t;
        }
    }

    /// <summary>Research mirror: faster rise only when power confirms heat; slow otherwise.</summary>
    private sealed class ResearchAsymmetricAdaptiveFilter
    {
        private double? _smoothed;
        private long _lastMs;
        public int Update(int? rawTemp, float? powerW, long nowMs)
        {
            if (rawTemp is not int raw || raw <= 0 || raw > 125)
                return _smoothed.HasValue ? (int)Math.Round(_smoothed.Value) : 0;
            if (!_smoothed.HasValue || _lastMs <= 0 || nowMs <= _lastMs)
            {
                _smoothed = raw; _lastMs = nowMs; return raw;
            }
            double dt = Math.Clamp((nowMs - _lastMs) / 1000.0, 0, 30);
            bool rising = raw > _smoothed.Value;
            double tau = rising
                ? (powerW is >= 35f || raw >= 95 ? 1.75 : 5.5)
                : 4.5;
            double alpha = 1.0 - Math.Exp(-dt / tau);
            _smoothed = _smoothed.Value + alpha * (raw - _smoothed.Value);
            _lastMs = nowMs;
            int smoothed = (int)Math.Round(_smoothed.Value);
            return raw >= 95 ? Math.Max(smoothed, raw) : smoothed;
        }
    }
}
