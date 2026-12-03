using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Text.Json.Nodes;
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
        cfg.Fans.Balanced.ControlMode = (int)FanControlMode.Auto;
        cfg.Fans.Turbo.ControlMode = (int)FanControlMode.Custom;
        cfg.Fans.Turbo.CpuPoints = [new FanPointConfig { TempC = 55, BoostPercent = 35 }, new FanPointConfig { TempC = 80, BoostPercent = 75 }];
        cfg.Fans.Turbo.GpuPoints = [new FanPointConfig { TempC = 52, BoostPercent = 30 }, new FanPointConfig { TempC = 78, BoostPercent = 70 }];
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
        vm.GameBoostPolicyReader = () => new CpuBoostPolicySnapshot(Guid.NewGuid(), 2, 2);
        vm.GameBoostPolicyRestorer = _ => true;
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

    private sealed class WmiFans : MockHardwareService, IHardwareService
    {
        public bool IsDirectEcBoostSupported => false;
        public bool IsWmiFanBoostSupported => true;
        public bool SetWmiFanBoost(byte cpuPercent, byte gpuPercent) => true;
    }

    [TestMethod]
    public async Task WmiGameCustomUsesSavedSlidersForSelectedMode()
    {
        var (vm, _, original) = CreateTestHarness(hardwareOverride: new WmiFans());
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
            Assert.AreEqual(24, vm.AppliedCpuFanPercent);
            Assert.AreEqual(37, vm.AppliedGpuFanPercent);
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
            Assert.AreEqual(10, running.DecreaseDelaySeconds);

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

    [TestMethod]
    public void Schema4Migration_GameProfileFanOverride_PreservesMaxCustomAndClearsDefaultAuto()
    {
        var root = JsonNode.Parse("""
        {
          "SchemaVersion": 3,
          "Games": {
            "Profiles": [
              { "DisplayName": "DefaultAuto", "FanMode": 0 },
              { "DisplayName": "ExplicitMax", "FanMode": 1 },
              { "DisplayName": "ExplicitCustom", "FanMode": 2 }
            ]
          }
        }
        """)!.AsObject();

        ConfigurationMigrations.MigrateToCurrent(root, 3, PreySenseConfig.CurrentSchemaVersion);
        var profiles = root["Games"]!["Profiles"]!.AsArray();
        Assert.IsFalse(profiles[0]!["ApplyFanOverride"]!.GetValue<bool>());
        Assert.IsTrue(profiles[1]!["ApplyFanOverride"]!.GetValue<bool>());
        Assert.IsTrue(profiles[2]!["ApplyFanOverride"]!.GetValue<bool>());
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
}
