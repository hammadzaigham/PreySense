using System.Text;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Bounded, self-restoring physical hardware validation suite for Predator PHN16S-71
/// (ITE IT5570, ZBJ-KQ EC 1.08). Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
/// Verifies all hardware read return values, CPU/GPU thermal telemetry, OEM Auto/Max/WMI Custom 100%,
/// PreySense Hybrid Software Custom 100%, unrounded WMI vs EC RPM agreement, Stage 0 lead-in and
/// above-factory targets, ENEK5130 RGB, and unconditional exact 132-byte factory restoration.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class Phn16s71HardwareValidationTests
{
    private const int MaxSafeCpuC = 95;
    private const int MaxSafeGpuC = 87;

    private readonly record struct EcSnapshot(
        byte Fanm,
        byte Stage,
        byte VariantByte,
        byte Ctmp,
        byte Gtmp,
        byte BoostCpu,
        byte BoostGpu,
        byte Flag0563,
        byte Flag0564,
        int EcCpuRpm,
        int EcGpuRpm,
        int WmiCpuRpm,
        int WmiGpuRpm,
        byte[] Table132);

    private static EcSnapshot CaptureSnapshotChecked(PreySenseDriverBackend backend, WmiController wmi, string model, string context)
    {
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out string d), $"[{context}] FANM read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out d), $"[{context}] Stage read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte variantByte, out d), $"[{context}] 0x054E read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0558, out byte ctmp, out d), $"[{context}] CTMP read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0559, out byte gtmp, out d), $"[{context}] GTMP read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out byte boostCpu, out d), $"[{context}] 0x0549 read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out byte boostGpu, out d), $"[{context}] 0x054A read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0563, out byte flag0563, out d), $"[{context}] 0x0563 read failed: {d}");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0564, out byte flag0564, out d), $"[{context}] 0x0564 read failed: {d}");
        Assert.IsTrue(EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int ecCpu, out int ecGpu), $"[{context}] EC ERAM fan RPM read failed.");
        var wmiSnap = wmi.ReadThermalSensors(includeTemperatures: false, readCpuRpm: true, readGpuRpm: true);
        Assert.IsGreaterThanOrEqualTo(0, wmiSnap.CpuRpm, $"[{context}] WMI CPU RPM read returned invalid {wmiSnap.CpuRpm}.");
        Assert.IsGreaterThanOrEqualTo(0, wmiSnap.GpuRpm, $"[{context}] WMI GPU RPM read returned invalid {wmiSnap.GpuRpm}.");
        byte[] table = new byte[NativeEcFanTableController.TableSizeBytes];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(NativeEcFanTableController.TableBaseAddress, table, out d), $"[{context}] 132-byte table read failed: {d}");
        return new EcSnapshot(
            fanm, stage, variantByte, ctmp, gtmp, boostCpu, boostGpu, flag0563, flag0564,
            ecCpu, ecGpu, wmiSnap.CpuRpm, wmiSnap.GpuRpm, table);
    }

    private static byte FanmToWmiMode(byte fanm) => fanm switch
    {
        0 => 0x05, // Turbo
        1 => 0x04, // Performance
        2 => 0x01, // Balanced
        3 => 0x00, // Quiet
        4 => 0x06, // Eco
        _ => throw new InvalidOperationException($"Unexpected FANM value 0x{fanm:X2}.")
    };

    private static byte WmiModeToFanm(byte wmiMode) => wmiMode switch
    {
        0x05 => 0,
        0x04 => 1,
        0x01 => 2,
        0x00 => 3,
        0x06 => 4,
        _ => throw new ArgumentOutOfRangeException(nameof(wmiMode))
    };

    private static string ModeName(byte wmiMode) => wmiMode switch
    {
        0x00 => "Quiet",
        0x01 => "Balanced",
        0x04 => "Performance",
        0x05 => "Turbo",
        0x06 => "Eco",
        _ => $"0x{wmiMode:X2}"
    };

    private static (int CpuRpm, int GpuRpm, string Hex) DecodeStage(byte[] table132, int stage)
    {
        int off = stage * 11;
        int cpu = (table132[off + 6] << 8) | table132[off + 7];
        int gpu = (table132[off + 8] << 8) | table132[off + 9];
        string hex = BitConverter.ToString(table132, off, 11);
        return (cpu, gpu, hex);
    }

    [TestMethod]
    public void Hardware_Phn16s71_ComprehensiveFanAndRgbValidation()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized, "PreySenseDriverBackend must be initialized.");

        using var wmi = new WmiController();
        var probe = new SystemHardwareDiagnosticsProbe();
        string model = probe.ReadModel();
        string ecVer = probe.ReadEcFirmwareVersion();
        var identity = new FanReferenceIdentity(model, null, ecVer);
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), detail);

        var sb = new StringBuilder();
        void Log(string line)
        {
            string stamped = $"[{DateTime.Now:HH:mm:ss.fff}] {line}";
            Console.WriteLine(stamped);
            sb.AppendLine(stamped);
        }

        var initial = CaptureSnapshotChecked(backend, wmi, model, "INITIAL");
        byte initialWmiMode = FanmToWmiMode(initial.Fanm);
        int variantBit = initial.VariantByte & 1;
        var initialFactory = FactoryFanReference.GetTable(initialWmiMode, variantBit);
        Log($"INITIAL: Model={model} EC={ecVer} Mode={ModeName(initialWmiMode)} (0x{initialWmiMode:X2}) FANM=0x{initial.Fanm:X2} Stage={initial.Stage} 0x054E=0x{initial.VariantByte:X2} (variant={variantBit}) CTMP={initial.Ctmp}C GTMP={initial.Gtmp}C EC=({initial.EcCpuRpm},{initial.EcGpuRpm}) WMI=({initial.WmiCpuRpm},{initial.WmiGpuRpm}) 0x0549={initial.BoostCpu} 0x054A={initial.BoostGpu} 0x0563=0x{initial.Flag0563:X2} 0x0564=0x{initial.Flag0564:X2}");

        void CheckThermalSafety(string phase)
        {
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0558, out byte ctmp, out string d), $"Safety telemetry missing (CTMP) during {phase}: {d}");
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0559, out byte gtmp, out d), $"Safety telemetry missing (GTMP) during {phase}: {d}");
            Assert.IsTrue(ctmp is > 0 and < 125, $"Invalid CPU safety telemetry CTMP={ctmp} during {phase}.");
            if (ctmp >= MaxSafeCpuC)
                Assert.Fail($"Thermal safety abort during {phase}: CTMP={ctmp}C >= {MaxSafeCpuC}C");
            if (gtmp is > 0 and < 125 && gtmp >= MaxSafeGpuC)
                Assert.Fail($"Thermal safety abort during {phase}: GTMP={gtmp}C >= {MaxSafeGpuC}C");
        }

        Exception? testFailure = null;
        try
        {
            // Ensure clean Auto baseline
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to set clean Auto baseline.");
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 0), "Failed to clear 0x0549.");
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 0), "Failed to clear 0x054A.");
            Thread.Sleep(1500);

            // =========================================================================
            // SECTION 1: Performance Modes, Terminal Stage 11, and Unrounded EC vs WMI RPM
            // =========================================================================
            Log("=== SECTION 1: Performance Modes & Terminal Stage 11 ===");
            byte[] modes = [0x06, 0x00, 0x01, 0x04, 0x05]; // Eco, Quiet, Balanced, Performance, Turbo
            string? firstStage11Hex = null;
            var rpmDeltasCpu = new List<int>();
            var rpmDeltasGpu = new List<int>();

            foreach (byte m in modes)
            {
                CheckThermalSafety($"Mode {ModeName(m)}");
                Assert.IsTrue(wmi.SetPowerMode(m), $"SetPowerMode({ModeName(m)}) failed.");
                Thread.Sleep(3000);
                var snap = CaptureSnapshotChecked(backend, wmi, model, $"MODE_{ModeName(m)}");
                Assert.AreEqual(WmiModeToFanm(m), snap.Fanm, $"Expected FANM for {ModeName(m)}.");
                var expectedFactory = FactoryFanReference.GetTable(m, variantBit);
                byte[] expectedBytes = NativeEcFanTableController.EncodeFactoryTable(expectedFactory);
                bool fullMatch = snap.Table132.SequenceEqual(expectedBytes);
                Assert.IsTrue(fullMatch, $"Expected exact 132-byte factory table match in {ModeName(m)}.");

                var st0 = DecodeStage(snap.Table132, 0);
                var st11 = DecodeStage(snap.Table132, 11);
                firstStage11Hex ??= st11.Hex;
                Assert.AreEqual(firstStage11Hex, st11.Hex, $"Terminal Stage 11 differed in {ModeName(m)}.");
                Assert.AreEqual(expectedFactory.MaxCpuRpm, st11.CpuRpm);
                Assert.AreEqual(expectedFactory.MaxGpuRpm, st11.GpuRpm);

                int dCpu = snap.WmiCpuRpm - snap.EcCpuRpm;
                int dGpu = snap.WmiGpuRpm - snap.EcGpuRpm;
                rpmDeltasCpu.Add(Math.Abs(dCpu));
                rpmDeltasGpu.Add(Math.Abs(dGpu));

                Log($"MODE {ModeName(m)} (0x{m:X2}): FANM=0x{snap.Fanm:X2} Stage={snap.Stage} CTMP={snap.Ctmp}C GTMP={snap.Gtmp}C " +
                    $"EC=({snap.EcCpuRpm},{snap.EcGpuRpm}) WMI=({snap.WmiCpuRpm},{snap.WmiGpuRpm}) Delta=({dCpu},{dGpu}) " +
                    $"FactoryExactMatch={fullMatch} Stage0=({st0.CpuRpm}/{st0.GpuRpm}) Stage11=({st11.CpuRpm}/{st11.GpuRpm} [{st11.Hex}])");
            }

            // =========================================================================
            // SECTION 2: OEM Auto vs OEM Max vs OEM WMI Custom 100% vs PreySense Hybrid Software Custom 100%
            // =========================================================================
            Log("=== SECTION 2: OEM Auto vs OEM Max vs OEM WMI Custom 100% vs Hybrid Software Custom 100% ===");
            Assert.IsTrue(wmi.SetPowerMode(0x05), "Failed to enter Turbo mode for Max vs Custom comparison.");
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to set Auto in Turbo.");
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 0));
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 0));
            Thread.Sleep(3000);

            var turboFactory = FactoryFanReference.GetTable(0x05, variantBit);
            byte[] turboFactoryBytes = NativeEcFanTableController.EncodeFactoryTable(turboFactory);
            var autoBefore = CaptureSnapshotChecked(backend, wmi, model, "TURBO_AUTO_BEFORE");
            Assert.IsTrue(autoBefore.Table132.SequenceEqual(turboFactoryBytes), "Turbo Auto baseline must match factory table.");
            Assert.AreEqual(0, autoBefore.BoostCpu);
            Assert.AreEqual(0, autoBefore.BoostGpu);
            Log($"[Turbo] AUTO_BEFORE: FANM=0x{autoBefore.Fanm:X2} Stage={autoBefore.Stage} EC=({autoBefore.EcCpuRpm},{autoBefore.EcGpuRpm}) WMI=({autoBefore.WmiCpuRpm},{autoBefore.WmiGpuRpm}) 0x0549={autoBefore.BoostCpu} 0x054A={autoBefore.BoostGpu} 0x0563=0x{autoBefore.Flag0563:X2} 0x0564=0x{autoBefore.Flag0564:X2}");

            // 2A) OEM Max
            Assert.IsTrue(wmi.SetFanControl(1, 1), "OEM Max WMI command failed.");
            int maxPeakEcCpu = 0, maxPeakEcGpu = 0;
            EcSnapshot maxLast = autoBefore;
            for (int i = 1; i <= 7; i++)
            {
                Thread.Sleep(1000);
                CheckThermalSafety($"OEM Max t={i}s");
                maxLast = CaptureSnapshotChecked(backend, wmi, model, $"OEM_MAX_T{i}");
                maxPeakEcCpu = Math.Max(maxPeakEcCpu, maxLast.EcCpuRpm);
                maxPeakEcGpu = Math.Max(maxPeakEcGpu, maxLast.EcGpuRpm);
            }
            Assert.IsTrue(maxLast.Table132.SequenceEqual(autoBefore.Table132), "OEM Max must not mutate the active 132-byte table.");
            Assert.AreEqual(100, maxLast.BoostCpu, "Expected 0x0549=100 in OEM Max on PHN16S-71.");
            Assert.AreEqual(100, maxLast.BoostGpu, "Expected 0x054A=100 in OEM Max on PHN16S-71.");
            Assert.AreEqual(0x30, maxLast.Flag0564 & 0x30, $"Expected custom/max flags 0x30 set in 0x0564, got 0x{maxLast.Flag0564:X2}.");
            Log($"[Turbo] OEM_MAX (7s): PeakEC=({maxPeakEcCpu},{maxPeakEcGpu}) FinalEC=({maxLast.EcCpuRpm},{maxLast.EcGpuRpm}) FinalWMI=({maxLast.WmiCpuRpm},{maxLast.WmiGpuRpm}) 0x0549={maxLast.BoostCpu} 0x054A={maxLast.BoostGpu} 0x0563=0x{maxLast.Flag0563:X2} 0x0564=0x{maxLast.Flag0564:X2} TableUnchanged=True");

            // Return to Auto — EC clears 0x0564 bits 4..5 (0x30) to disable boost while 0x0549/0x054A retain inert last values.
            Assert.IsTrue(wmi.SetFanControl(0));
            Thread.Sleep(2500);
            var autoAfterMax = CaptureSnapshotChecked(backend, wmi, model, "TURBO_AUTO_AFTER_MAX");
            Assert.AreEqual(0, autoAfterMax.Flag0564 & 0x30, $"Expected Auto to clear 0x0564 boost bits, got 0x{autoAfterMax.Flag0564:X2}.");
            Assert.IsTrue(autoAfterMax.Table132.SequenceEqual(autoBefore.Table132), "Auto after Max must preserve factory table.");
            Log($"[Turbo] AUTO_AFTER_MAX: EC=({autoAfterMax.EcCpuRpm},{autoAfterMax.EcGpuRpm}) WMI=({autoAfterMax.WmiCpuRpm},{autoAfterMax.WmiGpuRpm}) 0x0549={autoAfterMax.BoostCpu}(inert) 0x054A={autoAfterMax.BoostGpu}(inert) 0x0564=0x{autoAfterMax.Flag0564:X2}");

            // 2B) OEM WMI Custom 100% (WmiController.SetFanControl(2, 100, 100))
            Assert.IsTrue(wmi.SetFanControl(2, 100, 100), "OEM WMI Custom 100% command failed.");
            int wmiCustPeakCpu = 0, wmiCustPeakGpu = 0;
            EcSnapshot wmiCustLast = autoBefore;
            for (int i = 1; i <= 7; i++)
            {
                Thread.Sleep(1000);
                CheckThermalSafety($"OEM WMI Custom 100% t={i}s");
                wmiCustLast = CaptureSnapshotChecked(backend, wmi, model, $"OEM_WMI_CUSTOM100_T{i}");
                wmiCustPeakCpu = Math.Max(wmiCustPeakCpu, wmiCustLast.EcCpuRpm);
                wmiCustPeakGpu = Math.Max(wmiCustPeakGpu, wmiCustLast.EcGpuRpm);
            }
            Assert.IsTrue(wmiCustLast.Table132.SequenceEqual(autoBefore.Table132), "OEM WMI Custom 100% must not mutate the active 132-byte table.");
            Assert.AreEqual(100, wmiCustLast.BoostCpu);
            Assert.AreEqual(100, wmiCustLast.BoostGpu);
            Assert.AreEqual(0x30, wmiCustLast.Flag0564 & 0x30);
            Log($"[Turbo] OEM_WMI_CUSTOM_100 (7s): PeakEC=({wmiCustPeakCpu},{wmiCustPeakGpu}) FinalEC=({wmiCustLast.EcCpuRpm},{wmiCustLast.EcGpuRpm}) FinalWMI=({wmiCustLast.WmiCpuRpm},{wmiCustLast.WmiGpuRpm}) 0x0549={wmiCustLast.BoostCpu} 0x054A={wmiCustLast.BoostGpu} 0x0563=0x{wmiCustLast.Flag0563:X2} 0x0564=0x{wmiCustLast.Flag0564:X2} TableUnchanged=True");

            // Return to Auto before testing Hybrid Software Custom 100%
            Assert.IsTrue(wmi.SetFanControl(0));
            Thread.Sleep(2500);

            // 2C) PreySense Hybrid Software Custom 100% (0-RPM baseline table on stages 0..10 + WMI Custom init SetFanControl(2, 0, 0) + Direct EC 0x0549=100, 0x054A=100)
            byte[] zeroBaseline = NativeEcFanTableController.BuildAbsoluteHybridBaseline(turboFactory);
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, autoBefore.Fanm, zeroBaseline, out detail), $"Hybrid baseline apply failed: {detail}");
            Assert.IsTrue(wmi.SetFanControl(2, 0, 0), "WMI Custom init SetFanControl(2, 0, 0) failed for hybrid software path.");
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0564, out byte hybridFlags, out detail), detail);
            Assert.AreEqual(0x30, hybridFlags & 0x30, $"Expected 0x0564 bits 4..5 set for hybrid custom, got 0x{hybridFlags:X2}.");
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 100), "Hybrid direct EC 0x0549=100 failed.");
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 100), "Hybrid direct EC 0x054A=100 failed.");
            int hybridPeakCpu = 0, hybridPeakGpu = 0;
            EcSnapshot hybridLast = autoBefore;
            for (int i = 1; i <= 18; i++)
            {
                Thread.Sleep(1000);
                CheckThermalSafety($"Hybrid Software Custom 100% t={i}s");
                hybridLast = CaptureSnapshotChecked(backend, wmi, model, $"HYBRID_SW_CUSTOM100_T{i}");
                hybridPeakCpu = Math.Max(hybridPeakCpu, hybridLast.EcCpuRpm);
                hybridPeakGpu = Math.Max(hybridPeakGpu, hybridLast.EcGpuRpm);
                if (hybridPeakCpu >= 5800 && hybridPeakGpu >= 5800) break;
            }
            Assert.IsTrue(hybridLast.Table132.AsSpan(11 * 11, 11).SequenceEqual(turboFactoryBytes.AsSpan(11 * 11, 11)), "Hybrid Software Custom 100% must leave Stage 11 untouched.");
            Assert.AreEqual(100, hybridLast.BoostCpu);
            Assert.AreEqual(100, hybridLast.BoostGpu);
            Assert.IsGreaterThan(4500, hybridPeakCpu, "Expected Hybrid Software Custom 100% CPU fan to reach high speed (>4500 RPM).");
            Assert.IsGreaterThan(4500, hybridPeakGpu, "Expected Hybrid Software Custom 100% GPU fan to reach high speed (>4500 RPM).");
            Log($"[Turbo] HYBRID_SOFTWARE_CUSTOM_100: PeakEC=({hybridPeakCpu},{hybridPeakGpu}) FinalEC=({hybridLast.EcCpuRpm},{hybridLast.EcGpuRpm}) FinalWMI=({hybridLast.WmiCpuRpm},{hybridLast.WmiGpuRpm}) 0x0549={hybridLast.BoostCpu} 0x054A={hybridLast.BoostGpu} 0x0563=0x{hybridLast.Flag0563:X2} 0x0564=0x{hybridLast.Flag0564:X2} Stage11Unchanged=True");

            // Restore Turbo factory + Auto
            Assert.IsTrue(wmi.SetFanControl(0));
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 0));
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 0));
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, turboFactory, out detail), $"Turbo factory restore failed: {detail}");
            Thread.Sleep(2000);

            // =========================================================================
            // SECTION 3: Lead-In (Stage 0) Edit & Above-Factory Target + Exact Restoration
            // =========================================================================
            Log("=== SECTION 3: Lead-In Stage 0 & Above-Factory Target Validation ===");
            Assert.IsTrue(wmi.SetPowerMode(0x01), "Failed to enter Balanced for Stage 0 test.");
            Assert.IsTrue(wmi.SetFanControl(0));
            Thread.Sleep(2500);
            var balFactory = FactoryFanReference.GetTable(0x01, variantBit);
            byte[] balFactoryBytes = NativeEcFanTableController.EncodeFactoryTable(balFactory);
            var beforeLeadIn = CaptureSnapshotChecked(backend, wmi, model, "LEADIN_BEFORE");
            Assert.IsTrue(beforeLeadIn.Table132.SequenceEqual(balFactoryBytes), "Balanced baseline must match factory table.");

            byte[] customTable = (byte[])balFactoryBytes.Clone();
            int leadInCpu = 2800, leadInGpu = 2600;
            customTable[6] = (byte)(leadInCpu >> 8);
            customTable[7] = (byte)(leadInCpu & 0xFF);
            customTable[8] = (byte)(leadInGpu >> 8);
            customTable[9] = (byte)(leadInGpu & 0xFF);
            customTable[1] = 0xFF;
            for (int s = 1; s <= 10; s++)
            {
                int off = s * 11;
                int origCpu = (customTable[off + 6] << 8) | customTable[off + 7];
                int origGpu = (customTable[off + 8] << 8) | customTable[off + 9];
                int newCpu = s == 10 ? Math.Min(balFactory.MaxCpuRpm, Math.Max(origCpu + 500, 5200)) : Math.Max(origCpu, leadInCpu);
                int newGpu = s == 10 ? Math.Min(balFactory.MaxGpuRpm, Math.Max(origGpu + 500, 5000)) : Math.Max(origGpu, leadInGpu);
                customTable[off + 6] = (byte)(newCpu >> 8);
                customTable[off + 7] = (byte)(newCpu & 0xFF);
                customTable[off + 8] = (byte)(newGpu >> 8);
                customTable[off + 9] = (byte)(newGpu & 0xFF);
                customTable[off + 1] = 0xFF;
            }

            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, beforeLeadIn.Fanm, customTable, out detail), detail);
            Thread.Sleep(4000);
            var afterLeadIn = CaptureSnapshotChecked(backend, wmi, model, "LEADIN_APPLIED");
            var appliedSt0 = DecodeStage(afterLeadIn.Table132, 0);
            var appliedSt10 = DecodeStage(afterLeadIn.Table132, 10);
            Assert.AreEqual(leadInCpu, appliedSt0.CpuRpm);
            Assert.AreEqual(leadInGpu, appliedSt0.GpuRpm);
            Assert.IsTrue(afterLeadIn.Table132.AsSpan(11 * 11, 11).SequenceEqual(balFactoryBytes.AsSpan(11 * 11, 11)), "Stage 11 must remain byte-identical.");
            Log($"LEADIN_APPLIED (4s): Stage={afterLeadIn.Stage} EC=({afterLeadIn.EcCpuRpm},{afterLeadIn.EcGpuRpm}) WMI=({afterLeadIn.WmiCpuRpm},{afterLeadIn.WmiGpuRpm}) Stage0=({appliedSt0.CpuRpm}/{appliedSt0.GpuRpm}) Stage10=({appliedSt10.CpuRpm}/{appliedSt10.GpuRpm}) Stage11Unchanged=True");

            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, balFactory, out detail), detail);
            Thread.Sleep(1500);
            var afterRestore = CaptureSnapshotChecked(backend, wmi, model, "LEADIN_RESTORED");
            Assert.IsTrue(afterRestore.Table132.SequenceEqual(balFactoryBytes), "Expected exact 132-byte factory table restoration.");
            Log($"LEADIN_RESTORED: Exact132ByteMatch=True EC=({afterRestore.EcCpuRpm},{afterRestore.EcGpuRpm})");

            // =========================================================================
            // SECTION 4: Live ENEK5130 Descriptor-Validated RGB & Backlight Timeout Check
            // =========================================================================
            Log("=== SECTION 4: Live PHN16S-71 ENEK5130 RGB & Backlight Check ===");
            using var enek = new EnekRgbClient();
            using var ecHid = new AcerEcHidBacklight();
            bool hasOrigHid = ecHid.TryGet(out var origHid);
            Assert.IsTrue(enek.IsAvailable, "Descriptor-validated EnekRgbClient must remain available on PHN16S-71.");
            bool staticOk = enek.SetZoneColors(
                [System.Drawing.Color.Cyan, System.Drawing.Color.Cyan, System.Drawing.Color.Cyan, System.Drawing.Color.Cyan], 75);
            Thread.Sleep(150);
            bool dynamicOk = enek.SetDynamicEffect(1, System.Drawing.Color.FromArgb(0, 180, 255), 75, 5, 1);
            Thread.Sleep(150);
            bool logoOk = enek.SetLogoLighting(1, System.Drawing.Color.Cyan, 75, 3);
            if (hasOrigHid)
                Assert.IsTrue(ecHid.TrySet(origHid.Brightness, origHid.TimeoutSeconds), "Failed to restore original EC HID backlight.");
            Log($"RGB_CHECK: EnekAvailable={enek.IsAvailable} StaticOk={staticOk} DynamicOk={dynamicOk} LogoOk={logoOk} OrigEcHid=(ok={hasOrigHid}, bri={origHid.Brightness}, to={origHid.TimeoutSeconds}s)");
            Assert.IsTrue(staticOk && dynamicOk && logoOk, "All ENEK5130 RGB operations must succeed on PHN16S-71.");

            Log($"UNROUNDED_RPM_DELTA_SUMMARY: MaxAbsCpuDelta={rpmDeltasCpu.Max()} MaxAbsGpuDelta={rpmDeltasGpu.Max()}");
        }
        catch (Exception ex)
        {
            testFailure = ex;
            throw;
        }
        finally
        {
            // Unconditional restoration — any restoration failure MUST fail the test (never silently pass).
            Exception? restoreFailure = null;
            try
            {
                bool autoOk = wmi.SetFanControl(0);
                bool b1Ok = backend.WritePhysicalByte(0xFE800549, 0);
                bool b2Ok = backend.WritePhysicalByte(0xFE80054A, 0);
                bool modeOk = wmi.SetPowerMode(initialWmiMode);
                Thread.Sleep(1500);
                bool tableOk = NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, initialFactory, out string restoreDetail);
                var finalSnap = CaptureSnapshotChecked(backend, wmi, model, "FINAL_RESTORE");
                bool exactFactory = finalSnap.Table132.SequenceEqual(NativeEcFanTableController.EncodeFactoryTable(initialFactory));
                Log($"FINAL_RESTORE: Mode={ModeName(FanmToWmiMode(finalSnap.Fanm))} FANM=0x{finalSnap.Fanm:X2} EC=({finalSnap.EcCpuRpm},{finalSnap.EcGpuRpm}) WMI=({finalSnap.WmiCpuRpm},{finalSnap.WmiGpuRpm}) 0x0549={finalSnap.BoostCpu} 0x054A={finalSnap.BoostGpu} ExactFactoryMatch={exactFactory}");
                if (!autoOk || !b1Ok || !b2Ok || !modeOk || !tableOk || !exactFactory || finalSnap.BoostCpu != 0 || finalSnap.BoostGpu != 0)
                    restoreFailure = new InvalidOperationException($"Final hardware restoration incomplete (auto={autoOk}, b1={b1Ok}, b2={b2Ok}, mode={modeOk}, table={tableOk} '{restoreDetail}', exactFactory={exactFactory}, boost={finalSnap.BoostCpu}/{finalSnap.BoostGpu}).");
            }
            catch (Exception ex)
            {
                Log($"FINAL_RESTORE_ERROR: {ex.Message}");
                restoreFailure = ex;
            }
            finally
            {
                string outPath = Path.Combine(Path.GetTempPath(), "phn16s71-validation-run.txt");
                File.WriteAllText(outPath, sb.ToString());
            }

            if (restoreFailure is not null && testFailure is null)
                throw restoreFailure;
        }
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_Phn16s71_Stage11CustomCeilingValidation()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var probe = new SystemHardwareDiagnosticsProbe();
        string model = probe.ReadModel() ?? string.Empty;
        if (!model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase))
            Assert.Inconclusive($"Skipping PHN16S-71 hardware test on '{model}'.");

        var backend = CpuDriverRuntime.Backend;
        if (backend is null || !backend.IsInitialized)
            Assert.Inconclusive($"PreySense driver unavailable: {CpuDriverRuntime.Status}");

        using var wmi = new WmiController();
        Assert.IsTrue(wmi.TryGetPowerStatus(out bool onAc, out _) && onAc, "Must be on AC power for live Stage 11 validation.");

        var log = new List<string>();
        void Log(string line)
        {
            string entry = $"[{DateTime.Now:HH:mm:ss.fff}] {line}";
            log.Add(entry);
            Console.WriteLine(entry);
        }

        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte variantRaw, out string vDetail), vDetail);
        int variantBit = variantRaw & 0x01;
        Assert.IsTrue(wmi.BothFansReadBackAuto(), "Start the Stage 11 test in OEM Auto.");
        var initialSnap = CaptureSnapshotChecked(backend, wmi, model, "ST11_INITIAL");
        byte initialWmiMode = FanmToWmiMode(initialSnap.Fanm);
        CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(FactoryFanReference.GetTable(initialWmiMode, variantBit)),
            initialSnap.Table132, "Start with the exact factory table for the original mode.");
        var balFactory = FactoryFanReference.GetTable(0x01, variantBit);
        byte[] balFactoryBytes = NativeEcFanTableController.EncodeFactoryTable(balFactory);
        Exception? testFailure = null;

        try
        {
            Assert.IsTrue(wmi.SetFanControl(0), "Failed to set Auto before Stage 11 test.");
            Assert.IsTrue(wmi.SetPowerMode(0x01), "Failed to set Balanced mode.");
            Thread.Sleep(2000);

            var baseline = CaptureSnapshotChecked(backend, wmi, model, "ST11_BASELINE");
            Assert.IsTrue(baseline.Table132.SequenceEqual(balFactoryBytes), "Balanced table did not match factory baseline.");
            var baseSt11 = DecodeStage(baseline.Table132, 11);
            Log($"ST11_BASELINE: Stage11=({baseSt11.CpuRpm}/{baseSt11.GpuRpm}) EC=({baseline.EcCpuRpm},{baseline.EcGpuRpm}) Temp=({baseline.Ctmp},{baseline.Gtmp})");

            // Apply Stage 11 CPU/GPU RPM ceiling bytes (4500/4500 RPM) via NativeEcFanTableController so ownership is tracked.
            const ushort testCeiling = 4500;
            byte[] payload = [(byte)(testCeiling >> 8), (byte)(testCeiling & 0xFF), (byte)(testCeiling >> 8), (byte)(testCeiling & 0xFF)];
            var expected = baseline.Table132.ToArray();
            payload.CopyTo(expected, NativeEcFanTableController.TerminalRpmCeilingOffset);
            var stage11Identity = new FanReferenceIdentity(model, probe.ReadBiosVersion(), probe.ReadEcFirmwareVersion());
            bool wrote = NativeEcFanTableController.TryApplyNativeTable(backend, stage11Identity, baseline.Fanm, expected, out string writeDetail);
            Log($"ST11_WRITE: Wrote={wrote} Detail='{writeDetail}' Target={testCeiling}/{testCeiling}");
            Assert.IsTrue(wrote, $"Stage 11 RPM ceiling write failed: {writeDetail}");

            var afterWrite = CaptureSnapshotChecked(backend, wmi, model, "ST11_AFTER_WRITE");
            CollectionAssert.AreEqual(expected, afterWrite.Table132, "Write must alter only the four RPM bytes.");
            var modSt11 = DecodeStage(afterWrite.Table132, 11);
            Log($"ST11_READBACK: Stage11=({modSt11.CpuRpm}/{modSt11.GpuRpm}) Raw={Convert.ToHexString(afterWrite.Table132.AsSpan(121, 11))}");
            Assert.AreEqual(testCeiling, modSt11.CpuRpm, "Stage 11 CPU ceiling did not read back 4500 RPM.");
            Assert.AreEqual(testCeiling, modSt11.GpuRpm, "Stage 11 GPU ceiling did not read back 4500 RPM.");

            // Apply WMI Custom 100% and observe whether EC stabilizes near 4500/4500 RPM instead of 6000+ RPM.
            Assert.IsTrue(wmi.SetFanControl(2, 100, 100), "Failed to apply WMI Custom 100%.");
            int peakCpu = 0, peakGpu = 0, lastCpu = 0, lastGpu = 0;
            for (int sec = 1; sec <= 6; sec++)
            {
                Thread.Sleep(1000);
                var s = CaptureSnapshotChecked(backend, wmi, model, $"ST11_CUSTOM100_{sec}s");
                peakCpu = Math.Max(peakCpu, s.EcCpuRpm);
                peakGpu = Math.Max(peakGpu, s.EcGpuRpm);
                lastCpu = s.EcCpuRpm;
                lastGpu = s.EcGpuRpm;
                var curSt11 = DecodeStage(s.Table132, 11);
                Log($"ST11_CUSTOM100_{sec}s: EC=({s.EcCpuRpm},{s.EcGpuRpm}) 0x0549={s.BoostCpu} 0x054A={s.BoostGpu} 0x0564=0x{s.Flag0564:X2} Stage11=({curSt11.CpuRpm}/{curSt11.GpuRpm})");
                Assert.AreEqual(testCeiling, curSt11.CpuRpm, "Stage 11 CPU ceiling did not persist during Custom 100%.");
                Assert.AreEqual(testCeiling, curSt11.GpuRpm, "Stage 11 GPU ceiling did not persist during Custom 100%.");
            }
            Log($"ST11_SUMMARY: Ceiling={testCeiling}/{testCeiling} PeakEC=({peakCpu},{peakGpu}) FinalEC=({lastCpu},{lastGpu})");
        }
        catch (Exception ex)
        {
            testFailure = ex;
            throw;
        }
        finally
        {
            Exception? restoreFailure = null;
            try
            {
                bool autoOk = wmi.SetFanControl(0);
                bool restoreSt11Ok = NativeEcFanTableController.TryRestoreFactoryTable(backend,
                    new FanReferenceIdentity(model, probe.ReadBiosVersion(), probe.ReadEcFirmwareVersion()),
                    balFactory, out string st11Detail);
                bool b1Ok = backend.WritePhysicalByte(0xFE800549, 0);
                bool b2Ok = backend.WritePhysicalByte(0xFE80054A, 0);
                bool modeOk = wmi.SetPowerMode(initialWmiMode);
                Thread.Sleep(1500);
                var finalSnap = CaptureSnapshotChecked(backend, wmi, model, "ST11_FINAL_RESTORE");
                var restoredSt11 = DecodeStage(finalSnap.Table132, 11);
                bool exactSt11 = finalSnap.Fanm == initialSnap.Fanm && finalSnap.Table132.AsSpan().SequenceEqual(initialSnap.Table132);
                Log($"ST11_FINAL_RESTORE: Auto={autoOk} RestoreSt11={restoreSt11Ok} ('{st11Detail}') Stage11=({restoredSt11.CpuRpm}/{restoredSt11.GpuRpm}) ExactSt11={exactSt11}");
                if (!autoOk || !restoreSt11Ok || !b1Ok || !b2Ok || !modeOk || !exactSt11)
                    restoreFailure = new InvalidOperationException($"Stage 11 restore incomplete (auto={autoOk}, st11={restoreSt11Ok}, exact={exactSt11}).");
            }
            catch (Exception ex)
            {
                restoreFailure = ex;
            }
            finally
            {
                string outPath = Path.Combine(Path.GetTempPath(), "phn16s71-stage11-ceiling-run.txt");
                File.WriteAllLines(outPath, log);
                Console.WriteLine($"Stage 11 log written to {outPath}");
            }

            if (testFailure is null && restoreFailure is not null)
                throw restoreFailure;
        }
    }
}
