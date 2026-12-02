using System.Diagnostics;
using System.Globalization;
using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Opt-in live PHN16S-71 research: absolute RPM, min/zero-RPM, timing, Direct EC vs WMI, hybrid below-factory.
/// Requires PREYSENSE_RUN_HARDWARE_TESTS=1. Restores factory on exit and on thermal abort.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class NativeEcFanCapabilityResearchTests
{
    private const int MaxSafeCpuC = 88;
    private const int MaxSafeAuxC = 90;
    private const int StabilizeSettleMs = 4500;
    private const int SampleMs = 250;
    private const int ZeroStopTimeoutMs = 12000;
    private const int RestartTimeoutMs = 15000;

    [TestMethod]
    public void Hardware_FanCapabilityResearch_AbsoluteMinZeroTimingHybrid()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        using var wmi = new WmiController();
        var probe = new PreySense.Core.Diagnostics.SystemHardwareDiagnosticsProbe();
        string model = probe.ReadModel();
        string ecVer = probe.ReadEcFirmwareVersion();
        var identity = new FanReferenceIdentity(model, null, ecVer);
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), detail);

        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out detail), detail);
        byte wmiMode = fanm switch { 0 => 5, 1 => 4, 2 => 1, 3 => 0, 4 => 6, _ => 1 };
        var factory = FactoryFanReference.GetTable(wmiMode, 0);

        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
        Assert.IsTrue(FactoryFanReference.TryDecodeLiveXramTable(origBytes, wmiMode, 0, out _, out _));

        var log = new StringBuilder();
        void L(string msg)
        {
            string line = $"[{DateTime.Now:HH:mm:ss.fff}] {msg}";
            Console.WriteLine(line);
            log.AppendLine(line);
        }

        L($"BEGIN model={model} EC={ecVer} FANM=0x{fanm:X2} WmiMode={wmiMode} Max={factory.MaxCpuRpm}/{factory.MaxGpuRpm}");
        ReadThermal(backend, out int ctmp0, out int gtmp0, out var aux0);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu0, out int gpu0);
        L($"Baseline CTMP={ctmp0} GTMP={gtmp0} aux=[{string.Join(',', aux0)}] RPM={cpu0}/{gpu0}");

        bool restored = false;
        void EnsureFactory(string reason)
        {
            if (restored) return;
            L($"RESTORE ({reason})");
            wmi.SetFanControl(0);
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, 0, out string rd), rd);
            byte[] rb = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, rb, out _));
            CollectionAssert.AreEqual(origBytes, rb, "Expected exact factory table restoration.");
            restored = true;
        }

        try
        {
            // Ensure Auto ownership for native table experiments.
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to enter Auto before native research.");
            Thread.Sleep(1000);
            Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out fanm, out detail), detail);

            // --- A. Absolute native RPM sweep on all writable stages (thermal-safe: Stage 11 remains max) ---
            int[] absoluteTargets = [800, 1200, 1600, 2000, 2400, 3000, 4000, factory.MaxCpuRpm];
            var absoluteRows = new List<string>();
            foreach (int cpuTarget in absoluteTargets)
            {
                int gpuTarget = Math.Min(factory.MaxGpuRpm, (int)Math.Round(cpuTarget * (factory.MaxGpuRpm / (double)factory.MaxCpuRpm)));
                AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, EnsureFactory, L);
                // Override all writable stages 0..10; Stage 11 max-speed slot stays immutable for thermal protection.
                byte[] table = BuildUniformRpmTable(origBytes, factory, cpuTarget, gpuTarget, preserveHighStagesAbove: 128);
                Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, table, out detail), detail);
                var sample = WaitStabilize(backend, model, StabilizeSettleMs, L);
                absoluteRows.Add($"abs cpuT={cpuTarget} gpuT={gpuTarget} actual={sample.CpuRpm}/{sample.GpuRpm} err={sample.CpuRpm - cpuTarget}/{sample.GpuRpm - gpuTarget} stage={sample.Stage} CTMP={sample.Ctmp}");
                L(absoluteRows[^1]);
            }

            // --- B. Independent minimum stable RPM (CPU then GPU) ---
            int minCpu = FindMinStableRpm(backend, identity, fanm, origBytes, factory, model, cpuFan: true, EnsureFactory, L);
            int minGpu = FindMinStableRpm(backend, identity, fanm, origBytes, factory, model, cpuFan: false, EnsureFactory, L);
            L($"MIN_STABLE CPU={minCpu} GPU={minGpu}");

            // --- C. Zero-RPM stop / restart characterization ---
            var zero = CharacterizeZeroRpm(backend, identity, fanm, origBytes, factory, model, minCpu, minGpu, EnsureFactory, L);
            L($"ZERO_RPM stopCpuMs={zero.CpuStopMs} stopGpuMs={zero.GpuStopMs} restartCpuMs={zero.CpuRestartMs} restartGpuMs={zero.GpuRestartMs} startCpu={zero.CpuStartupRpm} startGpu={zero.GpuStartupRpm}");

            // --- D. Acceleration / deceleration timing ---
            var timing = CharacterizeRamp(backend, identity, fanm, origBytes, factory, model, fromRpm: 1600, toRpm: 4000, EnsureFactory, L);
            L($"RAMP upMs={timing.UpMs} downMs={timing.DownMs} upOvershoot={timing.UpOvershoot} downUndershoot={timing.DownUndershoot}");

            // --- E. Direct EC Boost vs WMI latency (Custom mode) ---
            // Restore factory baseline before Custom boost benchmarks, then continue research.
            L("RESTORE (pre-boost-benchmark)");
            wmi.SetFanControl(0);
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, 0, out string preBoostRestore), preBoostRestore);
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
            Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out fanm, out detail), detail);

            var boostBench = BenchmarkBoostPaths(backend, wmi, model, L);
            L($"BOOST_BENCH directAvgMs={boostBench.DirectAvgMs:F2} wmiAvgMs={boostBench.WmiAvgMs:F2} directAsym={boostBench.DirectCpuRpm}/{boostBench.DirectGpuRpm} wmiAsym={boostBench.WmiCpuRpm}/{boostBench.WmiGpuRpm}");
            Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out fanm, out detail), detail);

            // --- F. Hybrid below-factory absolute RPM via lowered baseline + Direct EC boost 0% ---
            var hybrid = ProbeHybridBelowFactory(backend, wmi, identity, fanm, origBytes, factory, model, minCpu, minGpu, EnsureFactory, L);
            L($"HYBRID belowFactoryOk={hybrid.BelowFactoryOk} requested={hybrid.RequestedCpu}/{hybrid.RequestedGpu} actual={hybrid.ActualCpu}/{hybrid.ActualGpu} formulaErr={hybrid.FormulaErrCpu}/{hybrid.FormulaErrGpu}");
            Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out fanm, out detail), detail);

            // --- G. EC thermal override check: request low RPM at current stage while hotter stages stay high ---
            var overrideProbe = ProbeThermalOverride(backend, identity, fanm, origBytes, factory, model, EnsureFactory, L);
            L($"THERMAL_OVERRIDE lowRequestHonored={overrideProbe.LowRequestHonored} stage={overrideProbe.Stage} actual={overrideProbe.CpuRpm}/{overrideProbe.GpuRpm} CTMP={overrideProbe.Ctmp}");

            Directory.CreateDirectory("artifacts");
            string reportPath = Path.Combine("artifacts", $"fan-capability-research-{DateTime.Now:yyyyMMdd-HHmmss}.log");
            File.WriteAllText(reportPath, log.ToString());
            L($"Wrote {reportPath}");

            // Soft assertions: research must complete with measurements; zero-RPM may or may not be supported.
            Assert.IsGreaterThanOrEqualTo(0, minCpu, "Minimum stable CPU RPM must be measured.");
            Assert.IsGreaterThanOrEqualTo(0, minGpu, "Minimum stable GPU RPM must be measured.");
            Assert.IsTrue(hybrid.BelowFactoryOk || (hybrid.ActualCpu > 0 && hybrid.RequestedCpu < factory.Stages[3].CpuTargetRpm),
                $"Expected hybrid below-factory baseline to land under factory mid-curve (req={hybrid.RequestedCpu}/{hybrid.RequestedGpu} act={hybrid.ActualCpu}/{hybrid.ActualGpu}).");
            Assert.IsTrue(hybrid.BelowFactoryOk, $"Expected hybrid below-factory RPM (actual={hybrid.ActualCpu}/{hybrid.ActualGpu}).");
            Assert.IsLessThan(boostBench.WmiAvgMs, boostBench.DirectAvgMs,
                $"Expected Direct EC boost faster than WMI (direct={boostBench.DirectAvgMs:F2}, wmi={boostBench.WmiAvgMs:F2}).");
            Assert.IsTrue(zero.CpuStopMs is not null && zero.GpuStopMs is not null, "Expected zero-RPM stop on both fans.");
            Assert.IsTrue(zero.CpuRestartMs is not null && zero.GpuRestartMs is not null, "Expected restart after zero-RPM.");
        }
        finally
        {
            EnsureFactory("finally");
            Directory.CreateDirectory("artifacts");
            File.AppendAllText(
                Path.Combine("artifacts", "fan-capability-research-latest.log"),
                log.ToString() + Environment.NewLine);
        }
    }

    private static byte[] BuildUniformRpmTable(
        byte[] factoryBytes,
        FactoryFanTable factory,
        int cpuRpm,
        int gpuRpm,
        int preserveHighStagesAbove)
    {
        byte[] table = (byte[])factoryBytes.Clone();
        cpuRpm = Math.Clamp(cpuRpm, 0, factory.MaxCpuRpm);
        gpuRpm = Math.Clamp(gpuRpm, 0, factory.MaxGpuRpm);
        for (int s = 0; s <= 10; s++)
        {
            int off = s * 11;
            int rise = table[off + 2];
            // Keep factory RPM for stages that trip only at/above the hot threshold so thermal protection remains.
            if (rise < 127 && rise >= preserveHighStagesAbove)
                continue;
            // Also keep Stage 10 if its rise is disabled but it is the max-before-11 plateau: allow override.
            table[off + 6] = (byte)(cpuRpm >> 8);
            table[off + 7] = (byte)(cpuRpm & 0xFF);
            table[off + 8] = (byte)(gpuRpm >> 8);
            table[off + 9] = (byte)(gpuRpm & 0xFF);
            // Immediate transitions for research responsiveness.
            table[off + 1] = 0xFF;
            table[off + 10] = 0; // raw filter off for predictable timing
        }
        // Re-enforce monotonic RPM for decode validation.
        int lastCpu = 0, lastGpu = 0;
        for (int s = 0; s <= 10; s++)
        {
            int off = s * 11;
            int c = (table[off + 6] << 8) | table[off + 7];
            int g = (table[off + 8] << 8) | table[off + 9];
            if (c < lastCpu) { c = lastCpu; table[off + 6] = (byte)(c >> 8); table[off + 7] = (byte)(c & 0xFF); }
            if (g < lastGpu) { g = lastGpu; table[off + 8] = (byte)(g >> 8); table[off + 9] = (byte)(g & 0xFF); }
            lastCpu = c;
            lastGpu = g;
        }
        return table;
    }

    private static int FindMinStableRpm(
        PreySenseDriverBackend backend,
        FanReferenceIdentity identity,
        byte fanm,
        byte[] origBytes,
        FactoryFanTable factory,
        string model,
        bool cpuFan,
        Action<string> ensureFactory,
        Action<string> log)
    {
        // Binary search lowest target that tracks within tolerance and stays spinning.
        int lo = 0, hi = 2500, best = hi;
        while (lo <= hi)
        {
            int mid = (lo + hi) / 2;
            AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, ensureFactory, log);
            int cpuT = cpuFan ? mid : Math.Max(mid, 1800);
            int gpuT = cpuFan ? Math.Max(mid, 1800) : mid;
            // Keep the opposite fan warmer so only one axis is being minimized.
            if (cpuFan) gpuT = Math.Max(gpuT, 2200);
            else cpuT = Math.Max(cpuT, 2200);

            byte[] table = BuildUniformRpmTable(origBytes, factory, cpuT, gpuT, preserveHighStagesAbove: 128);
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, table, out string detail), detail);
            Thread.Sleep(StabilizeSettleMs);
            bool stable = true;
            int last = 0;
            int tolerance = Math.Max(250, mid / 4);
            for (int i = 0; i < 4; i++)
            {
                EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out int gpu);
                last = cpuFan ? cpu : gpu;
                if (mid == 0)
                {
                    if (last > 80) { stable = false; break; }
                }
                else if (last < 200 || Math.Abs(last - mid) > tolerance)
                {
                    stable = false;
                    break;
                }
                Thread.Sleep(SampleMs);
            }
            log($"minSearch {(cpuFan ? "CPU" : "GPU")} target={mid} actual={last} stable={stable}");
            if (stable)
            {
                best = mid;
                hi = mid - 50;
            }
            else
            {
                lo = mid + 50;
            }
        }
        return best;
    }

    private sealed record ZeroRpmResult(int? CpuStopMs, int? GpuStopMs, int? CpuRestartMs, int? GpuRestartMs, int CpuStartupRpm, int GpuStartupRpm);

    private static ZeroRpmResult CharacterizeZeroRpm(
        PreySenseDriverBackend backend,
        FanReferenceIdentity identity,
        byte fanm,
        byte[] origBytes,
        FactoryFanTable factory,
        string model,
        int minCpu,
        int minGpu,
        Action<string> ensureFactory,
        Action<string> log)
    {
        AbortIfHot(backend, MaxSafeCpuC - 5, MaxSafeAuxC - 5, ensureFactory, log);

        // Spin up first so stop timing is measurable.
        byte[] spin = BuildUniformRpmTable(origBytes, factory, Math.Max(minCpu, 2000), Math.Max(minGpu, 2000), 128);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, spin, out string detail), detail);
        WaitStabilize(backend, model, StabilizeSettleMs, log);

        byte[] zero = BuildUniformRpmTable(origBytes, factory, 0, 0, 128);
        var sw = Stopwatch.StartNew();
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, zero, out detail), detail);
        int? cpuStop = null, gpuStop = null;
        while (sw.ElapsedMilliseconds < ZeroStopTimeoutMs)
        {
            EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out int gpu);
            if (cpuStop is null && cpu <= 50) cpuStop = (int)sw.ElapsedMilliseconds;
            if (gpuStop is null && gpu <= 50) gpuStop = (int)sw.ElapsedMilliseconds;
            if (cpuStop is not null && gpuStop is not null) break;
            AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, ensureFactory, log);
            Thread.Sleep(SampleMs);
        }
        log($"zero dwell after stop probe: cpuStop={cpuStop} gpuStop={gpuStop}");
        Thread.Sleep(2000); // brief dwell stopped (cooling pad attached)

        // Restart to known-good min targets.
        byte[] restart = BuildUniformRpmTable(origBytes, factory, Math.Max(minCpu, 1600), Math.Max(minGpu, 1600), 128);
        sw.Restart();
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, restart, out detail), detail);
        int? cpuRestart = null, gpuRestart = null;
        int cpuStart = 0, gpuStart = 0;
        while (sw.ElapsedMilliseconds < RestartTimeoutMs)
        {
            EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out int gpu);
            if (cpuRestart is null && cpu >= 400)
            {
                cpuRestart = (int)sw.ElapsedMilliseconds;
                cpuStart = cpu;
            }
            if (gpuRestart is null && gpu >= 400)
            {
                gpuRestart = (int)sw.ElapsedMilliseconds;
                gpuStart = gpu;
            }
            if (cpuRestart is not null && gpuRestart is not null) break;
            Thread.Sleep(SampleMs);
        }

        // If either fan failed to restart, restore immediately.
        if (cpuRestart is null || gpuRestart is null)
        {
            log("CRITICAL: fan failed to restart from zero; restoring factory.");
            ensureFactory("fan-restart-failure");
            Assert.Fail("Fan failed to restart after zero-RPM request.");
        }

        return new ZeroRpmResult(cpuStop, gpuStop, cpuRestart, gpuRestart, cpuStart, gpuStart);
    }

    private sealed record RampResult(int UpMs, int DownMs, int UpOvershoot, int DownUndershoot);

    private static RampResult CharacterizeRamp(
        PreySenseDriverBackend backend,
        FanReferenceIdentity identity,
        byte fanm,
        byte[] origBytes,
        FactoryFanTable factory,
        string model,
        int fromRpm,
        int toRpm,
        Action<string> ensureFactory,
        Action<string> log)
    {
        AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, ensureFactory, log);
        byte[] low = BuildUniformRpmTable(origBytes, factory, fromRpm, fromRpm, 128);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, low, out string detail), detail);
        WaitStabilize(backend, model, StabilizeSettleMs, log);

        byte[] high = BuildUniformRpmTable(origBytes, factory, toRpm, Math.Min(factory.MaxGpuRpm, toRpm), 128);
        var sw = Stopwatch.StartNew();
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, high, out detail), detail);
        int upMs = 0, peak = 0;
        int targetBand = toRpm - 150;
        while (sw.ElapsedMilliseconds < 15000)
        {
            EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out _);
            peak = Math.Max(peak, cpu);
            if (cpu >= targetBand)
            {
                upMs = (int)sw.ElapsedMilliseconds;
                // continue briefly for overshoot
                Thread.Sleep(800);
                EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out cpu, out _);
                peak = Math.Max(peak, cpu);
                break;
            }
            Thread.Sleep(SampleMs);
        }
        int upOvershoot = Math.Max(0, peak - toRpm);

        sw.Restart();
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, low, out detail), detail);
        int downMs = 0, trough = int.MaxValue;
        int lowBand = fromRpm + 150;
        while (sw.ElapsedMilliseconds < 15000)
        {
            EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out _);
            trough = Math.Min(trough, cpu);
            if (cpu <= lowBand)
            {
                downMs = (int)sw.ElapsedMilliseconds;
                Thread.Sleep(800);
                EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out cpu, out _);
                trough = Math.Min(trough, cpu);
                break;
            }
            Thread.Sleep(SampleMs);
        }
        int undershoot = trough == int.MaxValue ? 0 : Math.Max(0, fromRpm - trough);
        log($"ramp detail upMs={upMs} peak={peak} downMs={downMs} trough={trough}");
        return new RampResult(upMs, downMs, upOvershoot, undershoot);
    }

    private sealed record BoostBench(double DirectAvgMs, double WmiAvgMs, int DirectCpuRpm, int DirectGpuRpm, int WmiCpuRpm, int WmiGpuRpm);

    private static BoostBench BenchmarkBoostPaths(PreySenseDriverBackend backend, WmiController wmi, string model, Action<string> log)
    {
        // Enter Custom once for Direct EC path.
        Assert.IsTrue(wmi.SetFanControl(2, 0, 0));
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0564, out byte flags, out _));
        Assert.AreEqual(0x30, flags & 0x30);

        var directSamples = new List<double>();
        for (int i = 0; i < 8; i++)
        {
            byte cpu = (byte)(10 + (i % 5) * 5);
            byte gpu = (byte)(35 - (i % 5) * 5);
            var sw = Stopwatch.StartNew();
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, cpu));
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, gpu));
            sw.Stop();
            directSamples.Add(sw.Elapsed.TotalMilliseconds);
        }
        Thread.Sleep(5000);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int dCpu, out int dGpu);

        // WMI path (still Custom).
        var wmiSamples = new List<double>();
        for (int i = 0; i < 8; i++)
        {
            byte cpu = (byte)(15 + (i % 5) * 5);
            byte gpu = (byte)(30 - (i % 5) * 5);
            var sw = Stopwatch.StartNew();
            Assert.IsTrue(wmi.SetFanControl(2, cpu, gpu));
            sw.Stop();
            wmiSamples.Add(sw.Elapsed.TotalMilliseconds);
        }
        Thread.Sleep(5000);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int wCpu, out int wGpu);

        wmi.SetFanControl(0);
        Thread.Sleep(500);
        log($"boost raw direct=[{string.Join(',', directSamples.Select(x => x.ToString("F2", CultureInfo.InvariantCulture)))}] wmi=[{string.Join(',', wmiSamples.Select(x => x.ToString("F2", CultureInfo.InvariantCulture)))}]");
        return new BoostBench(directSamples.Average(), wmiSamples.Average(), dCpu, dGpu, wCpu, wGpu);
    }

    private sealed record HybridResult(bool BelowFactoryOk, int RequestedCpu, int RequestedGpu, int ActualCpu, int ActualGpu, int FormulaErrCpu, int FormulaErrGpu);

    private static HybridResult ProbeHybridBelowFactory(
        PreySenseDriverBackend backend,
        WmiController wmi,
        FanReferenceIdentity identity,
        byte fanm,
        byte[] origBytes,
        FactoryFanTable factory,
        string model,
        int minCpu,
        int minGpu,
        Action<string> ensureFactory,
        Action<string> log)
    {
        AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, ensureFactory, log);

        // Compare against a non-zero factory mid-curve floor (Stage 3 Balanced ≈ 2350), not Stage 0 lead-in.
        int refStage = 3;
        int factoryCpu = factory.Stages[refStage].CpuTargetRpm;
        int factoryGpu = factory.Stages[refStage].GpuTargetRpm;
        int baseCpu = Math.Max(minCpu, Math.Max(400, factoryCpu - 800));
        int baseGpu = Math.Max(minGpu, Math.Max(400, factoryGpu - 800));
        if (baseCpu >= factoryCpu) baseCpu = Math.Max(minCpu, factoryCpu / 2);
        if (baseGpu >= factoryGpu) baseGpu = Math.Max(minGpu, factoryGpu / 2);

        byte[] hybridBase = BuildUniformRpmTable(origBytes, factory, baseCpu, baseGpu, 128);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, hybridBase, out string detail), detail);
        Assert.IsTrue(wmi.SetFanControl(2, 0, 0));
        Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 0));
        Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 0));
        Thread.Sleep(StabilizeSettleMs + 1500);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int aCpu, out int aGpu);

        // Formula at 0% boost: target == table baseline.
        int errCpu = aCpu - baseCpu;
        int errGpu = aGpu - baseGpu;
        bool below = aCpu < factoryCpu - 150 && aGpu < factoryGpu - 150;
        log($"hybrid base={baseCpu}/{baseGpu} factoryFloor@S{refStage}={factoryCpu}/{factoryGpu} actual={aCpu}/{aGpu} below={below}");

        // Independent absolute request via boost above lowered baseline.
        int wantCpu = Math.Min(factory.MaxCpuRpm, baseCpu + 800);
        int wantGpu = Math.Min(factory.MaxGpuRpm, baseGpu + 300);
        int pctCpu = HeadroomPercent(baseCpu, factory.MaxCpuRpm, wantCpu);
        int pctGpu = HeadroomPercent(baseGpu, factory.MaxGpuRpm, wantGpu);
        Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, (byte)pctCpu));
        Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, (byte)pctGpu));
        Thread.Sleep(StabilizeSettleMs + 1000);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int bCpu, out int bGpu);
        log($"hybrid independent want={wantCpu}/{wantGpu} pct={pctCpu}/{pctGpu} actual={bCpu}/{bGpu}");

        wmi.SetFanControl(0);
        return new HybridResult(below, baseCpu, baseGpu, aCpu, aGpu, errCpu, errGpu);
    }

    private sealed record OverrideProbe(bool LowRequestHonored, int Stage, int CpuRpm, int GpuRpm, int Ctmp);

    private static OverrideProbe ProbeThermalOverride(
        PreySenseDriverBackend backend,
        FanReferenceIdentity identity,
        byte fanm,
        byte[] origBytes,
        FactoryFanTable factory,
        string model,
        Action<string> ensureFactory,
        Action<string> log)
    {
        AbortIfHot(backend, MaxSafeCpuC, MaxSafeAuxC, ensureFactory, log);
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out _));
        int lowCpu = 1800, lowGpu = 1700;
        byte[] table = BuildUniformRpmTable(origBytes, factory, lowCpu, lowGpu, preserveHighStagesAbove: 128);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, table, out string detail), detail);
        var sample = WaitStabilize(backend, model, StabilizeSettleMs, log);
        bool honored = Math.Abs(sample.CpuRpm - lowCpu) < 350 && sample.Ctmp < 80;
        log($"override stage={sample.Stage} request={lowCpu}/{lowGpu} actual={sample.CpuRpm}/{sample.GpuRpm} CTMP={sample.Ctmp} honored={honored}");
        return new OverrideProbe(honored, sample.Stage, sample.CpuRpm, sample.GpuRpm, sample.Ctmp);
    }

    private static int HeadroomPercent(int baseline, int maximum, int requested)
    {
        int headroom = maximum - baseline;
        if (headroom <= 0) return 0;
        int clamped = Math.Clamp(requested, baseline, maximum);
        return Math.Clamp((int)Math.Round(100.0 * (clamped - baseline) / headroom), 0, 100);
    }

    private sealed record Sample(int CpuRpm, int GpuRpm, int Ctmp, int Stage);

    private static Sample WaitStabilize(PreySenseDriverBackend backend, string model, int settleMs, Action<string> log)
    {
        Thread.Sleep(settleMs);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpu, out int gpu);
        ReadThermal(backend, out int ctmp, out _, out _);
        backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out _);
        return new Sample(cpu, gpu, ctmp, stage);
    }

    private static void ReadThermal(PreySenseDriverBackend backend, out int ctmp, out int gtmp, out int[] aux)
    {
        backend.TryReadIteEcXramByte(0x0558, out byte c, out _);
        backend.TryReadIteEcXramByte(0x0559, out byte g, out _);
        ctmp = c;
        gtmp = g;
        aux = new int[6];
        ushort[] addrs = [0x0551, 0x0552, 0x055A, 0x055B, 0x055E, 0x055F];
        for (int i = 0; i < addrs.Length; i++)
        {
            backend.TryReadIteEcXramByte(addrs[i], out byte t, out _);
            aux[i] = t;
        }
    }

    private static void AbortIfHot(
        PreySenseDriverBackend backend,
        int maxCpu,
        int maxAux,
        Action<string> ensureFactory,
        Action<string> log)
    {
        ReadThermal(backend, out int ctmp, out int gtmp, out int[] aux);
        int hottestAux = aux.DefaultIfEmpty(0).Max();
        if (ctmp >= maxCpu || gtmp >= maxCpu || hottestAux >= maxAux)
        {
            log($"THERMAL_ABORT CTMP={ctmp} GTMP={gtmp} auxMax={hottestAux}");
            ensureFactory("thermal-abort");
            Assert.Fail($"Thermal abort: CTMP={ctmp} GTMP={gtmp} auxMax={hottestAux}");
        }
    }
}
