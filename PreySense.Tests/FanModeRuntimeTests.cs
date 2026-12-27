using System.Reflection;
using System.Runtime.CompilerServices;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanModeRuntimeTests
{
    [TestMethod]
    public void CustomWithoutNativeOrDirectEcCapability_FallsBackToAutoWithoutWmiBoost()
    {
        var hardware = new RecordingFans { IsDirectEcBoostSupported = false };
        var vm = Create(hardware);
        Assert.IsFalse(vm.IsNativeFanTableSupported);
        Assert.IsFalse(vm.SupportsFanCurves);
        Assert.IsFalse(vm.SupportsCustomFanModeFor(1, new FanCurveProfile { ControlMode = FanControlMode.Custom }));
        var profile = new FanCurveProfile { ControlMode = FanControlMode.Custom, WmiCpuBoostPercent = 24, WmiGpuBoostPercent = 37 };
        Run(vm, "ApplyRunningFanProfile", (byte)1, profile);
        CollectionAssert.AreEqual(new[] { "mode:0" }, hardware.Calls.ToArray());
    }

    [TestMethod]
    public void ZpcFirmwareAppliesOnlyNormalRpmWordsAndRestoresOnAuto()
    {
        var hardware = new RecordingFans
        {
            IsDirectEcBoostSupported = false, IsZpcFirmwareFanTableSupported = true, TestMode = 5
        };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PH16-73", "V1.53", "1.05")));
        var factory = vm.TryGetFactoryFanTable(5)!;
        var profile = FanCurveProfile.CreateDefault(5, factory);
        profile.ControlMode = FanControlMode.Custom;
        profile.CustomMethod = CustomFanControlMethod.NativeEc;
        profile.NativeStages![2].CpuTargetRpm += 20;

        try
        {
            Run(vm, "ApplyRunningFanProfile", (byte)5, profile);
            Assert.HasCount(1, hardware.NativeTables);
            var expected = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 0), padToSnapshot132: true);
            System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(28),
                (ushort)profile.NativeStages[2].CpuTargetRpm);
            CollectionAssert.AreEqual(expected, hardware.NativeTables[0]);

            profile.ControlMode = FanControlMode.Auto;
            Run(vm, "ApplyRunningFanProfile", (byte)5, profile);
            CollectionAssert.AreEqual(new byte[] { 5 }, hardware.RestoredModes.ToArray());
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void ZpdDirectBoostDoesNotSubstituteForUnqualifiedFirmwareOrAbsoluteRpmCurves()
    {
        var hw = new RecordingFans { IsDirectEcBoostSupported = true, IsZpcFirmwareFanTableSupported = true, TestMode = 4 };
        var vm = Create(hw);
        var identity = new FanReferenceIdentity("Predator PH18-73", "V1.54", "1.09") { BoardProduct = "Vantage_ARX" };
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(identity));
        var profile = new FanCurveProfile { ControlMode = FanControlMode.Custom, CustomMethod = CustomFanControlMethod.NativeEc };
        Assert.IsFalse(vm.SupportsFanCurvesFor(4, profile));
        Assert.IsTrue(vm.UsesFanSliders(4));
        profile.CustomMethod = CustomFanControlMethod.Software;
        profile.SoftwareCoolingPoints = [new() { CpuTempC = 40, GpuTempC = 40, CpuTargetRpm = 2000, GpuTargetRpm = 2000 }];
        Assert.IsFalse(vm.SupportsFanCurvesFor(4, profile));
        profile.SoftwareCoolingPoints = [new() { CpuTempC = 40, GpuTempC = 40, CoolingPercent = 25 }];
        Assert.IsTrue(vm.SupportsCustomFanModeFor(4, profile));
        Assert.IsFalse(vm.SupportsFanCurvesFor(4, profile));
    }

    [TestMethod]
    public void ZpcSoftwareUsesNativeAbsoluteTargetsAndRestoresOnAuto()
    {
        var hardware = new RecordingFans
        {
            IsDirectEcBoostSupported = false, IsZpcFirmwareFanTableSupported = true,
            TestMode = 5
        };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PH16-73", "V1.53", "1.05")));
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 40, CpuTargetRpm = 1250, GpuTargetRpm = 1850 }
            ]
        };

        try
        {
            Run(vm, "ApplyRunningFanProfile", (byte)5, profile);
            var sample = hardware.GetCurrentTelemetry() with { CpuTemp = 60, GpuTemp = 50 };
            Run(vm, "ProcessFanCurves", sample);
            Run(vm, "ProcessFanCurves", sample);
            Assert.HasCount(1, hardware.NativeTables);
            CollectionAssert.AreEqual(ZpcFanTableCompiler.BuildSoftwareTargets(0, 0, 1250, 1850), hardware.NativeTables[0]);
            Assert.IsFalse(hardware.Calls.Any(call => call.StartsWith("wmi:", StringComparison.Ordinal)));

            Set(vm, "_lastZpcOwnershipCheckMs", Environment.TickCount64 - 5_000);
            Run(vm, "ProcessFanCurves", sample);
            Assert.HasCount(2, hardware.NativeTables, "The guard must reacquire after a reload at steady demand.");
            CollectionAssert.AreEqual(hardware.NativeTables[0], hardware.NativeTables[1]);

            profile.ControlMode = FanControlMode.Auto;
            Run(vm, "ApplyRunningFanProfile", (byte)5, profile);
            CollectionAssert.AreEqual(new byte[] { 5 }, hardware.RestoredModes.ToArray());
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    // Skip the UI constructor, which starts real hotkey watchers and startup work.
    // Supply only the state used by the fan controller, backed entirely by a fake.
    private static MainViewModel Create(RecordingFans hardware)
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        Set(vm, "_hw", hardware);
        Set(vm, "_dispatcher", System.Windows.Threading.Dispatcher.CurrentDispatcher);
        Set(vm, "_fanControlGate", new object());
        Set(vm, "_fanFollower", new FanCurveFollower());
        Set(vm, "_zpcObservedFactoryTables", new System.Collections.Concurrent.ConcurrentDictionary<byte, FactoryFanTable>());
        Set(vm, "_softwareCpuTempFilter", new SoftwareCpuTempFilter());
        return vm;
    }
    private static FanStage[] FixedDutyStages(int cpuPercent, int gpuPercent)
    {
        var stages = new FanStage[FanCurveProfile.StageCount];
        for (int i = 0; i < stages.Length; i++)
        {
            stages[i] = new FanStage
            {
                CpuRiseC = FanStage.DisabledTripCelsius,
                CpuFallC = FanStage.DisabledTripCelsius,
                GpuRiseC = FanStage.DisabledTripCelsius,
                GpuFallC = FanStage.DisabledTripCelsius,
                CpuBoostPercent = cpuPercent,
                GpuBoostPercent = gpuPercent
            };
        }
        return stages;
    }
    private static void Set(object target, string field, object value) =>
        target.GetType().GetField(field, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);
    private static void Run(MainViewModel vm, string method, params object[] args) =>
        typeof(MainViewModel).GetMethod(method, BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(vm, args);
    private static void Select(MainViewModel vm, FanControlMode mode)
    {
        Run(vm, "ResetFanFollower");
        Set(vm, "_runningFanProfileMode", (byte)1);
        Set(vm, "_runningFanProfile", new FanCurveProfile
        {
            ControlMode = mode,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 40, GpuTempC = 40, CoolingPercent = 40 },
                new SoftwareCoolingPoint { CpuTempC = 100, GpuTempC = 100, CoolingPercent = 40 }
            ],
            Stages = FixedDutyStages(40, 50)
        });
    }

    [TestMethod]
    public async Task FactoryProbeSharesOneTaskAndPublishesTheResolvedCurve()
    {
        var hardware = new RecordingFans { ModeReadable = false,
            FanReferenceIdentity = new("Predator PHN16S-71", "V1.28", "1.08") };
        var vm = Create(hardware);

        var first = vm.EnsureFanCapabilitiesProbedAsync();
        Assert.AreSame(first, vm.EnsureFanCapabilitiesProbedAsync());
        await first;
        Assert.IsNotNull(vm.TryGetFactoryFanTable(1));
        Assert.IsTrue(vm.LoadFanProfile(1).SoftwareCoolingPoints!.Any(point => point.CpuTargetRpm > 0));
    }

    [TestMethod]
    public void FirmwareResetReplacesAnAlreadyAppliedTableInTheSameMode()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true };
        var vm = Create(hardware);
        var reference = FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08"));
        Set(vm, "_fanReferenceResolution", reference);
        var table = reference.TryGetTable(1)!;
        var factory = FanCurveProfile.CreateDefault(1, table);
        factory.ControlMode = FanControlMode.Custom;
        factory.CustomMethod = CustomFanControlMethod.NativeEc;

        var edited = factory.Copy();
        edited.NativeCustomCpuCeilingRpm = 4500;
        edited.NativeCustomGpuCeilingRpm = 4600;
        var firstStage = edited.NativeStages![0];
        firstStage.TransitionCounter = firstStage.TransitionCounter == 5 ? 6 : 5;
        Run(vm, "ApplyRunningFanProfile", (byte)1, edited);
        Assert.HasCount(1, hardware.NativeTables);
        Assert.AreEqual(4500, (hardware.NativeTables[0][127] << 8) | hardware.NativeTables[0][128]);

        Run(vm, "ApplyRunningFanProfile", (byte)1, factory);
        Assert.HasCount(2, hardware.NativeTables);
        CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(table), hardware.NativeTables[1]);
    }

    [TestMethod]
    public void ConfiguredFirmwareCeilingDoesNotFollowTheProfileIntoMaxOrSoftware()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true };
        var vm = Create(hardware);
        var reference = FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08"));
        Set(vm, "_fanReferenceResolution", reference);
        var table = reference.TryGetTable(1)!;
        var edited = FanCurveProfile.CreateDefault(1, table);
        edited.ControlMode = FanControlMode.Custom;
        edited.CustomMethod = CustomFanControlMethod.NativeEc;
        edited.NativeCustomCpuCeilingRpm = 4500;
        edited.NativeCustomGpuCeilingRpm = 4600;
        Run(vm, "ApplyRunningFanProfile", (byte)1, edited);
        Assert.HasCount(1, hardware.NativeTables);

        var max = edited.Copy();
        max.ControlMode = FanControlMode.Max;
        Run(vm, "ApplyRunningFanProfile", (byte)1, max);
        CollectionAssert.AreEqual(new byte[] { 1 }, hardware.RestoredModes);
        Assert.AreEqual("mode:1", hardware.Calls[^1]);
        Assert.HasCount(1, hardware.NativeTables);

        var software = edited.Copy();
        software.CustomMethod = CustomFanControlMethod.Software;
        Run(vm, "ApplyRunningFanProfile", (byte)1, software);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Assert.HasCount(2, hardware.NativeTables);
        CollectionAssert.AreEqual(NativeEcFanTableController.BuildAbsoluteHybridBaseline(table), hardware.NativeTables[^1]);
    }

    [TestMethod]
    public void QualifiedMaxVerifiesFactoryBeforeActivationWithoutLocalTableOwnership()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
        Select(vm, FanControlMode.Max);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "verify", "mode:1" }, hardware.Calls);
    }

    [TestMethod]
    public void QualifiedMaxDoesNotActivateWhenFactoryRestorationFails()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true, FailRestore = true };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
        Select(vm, FanControlMode.Max);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "verify" }, hardware.Calls);
    }

    [TestMethod]
    public void CompassMaxDoesNotTreatFactoryTerminalTargetAsMaxCeiling()
    {
        var hardware = new RecordingFans { FailRestore = true };
        var vm = Create(hardware);
        var reference = FanReferenceResolver.Resolve(new("Predator PHN16-71", "V1.20", "1.05"));
        Assert.AreSame(NativeFanTableLayout.Compass, reference.Layout);
        Set(vm, "_fanReferenceResolution", reference);
        Select(vm, FanControlMode.Max);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "mode:1" }, hardware.Calls);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void HybridActuatorFailureRestoresOwnedTableOrRetries(bool failFirstRestore)
    {
        var hardware = new RecordingFans
        {
            NativeFanTableSupported = true,
            FailCurveWrite = true,
            FailRestore = failFirstRestore
        };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
        Select(vm, FanControlMode.Custom);
        var sample = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", sample);
        Assert.HasCount(1, hardware.NativeTables);
        Assert.HasCount(1, hardware.RestoredModes);
        if (failFirstRestore)
        {
            hardware.FailRestore = false;
            Run(vm, "ProcessFanCurves", sample);
            Assert.HasCount(2, hardware.RestoredModes);
        }
        Assert.HasCount(1, hardware.Calls.Where(c => c.StartsWith("curve:", StringComparison.Ordinal)));
        Assert.AreEqual("mode:0", hardware.Calls[^1]);
        Run(vm, "DisposeFanTelemetry");
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void ResumeRestoreRetryOnlyReleasesFailureLatchAfterVerifiedRecovery(bool remainsFailed)
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true, FailRestore = true };
        var vm = Create(hardware);
        Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
        Select(vm, FanControlMode.Custom);
        Set(vm, "_nativeEcTableApplied", true);
        Set(vm, "_nativeEcTableMode", (byte)1);
        Set(vm, "_fanOverrideActive", true);
        try
        {
            Run(vm, "ReconcileFanOwnershipAfterResume");
            Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
            Run(vm, "RestoreFanMode");
            Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);

            hardware.FailRestore = remainsFailed;
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            Assert.AreEqual(remainsFailed, (bool)typeof(MainViewModel)
                .GetField("_resumeFanRecoveryPending", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!);
            if (remainsFailed)
            {
                Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
                Assert.IsEmpty(hardware.NativeTables);
            }
            else
            {
                Assert.IsNotEmpty(hardware.RestoredModes);
                Assert.AreNotEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
            }
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void ShutdownRestoresOwnedNativeTableEvenWhenFansAreInOemAuto()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Set(vm, "_nativeEcTableApplied", true);
        Set(vm, "_nativeEcTableMode", (byte)4);

        Run(vm, "RestoreFansOnShutdown");

        CollectionAssert.AreEqual(new byte[] { 1 }, hardware.RestoredModes);
    }

    [TestMethod]
    public void DiagnosticsDistinguishRequestsFromUnavailableTemperatureAndFailure()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var sample = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", sample);
        var following = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControllerState.Following, following.State);
        Assert.AreEqual(40, following.CpuRequestPercent);
        Assert.AreEqual(1, following.CpuStage);

        Run(vm, "ProcessFanCurves", sample with { CpuTemp = -1 });
        var waiting = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControllerState.WaitingForCpuTemperature, waiting.State);
        Assert.AreEqual(40, waiting.CpuRequestPercent, "Missing telemetry must retain the last request, not claim a new measurement.");
        Assert.HasCount(1, hardware.Calls);

        hardware.FailWrites = true;
        Select(vm, FanControlMode.Custom);
        Run(vm, "ProcessFanCurves", sample);
        var failed = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControllerState.WriteFailed, failed.State);
        Assert.IsNull(failed.CpuRequestPercent);
    }

    [TestMethod]
    public void PersistentCpuTemperatureLoss_RestoresAutoAndResumesWhenTelemetryReturns()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var sample = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls.ToArray());

        // Age the last-valid reading past the 3 s Software grace window.
        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", sample with { CpuTemp = -1, GpuTemp = -1 });
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
        CollectionAssert.AreEqual(new[] { "curve:40/40", "mode:0" }, hardware.Calls.ToArray());
        Assert.IsTrue((bool)typeof(MainViewModel)
            .GetField("_softwareAwaitingTelemetryRecovery", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);

        hardware.Calls.Clear();
        // Three consecutive fresh valid samples are required before reclaiming Software control.
        Run(vm, "ProcessFanCurves", sample);
        Run(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
        Run(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls.ToArray());
        Assert.IsFalse((bool)typeof(MainViewModel)
            .GetField("_softwareAwaitingTelemetryRecovery", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);
    }

    [TestMethod]
    public void HybridSoftwareKeepsFactoryTableUntilThreeHealthyRecoverySamples()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true };
        var vm = Create(hardware);
        var reference = FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08"));
        Set(vm, "_fanReferenceResolution", reference);
        Select(vm, FanControlMode.Custom);
        var sample = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", sample);
        Assert.HasCount(1, hardware.NativeTables);

        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);
        var missing = sample with { CpuTemp = -1 };
        Run(vm, "ProcessFanCurves", missing);
        CollectionAssert.AreEqual(new byte[] { 1 }, hardware.RestoredModes);
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);

        hardware.Calls.Clear();
        Run(vm, "ProcessFanCurves", missing);
        Run(vm, "ProcessFanCurves", sample);
        Run(vm, "ProcessFanCurves", sample);
        Assert.HasCount(1, hardware.NativeTables);
        Assert.IsEmpty(hardware.Calls);

        Run(vm, "ProcessFanCurves", sample);
        Assert.HasCount(2, hardware.NativeTables);
        Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);
        Assert.DoesNotContain("mode:0", hardware.Calls);
    }

    [TestMethod]
    public void PersistentGpuSensorFailure_DoesNotFlapAutoAndSoftware()
    {
        var hardware = new RecordingFans { NvidiaDisplayPowerState = 1 };
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var ok = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", ok);
        Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);

        var gpuFail = ok with
        {
            GpuTemp = -1,
            GpuSensorSupply = PreySense.Gpu.GpuSensorSupply.ActiveMissingTemperature
        };
        // Age past the 5 s GPU grace so Relinquish runs once.
        Set(vm, "_gpuActiveSensorFailureSinceMs", Environment.TickCount64 - 6_000);
        Run(vm, "ProcessFanCurves", gpuFail);
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
        int modeCallsAfterRelinquish = hardware.Calls.Count(c => c == "mode:0");
        Assert.AreEqual(1, modeCallsAfterRelinquish);

        // Many ticks with valid CPU but still-failing GPU must not reclaim Software or re-enter Auto.
        for (int i = 0; i < 12; i++)
            Run(vm, "ProcessFanCurves", gpuFail with { CpuTemp = 70 });

        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
        Assert.AreEqual(1, hardware.Calls.Count(c => c == "mode:0"));
        Assert.AreEqual(1, hardware.Calls.Count(c => c.StartsWith("curve:", StringComparison.Ordinal)));
        Assert.IsTrue((bool)typeof(MainViewModel)
            .GetField("_softwareAwaitingTelemetryRecovery", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);
    }

    [TestMethod]
    public void FailedAutoRestore_RetriesOnBackoffWhileTelemetryMissing()
    {
        var hardware = new RecordingFans { FailWrites = true };
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        // Seed ownership without needing a successful curve write.
        Set(vm, "_fanOverrideActive", true);
        Set(vm, "_lastValidSoftwareCpuTempC", 54);
        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);

        var missing = hardware.GetCurrentTelemetry() with { CpuTemp = -1, GpuTemp = -1 };
        Run(vm, "ProcessFanCurves", missing);
        Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
        Assert.AreEqual(1, hardware.Calls.Count(c => c == "mode:0"));
        Assert.IsTrue((bool)typeof(MainViewModel)
            .GetField("_softwareAwaitingTelemetryRecovery", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);
        Assert.IsFalse((bool)typeof(MainViewModel)
            .GetField("_softwareAutoRestoreConfirmed", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);

        // Inside backoff: no second Auto attempt.
        Run(vm, "ProcessFanCurves", missing);
        Assert.AreEqual(1, hardware.Calls.Count(c => c == "mode:0"));

        // Past backoff: retry Auto while still missing telemetry.
        Set(vm, "_softwareAutoRestoreRetryMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", missing);
        Assert.AreEqual(2, hardware.Calls.Count(c => c == "mode:0"));
        Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
    }

    [TestMethod]
    public void FailedAutoRestore_SkipsAutoWriteOnThirdReclaimSample()
    {
        var hardware = new RecordingFans { FailWrites = true, NativeFanTableSupported = true };
        var vm = Create(hardware);
        var reference = FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08"));
        Set(vm, "_fanReferenceResolution", reference);
        Select(vm, FanControlMode.Custom);
        Set(vm, "_fanOverrideActive", true);
        Set(vm, "_lastValidSoftwareCpuTempC", 54);
        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);

        var sample = hardware.GetCurrentTelemetry();
        var missing = sample with { CpuTemp = -1, GpuTemp = -1 };
        Run(vm, "ProcessFanCurves", missing);
        Assert.IsFalse((bool)typeof(MainViewModel)
            .GetField("_softwareAutoRestoreConfirmed", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);

        // Allow Auto retries on the first two healthy recovery ticks only.
        hardware.FailWrites = false;
        hardware.Calls.Clear();
        hardware.NativeTables.Clear();
        Set(vm, "_softwareAutoRestoreRetryMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", sample);
        Set(vm, "_softwareAutoRestoreRetryMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", sample);
        int autoBeforeReclaim = hardware.Calls.Count(c => c == "mode:0");
        Assert.IsGreaterThanOrEqualTo(1, autoBeforeReclaim);

        // Third healthy sample reclaims Software without an Auto-then-Software write.
        hardware.Calls.Clear();
        Run(vm, "ProcessFanCurves", sample);
        Assert.DoesNotContain("mode:0", hardware.Calls);
        Assert.HasCount(1, hardware.NativeTables);
        Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);
        Assert.IsFalse((bool)typeof(MainViewModel)
            .GetField("_softwareAwaitingTelemetryRecovery", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);
    }

    [TestMethod]
    public void SoftwareFanUsesConfirmedSaveAndResetBeforeTelemetryRefreshes()
    {
        using var store = new ConfigurationService(Path.Combine(Path.GetTempPath(), $"preysense-fan-tcc-{Guid.NewGuid():N}.json"));
        using var cpu = new CpuThermalLimitControllerTests.FakeCpu();
        var hardware = new RecordingFans();
        var masks = IntelTccTempMasks.Default;
        var controller = new CpuThermalLimitController(cpu, store, masks, masks, () => "hardware", raw =>
            hardware.ConfirmedCpuThermalLimit = raw is ulong confirmed
                ? CpuProchotReadback.TryDecode(confirmed, masks)?.ActivationTemperatureCelsius : null);
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var filter = new SoftwareCpuTempFilter();
        Set(vm, "_softwareCpuTempFilter", filter);
        var sample = hardware.GetCurrentTelemetry() with { CpuTemp = 85, GpuTemp = 60, CpuPkgPowerWatts = 18f };

        try
        {
            Assert.IsTrue(controller.Apply(true, 90, persist: true).Succeeded);
            filter.Update(70, 18f, Environment.TickCount64 - 250);
            Run(vm, "ProcessFanCurves", sample with { CpuEffectiveThermalLimitC = 97 });
            Assert.AreEqual(85d, filter.SmoothedTempC!.Value);

            Assert.IsTrue(controller.Apply(false, null, persist: true).Succeeded);
            filter.Reset();
            filter.Update(70, 18f, Environment.TickCount64 - 250);
            Run(vm, "ProcessFanCurves", sample with { CpuEffectiveThermalLimitC = 90 });
            Assert.IsLessThan(85d, filter.SmoothedTempC!.Value);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void CpuGrace_FreezesFilterDecayOnSoftwarePath()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var hot = hardware.GetCurrentTelemetry() with { CpuTemp = 85, GpuTemp = 70, CpuPkgPowerWatts = 40f };
        Run(vm, "ProcessFanCurves", hot);
        var filter = (SoftwareCpuTempFilter)typeof(MainViewModel)
            .GetField("_softwareCpuTempFilter", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!;
        double? before = filter.SmoothedTempC;
        Assert.IsNotNull(before);

        // Enter CPU last-valid grace with a cooler stale reading — smoothed must not fall.
        Set(vm, "_lastValidSoftwareCpuTempC", 85);
        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 500);
        Run(vm, "ProcessFanCurves", hot with { CpuTemp = -1, GpuTemp = 70, CpuPkgPowerWatts = 40f });
        Assert.AreEqual(FanControllerState.WaitingForCpuTemperature, vm.GetFanControlDiagnostics().State);
        Assert.IsGreaterThanOrEqualTo(before!.Value - 0.01, filter.SmoothedTempC!.Value);
    }

    [TestMethod]
    public void RecoverySampleCount_ResetsWhenCpuGoesInvalidPastGrace()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var sample = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", sample);

        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", sample with { CpuTemp = -1, GpuTemp = -1 });
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);

        // Two valid recovery ticks, then a past-grace invalid stall that never reaches TryAdvance.
        Run(vm, "ProcessFanCurves", sample);
        Run(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(2, (int)typeof(MainViewModel)
            .GetField("_softwareRecoveryValidSamples", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);

        Set(vm, "_lastValidSoftwareCpuTempMs", Environment.TickCount64 - 5_000);
        Run(vm, "ProcessFanCurves", sample with { CpuTemp = -1, GpuTemp = -1 });
        Assert.AreEqual(0, (int)typeof(MainViewModel)
            .GetField("_softwareRecoveryValidSamples", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);

        // A single valid tick after the stall must not reclaim alone.
        hardware.Calls.Clear();
        Run(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
        Assert.AreEqual(1, (int)typeof(MainViewModel)
            .GetField("_softwareRecoveryValidSamples", BindingFlags.NonPublic | BindingFlags.Instance)!
            .GetValue(vm)!);
        Assert.HasCount(0, hardware.Calls);
    }

    [TestMethod]
    public void DiagnosticsAreCachedAndReportAutoWithoutSoftwareStages()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Auto);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        var first = vm.GetFanControlDiagnostics();
        var second = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControllerState.FirmwareAuto, first.State);
        Assert.IsNull(first.CpuRequestPercent);
        Assert.IsNull(first.CpuStage);
        Assert.AreEqual(first, second);
        CollectionAssert.AreEqual(new[] { "mode:0" }, hardware.Calls);
        Assert.AreEqual(0, hardware.PowerModeReads);
    }
    [TestMethod]
    public void MaxOperatesIndependentlyAndReturnsToAutoWithoutRepeatedWrites()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Max);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "mode:1" }, hardware.Calls);
        Assert.AreEqual(100, vm.AppliedCpuFanPercent);
        Select(vm, FanControlMode.Auto);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "mode:1", "mode:0" }, hardware.Calls);
        Assert.IsNull(vm.AppliedCpuFanPercent);
    }
    [TestMethod]
    public void CustomTargetsAreIndependentOfMaxAndReleaseOnExit()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Max);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Select(vm, FanControlMode.Custom);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Assert.AreEqual(40, vm.AppliedCpuFanPercent);
        Assert.AreEqual(40, vm.AppliedGpuFanPercent);
        Run(vm, "ReleaseCustomFans");
        CollectionAssert.AreEqual(new[] { "mode:1", "curve:40/40", "mode:0" }, hardware.Calls);
        Assert.IsNull(vm.AppliedGpuFanPercent);
    }
    [TestMethod]
    public void CustomTargetsSupportIndependentCpuAndGpuFanSpeeds()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Assert.AreEqual(40, vm.AppliedCpuFanPercent);
        Assert.AreEqual(40, vm.AppliedGpuFanPercent);
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
    }
    [TestMethod]
    public void HotSamplesUseSavedCurveAndMissingSamplesDoNotSwitchToAuto()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var normal = hardware.GetCurrentTelemetry();
        Run(vm, "ProcessFanCurves", normal with { CpuTemp = 99, GpuTemp = 90 });
        Run(vm, "ProcessFanCurves", normal with { CpuTemp = -1, GpuTemp = -1 });
        Run(vm, "ProcessFanCurves", normal);
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
        Assert.AreEqual(0, hardware.PowerModeReads);
        Assert.AreEqual(40, vm.AppliedCpuFanPercent);
    }

    [TestMethod]
    public void FailedFanWriteDoesNotFallbackOrRetryUntilExplicitReset()
    {
        var hardware = new RecordingFans { FailWrites = true };
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        for (int i = 0; i < 10; i++)
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
        Assert.IsNull(vm.AppliedCpuFanPercent);
        hardware.FailWrites = false;
        Select(vm, FanControlMode.Custom);
        Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        Assert.HasCount(2, hardware.Calls);
        Assert.AreEqual(40, vm.AppliedCpuFanPercent);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task FailedMaxWriteIsReportedByApplyInsteadOfClaimingSuccess()
    {
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        var hardware = new RecordingFans { FailWrites = true };
        var vm = Create(hardware);
        try
        {
            store.Update(config => config.Fans.Balanced.ControlMode = (int)FanControlMode.Max);
            await Assert.ThrowsAsync<InvalidOperationException>(() => vm.ApplyFanProfileAsync());
            CollectionAssert.AreEqual(new[] { "verify", "mode:1" }, hardware.Calls);
            for (int i = 0; i < 5; i++) Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            CollectionAssert.AreEqual(new[] { "verify", "mode:1" }, hardware.Calls);
        }
        finally { Run(vm, "DisposeFanTelemetry"); store.Save(original); }
    }

    [TestMethod]
    public void AutoFanWriteFailsImmediatelyWithoutTransientRetries()
    {
        var hardware = new RecordingFans { FailWrites = true };
        var vm = Create(hardware);
        Select(vm, FanControlMode.Auto);
        for (int i = 0; i < 5; i++)
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
        CollectionAssert.AreEqual(new[] { "mode:0" }, hardware.Calls);
    }

    [TestMethod]
    [DataRow(-1)]
    [DataRow(0)]
    public void CustomControlWritesFromCpuTemperatureWhenGpuIsAsleep(int gpuTemperature)
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        Select(vm, FanControlMode.Custom);
        var temperatures = hardware.GetCurrentTelemetry() with { CpuTemp = 78, GpuTemp = gpuTemperature, CpuRpm = -1, GpuRpm = -1 };
        Run(vm, "ProcessFanCurves", temperatures);
        Run(vm, "ProcessFanCurves", temperatures);
        CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
        Assert.AreEqual(0, hardware.PowerModeReads);
    }

    [TestMethod]
    [DoNotParallelize]
    public void SoftwareProfileAppliesTheFirstValidTemperatureSample()
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        TelemetryCoordinator.Reset();
        try
        {
            var profile = FanCurveProfile.CreateDefault(1);
            profile.ControlMode = FanControlMode.Custom;
            profile.CustomMethod = CustomFanControlMethod.Software;
            profile.DecreaseDelaySeconds = 5;
            var sample = hardware.GetCurrentTelemetry();
            Run(vm, "ApplyRunningFanProfile", (byte)1, profile);
            Run(vm, "ProcessFanCurves", sample with { CpuTemp = -1, GpuTemp = -1 });
            Assert.HasCount(0, hardware.Calls);
            Run(vm, "ProcessFanCurves", sample);
            Assert.HasCount(1, hardware.Calls);
            Assert.AreEqual(FanControllerState.Following, vm.GetFanControlDiagnostics().State);
        }
        finally
        {
            Run(vm, "DisposeFanTelemetry");
            TelemetryCoordinator.Reset();
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public void OnlyCustomControlSubscribesToSharedTemperatureSamples()
    {
        TelemetryCoordinator.Reset();
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        try
        {
            int samples = 0;
            TelemetryCoordinator.ConfigureSampler(() =>
            {
                samples++;
                return TelemetrySnapshot.Empty with { CpuTemp = 78, GpuTemp = -1, IsValid = true, IsFanOnly = true };
            });
            Select(vm, FanControlMode.Auto);
            Run(vm, "UpdateFanDemand");
            TelemetryCoordinator.Poll();
            Assert.AreEqual(0, samples);
            Select(vm, FanControlMode.Custom);
            Run(vm, "UpdateFanDemand");
            Assert.AreEqual(TelemetryMetrics.Temperatures | TelemetryMetrics.CpuPower | TelemetryMetrics.CpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, samples);
            CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
            Select(vm, FanControlMode.Max);
            Run(vm, "UpdateFanDemand");
            Assert.AreEqual(TelemetryMetrics.None, TelemetryCoordinator.RequestedMetrics);
        }
        finally { Run(vm, "DisposeFanTelemetry"); TelemetryCoordinator.Reset(); }
    }

    [TestMethod]
    [DoNotParallelize]
    public void SavingADraftKeepsTheCurrentCurveFollowingTemperature()
    {
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        TelemetryCoordinator.Reset();
        try
        {
            Select(vm, FanControlMode.Custom);
            Run(vm, "UpdateFanDemand");
            var draft = FanCurveProfile.CreateDefault(1);
            draft.ControlMode = FanControlMode.Auto;
            vm.SaveFanProfile(1, draft);
            Assert.AreEqual(FanControlMode.Auto, vm.LoadFanProfile(1).ControlMode);
            Assert.AreEqual(TelemetryMetrics.Temperatures | TelemetryMetrics.CpuPower | TelemetryMetrics.CpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
            TelemetryCoordinator.ConfigureSampler(() => TelemetrySnapshot.Empty with
            {
                CpuTemp = 78, IsValid = true, IsFanOnly = true
            });
            TelemetryCoordinator.Poll();
            CollectionAssert.AreEqual(new[] { "curve:40/40" }, hardware.Calls);
        }
        finally
        {
            Run(vm, "DisposeFanTelemetry");
            TelemetryCoordinator.Reset();
            store.Save(original);
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public void FailedFanSavePreservesTheCommittedProfileAndCanBeRetried()
    {
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        var vm = Create(new RecordingFans());
        try
        {
            store.Save(original);
            var draft = vm.LoadFanProfile(1);
            var priorMode = draft.ControlMode;
            draft.ControlMode = priorMode == FanControlMode.Max ? FanControlMode.Auto : FanControlMode.Max;
            using (var locked = System.IO.File.Open(store.ConfigPath, System.IO.FileMode.Open,
                       System.IO.FileAccess.Read, System.IO.FileShare.Read))
            {
                Assert.ThrowsExactly<System.IO.IOException>(() => vm.SaveFanProfile(1, draft));
                Assert.AreEqual(priorMode, vm.LoadFanProfile(1).ControlMode);
            }
            vm.SaveFanProfile(1, draft);
            Assert.AreEqual(draft.ControlMode, vm.LoadFanProfile(1).ControlMode);
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task FailedModeReadReleasesCustomFanDemand()
    {
        TelemetryCoordinator.Reset();
        var vm = Create(new RecordingFans { ModeReadable = false });
        try
        {
            Select(vm, FanControlMode.Custom);
            Run(vm, "UpdateFanDemand");
            Assert.AreEqual(TelemetryMetrics.Temperatures | TelemetryMetrics.CpuPower | TelemetryMetrics.CpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
            await Assert.ThrowsAsync<InvalidOperationException>(() => vm.ApplyFanProfileAsync());
            Assert.AreEqual(TelemetryMetrics.None, TelemetryCoordinator.RequestedMetrics);
        }
        finally { Run(vm, "DisposeFanTelemetry"); TelemetryCoordinator.Reset(); }
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void FactoryBoost_UsesDirectRequestsAndRecoversToAutoOnFailure(bool rom)
    {
        var hardware = new RecordingFans();
        var vm = Create(hardware);
        try
        {
            var identity = rom
                ? new FanReferenceIdentity("Predator PHN16-72", "V1.20", "1.15") { BoardProduct = "EQE_RTX" }
                : new FanReferenceIdentity("Predator PH16-72", "V1.11", "1.05") { BoardProduct = "eTron_RTX" };
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(identity, directEcVariantBit: 0));
            Set(vm, "_romBoost", rom);
            var profile = new FanCurveProfile { ControlMode = FanControlMode.Custom, RomCurve = rom ? CompalFanCurve.ForNeo(1, false) : null,
                SoftwareCoolingPoints = [new() { CpuTempC = 54, GpuTempC = 48, CoolingPercent = 43, GpuCoolingPercent = 72 }] };
            Run(vm, "ApplyRunningFanProfile", (byte)1, profile);
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            CollectionAssert.AreEqual(new[] { rom ? "boost:40/70" : "boost:43/72" }, hardware.Calls.ToArray());
            hardware.FailBoost = true;
            profile.SoftwareCoolingPoints[0].CoolingPercent = 80;
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            Assert.AreEqual("mode:0", hardware.Calls[^1]);
            Assert.IsEmpty(hardware.NativeTables);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void ManualBoostAppliesOnceWithoutCurveTicksAndRecoversPartialWrites(bool fail)
    {
        var hardware = new RecordingFans { IsDirectEcBoostSupported = false, FailBoost = fail };
        var vm = Create(hardware);
        Set(vm, "_manualFanBoost", true);
        var profile = new FanCurveProfile { ControlMode = FanControlMode.Custom };
        try
        {
            Assert.IsTrue(vm.SupportsCustomFanModeFor(1, profile));
            Assert.IsFalse(vm.SupportsFanCurvesFor(1, profile));
            Run(vm, "ApplyRunningFanProfile", (byte)1, profile);
            CollectionAssert.AreEqual(new[] { "mode:0" }, hardware.Calls.ToArray());
            hardware.Calls.Clear();
            profile.WmiCpuBoostPercent = 24;
            profile.WmiGpuBoostPercent = 37;
            Run(vm, "ApplyRunningFanProfile", (byte)1, profile);
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
            CollectionAssert.AreEqual(fail ? new[] { "manual:24/37", "mode:0" } : new[] { "manual:24/37" },
                hardware.Calls.ToArray());
            Assert.AreEqual(fail ? FanControllerState.WriteFailed : FanControllerState.FixedBoost,
                vm.GetFanControlDiagnostics().State);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task ApplyFanProfileAsync_BreaksOutOfStuckResumeOwnershipLockoutOnceFactoryVerifies()
    {
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        var hardware = new RecordingFans { NativeFanTableSupported = true, FailRestore = false };
        var vm = Create(hardware);
        try
        {
            store.Update(config => config.Fans.Balanced.ControlMode = (int)FanControlMode.Auto);
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Set(vm, "_nativeEcTableApplied", true);
            Set(vm, "_nativeEcTableMode", (byte)1);
            Set(vm, "_resumeRequiresFanOwnershipProof", true);
            Set(vm, "_resumeFanRecoveryPending", true);
            Set(vm, "_fanWriteFailed", true);
            Set(vm, "_fanRestoreRetries", 0);

            await vm.ApplyFanProfileAsync();

            Assert.IsFalse((bool)typeof(MainViewModel)
                .GetField("_resumeFanRecoveryPending", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!);
            Assert.IsFalse((bool)typeof(MainViewModel)
                .GetField("_resumeRequiresFanOwnershipProof", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!);
            Assert.AreNotEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
            Assert.IsNotEmpty(hardware.RestoredModes);
        }
        finally { Run(vm, "DisposeFanTelemetry"); store.Save(original); }
    }

    [TestMethod]
    [DataRow(1, false)]
    [DataRow(3, true)]
    public void HybridBaselineWrite_RetriesTransientFailureAndSurfacesDetailOnPersistentFailure(int failures, bool expectWriteFailed)
    {
        var hardware = new RecordingFans
        {
            NativeFanTableSupported = true,
            HybridApplyFailuresRemaining = failures,
            HybridApplyFailureDetail = "EC XRAM busy after mode transition."
        };
        var vm = Create(hardware);
        try
        {
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Select(vm, FanControlMode.Custom);
            for (int tick = 0; tick < 3; tick++)
            {
                Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());
                if (vm.GetFanControlDiagnostics().State == FanControllerState.WriteFailed)
                    break;
                if (hardware.NativeTables.Count > 0)
                    break;
            }

            if (expectWriteFailed)
            {
                Assert.AreEqual(3, hardware.HybridApplyAttempts);
                Assert.AreEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
                StringAssert.Contains(
                    (string)typeof(MainViewModel).GetField("_lastFanWriteError", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!,
                    "EC XRAM busy after mode transition.");
            }
            else
            {
                Assert.AreEqual(2, hardware.HybridApplyAttempts);
                Assert.AreNotEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
                Assert.HasCount(1, hardware.NativeTables);
            }
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void ReconcileFanOwnershipAfterResume_RetriesTransientFailureBeforeLatching()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true, RestoreFailuresRemaining = 1 };
        var vm = Create(hardware);
        try
        {
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Select(vm, FanControlMode.Custom);
            Set(vm, "_nativeEcTableApplied", true);
            Set(vm, "_nativeEcTableMode", (byte)1);
            Set(vm, "_fanOverrideActive", true);

            Run(vm, "ReconcileFanOwnershipAfterResume");

            Assert.IsFalse((bool)typeof(MainViewModel)
                .GetField("_resumeFanRecoveryPending", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!);
            Assert.AreNotEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
            Assert.HasCount(1, hardware.RestoredModes);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void TryRestoreFactoryFanTableIfOwned_UsesVerifiedLiveModeInsteadOfStaleMode()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true, TestMode = 0 };
        var vm = Create(hardware);
        try
        {
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Set(vm, "_nativeEcTableApplied", true);
            Set(vm, "_nativeEcTableMode", (byte)5);
            Set(vm, "_resumeRequiresFanOwnershipProof", true);

            bool ok = (bool)typeof(MainViewModel)
                .GetMethod("TryRestoreFactoryFanTableIfOwned", BindingFlags.NonPublic | BindingFlags.Instance)!
                .Invoke(vm, new object[] { (byte)5 })!;

            Assert.IsTrue(ok);
            CollectionAssert.AreEqual(new byte[] { 0 }, hardware.RestoredModes.ToArray());
            Assert.IsFalse((bool)typeof(MainViewModel)
                .GetField("_resumeRequiresFanOwnershipProof", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(vm)!);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    public void ShutdownFlag_SuppressesFanCurveReapplyAndPostSwitchFanUpdates()
    {
        var hardware = new RecordingFans { NativeFanTableSupported = true, FailWrites = true };
        var vm = Create(hardware);
        try
        {
            Set(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Select(vm, FanControlMode.Custom);
            Set(vm, "_fanShutdownInProgress", true);

            Run(vm, "RestoreFanModeAfterSwitch", (byte)0);
            Run(vm, "ProcessFanCurves", hardware.GetCurrentTelemetry());

            Assert.IsEmpty(hardware.Calls);
            Assert.IsEmpty(hardware.NativeTables);
            Assert.AreNotEqual(FanControllerState.WriteFailed, vm.GetFanControlDiagnostics().State);
        }
        finally { Run(vm, "DisposeFanTelemetry"); }
    }

    [TestMethod]
    [DataRow(true, false)]
    [DataRow(true, true)]
    [DataRow(false, false)]
    public async Task NeoPerformanceEditorUsesQualifiedSoftwareCurveWithoutWritingFans(bool qualified, bool missingSelector)
    {
        var hardware = new RecordingFans
        {
            FanReferenceIdentity = new("Predator PHN16-72", "V1.20", "1.15") { BoardProduct = "EQE_RTX" },
            RomBoostQualified = qualified,
            MissingSelector = missingSelector,
            IsDirectEcBoostSupported = qualified,
            TestMode = 4
        };
        var vm = Create(hardware);
        await vm.EnsureFanCapabilitiesProbedAsync();
        var profile = vm.LoadFanProfile(4);
        Assert.AreEqual(qualified, profile.RomCurve is not null);
        Assert.AreEqual(qualified, vm.SupportsFanCurvesFor(4, profile));
        Assert.AreEqual(qualified, vm.SupportsCustomFanModeFor(4, profile));
        var diagnostics = vm.GetFanControlDiagnostics();
        Assert.AreEqual(qualified, diagnostics.RpmEditorAvailable);
        if (missingSelector)
        {
            Assert.IsTrue(profile.RomCurve!.UsesCombinedEstimate);
            Assert.Contains("both ROM profiles", diagnostics.TableVariant!);
        }
        Assert.IsFalse(vm.UsesFanSliders(4));
        Assert.IsFalse(vm.SupportsFirmwareFanCurve(4));
        Assert.IsEmpty(hardware.Calls);
    }

    private sealed class RecordingFans : MockHardwareService, IHardwareService
    {
        public bool RomBoostQualified { get; init; }
        public bool MissingSelector { get; init; }
        public bool TryQualifyRomBoost() => RomBoostQualified;
        public CompalFanCurve? GetRomFanCurve(byte mode) => !RomBoostQualified ? null :
            CompalFanBoost.CurveFor(mode, MissingSelector ? CompalFanBoost.Calibration.NeoUnknown : CompalFanBoost.Calibration.NeoDefault);
        public bool IsDirectEcBoostSupported { get; set; } = true;
        public bool IsZpcFirmwareFanTableSupported { get; init; }
        public byte TestMode { get; init; } = 1;
        public int? NvidiaDisplayPowerState { get; init; }
        public int? GetNvidiaDisplayPowerState() => NvidiaDisplayPowerState;
        public int? ConfirmedCpuThermalLimit { get; set; }
        public int? GetEffectiveCpuThermalLimitCelsius(int? sampledLimit) => ConfirmedCpuThermalLimit ?? sampledLimit;
        public List<string> Calls { get; } = new();
        public List<byte[]> NativeTables { get; } = new();
        public List<byte> RestoredModes { get; } = new();
        public bool FailRestore { get; set; }
        public int RestoreFailuresRemaining { get; set; }
        public int HybridApplyFailuresRemaining { get; set; }
        public string HybridApplyFailureDetail { get; set; } = string.Empty;
        public int HybridApplyAttempts { get; private set; }

        public bool TryVerifyNativeEcFactoryTable(int variantBit, out string detail)
        {
            Calls.Add("verify");
            if (RestoreFailuresRemaining > 0)
            {
                RestoreFailuresRemaining--;
                detail = "Factory table still settling.";
                return false;
            }
            detail = FailRestore ? "Factory table did not verify." : string.Empty;
            return !FailRestore;
        }

        public bool TryRestoreNativeEcFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            RestoredModes.Add(wmiMode);
            Calls.Add($"restore:{wmiMode}");
            detail = FailRestore ? "Factory table did not verify." : string.Empty;
            return !FailRestore;
        }


        public bool TryApplyNativeEcFanTable(byte mode, ReadOnlySpan<byte> table, out string detail)
        {
            HybridApplyAttempts++;
            if (HybridApplyFailuresRemaining > 0)
            {
                HybridApplyFailuresRemaining--;
                detail = HybridApplyFailureDetail;
                return false;
            }
            NativeTables.Add(table.ToArray());
            detail = string.Empty;
            return true;
        }
        public bool FailWrites { get; set; }
        public bool FailCurveWrite { get; init; }
        public bool FailBoost { get; set; }
        public bool SetManualFanBoost(byte cpu, byte gpu)
        {
            Calls.Add($"manual:{cpu}/{gpu}");
            return !FailBoost;
        }

        public bool TrySetFactoryBoost(byte mode, int group, byte cpu, byte gpu)
        {
            Calls.Add($"boost:{cpu}/{gpu}");
            return !FailBoost;
        }
        public bool ModeReadable { get; init; } = true;
        public int PowerModeReads { get; private set; }
        public bool TryGetPowerMode(out byte mode) { PowerModeReads++; mode = TestMode; return ModeReadable; }
        public new bool SetFanMode(byte cpuMode, byte gpuMode) { Calls.Add($"mode:{cpuMode}"); return !FailWrites; }
        public new bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) { Calls.Add($"curve:{cpuPercentage}/{gpuPercentage}"); return !FailWrites && !FailCurveWrite; }
    }
}
