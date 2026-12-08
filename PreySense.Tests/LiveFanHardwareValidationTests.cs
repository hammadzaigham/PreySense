using System.Buffers.Binary;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Opt-in live PHN16S-71 hardware validation for:
/// 1) Nonzero first-point Software curve &amp; below-first-point target maintenance + optional 0 RPM
/// 2) Stage 11 custom ceiling range (3,000 RPM and 2,000 RPM) + OEM Max + Software Hybrid + exact 132-byte restore
/// 3) End-to-end DirectEcFanBoostController (ERAM 0xFE800549/0xFE80054A + 0xFE800564 ownership, unchanged suppression, takeover recovery)
/// </summary>
[TestClass]
[DoNotParallelize]
public sealed class LiveFanHardwareValidationTests
{
    private const int MaxSafeTempC = 95;

    private static bool ShouldRun() =>
        string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal);

    private static byte ResolveEffectiveMode(byte activeFanm, byte wmiMode) => activeFanm switch
    {
        0 => 0x05,
        1 => 0x04,
        2 => 0x01,
        3 => 0x00,
        4 => 0x06,
        _ => wmiMode
    };

    private static int ReadVariantBit(PreySenseDriverBackend backend) =>
        backend.TryReadIteEcXramByte(0x054E, out byte variantRaw, out _) ? (variantRaw & 0x01) : 0;

    private static void EnsureCooledBelow(PreySenseDriverBackend backend, WmiController wmi, string model, int targetMaxC)
    {
        EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var thermal);
        if (thermal.CpuTempC is not int temp || temp < targetMaxC)
            return;

        wmi.SetFanBehavior(1);
        try
        {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            while (sw.Elapsed.TotalSeconds < 15)
            {
                Thread.Sleep(1000);
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var now);
                if (now.CpuTempC is int t && t < targetMaxC)
                    break;
            }
        }
        finally
        {
            wmi.SetFanBehavior(0);
            Thread.Sleep(500);
        }
    }

    private static byte[] ReadTable132(PreySenseDriverBackend backend)
    {
        byte[] buf = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, buf, out string err), err);
        return buf;
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_EndToEnd_SoftwareFirstPoint_DirectEramBoost_AndTakeoverRecovery()
    {
        if (!ShouldRun())
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run live hardware validation.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend, $"Driver unavailable: {CpuDriverRuntime.Status}");
        using var wmi = new WmiController();
        var identity = wmi.GetSystemIdentity();
        string model = identity.Model ?? "";
        Assert.Contains("PHN16S-71", model, $"Expected PHN16S-71, found '{model}'.");
        var fanIdentity = identity;

        Assert.IsTrue(wmi.TryGetPowerProfileWmi(out byte wmiMode), "Could not read WMI power mode.");
        EnsureCooledBelow(backend, wmi, model, 78);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0554, out byte activeFanm, out string fanmErr), fanmErr);
        byte mode = ResolveEffectiveMode(activeFanm, wmiMode);
        int variantBit = ReadVariantBit(backend);
        byte[] origTable = ReadTable132(backend);
        var factory = FactoryFanReference.GetTable(mode, variantBit);
        Console.WriteLine($"LIVE STATE: WMI mode=0x{wmiMode:X2}, EC FANM={activeFanm}, effective table mode=0x{mode:X2}");

        try
        {
            // Apply Software Hybrid absolute baseline (0..Max, preserving factory Stage 11 = 6800/6400).
            byte[] hybridTable = NativeEcFanTableController.BuildAbsoluteHybridBaseline(factory);
            Assert.AreEqual((ushort)factory.MaxCpuRpm, BinaryPrimitives.ReadUInt16BigEndian(hybridTable.AsSpan(127, 2)), "Hybrid table must keep factory CPU Stage 11.");
            Assert.AreEqual((ushort)factory.MaxGpuRpm, BinaryPrimitives.ReadUInt16BigEndian(hybridTable.AsSpan(129, 2)), "Hybrid table must keep factory GPU Stage 11.");
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, fanIdentity, activeFanm, hybridTable, out string err), err);

            var controller = new DirectEcFanBoostController(() => backend, wmi);
            Assert.IsTrue(controller.IsDirectEcBoostSupported, "Direct EC Boost should be supported on PHN16S-71.");

            // Nonzero first point at 70°C -> 2400 RPM CPU, 2200 RPM GPU.
            var profile = new FanCurveProfile
            {
                ControlMode = FanControlMode.Custom,
                CustomMethod = CustomFanControlMethod.Software,
                InterpolationMode = FanCurveInterpolationMode.Linear,
                HysteresisCelsius = 0,
                DecreaseDelaySeconds = 0,
                SoftwareCoolingPoints =
                [
                    new SoftwareCoolingPoint { CpuTempC = 70, GpuTempC = 70, CpuTargetRpm = 2400, GpuTargetRpm = 2200 },
                    new SoftwareCoolingPoint { CpuTempC = 85, GpuTempC = 85, CpuTargetRpm = 4500, GpuTargetRpm = 4200 }
                ]
            };
            profile.Normalize(mode);
            Assert.AreEqual(2400, profile.SoftwareCoolingPoints[0].CpuTargetRpm);
            Assert.AreEqual(2200, profile.SoftwareCoolingPoints[0].GpuTargetRpm);

            // Evaluate below first point (live idle temp < 70°C) -> must maintain 2400 / 2200 RPM!
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var initialThermal);
            Assert.IsTrue(initialThermal.CpuTempC is > 0 and < MaxSafeTempC, $"Unsafe CPU temp: {initialThermal.CpuTempC}");
            int evalTemp = Math.Min(initialThermal.CpuTempC ?? 45, 55);
            var follower = new FanCurveFollower();
            var (cpuPct, gpuPct, _) = follower.EvaluateProfile(evalTemp, evalTemp, profile, factory, nowMs: 1000, absoluteOfMaxRpm: true);
            Assert.IsGreaterThan(0, cpuPct, "Below first point must produce nonzero CPU boost.");
            Assert.IsGreaterThan(0, gpuPct, "Below first point must produce nonzero GPU boost.");

            // Apply via DirectEcFanBoostController (ERAM 0xFE800549 / 0xFE80054A).
            long beforeCalls = wmi.DirectEcBoostCallCount;
            Assert.IsTrue(controller.SetFanSpeeds((byte)cpuPct, (byte)gpuPct));
            Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
            long afterFirst = wmi.DirectEcBoostCallCount;
            Assert.AreEqual(beforeCalls + 1, afterFirst);

            // Unchanged-value suppression: repeated identical calls do NOT write or increment call count.
            Assert.IsTrue(controller.SetFanSpeeds((byte)cpuPct, (byte)gpuPct));
            Assert.AreEqual(afterFirst, wmi.DirectEcBoostCallCount, "Unchanged speed call must be suppressed.");

            // Wait up to 8 s for fans to accelerate from idle/zero and read live tachometers.
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var nonzeroThermal);
            var rampWait = System.Diagnostics.Stopwatch.StartNew();
            while (rampWait.Elapsed.TotalSeconds < 8)
            {
                Thread.Sleep(1000);
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out nonzeroThermal);
                if (nonzeroThermal.CpuRpm is > 1500)
                    break;
            }
            Console.WriteLine($"NONZERO FIRST POINT (target ~2400/2200 via {cpuPct}%/{gpuPct}%): live CPU={nonzeroThermal.CpuRpm} RPM, GPU={nonzeroThermal.GpuRpm} RPM, CPU temp={nonzeroThermal.CpuTempC}C");
            Assert.IsTrue(nonzeroThermal.CpuRpm is > 1500, $"Expected nonzero CPU fan response, observed {nonzeroThermal.CpuRpm} RPM.");

            // Test external ownership takeover: force OEM Auto (flips 0xFE800564 bits 4/5 off), then re-apply same speeds.
            Assert.IsTrue(wmi.SetFanBehavior(0), "Could not switch to OEM Auto to test takeover.");
            Thread.Sleep(300);
            Assert.IsTrue(controller.SetFanSpeeds((byte)cpuPct, (byte)gpuPct), "Takeover recovery failed.");
            Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
            Assert.AreEqual(afterFirst + 1, wmi.DirectEcBoostCallCount, "Takeover must force re-write even with same target speeds.");
            Console.WriteLine($"TAKEOVER RECOVERY OK: ActiveTransport={controller.ActiveTransport}, DeltaCalls={wmi.DirectEcBoostCallCount - beforeCalls}");

            // Test optional 0 RPM target briefly (3.5 s, thermal-guarded).
            Assert.IsTrue(controller.SetFanSpeeds(0, 0));
            Thread.Sleep(3500);
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var zeroThermal);
            Console.WriteLine($"OPTIONAL 0 RPM (0%/0%): live CPU={zeroThermal.CpuRpm} RPM, GPU={zeroThermal.GpuRpm} RPM, CPU temp={zeroThermal.CpuTempC}C");
            Assert.IsTrue(zeroThermal.CpuRpm is < 1500, $"Expected CPU fan decelerating toward 0 RPM, observed {zeroThermal.CpuRpm} RPM.");
        }
        finally
        {
            wmi.SetFanBehavior(0);
            bool restored = NativeEcFanTableController.TryApplyNativeTable(backend, fanIdentity, activeFanm, origTable, out string rErr);
            bool exact = ReadTable132(backend).AsSpan().SequenceEqual(origTable);
            Console.WriteLine($"RESTORE (Software test): ok={restored}, exact132={exact}, detail={rErr}");
            Assert.IsTrue(restored && exact, $"Failed exact 132-byte restoration: {rErr}");
        }
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_Stage11CeilingSweep_AndOemMaxIndependence()
    {
        if (!ShouldRun())
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run live hardware validation.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend, $"Driver unavailable: {CpuDriverRuntime.Status}");
        using var wmi = new WmiController();
        var identity = wmi.GetSystemIdentity();
        string model = identity.Model ?? "";
        Assert.Contains("PHN16S-71", model, $"Expected PHN16S-71, found '{model}'.");
        var fanIdentity = identity;

        Assert.IsTrue(wmi.TryGetPowerProfileWmi(out byte wmiMode), "Could not read WMI power mode.");
        EnsureCooledBelow(backend, wmi, model, 78);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0554, out byte activeFanm, out string fanmErr), fanmErr);
        byte mode = ResolveEffectiveMode(activeFanm, wmiMode);
        int variantBit = ReadVariantBit(backend);
        byte[] origTable = ReadTable132(backend);
        var factory = FactoryFanReference.GetTable(mode, variantBit);
        Console.WriteLine($"LIVE STATE: WMI mode=0x{wmiMode:X2}, EC FANM={activeFanm}, effective table mode=0x{mode:X2}");
        var defaultStages = FanCurveProfile.CreateDefaultNativeStages(factory);

        try
        {
            // Test Stage 11 ceilings at 3000 RPM and 2000 RPM under Custom 100% (5 s each, thermal guarded < 85 C).
            foreach (int ceilingRpm in new[] { 3000, 2000 })
            {
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var preThermal);
                Assert.IsTrue(preThermal.CpuTempC is > 0 and < MaxSafeTempC, $"Aborting ceiling {ceilingRpm}: CPU temp={preThermal.CpuTempC}C");

                // Clamp normal stages to <= ceilingRpm so normal stage targets remain compatible with the ceiling.
                var clampedStages = defaultStages.Select(s => s.Copy()).ToList();
                foreach (var s in clampedStages)
                {
                    s.CpuTargetRpm = Math.Min(s.CpuTargetRpm, ceilingRpm);
                    s.GpuTargetRpm = Math.Min(s.GpuTargetRpm, ceilingRpm);
                }

                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
                    clampedStages, factory, out byte[] customTable, out string? compileErr,
                    customCpuCeilingRpm: ceilingRpm, customGpuCeilingRpm: ceilingRpm), compileErr);
                Assert.AreEqual((ushort)ceilingRpm, BinaryPrimitives.ReadUInt16BigEndian(customTable.AsSpan(127, 2)));
                Assert.AreEqual((ushort)ceilingRpm, BinaryPrimitives.ReadUInt16BigEndian(customTable.AsSpan(129, 2)));

                Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, fanIdentity, activeFanm, customTable, out string err), err);
                Assert.IsTrue(wmi.SetFanControlWmi(2, 100, 100), "Could not set Custom 100%.");
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var postThermal);
                var sweepWait = System.Diagnostics.Stopwatch.StartNew();
                while (sweepWait.Elapsed.TotalSeconds < 8)
                {
                    Thread.Sleep(1000);
                    EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out postThermal);
                    if (postThermal.CpuRpm is > 1500 && sweepWait.Elapsed.TotalSeconds >= 5)
                        break;
                }

                // Verify persistence of Stage 11 bytes + live tachometer response.
                byte[] verifyTable = ReadTable132(backend);
                ushort persistedCpu = BinaryPrimitives.ReadUInt16BigEndian(verifyTable.AsSpan(127, 2));
                ushort persistedGpu = BinaryPrimitives.ReadUInt16BigEndian(verifyTable.AsSpan(129, 2));

                Console.WriteLine($"STAGE 11 CEILING {ceilingRpm} RPM (Custom 100%, 5s): persisted={persistedCpu}/{persistedGpu} RPM, live CPU={postThermal.CpuRpm} RPM, GPU={postThermal.GpuRpm} RPM, CPU temp={postThermal.CpuTempC}C");
                Assert.AreEqual((ushort)ceilingRpm, persistedCpu, "Stage 11 CPU ceiling did not persist.");
                Assert.AreEqual((ushort)ceilingRpm, persistedGpu, "Stage 11 GPU ceiling did not persist.");
                Assert.IsTrue(postThermal.CpuRpm is > 1500 && postThermal.CpuRpm <= ceilingRpm + 500,
                    $"Expected CPU fan near {ceilingRpm} RPM ceiling, observed {postThermal.CpuRpm} RPM.");
            }

            // Verify OEM Max behavior: on PHN16S-71, OEM Max reads the Stage 11 slot (0x087F..0x0882),
            // so PreySense's MainViewModel restores the factory 132-byte table before SetFanBehavior(1)
            // to guarantee OEM Max always retains full maximum cooling!
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, fanIdentity, activeFanm, origTable, out string restoreForMaxErr), restoreForMaxErr);
            Assert.IsTrue(wmi.SetFanBehavior(1), "Could not enter OEM Max.");
            Thread.Sleep(4000);
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var maxThermal);
            Console.WriteLine($"OEM MAX (after factory Stage 11 restore): live CPU={maxThermal.CpuRpm} RPM, GPU={maxThermal.GpuRpm} RPM");
            Assert.IsTrue(maxThermal.CpuRpm is > 2600, $"Expected OEM Max to ramp well above 2000 RPM ceiling after factory restore, observed {maxThermal.CpuRpm} RPM.");
        }
        finally
        {
            wmi.SetFanBehavior(0);
            bool restored = NativeEcFanTableController.TryApplyNativeTable(backend, fanIdentity, activeFanm, origTable, out string rErr);
            bool exact = ReadTable132(backend).AsSpan().SequenceEqual(origTable);
            Console.WriteLine($"RESTORE (Stage 11 test): ok={restored}, exact132={exact}, detail={rErr}");
            Assert.IsTrue(restored && exact, $"Failed exact 132-byte restoration: {rErr}");
        }
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_Stage11ZeroAndSub2000CeilingValidation()
    {
        if (!ShouldRun())
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run live hardware validation.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend, $"Driver unavailable: {CpuDriverRuntime.Status}");
        using var wmi = new WmiController();
        var identity = wmi.GetSystemIdentity();
        string model = identity.Model ?? "";
        Assert.Contains("PHN16S-71", model, $"Expected PHN16S-71, found '{model}'.");

        Assert.IsTrue(wmi.TryGetPowerProfileWmi(out byte wmiMode), "Could not read WMI power mode.");
        EnsureCooledBelow(backend, wmi, model, 78);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0554, out byte activeFanm, out string fanmErr), fanmErr);
        byte mode = ResolveEffectiveMode(activeFanm, wmiMode);
        int variantBit = ReadVariantBit(backend);
        var factory = FactoryFanReference.GetTable(mode, variantBit);
        byte[] origTable = NativeEcFanTableController.EncodeFactoryTable(factory);
        var defaultStages = FanCurveProfile.CreateDefaultNativeStages(factory);
        ushort factoryCpu = BinaryPrimitives.ReadUInt16BigEndian(origTable.AsSpan(127, 2));
        ushort factoryGpu = BinaryPrimitives.ReadUInt16BigEndian(origTable.AsSpan(129, 2));
        Console.WriteLine($"STAGE11_ZERO_BASELINE: WMI=0x{wmiMode:X2}, FANM={activeFanm}, FactorySt11=({factoryCpu}/{factoryGpu})");

        void RunCase(string label, ushort cpuCeil, ushort gpuCeil, int durationSec)
        {
            EnsureCooledBelow(backend, wmi, model, 74);
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var pre);
            Assert.IsTrue(pre.CpuTempC is > 0 and < MaxSafeTempC, $"Abort {label}: pre CPU temp={pre.CpuTempC}C");

            var clampedStages = defaultStages.Select(s => s.Copy()).ToList();
            foreach (var s in clampedStages)
            {
                s.CpuTargetRpm = Math.Min(s.CpuTargetRpm, (int)cpuCeil);
                s.GpuTargetRpm = Math.Min(s.GpuTargetRpm, (int)gpuCeil);
            }

            Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
                clampedStages, factory, out byte[] customTable, out string? encErr,
                customCpuCeilingRpm: cpuCeil, customGpuCeilingRpm: gpuCeil), encErr);
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, activeFanm, customTable, out string err), err);
            Assert.IsTrue(wmi.SetFanControlWmi(2, 100, 100), $"SetFanControlWmi failed for {label}");

            for (int sec = 1; sec <= durationSec; sec++)
            {
                Thread.Sleep(1000);
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var t);
                byte[] cur = ReadTable132(backend);
                ushort pCpu = BinaryPrimitives.ReadUInt16BigEndian(cur.AsSpan(127, 2));
                ushort pGpu = BinaryPrimitives.ReadUInt16BigEndian(cur.AsSpan(129, 2));
                backend.TryReadIteEcXramByte(0x0564, out byte flag0564, out _);
                Console.WriteLine($"  [{label} t={sec}s] persisted=({pCpu}/{pGpu}) live=({t.CpuRpm}/{t.GpuRpm} RPM) temp=({t.CpuTempC}/{t.GpuTempC} C) flag0564=0x{flag0564:X2}");
                if (t.CpuTempC >= MaxSafeTempC || (t.GpuTempC.HasValue && t.GpuTempC.Value >= MaxSafeTempC))
                    Assert.Fail($"Thermal abort during {label} at t={sec}s: CPU={t.CpuTempC}C GPU={t.GpuTempC}C");
            }
        }

        try
        {
            // 1. Both CPU & GPU Stage 11 = 0 RPM (8s to observe full spin-down or sentinel behavior)
            RunCase("BOTH_0", 0, 0, 8);

            // 2. Independent CPU = 0, GPU = 2500
            RunCase("CPU0_GPU2500", 0, 2500, 6);

            // 3. Independent CPU = 2500, GPU = 0
            RunCase("CPU2500_GPU0", 2500, 0, 6);

            // 4. Sub-2000 RPM targets: 1000/1000 and 1500/1500
            RunCase("BOTH_1000", 1000, 1000, 6);
            RunCase("BOTH_1500", 1500, 1500, 6);

            // 5. Exact factory restore + OEM Max check
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, activeFanm, origTable, out string rMaxErr), rMaxErr);
            Assert.IsTrue(wmi.SetFanBehavior(1), "Could not enter OEM Max.");
            Thread.Sleep(5000);
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, model, out var maxT);
            Console.WriteLine($"  [OEM_MAX_AFTER_RESTORE t=5s] live=({maxT.CpuRpm}/{maxT.GpuRpm} RPM) temp=({maxT.CpuTempC}/{maxT.GpuTempC} C)");
            Assert.IsTrue(maxT.CpuRpm > 2400 && maxT.GpuRpm > 2400, $"OEM Max did not ramp after factory restore: CPU={maxT.CpuRpm}, GPU={maxT.GpuRpm}");
        }
        finally
        {
            wmi.SetFanBehavior(0);
            bool restored = NativeEcFanTableController.TryApplyNativeTable(backend, identity, activeFanm, origTable, out string rErr);
            bool exact = ReadTable132(backend).AsSpan().SequenceEqual(origTable);
            Console.WriteLine($"STAGE11_ZERO_FINAL_RESTORE: ok={restored}, exact132={exact}, detail={rErr}");
            Assert.IsTrue(restored && exact, $"Failed exact 132-byte restoration: {rErr}");
        }
    }
}
