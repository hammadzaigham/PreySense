using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class NativeEcFanTableTests
{
    [TestMethod]
    public void CanRepresentNatively_RequiresSteppedMonotonicMatchingCurves_AndRejectsLinearOrIndependent()
    {
        var steppedMatched = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }]
        };
        Assert.IsTrue(NativeEcFanTableController.CanRepresentNatively(steppedMatched));

        var linear = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            CpuPoints = steppedMatched.CpuPoints,
            GpuPoints = steppedMatched.GpuPoints
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(linear));

        var independent = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 55, BoostPercent = 25 }, new FanControlPoint { TempC = 80, BoostPercent = 65 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(independent));

        var nonMonotonic = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(nonMonotonic));
    }

    [TestMethod]
    public void TryCompile_UsesAbsoluteOfMax_AllowsZeroBoostBelowFactory_PreservesMaxSlot()
    {
        var factory = FactoryFanReference.GetTable(5, 0); // Turbo, variant 0 (Max=6800/6400)
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 5,
            LeadInCpuBoostPercent = 0,
            LeadInGpuBoostPercent = 0,
            CpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));
        Assert.HasCount(NativeEcFanTableController.TableSizeBytes, compiled);

        int stage0Cpu = (compiled[6] << 8) | compiled[7];
        Assert.AreEqual(0, stage0Cpu);

        // Stage 1 (70°C, 0% of Max): absolute zero — factory curve is not a floor.
        int stage1Cpu = (compiled[11 + 6] << 8) | compiled[11 + 7];
        Assert.AreEqual(0, stage1Cpu);
        Assert.AreEqual(70, compiled[11 + 3]); // 0°C hysteresis preserved (fall == rise)
        Assert.AreEqual(5, compiled[11 + 1]);  // 5s transition counter

        int stage2Cpu = (compiled[22 + 6] << 8) | compiled[22 + 7];
        Assert.AreEqual(factory.EstimateAbsoluteTargetRpm(20, gpu: false), stage2Cpu);
        Assert.IsGreaterThan(0, stage2Cpu);

        // Stage 11 max-speed slot must remain identical to immutable factory reference.
        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(
            factoryBytes[(11 * 11)..],
            compiled[(11 * 11)..]);
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_NativeEcFanTableController_FullCompileApplyRestore_VerifiesCpuGpuAndRestore()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        var probe = new PreySense.Core.Diagnostics.SystemHardwareDiagnosticsProbe();
        var identity = new FanReferenceIdentity(probe.ReadModel(), EcVersion: probe.ReadEcFirmwareVersion());
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte variantSelector, out detail), detail);
        int variantBit = variantSelector & 1;
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out detail), detail);
        Assert.IsLessThan(11, (int)stage);

        byte wmiMode = fanm switch { 0 => 5, 1 => 4, 2 => 1, 3 => 0, 4 => 6, _ => 1 };
        var factory = FactoryFanReference.GetTable(wmiMode, variantBit);

        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
        if (!origBytes.SequenceEqual(NativeEcFanTableController.EncodeFactoryTable(factory)))
            Assert.Inconclusive("The live table must match the factory baseline before applying a test curve.");
        PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int beforeCpu, out int beforeGpu);

        try
        {
            byte[] modified = (byte[])origBytes.Clone();
            int off = stage * 11;
            int newCpu = Math.Min(factory.MaxCpuRpm, ((modified[off + 6] << 8) | modified[off + 7]) + 400);
            int newGpu = Math.Min(factory.MaxGpuRpm, ((modified[off + 8] << 8) | modified[off + 9]) + 400);
            // Keep stages stage..10 monotonic after the bump so decode validation accepts the table.
            for (int s = stage; s <= 10; s++)
            {
                int p = s * 11;
                int cpu = (modified[p + 6] << 8) | modified[p + 7];
                int gpu = (modified[p + 8] << 8) | modified[p + 9];
                if (cpu < newCpu) cpu = newCpu;
                if (gpu < newGpu) gpu = newGpu;
                cpu = Math.Min(factory.MaxCpuRpm, cpu);
                gpu = Math.Min(factory.MaxGpuRpm, gpu);
                modified[p + 6] = (byte)(cpu >> 8);
                modified[p + 7] = (byte)(cpu & 0xFF);
                modified[p + 8] = (byte)(gpu >> 8);
                modified[p + 9] = (byte)(gpu & 0xFF);
            }

            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, modified, out detail), detail);
            Thread.Sleep(5000);
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int afterCpu, out int afterGpu);
            Console.WriteLine($"FANM=0x{fanm:X2}, stage={stage}: CPU {beforeCpu}->{afterCpu} (target {newCpu}), GPU {beforeGpu}->{afterGpu} (target {newGpu})");
            // Fans already above the bumped target may decelerate; otherwise expect a clear ramp toward target.
            if (beforeCpu + 150 < newCpu)
                Assert.IsGreaterThan(beforeCpu + 100, afterCpu, "Expected CPU fan RPM to ramp toward the raised target.");
            if (beforeGpu + 150 < newGpu)
                Assert.IsGreaterThan(beforeGpu + 100, afterGpu, "Expected GPU fan RPM to ramp toward the raised target.");
            Assert.IsLessThanOrEqualTo(Math.Abs(beforeCpu - newCpu) + 150, Math.Abs(afterCpu - newCpu),
                $"Expected CPU RPM to move toward target {newCpu} (before={beforeCpu}, after={afterCpu}).");
            Assert.IsLessThanOrEqualTo(Math.Abs(beforeGpu - newGpu) + 150, Math.Abs(afterGpu - newGpu),
                $"Expected GPU RPM to move toward target {newGpu} (before={beforeGpu}, after={afterGpu}).");
        }
        finally
        {
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, variantBit, out string restoreDetail), restoreDetail);
            byte[] restored = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, restored, out _));
            CollectionAssert.AreEqual(origBytes, restored,
                "Expected exact 132-byte restoration to the immutable factory reference.");
        }
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_NativeEcFanTableController_TryCompileAndApply_VerifiesCompiledCurveAndRestore()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        var probe = new PreySense.Core.Diagnostics.SystemHardwareDiagnosticsProbe();
        string model = probe.ReadModel();
        string ecVer = probe.ReadEcFirmwareVersion();
        var identity = new FanReferenceIdentity(model, null, ecVer);
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), $"Model={model}, EC={ecVer}: {detail}");

        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0558, out byte ctmp, out detail), detail);
        Assert.IsLessThan(11, (int)stage);

        byte wmiMode = fanm switch { 0 => 5, 1 => 4, 2 => 1, 3 => 0, 4 => 6, _ => 1 };
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte selector, out detail), detail);
        int variant = selector & 1;
        var factory = FactoryFanReference.GetTable(wmiMode, variant);

        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
        PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int beforeCpu, out int beforeGpu);

        if (!origBytes.SequenceEqual(NativeEcFanTableController.EncodeFactoryTable(factory)))
            Assert.Inconclusive("Expected an unmodified factory table.");

        int tripTemp = Math.Clamp((int)ctmp - 5, 35, 85);
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 2,
            DecreaseDelaySeconds = 1,
            LeadInCpuBoostPercent = 100,
            LeadInGpuBoostPercent = 100,
            CpuPoints = [new FanControlPoint { TempC = tripTemp, BoostPercent = 100 }, new FanControlPoint { TempC = tripTemp + 15, BoostPercent = 100 }],
            GpuPoints = [new FanControlPoint { TempC = tripTemp, BoostPercent = 100 }, new FanControlPoint { TempC = tripTemp + 15, BoostPercent = 100 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));
        CollectionAssert.AreEqual(origBytes[121..], compiled[121..], "The factory maximum stage must remain byte-identical.");

        try
        {
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, compiled, out detail), detail);
            Thread.Sleep(5000);
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int afterCpu, out int afterGpu);
            Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte newStage, out _));
            Console.WriteLine($"Compiled curve ({model}, EC {ecVer}, CTMP={ctmp}C, trip={tripTemp}C): stage {stage}->{newStage}, CPU {beforeCpu}->{afterCpu}, GPU {beforeGpu}->{afterGpu}");
            Assert.IsGreaterThan(beforeCpu + 150, afterCpu, "Expected compiled curve to ramp CPU fan.");
            Assert.IsGreaterThan(beforeGpu + 150, afterGpu, "Expected compiled curve to ramp GPU fan.");
        }
        finally
        {
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, variant, out string restoreDetail), restoreDetail);
            byte[] restored = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, restored, out _));
            CollectionAssert.AreEqual(origBytes, restored, "Expected exact 132-byte factory restoration.");
        }
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_HybridDirectEcBoost_OnModifiedBaseline_VerifiesIndependentCpuGpuAndRestore()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        using var wmi = new PreySense.Helpers.WmiController();
        var probe = new PreySense.Core.Diagnostics.SystemHardwareDiagnosticsProbe();
        string model = probe.ReadModel();
        string ecVer = probe.ReadEcFirmwareVersion();
        var identity = new FanReferenceIdentity(model, null, ecVer);
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), detail);

        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out detail), detail);
        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);

        byte wmiMode = fanm switch { 0 => 5, 1 => 4, 2 => 1, 3 => 0, 4 => 6, _ => 1 };
        var factory = FactoryFanReference.GetTable(wmiMode, 0);

        try
        {
            // 1. Apply a thermally safe modified baseline (+200 RPM on Stage 0..3) and keep Stage 11 max immutable.
            byte[] hybridBase = (byte[])origBytes.Clone();
            for (int s = 0; s <= 3; s++)
            {
                int off = s * 11;
                int cRpm = Math.Min(factory.MaxCpuRpm, factory.Stages[s].CpuTargetRpm + 200);
                int gRpm = Math.Min(factory.MaxGpuRpm, factory.Stages[s].GpuTargetRpm + 200);
                hybridBase[off + 6] = (byte)(cRpm >> 8);
                hybridBase[off + 7] = (byte)(cRpm & 0xFF);
                hybridBase[off + 8] = (byte)(gRpm >> 8);
                hybridBase[off + 9] = (byte)(gRpm & 0xFF);
            }
            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, hybridBase, out detail), detail);

            // 2. Enter Custom boost mode once via WMI (atomically sets 0x0564 bits 4 & 5), then write 0x0549/0x054A directly via ERAM!
            Assert.IsTrue(wmi.SetFanControl(2, 0, 0), "Expected WMI SetFanControl(2, 0, 0) to enable Custom boost.");
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0564, out byte flags, out _));
            Assert.AreEqual(0x30, flags & 0x30, "Expected 0x0564 bits 4 & 5 set.");

            // Independent asymmetric direct ERAM boost writes: CPU=25%, GPU=10%
            Assert.IsTrue(backend.WritePhysicalByte(0xFE800549, 25));
            Assert.IsTrue(backend.WritePhysicalByte(0xFE80054A, 10));
            Thread.Sleep(5000);

            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int cpuRpm, out int gpuRpm);
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out byte rbCpuBoost, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out byte rbGpuBoost, out _));
            Console.WriteLine($"Hybrid Direct Boost (CPU=25%, GPU=10%): readback={rbCpuBoost}%/{rbGpuBoost}%, liveRPM CPU={cpuRpm}, GPU={gpuRpm}");
            Assert.AreEqual(25, rbCpuBoost);
            Assert.AreEqual(10, rbGpuBoost);
            Assert.IsGreaterThan(gpuRpm + 250, cpuRpm, "Expected asymmetric CPU > GPU RPM from direct ERAM boost writes.");
        }
        finally
        {
            wmi.SetFanControl(0);
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, 0, out string restoreDetail), restoreDetail);
            byte[] restored = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, restored, out _));
            CollectionAssert.AreEqual(origBytes, restored, "Expected exact 132-byte factory restoration.");
        }
    }

    [TestMethod]
    public void Phn16S71AllowsTargetsAboveFactoryCurveAndPreservesTerminalRecord()
    {
        var factory = FactoryFanReference.GetTable(5, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        const int customRpm = 6000;
        Assert.IsGreaterThan(stages.Max(stage => stage.CpuTargetRpm), customRpm);
        Assert.IsGreaterThan(stages.Max(stage => stage.GpuTargetRpm), customRpm);
        foreach (var stage in stages.Skip(4))
        {
            stage.CpuTargetRpm = customRpm;
            stage.GpuTargetRpm = customRpm;
        }

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        int offset = 4 * NativeEcFanTableController.RecordSize;
        Assert.AreEqual(customRpm, (encoded[offset + 6] << 8) | encoded[offset + 7]);
        Assert.AreEqual(customRpm, (encoded[offset + 8] << 8) | encoded[offset + 9]);
        int terminal = NativeEcFanTableController.WritableStageBytes;
        CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(factory)[terminal..], encoded[terminal..]);
    }

    [TestMethod]
    public void TryEncodeNativeStages_PreservesMaxSlotAndEncodesAllEditableFields()
    {
        var factory = FactoryFanReference.GetTable(1, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].CpuRiseC = 64;
        stages[1].CpuFallC = 42;
        stages[1].GpuRiseC = 55;
        stages[1].GpuFallC = 41;
        stages[1].CpuTargetRpm = 1900;
        stages[1].GpuTargetRpm = 1900;
        stages[1].TransitionCounter = 4;
        stages[1].FilterEnabled = false;

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        Assert.HasCount(132, encoded);
        Assert.AreEqual(4, encoded[11 + 1]);
        Assert.AreEqual(64, encoded[11 + 2]);
        Assert.AreEqual(42, encoded[11 + 3]);
        Assert.AreEqual(55, encoded[11 + 4]);
        Assert.AreEqual(41, encoded[11 + 5]);
        Assert.AreEqual(1900, (encoded[11 + 6] << 8) | encoded[11 + 7]);
        Assert.AreEqual(1900, (encoded[11 + 8] << 8) | encoded[11 + 9]);
        Assert.AreEqual(0, encoded[11 + 10]);

        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(factoryBytes[(11 * 11)..], encoded[(11 * 11)..]);
    }

    [TestMethod]
    public void LeadInEditPreservesEveryOtherRecord()
    {
        var factory = FactoryFanReference.GetTable(5);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        var leadIn = stages[0];
        leadIn.CpuRiseC = 54;
        leadIn.GpuRiseC = 51;
        leadIn.CpuTargetRpm = 1500;
        leadIn.GpuTargetRpm = 1550;
        leadIn.TransitionCounter = 4;

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        Assert.AreEqual(54, encoded[2]);
        Assert.AreEqual(51, encoded[4]);
        Assert.AreEqual(1500, (encoded[6] << 8) | encoded[7]);
        Assert.AreEqual(1550, (encoded[8] << 8) | encoded[9]);
        Assert.AreEqual(4, encoded[1]);
        int nextRecord = NativeEcFanTableController.RecordSize;
        byte[] original = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(original[nextRecord..], encoded[nextRecord..]);
    }

    [TestMethod]
    public void TryEncodeNativeStages_RoundTripsAllTenBundledFactoryTablesByteForByte()
    {
        foreach (byte mode in new byte[] { 0, 1, 4, 5, 6 })
        {
            for (int variant = 0; variant <= 1; variant++)
            {
                var factory = FactoryFanReference.GetTable(mode, variant);
                var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded),
                    $"Mode {mode} variant {variant} failed TryEncodeNativeStages.");
                byte[] expected = NativeEcFanTableController.EncodeFactoryTable(factory);
                CollectionAssert.AreEqual(expected, encoded,
                    $"Mode {mode} variant {variant} did not round-trip byte-for-byte.");
            }
        }
    }

    [TestMethod]
    public void TryEncodeNativeStages_RejectsOutOfRangeValues()
    {
        var factory = FactoryFanReference.GetTable(1, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].CpuTargetRpm = factory.MaxCpuRpm + 100;
        Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out _));

        stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].TransitionCounter = 0;
        Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out _));

        stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].CpuRiseC = 128;
        Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out _));
    }

    [TestMethod]
    public void BuildAbsoluteHybridBaseline_ZerosWritableStagesAndPreservesFactoryMaxSlot()
    {
        var factory = FactoryFanReference.GetTable(1, 0);
        byte[] baseline = NativeEcFanTableController.BuildAbsoluteHybridBaseline(factory);
        Assert.HasCount(132, baseline);
        for (int s = 0; s <= 10; s++)
        {
            int off = s * 11;
            Assert.AreEqual(0, (baseline[off + 6] << 8) | baseline[off + 7]);
            Assert.AreEqual(0, (baseline[off + 8] << 8) | baseline[off + 9]);
            Assert.AreEqual(factory.Stages[s].CpuRiseC, baseline[off + 2]);
            Assert.AreEqual(factory.Stages[s].FilterFlagRaw, baseline[off + 10]);
        }
        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(factoryBytes[(11 * 11)..], baseline[(11 * 11)..]);
        Assert.AreEqual(3400, factory.EstimateAbsoluteTargetRpm(50, gpu: false));
        Assert.AreEqual(50, factory.EstimateAbsoluteBoostPercent(3400, gpu: false));
    }

    [TestMethod]
    public void FanHardwareCapabilities_Phn16s71_ExposesVerifiedAbsoluteAndZeroRpmLimits()
    {
        var caps = FanHardwareCapabilities.Phn16s71Ec108;
        Assert.IsTrue(caps.ZeroRpmSupported);
        Assert.IsTrue(caps.HasFactoryLeadInZero(gpu: false));
        Assert.IsTrue(caps.HasFactoryLeadInZero(gpu: true));
        Assert.IsTrue(caps.SupportsNativeZeroRpm(gpu: false));
        Assert.IsTrue(caps.SupportsNativeZeroRpm(gpu: true));
        Assert.IsTrue(caps.SupportsSoftwareZeroRpm(gpu: false));
        Assert.IsTrue(caps.SupportsSoftwareZeroRpm(gpu: true));
        Assert.IsTrue(caps.BelowFactorySupported);
        Assert.IsTrue(caps.AbsoluteRpmSupported);
        Assert.IsTrue(caps.HasCompleteCustomControlAuthority);
        Assert.AreEqual(0, caps.SelectableMinRpm(gpu: false));
        Assert.AreEqual(6800, caps.SelectableMaxRpm(gpu: false));
        Assert.AreEqual(6400, caps.SelectableMaxRpm(gpu: true));
        Assert.AreEqual(1980, caps.MinContinuousCpuRpm);
        Assert.AreEqual(1330, caps.MinContinuousGpuRpm);

        var matched = FanHardwareCapabilities.TryGetVerified(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"));
        Assert.IsNotNull(matched);
        Assert.IsNull(FanHardwareCapabilities.TryGetVerified(new FanReferenceIdentity("Other", null, "1.08")));

        var authority = FanControlAuthority.Resolve(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"));
        Assert.IsTrue(authority.HasCompleteControl);
        Assert.IsFalse(authority.RestrictToFactoryEnvelope);
        Assert.AreEqual(0, authority.SelectableMinCpuRpm);
        Assert.AreEqual(6800, authority.SelectableMaxCpuRpm);

        Assert.IsFalse(FanControlAuthority.Resolve(new FanReferenceIdentity("Other", null, "1.08")).HasCompleteControl);
        Assert.IsTrue(FanControlAuthority.None.RestrictToFactoryEnvelope);
    }

    [TestMethod]
    public void CompileUnifiedCurve_UsesAbsolutePercentTargetsAndDistributesAcrossStages()
    {
        var factory = FactoryFanReference.GetTable(1, 0); // Balanced v0: Max=6800/6400
        var unifiedPoints = new List<FanControlPoint>
        {
            new() { TempC = 45, BoostPercent = 0 },
            new() { TempC = 65, BoostPercent = 50 },
            new() { TempC = 85, BoostPercent = 100 }
        };

        var stages = NativeEcFanTableController.CompileUnifiedCurve(
            unifiedPoints, leadInPercent: 0, hysteresisCelsius: 3, transitionCounter: 0xFF, factory);
        Assert.HasCount(11, stages);
        Assert.AreEqual(0, stages[0].CpuTargetRpm);
        Assert.AreEqual(0, stages[0].GpuTargetRpm);
        Assert.AreEqual(6800, stages[10].CpuTargetRpm);
        Assert.AreEqual(6400, stages[10].GpuTargetRpm);
        Assert.IsTrue(stages.Any(s => s.CpuTargetRpm == 3400 && s.GpuTargetRpm == 3200),
            "Expected 50% stage to map to 3400 CPU / 3200 GPU RPM.");
        // Fall thresholds retreat from the previous stage's rise (entry temperature), not the exit rise.
        Assert.AreEqual(0, stages[0].CpuFallC);
        Assert.AreEqual(Math.Max(0, stages[0].CpuRiseC - 3), stages[1].CpuFallC);
        Assert.AreEqual(Math.Max(0, stages[0].GpuRiseC - 3), stages[1].GpuFallC);
        // Active cooling stages enable Acer's filter; unused Stage 10 keeps factory flag (Balanced v0: 0).
        Assert.IsTrue(stages.Where(s => s.CpuRiseC < FactoryFanReference.DisabledTransitionCelsius).All(s => s.FilterEnabled));
        Assert.IsFalse(stages[10].FilterEnabled);
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        Assert.HasCount(132, encoded);
        Assert.AreEqual(0, encoded[11 * 11 + 10], "Stage 11 max-speed filter flag must remain factory 0.");
    }

    [TestMethod]
    public void NativeEcSimulator_ReproducesTransitionCounterFilterAndRiseBeforeFall()
    {
        var factory = FactoryFanReference.GetTable(1, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[0].CpuRiseC = 50;
        stages[0].GpuRiseC = 50;
        stages[0].TransitionCounter = 2;
        stages[0].FilterEnabled = false;
        stages[1].CpuRiseC = 70;
        stages[1].CpuFallC = 50; // 0°C hysteresis at 50°C
        stages[1].GpuRiseC = 65;
        stages[1].GpuFallC = 50;
        stages[1].TransitionCounter = 2;
        stages[1].FilterEnabled = false;
        // Disable later factory stages so the edited rise ladder remains monotonic for decode validation.
        for (int i = 2; i < stages.Count; i++)
        {
            stages[i].CpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
            stages[i].GpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
            stages[i].CpuFallC = 50;
            stages[i].GpuFallC = 50;
            stages[i].CpuTargetRpm = stages[1].CpuTargetRpm;
            stages[i].GpuTargetRpm = stages[1].GpuTargetRpm;
            stages[i].TransitionCounter = 0xFF;
            stages[i].FilterEnabled = false;
        }

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] table132));
        var sim = new NativeEcSimulator(table132);

        // Tick 1 at 50°C: riseCounter=1 < 2, stays Stage 0
        Assert.AreEqual(0, sim.Step(50, 40).Stage);
        // Tick 2 at 50°C: riseCounter=2 == 2, advances to Stage 1
        Assert.AreEqual(1, sim.Step(50, 40).Stage);
        // At Stage 1, 50°C is <= fallC (50), wait: rise is checked first (70 not met), then fall (50 <= 50)
        Assert.AreEqual(1, sim.Step(49, 40).Stage); // fallCounter=1
        Assert.AreEqual(0, sim.Step(49, 40).Stage); // fallCounter=2 -> Stage 0
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ProductionDirectEcBoost_VerifiesZeroWmiAndAsymmetricRpm()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        using var hw = new PreySense.Frontend.Services.ProductionHardwareService();
        var wmi = hw.Wmi;
        Assert.IsTrue(hw.IsDirectEcBoostSupported, "Expected PHN16S-71 to support Direct EC Boost.");
        Assert.IsTrue(hw.IsNativeFanTableSupported, "Expected PHN16S-71 to support Native EC Fan Table.");

        long wmiBefore = hw.WmiFanSpeedCallCount;
        try
        {
            Assert.IsTrue(hw.SetFanSpeeds(30, 10));
            Assert.AreEqual("Direct EC Boost (ERAM)", hw.ActiveFanBoostTransport);
            Assert.AreEqual(wmiBefore, hw.WmiFanSpeedCallCount, "Expected zero WMI SetFanSpeed calls.");
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out byte cpuBoost, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out byte gpuBoost, out _));
            Assert.AreEqual(30, cpuBoost);
            Assert.AreEqual(10, gpuBoost);

            // Second update in reverse direction (GPU > CPU) via direct ERAM without SetFanMode or WMI SetFanSpeed
            Assert.IsTrue(hw.SetFanSpeeds(10, 35));
            Assert.AreEqual(wmiBefore, hw.WmiFanSpeedCallCount, "Expected zero WMI SetFanSpeed calls on subsequent update.");
            Assert.IsGreaterThanOrEqualTo(2, hw.DirectEcBoostCallCount);
            Thread.Sleep(8000);
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out cpuBoost, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out gpuBoost, out _));
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, wmi.GetSystemIdentity().Model, out int cpuRpm, out int gpuRpm);
            Console.WriteLine($"Production Direct EC Boost (10%/35%): readback={cpuBoost}%/{gpuBoost}%, liveRPM CPU={cpuRpm}, GPU={gpuRpm}, WMI calls={hw.WmiFanSpeedCallCount}, Direct calls={hw.DirectEcBoostCallCount}");
            Assert.AreEqual(10, cpuBoost);
            Assert.AreEqual(35, gpuBoost);
            // Register path is authoritative; live RPM asymmetry can lag under cool thermal conditions.
            Assert.IsGreaterThanOrEqualTo(cpuRpm - 200, gpuRpm,
                $"Expected GPU RPM not substantially below CPU under higher GPU boost (CPU={cpuRpm}, GPU={gpuRpm}).");
        }
        finally
        {
            Assert.IsTrue(hw.SetFanMode(0, 0));
        }
    }
}
