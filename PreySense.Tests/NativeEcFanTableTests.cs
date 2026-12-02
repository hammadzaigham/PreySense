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
            UseSlider = false,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }]
        };
        Assert.IsTrue(NativeEcFanTableController.CanRepresentNatively(steppedMatched));

        var linear = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            UseSlider = false,
            CpuPoints = steppedMatched.CpuPoints,
            GpuPoints = steppedMatched.GpuPoints
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(linear));

        var independent = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 20 }, new FanControlPoint { TempC = 75, BoostPercent = 60 }],
            GpuPoints = [new FanControlPoint { TempC = 55, BoostPercent = 25 }, new FanControlPoint { TempC = 80, BoostPercent = 65 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(independent));

        var nonMonotonic = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            CpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 50, BoostPercent = 60 }, new FanControlPoint { TempC = 75, BoostPercent = 20 }]
        };
        Assert.IsFalse(NativeEcFanTableController.CanRepresentNatively(nonMonotonic));
    }

    [TestMethod]
    public void TryCompile_UsesFactoryHeadroomSemantics_PreservesZeroBoostAndZeroHysteresisAndMaxSlot()
    {
        var factory = FactoryFanReference.GetTable(5, 0); // Turbo, variant 0 (Max=6800/6400)
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 5,
            CpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }],
            GpuPoints = [new FanControlPoint { TempC = 70, BoostPercent = 0 }, new FanControlPoint { TempC = 74, BoostPercent = 20 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));
        Assert.HasCount(NativeEcFanTableController.TableSizeBytes, compiled);

        // Stage 0 preserves factory lead-in, NOT forced 0 RPM if factory has lead-in.
        int stage0Cpu = (compiled[6] << 8) | compiled[7];
        Assert.AreEqual(factory.Stages[0].CpuTargetRpm, stage0Cpu);

        // Stage 1 (70°C, 0% boost): must preserve factory RPM (> 0), NOT 0 RPM!
        int stage1Cpu = (compiled[11 + 6] << 8) | compiled[11 + 7];
        Assert.IsGreaterThan(0, stage1Cpu);
        Assert.AreEqual(70, compiled[11 + 3]); // 0°C hysteresis preserved (fall == rise)
        Assert.AreEqual(5, compiled[11 + 1]);  // 5s transition counter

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

        var identity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08");
        Assert.IsTrue(NativeEcFanTableController.IsSupportedHardware(backend, identity, out string detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanmAddress, out byte fanm, out detail), detail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(NativeEcFanTableController.FanStageAddress, out byte stage, out detail), detail);
        Assert.IsLessThan(11, (int)stage);

        byte wmiMode = fanm switch { 0 => 5, 1 => 4, 2 => 1, 3 => 0, 4 => 6, _ => 1 };
        var factory = FactoryFanReference.GetTable(wmiMode, 0);

        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
        PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int beforeCpu, out int beforeGpu);

        try
        {
            byte[] modified = (byte[])origBytes.Clone();
            int off = stage * 11;
            int newCpu = Math.Min(factory.MaxCpuRpm, factory.Stages[stage].CpuTargetRpm + 400);
            int newGpu = Math.Min(factory.MaxGpuRpm, factory.Stages[stage].GpuTargetRpm + 400);
            modified[off + 6] = (byte)(newCpu >> 8);
            modified[off + 7] = (byte)(newCpu & 0xFF);
            modified[off + 8] = (byte)(newGpu >> 8);
            modified[off + 9] = (byte)(newGpu & 0xFF);

            Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, identity, fanm, modified, out detail), detail);
            Thread.Sleep(5000);
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int afterCpu, out int afterGpu);
            Console.WriteLine($"FANM=0x{fanm:X2}, stage={stage}: CPU {beforeCpu}->{afterCpu} (target {newCpu}), GPU {beforeGpu}->{afterGpu} (target {newGpu})");
            Assert.IsGreaterThan(beforeCpu + 100, afterCpu, "Expected CPU fan RPM to ramp up.");
            Assert.IsGreaterThan(beforeGpu + 100, afterGpu, "Expected GPU fan RPM to ramp up.");
        }
        finally
        {
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, 0, out string restoreDetail), restoreDetail);
            byte[] restored = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, restored, out _));
            CollectionAssert.AreEqual(origBytes, restored, "Expected exact 132-byte factory restoration.");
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
        var factory = FactoryFanReference.GetTable(wmiMode, 0);

        byte[] origBytes = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, origBytes, out detail), detail);
        PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, model, out int beforeCpu, out int beforeGpu);

        int tripTemp = Math.Clamp((int)ctmp - 5, 35, 85);
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            UseSlider = false,
            HysteresisCelsius = 2,
            DecreaseDelaySeconds = 1,
            CpuPoints = [new FanControlPoint { TempC = tripTemp, BoostPercent = 45 }, new FanControlPoint { TempC = tripTemp + 15, BoostPercent = 65 }],
            GpuPoints = [new FanControlPoint { TempC = tripTemp, BoostPercent = 45 }, new FanControlPoint { TempC = tripTemp + 15, BoostPercent = 65 }]
        };

        Assert.IsTrue(NativeEcFanTableController.TryCompile(profile, factory, out byte[] compiled));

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
            Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(backend, identity, 0, out string restoreDetail), restoreDetail);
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
    public void TryEncodeNativeStages_PreservesMaxSlotAndEncodesAllEditableFields()
    {
        var factory = FactoryFanReference.GetTable(1, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].CpuRiseC = 48;
        stages[1].CpuFallC = 44;
        stages[1].GpuRiseC = 52;
        stages[1].GpuFallC = 47;
        stages[1].CpuTargetRpm = 2400;
        stages[1].GpuTargetRpm = 2100;
        stages[1].TransitionCounter = 4;
        stages[1].FilterEnabled = false;

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        Assert.HasCount(132, encoded);
        Assert.AreEqual(4, encoded[11 + 1]);
        Assert.AreEqual(48, encoded[11 + 2]);
        Assert.AreEqual(44, encoded[11 + 3]);
        Assert.AreEqual(52, encoded[11 + 4]);
        Assert.AreEqual(47, encoded[11 + 5]);
        Assert.AreEqual(2400, (encoded[11 + 6] << 8) | encoded[11 + 7]);
        Assert.AreEqual(2100, (encoded[11 + 8] << 8) | encoded[11 + 9]);
        Assert.AreEqual(0, encoded[11 + 10]);

        byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
        CollectionAssert.AreEqual(factoryBytes[(11 * 11)..], encoded[(11 * 11)..]);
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

        try
        {
            Assert.IsTrue(hw.SetFanSpeeds(30, 10));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out byte cpuBoost, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out byte gpuBoost, out _));
            Assert.AreEqual(30, cpuBoost);
            Assert.AreEqual(10, gpuBoost);

            // Second update in reverse direction (GPU > CPU) via direct ERAM without SetFanMode
            Assert.IsTrue(hw.SetFanSpeeds(10, 35));
            Thread.Sleep(5000);
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0549, out cpuBoost, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x054A, out gpuBoost, out _));
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, wmi.GetSystemIdentity().Model, out int cpuRpm, out int gpuRpm);
            Console.WriteLine($"Production Direct EC Boost (10%/35%): readback={cpuBoost}%/{gpuBoost}%, liveRPM CPU={cpuRpm}, GPU={gpuRpm}");
            Assert.AreEqual(10, cpuBoost);
            Assert.AreEqual(35, gpuBoost);
            Assert.IsGreaterThan(cpuRpm + 300, gpuRpm, "Expected GPU RPM > CPU RPM on asymmetric GPU boost.");
        }
        finally
        {
            Assert.IsTrue(hw.SetFanMode(0, 0));
        }
    }
}
