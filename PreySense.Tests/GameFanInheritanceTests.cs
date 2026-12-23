using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Xml.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class GameFanInheritanceTests
{
    private static (MainViewModel Vm, MockHardwareService Hardware, PreySenseConfig OriginalConfig) CreateTestHarness(
        byte initialMode = 1,
        MockHardwareService? hardwareOverride = null)
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        var cfg = original.Clone();
        cfg.Fans.InterpolationMode = (int)FanCurveInterpolationMode.Linear;
        cfg.Fans.CustomMethod = (int)CustomFanControlMethod.Software;
        cfg.Fans.HysteresisCelsius = 4;
        cfg.Fans.DecreaseDelaySeconds = 10;
        cfg.Fans.SoftwareResponseMode = (int)SoftwareFanResponseMode.Smooth;
        cfg.Fans.Balanced.ControlMode = (int)FanControlMode.Auto;
        cfg.Fans.Turbo.ControlMode = (int)FanControlMode.Custom;
        cfg.Fans.Turbo.SoftwareCoolingPoints =
        [
            new SoftwareCoolingPoint { CpuTempC = 55, GpuTempC = 52, CoolingPercent = 0 },
            new SoftwareCoolingPoint { CpuTempC = 80, GpuTempC = 78, CoolingPercent = 75 },
            .. Enumerable.Range(1, 12).Select(offset => new SoftwareCoolingPoint
            {
                CpuTempC = 80 + offset,
                GpuTempC = 78 + offset,
                CoolingPercent = 75 + offset * 2
            })
        ];
        cfg.Tuning.GpuBasePowerWatts = 85;
        foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
        {
            cfg.Tuning.FactoryDefaults[mode] = new()
            {
                CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, GpuWatts = 140
            };
        }
        store.Save(cfg);

        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var hardware = hardwareOverride ?? new MockHardwareService();
        void Set(string name, object value) => typeof(MainViewModel).GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
        Set("_hw", hardware);
        Set("_dispatcher", System.Windows.Threading.Dispatcher.CurrentDispatcher);
        Set("_modeSwitchGate", new SemaphoreSlim(1, 1));
        Set("_modeSwitchLock", new object());
        Set("_exclusiveGameSession", new GameSessionCoordinator());
        Set("_fanControlGate", new object());
        Set("_fanFollower", new FanCurveFollower());
        Set("_softwareCpuTempFilter", new SoftwareCpuTempFilter());
        Set("_quickTuningEdits", new MainViewModel.QuickTuningChange());
        Set("_isHardwareTuningEnabled", true);
        Set("_pendingHardwareMode", (byte)0xFF);
        void Select(byte mode)
        {
            Set("_activePowerMode", mode);
            hardware.SetPowerMode(mode);
            typeof(MainViewModel).GetMethod("RestoreFanMode", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(vm, null);
        }
        Select(initialMode);
        vm.TuningConfigurationReader = () => store.GetCurrent();
        vm.GameModeSwitcher = mode => { Select(mode); return Task.FromResult(true); };
        vm.CpuBoostWriter = _ => true;
        vm.DriverTuningExecutor = _ => new(true, "ok");
        return (vm, hardware, original);
    }

    private static void Cleanup(MainViewModel vm, PreySenseConfig original)
    {
        ConfigurationService.Instance.Save(original);
        var gate = (SemaphoreSlim)typeof(MainViewModel).GetField("_modeSwitchGate", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm)!;
        gate.Dispose();
    }

    private static FanCurveProfile? GetRunningFanProfile(MainViewModel vm) =>
        (FanCurveProfile?)typeof(MainViewModel).GetField("_runningFanProfile", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm);

    private sealed class WmiOnlyFans : MockHardwareService, IHardwareService
    {
        public bool IsDirectEcBoostSupported => false;
    }

    private sealed class ModeSwitchHardware : MockHardwareService, IHardwareService
    {
        public int ModeReads, ModeWrites, ThermalReconciliations;
        public List<byte> FanWrites { get; } = [];
        public byte? ReportedMode { get; set; }
        public bool HasOwnedZpcFanTable { get; set; }
        public byte? RestoredTableMode { get; private set; }

        public bool TryRestoreNativeEcFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            RestoredTableMode = wmiMode;
            HasOwnedZpcFanTable = false;
            detail = "Verified";
            return true;
        }

        public override bool SetPowerMode(byte mode)
        {
            ModeWrites++;
            return base.SetPowerMode(mode);
        }

        public bool TryGetPowerMode(out byte mode)
        {
            ModeReads++;
            mode = ReportedMode ?? CurrentPowerMode;
            return true;
        }

        public void ReconcileCpuThermalLimit() => ThermalReconciliations++;
        public new bool SetFanMode(byte cpuMode, byte gpuMode)
        {
            FanWrites.Add(cpuMode);
            return true;
        }
    }

    private static void PrepareModeSwitch(MainViewModel vm)
    {
        void Set(string name, object? value) => typeof(MainViewModel)
            .GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
        Set("_dispatcher", null);
        Set("_sessionPersistGate", new object());
        Set("_sessionPersistenceClosed", true);
        vm.ModeToastPresenter = (_, _) => { };
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task ConfirmedModeSwitch_AutoToAutoUsesOneModeReadAndNoFanWrite(bool applyCustomLimits)
    {
        var hardware = new ModeSwitchHardware();
        var (vm, _, original) = CreateTestHarness(hardwareOverride: hardware);
        try
        {
            PrepareModeSwitch(vm);
            ConfigurationService.Instance.Update(cfg =>
            {
                cfg.Fans.Performance.ControlMode = (int)FanControlMode.Auto;
                cfg.Fans.Quiet.ControlMode = (int)FanControlMode.Max;
            });
            vm.TuningConfigurationReader = () => new PreySenseConfig();
            vm.DriverTuningExecutor = _ => throw new AssertFailedException("No driver transaction expected.");
            CollectionAssert.AreEqual(new byte[] { 0 }, hardware.FanWrites, "Startup must establish Auto.");
            hardware.ModeReads = hardware.ModeWrites = 0;
            hardware.FanWrites.Clear();

            Assert.IsTrue(await vm.ApplyModeSwitchAsync(4, applyCustomLimits));
            Assert.AreEqual(1, hardware.ModeWrites);
            Assert.AreEqual(1, hardware.ModeReads);
            Assert.AreEqual(1, hardware.ThermalReconciliations);
            Assert.AreEqual((byte)4, vm.ActivePowerMode);
            Assert.IsEmpty(hardware.FanWrites);
            var fans = vm.GetFanControlDiagnostics();
            Assert.AreEqual(FanControllerState.FirmwareAuto, fans.State);
            Assert.AreEqual((byte)4, fans.PowerMode);

            Assert.IsTrue(await vm.ApplyModeSwitchAsync(0, applyCustomLimits));
            Assert.IsTrue(await vm.ApplyModeSwitchAsync(1, applyCustomLimits));
            CollectionAssert.AreEqual(new byte[] { 1, 0 }, hardware.FanWrites);
            Assert.AreEqual(5, hardware.ModeReads, "Both fan writes need a fresh live mode.");

            hardware.HasOwnedZpcFanTable = true;
            Assert.IsTrue(await vm.ApplyModeSwitchAsync(4, applyCustomLimits));
            Assert.AreEqual((byte)4, hardware.RestoredTableMode);
            Assert.AreEqual(7, hardware.ModeReads, "Owned tables always require live mode reconciliation.");
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task ModeMismatch_BlocksTuningOrRejectsStaleDriverResult(bool mismatchBeforeTuning)
    {
        var hardware = new ModeSwitchHardware();
        var (vm, _, original) = CreateTestHarness(hardwareOverride: hardware);
        try
        {
            PrepareModeSwitch(vm);
            var config = new PreySenseConfig();
            config.Tuning.Performance.ApplyCpuLimits = true;
            config.Tuning.Performance.CpuPl1Watts = 50;
            config.Tuning.Performance.CpuPl2Watts = 90;
            vm.TuningConfigurationReader = () => config;
            int transactions = 0, notifications = 0;
            vm.ModeToastPresenter = (_, _) => notifications++;
            if (mismatchBeforeTuning) hardware.ReportedMode = 1;
            vm.DriverTuningExecutor = _ =>
            {
                transactions++;
                hardware.ReportedMode = 1;
                return new(true, "verified");
            };
            Assert.IsFalse(await vm.ApplyModeSwitchAsync(4));
            Assert.AreEqual(mismatchBeforeTuning ? 0 : 1, transactions);
            Assert.AreEqual(0, notifications);
            Assert.AreEqual((byte)1, vm.ActivePowerMode);
            Assert.AreEqual(1, hardware.ThermalReconciliations);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public async Task WmiOnlyGameCustom_FallsBackToAutoWithoutApplyingSliders()
    {
        var (vm, _, original) = CreateTestHarness(hardwareOverride: new WmiOnlyFans());
        try
        {
            var config = ConfigurationService.Instance.GetCurrent().Clone();
            config.Fans.Turbo.WmiCpuBoostPercent = 24;
            config.Fans.Turbo.WmiGpuBoostPercent = 37;
            ConfigurationService.Instance.Save(config);
            var game = new GameProfile
            {
                PowerMode = 5,
                ApplyFanOverride = true,
                FanMode = FanControlMode.Custom
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
            Assert.AreEqual((byte)5, vm.ActivePowerMode);
            Assert.IsNull(vm.AppliedCpuFanPercent);
            Assert.IsNull(vm.AppliedGpuFanPercent);
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
            Assert.IsNull(vm.AppliedCpuFanPercent);
            Assert.IsNull(vm.AppliedGpuFanPercent);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public async Task BalancedToTurboGame_InheritFalse_FollowsTurboCustomCurve_AndRestoresOnExit()
    {
        var (vm, _, original) = CreateTestHarness(initialMode: 1);
        try
        {
            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 5,
                ApplyFanOverride = false,
                FanMode = FanControlMode.Auto
            };

            bool ok = await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath));
            Assert.IsTrue(ok);
            Assert.AreEqual((byte)5, vm.ActivePowerMode);
            var running = GetRunningFanProfile(vm);
            Assert.IsNotNull(running);
            Assert.AreEqual(FanControlMode.Custom, running.ControlMode);
            Assert.AreEqual(4, running.HysteresisCelsius);
            Assert.AreEqual(0, running.DecreaseDelaySeconds);
            Assert.AreEqual(SoftwareFanResponseMode.Smooth, running.SoftwareResponseMode);

            await vm.EndExclusiveGameSessionAsync();
            Assert.AreEqual((byte)1, vm.ActivePowerMode);
            Assert.AreEqual(FanControlMode.Auto, GetRunningFanProfile(vm)?.ControlMode);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public async Task AlreadyInTurbo_LaunchTurboGame_InheritFalse_FollowsTurboCustomCurve()
    {
        var (vm, _, original) = CreateTestHarness(initialMode: 5);
        try
        {
            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 5,
                ApplyFanOverride = false,
                FanMode = FanControlMode.Auto
            };

            bool ok = await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath));
            Assert.IsTrue(ok);
            Assert.AreEqual(FanControlMode.Custom, GetRunningFanProfile(vm)?.ControlMode);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    [DataRow(CustomFanControlMethod.Software)]
    [DataRow(CustomFanControlMethod.NativeEc)]
    public async Task ExplicitFanOverrides_ApplyAutoMaxCustom_AndDisableRestoresInherited(CustomFanControlMethod method)
    {
        var factoryHardware = new FactoryRestoringFanHardware();
        var (vm, hardware, original) = CreateTestHarness(initialMode: 1, hardwareOverride: factoryHardware);
        try
        {
            var config = ConfigurationService.Instance.GetCurrent().Clone();
            config.Fans.CustomMethod = (int)method;
            config.Fans.Turbo.NativeCustomCpuCeilingRpm = 4500;
            config.Fans.Turbo.NativeCustomGpuCeilingRpm = 4600;
            ConfigurationService.Instance.Save(config);
            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 5,
                ApplyFanOverride = true,
                FanMode = FanControlMode.Max
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath)));
            Assert.AreEqual(FanControlMode.Max, GetRunningFanProfile(vm)?.ControlMode);
            Assert.AreEqual(100, vm.AppliedCpuFanPercent);

            long gen = vm.ExclusiveGameSession.Generation;
            Assert.IsNull(await vm.ApplyQuickTuningAsync(gen, new(ApplyFanOverride: true, FanMode: FanControlMode.Auto)));
            Assert.AreEqual(FanControlMode.Auto, GetRunningFanProfile(vm)?.ControlMode);
            Assert.IsNull(vm.AppliedCpuFanPercent);

            // Disabling override immediately restores Turbo's inherited Custom fan profile.
            Assert.IsNull(await vm.ApplyQuickTuningAsync(gen, new(ApplyFanOverride: false)));
            Assert.AreEqual(FanControlMode.Custom, GetRunningFanProfile(vm)?.ControlMode);

            Assert.IsNull(await vm.ApplyQuickTuningAsync(gen, new(ApplyFanOverride: true, FanMode: FanControlMode.Custom)));
            var profile = GetRunningFanProfile(vm);
            Assert.IsNotNull(profile);
            Assert.AreEqual(method, profile.CustomMethod);
            Assert.AreEqual(4500, profile.NativeCustomCpuCeilingRpm);
            Assert.AreEqual(4600, profile.NativeCustomGpuCeilingRpm);
            Assert.IsNotNull(profile.SoftwareCoolingPoints);
            Assert.HasCount(14, profile.SoftwareCoolingPoints);
            var point = profile.SoftwareCoolingPoints[1];
            Assert.AreEqual(80, point.CpuTempC);
            Assert.AreEqual(78, point.GpuTempC);
            Assert.AreEqual(75, point.CoolingPercent);

            // A mode event must keep the active game override.
            Assert.IsNull(await vm.ApplyQuickTuningAsync(gen, new(ApplyFanOverride: true, FanMode: FanControlMode.Max)));
            Assert.IsTrue(factoryHardware.FactoryVerified);
            typeof(MainViewModel).GetMethod("RestoreFanMode", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(vm, null);
            Assert.AreEqual(FanControlMode.Max, GetRunningFanProfile(vm)?.ControlMode);
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
            Assert.AreEqual((byte)1, vm.ActivePowerMode);
            Assert.AreEqual(FanControlMode.Auto, GetRunningFanProfile(vm)?.ControlMode);
        }
        finally { Cleanup(vm, original); }
    }

    private sealed class FactoryRestoringFanHardware : MockHardwareService, IHardwareService
    {
        public bool FactoryVerified { get; private set; }

        public bool TryVerifyNativeEcFactoryTable(int variantBit, out string detail)
        {
            FactoryVerified = true;
            detail = string.Empty;
            return true;
        }

        public bool TryRestoreNativeEcFactoryTable(byte mode, int variantBit, out string detail)
        {
            FactoryVerified = true;
            detail = string.Empty;
            return true;
        }
    }

    private sealed class FailingFanHardware : MockHardwareService, IHardwareService
    {
        public bool FailFanWrites { get; set; }
        public new bool SetFanMode(byte cpuMode, byte gpuMode) => !FailFanWrites;
        public new bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) => !FailFanWrites;
    }

    [TestMethod]
    public async Task QuickTuningModeSwitch_InheritFalse_InheritsNewModeFanProfile()
    {
        var (vm, _, original) = CreateTestHarness(initialMode: 1);
        try
        {
            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 1,
                ApplyFanOverride = false,
                FanMode = FanControlMode.Auto
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath)));
            Assert.AreEqual(FanControlMode.Auto, GetRunningFanProfile(vm)?.ControlMode);

            long gen = vm.ExclusiveGameSession.Generation;
            Assert.IsNull(await vm.ApplyQuickTuningAsync(gen, new(PowerMode: 5)));
            Assert.AreEqual((byte)5, vm.ActivePowerMode);
            Assert.AreEqual(FanControlMode.Custom, GetRunningFanProfile(vm)?.ControlMode);
            Assert.IsFalse(vm.GetQuickTuningState(gen)!.ApplyFanOverride);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public async Task QuickTuningFailedFanWrite_DoesNotMarkOverrideAsApplied()
    {
        var hardware = new FailingFanHardware();
        var (vm, _, original) = CreateTestHarness(initialMode: 1, hardwareOverride: hardware);
        try
        {
            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 1,
                ApplyFanOverride = false,
                FanMode = FanControlMode.Auto
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath)));
            long gen = vm.ExclusiveGameSession.Generation;

            hardware.FailFanWrites = true;
            string? error = await vm.ApplyQuickTuningAsync(gen, new(ApplyFanOverride: true, FanMode: FanControlMode.Max));
            Assert.IsNotNull(error);
            Assert.IsFalse(vm.GetQuickTuningState(gen)!.ApplyFanOverride);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public void MainWindowXaml_HasShowInTaskbarTrue()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "PreySense.slnx")))
            dir = dir.Parent;
        Assert.IsNotNull(dir, "Could not locate repository root.");

        var doc = XDocument.Load(Path.Combine(dir.FullName, "PreySense.Frontend", "MainWindow.xaml"));
        Assert.AreEqual("True", doc.Root?.Attribute("ShowInTaskbar")?.Value);
    }

    [TestMethod]
    [DataRow(CustomFanControlMethod.Software)]
    [DataRow(CustomFanControlMethod.NativeEc)]
    public async Task CustomDesktopToGameAndExit_PreservesCustomFanCurveAndMethod(CustomFanControlMethod method)
    {
        var factoryHardware = new FactoryRestoringFanHardware();
        var (vm, _, original) = CreateTestHarness(initialMode: 1, hardwareOverride: factoryHardware);
        try
        {
            var config = ConfigurationService.Instance.GetCurrent().Clone();
            config.Fans.CustomMethod = (int)method;
            config.Fans.Balanced.ControlMode = (int)FanControlMode.Custom;
            config.Fans.Balanced.SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 50, GpuTempC = 48, CoolingPercent = 20 },
                new SoftwareCoolingPoint { CpuTempC = 85, GpuTempC = 80, CoolingPercent = 90 }
            ];
            config.Fans.Turbo.ControlMode = (int)FanControlMode.Custom;
            ConfigurationService.Instance.Save(config);

            typeof(MainViewModel).GetMethod("RestoreFanMode", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(vm, null);
            Assert.AreEqual(FanControlMode.Custom, GetRunningFanProfile(vm)?.ControlMode);
            Assert.AreEqual(method, GetRunningFanProfile(vm)?.CustomMethod);

            var game = new GameProfile
            {
                ExecutablePath = @"C:\Games\Test\game.exe",
                DisplayName = "Test Game",
                PowerMode = 5,
                ApplyFanOverride = true,
                FanMode = FanControlMode.Custom
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath)));
            Assert.AreEqual((byte)5, vm.ActivePowerMode);
            Assert.AreEqual(FanControlMode.Custom, GetRunningFanProfile(vm)?.ControlMode);
            Assert.AreEqual(method, GetRunningFanProfile(vm)?.CustomMethod);

            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
            Assert.AreEqual((byte)1, vm.ActivePowerMode);
            var restored = GetRunningFanProfile(vm);
            Assert.IsNotNull(restored);
            Assert.AreEqual(FanControlMode.Custom, restored.ControlMode);
            Assert.AreEqual(method, restored.CustomMethod);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    public async Task ApplyTemporaryFanMode_BlocksWhenResumeOwnershipProofOrRecoveryPending()
    {
        var (vm, _, original) = CreateTestHarness(initialMode: 1);
        try
        {
            var proofField = typeof(MainViewModel).GetField("_resumeRequiresFanOwnershipProof", BindingFlags.Instance | BindingFlags.NonPublic)!;
            var recoveryField = typeof(MainViewModel).GetField("_resumeFanRecoveryPending", BindingFlags.Instance | BindingFlags.NonPublic)!;
            var applyTemp = typeof(MainViewModel).GetMethod("ApplyTemporaryFanModeAsync", BindingFlags.Instance | BindingFlags.NonPublic)!;

            proofField.SetValue(vm, true);
            await Assert.ThrowsExactlyAsync<InvalidOperationException>(async () =>
                await (Task)applyTemp.Invoke(vm, [(byte)5, FanControlMode.Custom, CancellationToken.None, null])!);

            proofField.SetValue(vm, false);
            recoveryField.SetValue(vm, true);
            await Assert.ThrowsExactlyAsync<InvalidOperationException>(async () =>
                await (Task)applyTemp.Invoke(vm, [(byte)5, FanControlMode.Auto, CancellationToken.None, null])!);
        }
        finally { Cleanup(vm, original); }
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void MissingGpuTemperature_SamplesEcOnlyOncePerCycle(bool deferred)
    {
        using var hw = new ProductionHardwareService();
        hw.DeferNvidiaTelemetry = _ => deferred;
        var calls = new List<string>();
        var result = hw.ReadGpuTelemetry(
            TelemetryMetrics.GpuTemperature, TelemetryDemand.FanController,
            () => { calls.Add("power"); return 1; },
            _ => { calls.Add("native"); return default; },
            () => { calls.Add("EC"); return null; },
            () => Assert.Fail("An awake device should not be released here."));
        Assert.IsNull(result.Temperature);
        CollectionAssert.AreEqual(deferred ? new[] { "power", "EC", "native" } : new[] { "power", "native", "EC" }, calls);
    }

    [TestMethod]
    public void ReadGpuTelemetry_DuringDisplayReturnDeferral_PreservesFanTemperatureOnlyWhenFanControllerActive()
    {
        using var hw = new ProductionHardwareService();
        hw.DeferNvidiaTelemetry = _ => true;
        TelemetryMetrics? nativeRequested = null;
        int released = 0;

        // With FanController active and no EC GPU temperature, narrow to GpuTemperature rather than starving fans.
        var fanMetrics = hw.ReadGpuTelemetry(
            TelemetryMetrics.GpuTemperature | TelemetryMetrics.GpuUsage | TelemetryMetrics.GpuPower,
            TelemetryDemand.FanController | TelemetryDemand.MainWindow,
            () => 1,
            requested =>
            {
                nativeRequested = requested;
                return new PreySense.Gpu.NvidiaGpuControl.Metrics(true, 74, null, null, null, null, null, null,
                    SensorSupply: PreySense.Gpu.GpuSensorSupply.Measured);
            },
            () => null,
            () => released++);

        Assert.AreEqual(TelemetryMetrics.GpuTemperature, nativeRequested);
        Assert.IsTrue(fanMetrics.InUse);
        Assert.AreEqual(74, fanMetrics.Temperature);
        Assert.AreEqual(PreySense.Gpu.GpuSensorSupply.Measured, fanMetrics.SensorSupply);
        Assert.AreEqual(0, released);

        // Without FanController demand, deferral suppresses awake NVAPI/NVML sampling completely.
        nativeRequested = null;
        var deferredMetrics = hw.ReadGpuTelemetry(
            TelemetryMetrics.GpuTemperature | TelemetryMetrics.GpuUsage,
            TelemetryDemand.MainWindow,
            () => 1,
            requested =>
            {
                nativeRequested = requested;
                return default;
            },
            () => null,
            () => released++);

        Assert.IsNull(nativeRequested);
        Assert.IsFalse(deferredMetrics.InUse);
        Assert.AreEqual(PreySense.Gpu.GpuSensorSupply.Unknown, deferredMetrics.SensorSupply);

        // When EC temperature is available during deferral, prefer it without touching NVAPI/NVML.
        var ecFallback = hw.ReadGpuTelemetry(
            TelemetryMetrics.GpuTemperature | TelemetryMetrics.GpuUsage,
            TelemetryDemand.FanController,
            () => 1,
            requested =>
            {
                nativeRequested = requested;
                return default;
            },
            () => 68,
            () => released++);

        Assert.IsNull(nativeRequested);
        Assert.IsTrue(ecFallback.InUse);
        Assert.AreEqual(68, ecFallback.Temperature);
        Assert.AreEqual(PreySense.Gpu.GpuSensorSupply.EcTemperatureOnly, ecFallback.SensorSupply);
    }

    [TestMethod]
    public async Task SameModeGameSessionSwitch_InvalidatesZgrjSoftwareOwnershipForReapply()
    {
        var (vm, _, original) = CreateTestHarness(initialMode: 1);
        try
        {
            int ensureAutoCalls = 0;
            int applyCalls = 0;
            var transport = new TestZgrjTransport(
                () => { ensureAutoCalls++; return true; },
                () => { applyCalls++; return true; });
            PrepareModeSwitch(vm);
            var zgrj = new ZgrjSoftwareFanController(transport);
            typeof(MainViewModel).GetField("_zgrjSoftwareController", BindingFlags.Instance | BindingFlags.NonPublic)!
                .SetValue(vm, zgrj);

            var profile = FanCurveProfile.CreateDefault(1);
            profile.ControlMode = FanControlMode.Custom;
            profile.CustomMethod = CustomFanControlMethod.Software;
            var follower = new FanCurveFollower();
            var caps = FanHardwareCapabilities.Phn1671Ec105;

            var first = zgrj.ApplyCurveTick(1, 65, 60, profile, follower, caps, nowMs: 1000);
            Assert.IsTrue(first.Succeeded);
            Assert.IsTrue(first.WroteHardware);
            Assert.IsTrue(zgrj.IsTableOwned);

            // Simulate firmware mode switch in the same mode (e.g., Balanced game session without fan override).
            var switchMethod = typeof(MainViewModel).GetMethod("ApplyModeSwitchAsync", BindingFlags.Instance | BindingFlags.NonPublic)!;
            Assert.IsTrue(await (Task<bool>)switchMethod.Invoke(vm, [(byte)1, false, false])!);
            Assert.IsFalse(zgrj.IsTableOwned, "Firmware SetPowerMode resets EC XRAM to ROM even for the same mode.");

            var reapplied = zgrj.ApplyCurveTick(1, 65, 60, profile, follower, caps, nowMs: 2000);
            Assert.IsTrue(reapplied.Succeeded);
            Assert.IsTrue(reapplied.WroteHardware, "Next curve tick must re-write the EC table after mode switch.");
            Assert.AreEqual(2, ensureAutoCalls);
            Assert.AreEqual(2, applyCalls);
        }
        finally { Cleanup(vm, original); }
    }

    private sealed class TestZgrjTransport(Func<bool> ensureAuto, Func<bool> apply) : IZgrjFanTableTransport
    {
        public bool EnsureAutoFanMode() => ensureAuto();
        public bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail)
        {
            detail = "ok";
            return apply();
        }
        public bool TryRestoreFactoryTable(byte wmiMode, out string detail)
        {
            detail = "ok";
            return true;
        }
    }
}
