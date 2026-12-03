using System.Text;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

/// <summary>
/// Bounded, self-restoring physical hardware validation suite for Predator PHN16S-71
/// (ITE IT5570, ZBJ-KQ EC 1.08). Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
/// Captures read-only EC state before, during, and after transitions and restores the
/// original operating mode, fan behavior, direct boost bytes, and factory table on exit.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class Phn16s71HardwareValidationTests
{
    private const int MaxSafeCpuC = 95;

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

    private static EcSnapshot CaptureSnapshot(PreySenseDriverBackend backend, WmiController wmi, string model)
    {
        backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out _);
        backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out _);
        backend.TryReadIteEcXramByte(0x054E, out byte variantByte, out _);
        backend.TryReadIteEcXramByte(0x0558, out byte ctmp, out _);
        backend.TryReadIteEcXramByte(0x0559, out byte gtmp, out _);
        backend.TryReadIteEcXramByte(0x0549, out byte boostCpu, out _);
        backend.TryReadIteEcXramByte(0x054A, out byte boostGpu, out _);
        backend.TryReadIteEcXramByte(0x0563, out byte flag0563, out _);
        backend.TryReadIteEcXramByte(0x0564, out byte flag0564, out _);
        EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int ecCpu, out int ecGpu);
        var wmiSnap = wmi.ReadThermalSensors(includeTemperatures: false, readCpuRpm: true, readGpuRpm: true);
        byte[] table = new byte[NativeEcFanTableController.TableSizeBytes];
        backend.TryReadIteEcXramBytes(NativeEcFanTableController.TableBaseAddress, table, out _);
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
        _ => 0x01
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

        var initial = CaptureSnapshot(backend, wmi, model);
        byte initialWmiMode = FanmToWmiMode(initial.Fanm);
        int variantBit = initial.VariantByte & 1;
        var initialFactory = FactoryFanReference.GetTable(initialWmiMode, variantBit);
        Log($"INITIAL: Model={model} EC={ecVer} Mode={ModeName(initialWmiMode)} (0x{initialWmiMode:X2}) FANM=0x{initial.Fanm:X2} Stage={initial.Stage} 0x054E=0x{initial.VariantByte:X2} (variant={variantBit}) CTMP={initial.Ctmp}C GTMP={initial.Gtmp}C EC=({initial.EcCpuRpm},{initial.EcGpuRpm}) WMI=({initial.WmiCpuRpm},{initial.WmiGpuRpm}) 0x0549={initial.BoostCpu} 0x054A={initial.BoostGpu} 0x0563=0x{initial.Flag0563:X2} 0x0564=0x{initial.Flag0564:X2}");

        void AbortIfHot(string phase)
        {
            if (backend.TryReadIteEcXramByte(0x0558, out byte ctmp, out _) && ctmp is > 0 and < 125 && ctmp >= MaxSafeCpuC)
                Assert.Fail($"Thermal safety abort during {phase}: CTMP={ctmp}C >= {MaxSafeCpuC}C");
        }

        try
        {
            // Ensure clean Auto baseline
            wmi.SetFanControl(0);
            backend.WritePhysicalByte(0xFE800549, 0);
            backend.WritePhysicalByte(0xFE80054A, 0);
            Thread.Sleep(1500);

            // =========================================================================
            // SECTION 1: Performance Modes, Terminal Stage 11, and EC vs WMI RPM Agreement
            // =========================================================================
            Log("=== SECTION 1: Performance Modes & Terminal Stage 11 ===");
            byte[] modes = [0x06, 0x00, 0x01, 0x04, 0x05]; // Eco, Quiet, Balanced, Performance, Turbo
            var stage11ByMode = new Dictionary<byte, (int Cpu, int Gpu, string Hex)>();
            var rpmDeltasCpu = new List<int>();
            var rpmDeltasGpu = new List<int>();

            foreach (byte m in modes)
            {
                AbortIfHot($"Mode {ModeName(m)}");
                bool setOk = wmi.SetPowerMode(m);
                Thread.Sleep(3000);
                var snap = CaptureSnapshot(backend, wmi, model);
                var expectedFactory = FactoryFanReference.GetTable(m, variantBit);
                byte[] expectedBytes = NativeEcFanTableController.EncodeFactoryTable(expectedFactory);
                bool fullMatch = snap.Table132.SequenceEqual(expectedBytes);
                var st0 = DecodeStage(snap.Table132, 0);
                var st11 = DecodeStage(snap.Table132, 11);
                stage11ByMode[m] = st11;
                int dCpu = snap.WmiCpuRpm - snap.EcCpuRpm;
                int dGpu = snap.WmiGpuRpm - snap.EcGpuRpm;
                rpmDeltasCpu.Add(Math.Abs(dCpu));
                rpmDeltasGpu.Add(Math.Abs(dGpu));

                Log($"MODE {ModeName(m)} (0x{m:X2}) setOk={setOk}: FANM=0x{snap.Fanm:X2} Stage={snap.Stage} CTMP={snap.Ctmp}C GTMP={snap.Gtmp}C " +
                    $"EC=({snap.EcCpuRpm},{snap.EcGpuRpm}) WMI=({snap.WmiCpuRpm},{snap.WmiGpuRpm}) Delta=({dCpu},{dGpu}) " +
                    $"FactoryExactMatch={fullMatch} Stage0=({st0.CpuRpm}/{st0.GpuRpm}) Stage11=({st11.CpuRpm}/{st11.GpuRpm} [{st11.Hex}])");
            }

            // =========================================================================
            // SECTION 2: OEM Auto vs OEM Max vs Software Custom 100% (in Balanced & Turbo)
            // =========================================================================
            Log("=== SECTION 2: OEM Auto vs OEM Max vs Software Custom 100% ===");
            foreach (byte testMode in new byte[] { 0x01, 0x05 }) // Balanced, Turbo
            {
                AbortIfHot($"MaxVsCustom {ModeName(testMode)}");
                wmi.SetPowerMode(testMode);
                wmi.SetFanControl(0);
                backend.WritePhysicalByte(0xFE800549, 0);
                backend.WritePhysicalByte(0xFE80054A, 0);
                Thread.Sleep(3000);

                var autoBefore = CaptureSnapshot(backend, wmi, model);
                var autoSt11 = DecodeStage(autoBefore.Table132, 11);
                Log($"[{ModeName(testMode)}] AUTO_BEFORE: FANM=0x{autoBefore.Fanm:X2} Stage={autoBefore.Stage} EC=({autoBefore.EcCpuRpm},{autoBefore.EcGpuRpm}) WMI=({autoBefore.WmiCpuRpm},{autoBefore.WmiGpuRpm}) 0x0549={autoBefore.BoostCpu} 0x054A={autoBefore.BoostGpu} 0x0563=0x{autoBefore.Flag0563:X2} 0x0564=0x{autoBefore.Flag0564:X2} Stage11={autoSt11.Hex}");

                // OEM Max
                bool maxOk = wmi.SetFanControl(1, 1);
                int maxPeakEcCpu = 0, maxPeakEcGpu = 0, maxPeakWmiCpu = 0, maxPeakWmiGpu = 0;
                EcSnapshot maxLast = autoBefore;
                for (int i = 1; i <= 7; i++)
                {
                    Thread.Sleep(1000);
                    AbortIfHot($"OEM Max {ModeName(testMode)} t={i}s");
                    maxLast = CaptureSnapshot(backend, wmi, model);
                    maxPeakEcCpu = Math.Max(maxPeakEcCpu, maxLast.EcCpuRpm);
                    maxPeakEcGpu = Math.Max(maxPeakEcGpu, maxLast.EcGpuRpm);
                    maxPeakWmiCpu = Math.Max(maxPeakWmiCpu, maxLast.WmiCpuRpm);
                    maxPeakWmiGpu = Math.Max(maxPeakWmiGpu, maxLast.WmiGpuRpm);
                }
                bool maxTableUnchanged = maxLast.Table132.SequenceEqual(autoBefore.Table132);
                bool maxStage11Unchanged = maxLast.Table132.AsSpan(11 * 11, 11).SequenceEqual(autoBefore.Table132.AsSpan(11 * 11, 11));
                Log($"[{ModeName(testMode)}] OEM_MAX (setOk={maxOk}, 7s): FANM=0x{maxLast.Fanm:X2} Stage={maxLast.Stage} PeakEC=({maxPeakEcCpu},{maxPeakEcGpu}) FinalEC=({maxLast.EcCpuRpm},{maxLast.EcGpuRpm}) PeakWMI=({maxPeakWmiCpu},{maxPeakWmiGpu}) FinalWMI=({maxLast.WmiCpuRpm},{maxLast.WmiGpuRpm}) 0x0549={maxLast.BoostCpu} 0x054A={maxLast.BoostGpu} 0x0563=0x{maxLast.Flag0563:X2} 0x0564=0x{maxLast.Flag0564:X2} TableUnchanged={maxTableUnchanged} Stage11Unchanged={maxStage11Unchanged}");

                // Return to Auto
                wmi.SetFanControl(0);
                Thread.Sleep(3000);
                var autoAfterMax = CaptureSnapshot(backend, wmi, model);
                Log($"[{ModeName(testMode)}] AUTO_AFTER_MAX: FANM=0x{autoAfterMax.Fanm:X2} Stage={autoAfterMax.Stage} EC=({autoAfterMax.EcCpuRpm},{autoAfterMax.EcGpuRpm}) 0x0563=0x{autoAfterMax.Flag0563:X2} 0x0564=0x{autoAfterMax.Flag0564:X2} TableMatchesAutoBefore={autoAfterMax.Table132.SequenceEqual(autoBefore.Table132)}");

                // Software Custom 100% (WMI Custom behavior + 100/100)
                bool custOk = wmi.SetFanControl(2, 100, 100);
                int custPeakEcCpu = 0, custPeakEcGpu = 0, custPeakWmiCpu = 0, custPeakWmiGpu = 0;
                EcSnapshot custLast = autoBefore;
                for (int i = 1; i <= 7; i++)
                {
                    Thread.Sleep(1000);
                    AbortIfHot($"Custom100 {ModeName(testMode)} t={i}s");
                    custLast = CaptureSnapshot(backend, wmi, model);
                    custPeakEcCpu = Math.Max(custPeakEcCpu, custLast.EcCpuRpm);
                    custPeakEcGpu = Math.Max(custPeakEcGpu, custLast.EcGpuRpm);
                    custPeakWmiCpu = Math.Max(custPeakWmiCpu, custLast.WmiCpuRpm);
                    custPeakWmiGpu = Math.Max(custPeakWmiGpu, custLast.WmiGpuRpm);
                }
                bool custTableUnchanged = custLast.Table132.SequenceEqual(autoBefore.Table132);
                bool custStage11Unchanged = custLast.Table132.AsSpan(11 * 11, 11).SequenceEqual(autoBefore.Table132.AsSpan(11 * 11, 11));
                Log($"[{ModeName(testMode)}] CUSTOM_100 (setOk={custOk}, 7s): FANM=0x{custLast.Fanm:X2} Stage={custLast.Stage} PeakEC=({custPeakEcCpu},{custPeakEcGpu}) FinalEC=({custLast.EcCpuRpm},{custLast.EcGpuRpm}) PeakWMI=({custPeakWmiCpu},{custPeakWmiGpu}) FinalWMI=({custLast.WmiCpuRpm},{custLast.WmiGpuRpm}) 0x0549={custLast.BoostCpu} 0x054A={custLast.BoostGpu} 0x0563=0x{custLast.Flag0563:X2} 0x0564=0x{custLast.Flag0564:X2} TableUnchanged={custTableUnchanged} Stage11Unchanged={custStage11Unchanged}");

                // Return to Auto
                wmi.SetFanControl(0);
                backend.WritePhysicalByte(0xFE800549, 0);
                backend.WritePhysicalByte(0xFE80054A, 0);
                Thread.Sleep(3000);
            }

            // =========================================================================
            // SECTION 3: Lead-In (Stage 0) Edit & Above-Factory Target + Exact Restoration
            // =========================================================================
            Log("=== SECTION 3: Lead-In Stage 0 & Above-Factory Target Validation ===");
            wmi.SetPowerMode(0x01); // Balanced
            wmi.SetFanControl(0);
            Thread.Sleep(2500);
            var balFactory = FactoryFanReference.GetTable(0x01, variantBit);
            byte[] balFactoryBytes = NativeEcFanTableController.EncodeFactoryTable(balFactory);
            var beforeLeadIn = CaptureSnapshot(backend, wmi, model);
            Log($"LEADIN_BEFORE: FANM=0x{beforeLeadIn.Fanm:X2} Stage={beforeLeadIn.Stage} CTMP={beforeLeadIn.Ctmp}C EC=({beforeLeadIn.EcCpuRpm},{beforeLeadIn.EcGpuRpm}) FactoryMatch={beforeLeadIn.Table132.SequenceEqual(balFactoryBytes)}");

            // Build a native table with raised Stage 0 lead-in (2800/2600 RPM) and stages 1..10 bumped monotonically
            // above the Balanced factory curve ceiling (e.g., Stage 10 set to 5200/5000 RPM, still <= Stage 11 max).
            byte[] customTable = (byte[])balFactoryBytes.Clone();
            int leadInCpu = 2800, leadInGpu = 2600;
            customTable[6] = (byte)(leadInCpu >> 8);
            customTable[7] = (byte)(leadInCpu & 0xFF);
            customTable[8] = (byte)(leadInGpu >> 8);
            customTable[9] = (byte)(leadInGpu & 0xFF);
            customTable[1] = 0xFF; // immediate transition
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
            Thread.Sleep(5000);
            var afterLeadIn = CaptureSnapshot(backend, wmi, model);
            var appliedSt0 = DecodeStage(afterLeadIn.Table132, 0);
            var appliedSt10 = DecodeStage(afterLeadIn.Table132, 10);
            bool leadInSt11Unchanged = afterLeadIn.Table132.AsSpan(11 * 11, 11).SequenceEqual(balFactoryBytes.AsSpan(11 * 11, 11));
            Log($"LEADIN_APPLIED (5s): Stage={afterLeadIn.Stage} EC=({afterLeadIn.EcCpuRpm},{afterLeadIn.EcGpuRpm}) WMI=({afterLeadIn.WmiCpuRpm},{afterLeadIn.WmiGpuRpm}) Stage0=({appliedSt0.CpuRpm}/{appliedSt0.GpuRpm}) Stage10=({appliedSt10.CpuRpm}/{appliedSt10.GpuRpm}) Stage11Unchanged={leadInSt11Unchanged}");
            Assert.AreEqual(leadInCpu, appliedSt0.CpuRpm);
            Assert.AreEqual(leadInGpu, appliedSt0.GpuRpm);
            Assert.IsTrue(leadInSt11Unchanged, "Stage 11 must remain byte-identical.");

            // Exact factory restoration
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, balFactory, out detail), detail);
            Thread.Sleep(1500);
            var afterRestore = CaptureSnapshot(backend, wmi, model);
            bool exactRestored = afterRestore.Table132.SequenceEqual(balFactoryBytes);
            Log($"LEADIN_RESTORED: Exact132ByteMatch={exactRestored} EC=({afterRestore.EcCpuRpm},{afterRestore.EcGpuRpm})");
            Assert.IsTrue(exactRestored, "Expected exact 132-byte factory table restoration.");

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
                ecHid.TrySet(origHid.Brightness, origHid.TimeoutSeconds);
            Log($"RGB_CHECK: EnekAvailable={enek.IsAvailable} StaticOk={staticOk} DynamicOk={dynamicOk} LogoOk={logoOk} OrigEcHid=(ok={hasOrigHid}, bri={origHid.Brightness}, to={origHid.TimeoutSeconds}s)");
            Assert.IsTrue(staticOk && dynamicOk && logoOk, "All ENEK5130 RGB operations must succeed on PHN16S-71.");

            Log($"RPM_DELTA_SUMMARY: MaxAbsCpuDelta={rpmDeltasCpu.Max()} MaxAbsGpuDelta={rpmDeltasGpu.Max()}");
        }
        finally
        {
            // Unconditional restoration to original mode, Auto fan behavior, zero direct boost, and factory table.
            try
            {
                wmi.SetFanControl(0);
                backend.WritePhysicalByte(0xFE800549, 0);
                backend.WritePhysicalByte(0xFE80054A, 0);
                wmi.SetPowerMode(initialWmiMode);
                Thread.Sleep(1500);
                NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, initialFactory, out _);
                var finalSnap = CaptureSnapshot(backend, wmi, model);
                Log($"FINAL_RESTORE: Mode={ModeName(FanmToWmiMode(finalSnap.Fanm))} FANM=0x{finalSnap.Fanm:X2} EC=({finalSnap.EcCpuRpm},{finalSnap.EcGpuRpm}) 0x0549={finalSnap.BoostCpu} 0x054A={finalSnap.BoostGpu} ExactFactoryMatch={finalSnap.Table132.SequenceEqual(NativeEcFanTableController.EncodeFactoryTable(initialFactory))}");
            }
            catch (Exception ex)
            {
                Log($"FINAL_RESTORE_ERROR: {ex.Message}");
            }

            string outPath = Path.Combine(Path.GetTempPath(), "phn16s71-validation-run.txt");
            File.WriteAllText(outPath, sb.ToString());
        }
    }
}
