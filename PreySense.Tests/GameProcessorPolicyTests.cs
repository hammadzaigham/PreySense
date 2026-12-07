using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Xml.Linq;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class GameProcessorPolicyTests
{
    private static readonly Guid EppClass0Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6863");
    private static readonly Guid EppClass1Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6864");
    private static readonly Guid SchedulingGuid = new("93b8b6dc-0698-4d1c-9ee4-0644e900c85d");
    private static readonly Guid ShortSchedulingGuid = new("bae08b81-2d5e-4688-ad6a-13243356654b");
    private static readonly Guid BalancedScheme = new("381b4222-f694-41f0-9685-ff5bb260df2e");

    private sealed class PolicyHardwareService : MockHardwareService, IHardwareService
    {
        public bool IsDirectEcBoostSupported => true;
    }

    private sealed class FakePowerSchemeStore : IPowerSchemeStore
    {
        private readonly Guid _activeScheme;
        private readonly Dictionary<(Guid Scheme, Guid Setting), (uint Ac, uint Dc)> _values = new();

        public FakePowerSchemeStore(Guid activeScheme) => _activeScheme = activeScheme;

        public Func<Guid, Guid, uint, uint, Dictionary<(Guid Scheme, Guid Setting), (uint Ac, uint Dc)>, bool>? WriteHandler { get; set; }
        public bool FailActiveSchemeRefresh { get; set; }
        public List<(Guid Scheme, Guid Setting, uint Ac, uint Dc)> Writes { get; } = [];

        public void Seed(Guid scheme, Guid setting, uint ac, uint dc) =>
            _values[(scheme, setting)] = (ac, dc);

        public void SeedAllStandardSettings(Guid scheme, uint ac, uint dc)
        {
            Seed(scheme, EppClass0Guid, ac, dc);
            Seed(scheme, EppClass1Guid, ac, dc);
            Seed(scheme, SchedulingGuid, ac, dc);
            Seed(scheme, ShortSchedulingGuid, ac, dc);
        }

        public (uint Ac, uint Dc) Get(Guid scheme, Guid setting) => _values[(scheme, setting)];

        public bool TryGetActiveScheme(out Guid scheme)
        {
            scheme = _activeScheme;
            return true;
        }

        public bool TryGetEffectiveOverlayScheme(out Guid scheme)
        {
            scheme = Guid.Empty;
            return false;
        }

        public bool TryReadAcDc(Guid scheme, Guid setting, out uint ac, out uint dc)
        {
            if (_values.TryGetValue((scheme, setting), out var pair))
            {
                ac = pair.Ac;
                dc = pair.Dc;
                return true;
            }
            ac = dc = 0;
            return false;
        }

        public bool TryWriteAcDc(Guid scheme, Guid setting, uint ac, uint dc)
        {
            Writes.Add((scheme, setting, ac, dc));
            if (WriteHandler is not null)
                return WriteHandler(scheme, setting, ac, dc, _values);
            _values[(scheme, setting)] = (ac, dc);
            return true;
        }

        public bool TryApplyActiveScheme(Guid scheme) => !FailActiveSchemeRefresh && scheme == _activeScheme;
        public bool IsIntelEpoActive() => false;
    }

    private static CpuTopologyInfo SingleClassTopology() =>
        new(
            TotalLogicalProcessors: 16,
            PhysicalCores: 8,
            EfficiencyClasses: Array.AsReadOnly<byte>([0]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 8 });

    private static CpuTopologyInfo HybridTwoClassTopology() =>
        new(
            TotalLogicalProcessors: 24,
            PhysicalCores: 16,
            EfficiencyClasses: Array.AsReadOnly<byte>([0, 1]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 8, [1] = 8 });

    private static (MainViewModel Vm, PreySenseConfig Config, FakePowerSchemeStore Store, Action<byte> SelectMode)
        CreateSessionVm(CpuTopologyInfo? topology = null, ConfigurationService? configStore = null)
    {
        var config = new PreySenseConfig();
        config.Tuning.GpuBasePowerWatts = 85;
        foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
        {
            config.Tuning.FactoryDefaults[mode] = new()
            {
                CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, GpuWatts = 140
            };
        }

        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var hardware = new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes };
        var schemeStore = new FakePowerSchemeStore(BalancedScheme);
        schemeStore.SeedAllStandardSettings(BalancedScheme, ac: 50, dc: 75);

        void Set(string name, object value) =>
            typeof(MainViewModel).GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);

        Set("_hw", hardware);
        Set("_modeSwitchGate", new SemaphoreSlim(1, 1));
        Set("_modeSwitchLock", new object());
        Set("_exclusiveGameSession", new GameSessionCoordinator());
        Set("_quickBoostWrites", new Dictionary<Guid, (CpuBoostPolicySnapshot Before, CpuBoostPolicySnapshot Applied)>());
        Set("_fanControlGate", new object());
        Set("_fanFollower", new FanCurveFollower());
        Set("_softwareCpuTempFilter", new SoftwareCpuTempFilter());
        Set("_quickTuningEdits", new MainViewModel.QuickTuningChange());
        Set("_isHardwareTuningEnabled", true);
        Set("_pendingHardwareMode", (byte)0xFF);

        void SelectMode(byte mode)
        {
            Set("_activePowerMode", mode);
            hardware.SetPowerMode(mode);
        }

        SelectMode(0x01);
        vm.TuningConfigurationStore = configStore;
        vm.TuningConfigurationReader = configStore is null ? () => config : null;
        vm.ProcessorSchemeStore = schemeStore;
        vm.CpuTopologyOverride = topology ?? HybridTwoClassTopology();
        vm.GameModeSwitcher = mode => { SelectMode(mode); return Task.FromResult(true); };
        vm.DriverTuningExecutor = _ => new(true, "ok");
        vm.CpuBoostWriter = _ => true;
        vm.GameBoostPolicyReader = () => new CpuBoostPolicySnapshot(BalancedScheme, 1, 1);
        vm.GameBoostPolicyRestorer = _ => true;
        return (vm, config, schemeStore, SelectMode);
    }

    private static void RunWithFrontendResources(Action action) => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        var frontend = typeof(PreySense.Frontend.App).Assembly;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[]
        {
            "Styles/Colors.xaml",
            "Styles/Typography.xaml",
            "Styles/Spacing.xaml",
            "Styles/LucideIcons.xaml",
            "Styles/Controls.xaml"
        })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{frontend.GetName().Name};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }

        string previousLang = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            action();
        }
        finally
        {
            LocalizationService.SetLanguage(previousLang, persist: false);
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    private static void WaitWithDispatcherPump(Task task)
    {
        if (!task.IsCompleted)
        {
            var frame = new System.Windows.Threading.DispatcherFrame();
            task.ContinueWith(_ => frame.Continue = false, TaskScheduler.Default);
            System.Windows.Threading.Dispatcher.PushFrame(frame);
        }
        task.GetAwaiter().GetResult();
    }

    private static T WaitWithDispatcherPump<T>(Task<T> task)
    {
        if (!task.IsCompleted)
        {
            var frame = new System.Windows.Threading.DispatcherFrame();
            task.ContinueWith(_ => frame.Continue = false, TaskScheduler.Default);
            System.Windows.Threading.Dispatcher.PushFrame(frame);
        }
        return task.GetAwaiter().GetResult();
    }

    private static void PumpDispatcher()
    {
        var frame = new System.Windows.Threading.DispatcherFrame();
        System.Windows.Threading.Dispatcher.CurrentDispatcher.BeginInvoke(
            System.Windows.Threading.DispatcherPriority.Background,
            new Action(() => frame.Continue = false));
        System.Windows.Threading.Dispatcher.PushFrame(frame);
    }

    [TestMethod]
    public async Task GameOverrideTakesPrecedenceOverTargetPerformanceModePolicy()
    {
        var (vm, config, store, _) = CreateSessionVm();
        config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
        config.Tuning.Balanced.CpuPCoreEpp = 45;
        config.Tuning.Balanced.CpuECoreEpp = 70;
        config.Tuning.Balanced.CpuSchedulingPolicy = 5;
        config.Tuning.Balanced.CpuShortSchedulingPolicy = 5;

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreEpp = 25;
        config.Tuning.Turbo.CpuECoreEpp = 60;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;
        config.Tuning.Turbo.CpuShortSchedulingPolicy = 5;

        Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        Assert.AreEqual((45u, 45u), store.Get(BalancedScheme, EppClass1Guid));

        var game = new GameProfile
        {
            DisplayName = "Override Game",
            ExecutablePath = @"D:\Games\Override\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 5,
            CpuECoreEpp = 30,
            CpuSchedulingPolicy = 2,
            CpuShortSchedulingPolicy = 3
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, game.ExecutablePath)));
        try
        {
            Assert.AreEqual((byte)0x05, vm.ActivePowerMode);
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((30u, 30u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((3u, 3u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        finally
        {
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
        }
    }

    [TestMethod]
    public async Task GameWithoutProcessorPolicyOverrideUsesTargetModePolicyAndSupportsPartialUnmodifiedFields()
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, EppClass0Guid, ac: 55, dc: 80);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreEpp = 20;
        config.Tuning.Turbo.CpuECoreEpp = 65;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;
        config.Tuning.Turbo.CpuShortSchedulingPolicy = 4;

        var inheritGame = new GameProfile
        {
            DisplayName = "Inherit Game",
            ExecutablePath = @"D:\Games\Inherit\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = false
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(inheritGame, new GameLaunchContext(1234, null, inheritGame.ExecutablePath)));
        Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((65u, 65u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, ShortSchedulingGuid));
        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());

        // Partial game override: set P-Core EPP and Long-Running Scheduling, leave E-Core EPP and Short-Running null.
        // Because Turbo has ApplyCpuProcessorPolicy = true, null fields inherit from Turbo instead of wiping Turbo's settings.
        var partialGame = new GameProfile
        {
            DisplayName = "Partial Game",
            ExecutablePath = @"D:\Games\Partial\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 10,
            CpuECoreEpp = null,
            CpuSchedulingPolicy = 2,
            CpuShortSchedulingPolicy = null
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(partialGame, new GameLaunchContext(2345, null, partialGame.ExecutablePath)));
        try
        {
            Assert.AreEqual((10u, 10u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((65u, 65u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        finally
        {
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        }

        // When the target mode has ApplyCpuProcessorPolicy = false, null fields stay Unmodified (untouched).
        config.Tuning.Turbo.ApplyCpuProcessorPolicy = false;
        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(partialGame, new GameLaunchContext(3456, null, partialGame.ExecutablePath)));
        try
        {
            Assert.AreEqual((10u, 10u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((55u, 80u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        finally
        {
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        }
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task GameOverride_InheritsUnspecifiedFieldsFromTargetMode_AndRestoresUnderlyingModeOrBaselineOnExit(bool balancedHasProcessorPolicy)
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 66);
        store.Seed(BalancedScheme, EppClass0Guid, ac: 55, dc: 85);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        if (balancedHasProcessorPolicy)
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreEpp = 45;
            config.Tuning.Balanced.CpuECoreEpp = 70;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;
            config.Tuning.Balanced.CpuShortSchedulingPolicy = 1;
            Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        }

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreEpp = 20;
        config.Tuning.Turbo.CpuECoreEpp = 60;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;
        config.Tuning.Turbo.CpuShortSchedulingPolicy = 4;

        var game = new GameProfile
        {
            DisplayName = "Inherit Partial Game",
            ExecutablePath = @"D:\Games\InheritPartial\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 12,
            CpuECoreEpp = null,
            CpuSchedulingPolicy = 2,
            CpuShortSchedulingPolicy = null
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, game.ExecutablePath)));
        Assert.AreEqual((12u, 12u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((60u, 60u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, ShortSchedulingGuid));

        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);

        if (balancedHasProcessorPolicy)
        {
            Assert.AreEqual((45u, 45u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((70u, 70u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((1u, 1u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        else
        {
            Assert.AreEqual((33u, 66u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((55u, 85u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, ShortSchedulingGuid));
            Assert.IsNull(config.Tuning.ProcessorPolicySnapshot);
        }
    }

    [TestMethod]
    public async Task GameProfile_AutomaticFiveVsUnmodifiedNull_SerializeAndBehaveDistinctly()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-game-sched-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);

        try
        {
            using (var store1 = new ConfigurationService(configPath))
            {
                store1.Update(cfg =>
                {
                    cfg.Games.Profiles.Add(new GameProfile
                    {
                        Id = "g-auto",
                        DisplayName = "Automatic Five",
                        ExecutablePath = @"D:\Games\Auto\game.exe",
                        PowerMode = 0x05,
                        ApplyCpuProcessorPolicy = true,
                        CpuSchedulingPolicy = 5,
                        CpuShortSchedulingPolicy = null
                    });
                    cfg.Games.Profiles.Add(new GameProfile
                    {
                        Id = "g-unmod",
                        DisplayName = "Unmodified Null",
                        ExecutablePath = @"D:\Games\Unmod\game.exe",
                        PowerMode = 0x05,
                        ApplyCpuProcessorPolicy = true,
                        CpuSchedulingPolicy = null,
                        CpuShortSchedulingPolicy = 5
                    });
                });

                string json = File.ReadAllText(configPath);
                Assert.Contains("\"CpuSchedulingPolicy\": 5", json);
                Assert.Contains("\"CpuShortSchedulingPolicy\": null", json);
                Assert.Contains("\"CpuSchedulingPolicy\": null", json);
                Assert.Contains("\"CpuShortSchedulingPolicy\": 5", json);
            }

            using var store2 = new ConfigurationService(configPath);
            var profiles = store2.GetCurrent().Games.Profiles;
            var autoGame = profiles.Single(p => p.Id == "g-auto");
            var unmodGame = profiles.Single(p => p.Id == "g-unmod");

            Assert.AreEqual(5, autoGame.CpuSchedulingPolicy);
            Assert.IsNull(autoGame.CpuShortSchedulingPolicy);
            Assert.IsNull(unmodGame.CpuSchedulingPolicy);
            Assert.AreEqual(5, unmodGame.CpuShortSchedulingPolicy);

            var (vm, config, store, _) = CreateSessionVm();
            store.Seed(BalancedScheme, SchedulingGuid, ac: 2, dc: 4);
            store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 1, dc: 3);

            // 1) With Turbo policy disabled, Automatic (5) writes 5 while Unmodified (null) leaves Windows untouched.
            config.Tuning.Turbo.ApplyCpuProcessorPolicy = false;
            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(autoGame, new GameLaunchContext(1111, null, autoGame.ExecutablePath)));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((1u, 3u), store.Get(BalancedScheme, ShortSchedulingGuid));
            Assert.IsFalse(store.Writes.Any(w => w.Setting == ShortSchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
            Assert.AreEqual((2u, 4u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((1u, 3u), store.Get(BalancedScheme, ShortSchedulingGuid));

            // 2) With Turbo policy enabled (Scheduling = 2), Automatic (5) overrides Turbo while null inherits Turbo.
            config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
            config.Tuning.Turbo.CpuSchedulingPolicy = 2;
            config.Tuning.Turbo.CpuShortSchedulingPolicy = 4;

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(autoGame, new GameLaunchContext(2222, null, autoGame.ExecutablePath)));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, ShortSchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(unmodGame, new GameLaunchContext(3333, null, unmodGame.ExecutablePath)));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, ShortSchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
            Assert.AreEqual((2u, 4u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((1u, 3u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    public async Task SingleClassTopologyGameOverrideWritesOnlyCpuEppAndSkipsHybridSettings()
    {
        var (vm, config, store, _) = CreateSessionVm(SingleClassTopology());
        config.Tuning.Balanced.ApplyCpuProcessorPolicy = false;
        store.Seed(BalancedScheme, EppClass0Guid, ac: 40, dc: 70);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 99, dc: 99);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 15,
            CpuECoreEpp = 80,
            CpuSchedulingPolicy = 2,
            CpuShortSchedulingPolicy = 3
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.AreEqual((15u, 15u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == EppClass1Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == SchedulingGuid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == ShortSchedulingGuid));

        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        Assert.AreEqual((40u, 70u), store.Get(BalancedScheme, EppClass0Guid));
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task GameExitRestoresPreviousModePolicyOrOriginalAcDcValues(bool balancedHasProcessorPolicy)
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 66);
        store.Seed(BalancedScheme, EppClass0Guid, ac: 55, dc: 85);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        if (balancedHasProcessorPolicy)
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreEpp = 45;
            config.Tuning.Balanced.CpuECoreEpp = 70;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;
            config.Tuning.Balanced.CpuShortSchedulingPolicy = 0;
            Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        }

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 0,
            CpuECoreEpp = 25,
            CpuSchedulingPolicy = 2,
            CpuShortSchedulingPolicy = 3
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((25u, 25u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((3u, 3u), store.Get(BalancedScheme, ShortSchedulingGuid));

        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);

        if (balancedHasProcessorPolicy)
        {
            Assert.AreEqual((45u, 45u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((70u, 70u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, ShortSchedulingGuid));
        }
        else
        {
            Assert.AreEqual((33u, 66u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((55u, 85u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, ShortSchedulingGuid));
            Assert.IsNull(config.Tuning.ProcessorPolicySnapshot);
        }
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task FailedActivationRollback_RestoresPreviousModeProcessorPolicy(bool balancedHasProcessorPolicy)
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 66);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        if (balancedHasProcessorPolicy)
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreEpp = 40;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;
            Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        }

        // Simulate processor policy write failure on a later setting after EppClass1 was already written.
        bool failGamePolicyWrite = true;
        store.WriteHandler = (scheme, setting, ac, dc, backing) =>
        {
            if (failGamePolicyWrite && setting == SchedulingGuid && ac == 2)
                return false;
            backing[(scheme, setting)] = (ac, dc);
            return true;
        };

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 5,
            CpuSchedulingPolicy = 2
        };

        failGamePolicyWrite = true;
        Assert.IsFalse(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.IsFalse(vm.IsExclusiveGameSessionActive);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
        Assert.AreEqual(balancedHasProcessorPolicy ? (40u, 40u) : (33u, 66u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
        if (!balancedHasProcessorPolicy)
            Assert.IsNull(config.Tuning.ProcessorPolicySnapshot);
    }

    [TestMethod]
    public async Task InterruptedSessionRecovery_AndShutdownRestorePreviousModeProcessorPolicy()
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, EppClass1Guid, ac: 35, dc: 70);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);

        config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
        config.Tuning.Balanced.CpuPCoreEpp = 40;
        config.Tuning.Balanced.CpuSchedulingPolicy = 5;
        Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreEpp = 10,
            CpuSchedulingPolicy = 2
        };

        // 1) Failed restore leaves session in RecoveryRequired, then subsequent recovery restores Balanced policy.
        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.AreEqual((10u, 10u), store.Get(BalancedScheme, EppClass1Guid));

        bool blockRestore = true;
        store.WriteHandler = (scheme, setting, ac, dc, backing) =>
        {
            if (blockRestore && setting == EppClass1Guid && ac == 40)
                return false;
            backing[(scheme, setting)] = (ac, dc);
            return true;
        };

        Assert.IsFalse(await vm.EndExclusiveGameSessionAsync());
        Assert.AreEqual(GameSessionPhase.RecoveryRequired, vm.ExclusiveGameSession.Phase);

        blockRestore = false;
        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(5678, null, null)));
        Assert.AreEqual(GameSessionPhase.Active, vm.ExclusiveGameSession.Phase);

        // 2) Shutdown while a game session is active restores Balanced's processor policy.
        await vm.PrepareGameModeShutdownAsync();
        Assert.IsFalse(vm.IsExclusiveGameSessionActive);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
        Assert.AreEqual((40u, 40u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task InterruptedSessionAcrossAppRestart_RestoresPersistedSnapshotBaseline(bool balancedHasProcessorPolicy)
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-game-procpol-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);

        try
        {
            var schemeStore = new FakePowerSchemeStore(BalancedScheme);
            schemeStore.Seed(BalancedScheme, EppClass0Guid, ac: 33, dc: 66);
            schemeStore.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 66);
            schemeStore.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
            schemeStore.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

            using (var store1 = new ConfigurationService(configPath))
            {
                if (balancedHasProcessorPolicy)
                {
                    store1.Update(cfg =>
                    {
                        cfg.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
                        cfg.Tuning.Balanced.CpuPCoreEpp = 45;
                        cfg.Tuning.Balanced.CpuSchedulingPolicy = 0;
                    });
                }

                var (vm1, _, _, _) = CreateSessionVm(HybridTwoClassTopology(), store1);
                vm1.ProcessorSchemeStore = schemeStore;
                if (balancedHasProcessorPolicy)
                    Assert.IsTrue(await vm1.ApplyCpuProcessorPolicyForModeAsync(0x01));

                var game = new GameProfile
                {
                    PowerMode = 0x05,
                    ApplyCpuProcessorPolicy = true,
                    CpuPCoreEpp = 10,
                    CpuSchedulingPolicy = 2
                };

                Assert.IsTrue(await vm1.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
                Assert.AreEqual((10u, 10u), schemeStore.Get(BalancedScheme, EppClass1Guid));
                Assert.AreEqual((2u, 2u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.IsNotNull(store1.GetCurrent().Tuning.ProcessorPolicySnapshot);
                // Simulate abrupt termination without calling EndExclusiveGameSessionAsync.
            }

            using var store2 = new ConfigurationService(configPath);
            Assert.IsNotNull(store2.GetCurrent().Tuning.ProcessorPolicySnapshot);
            var (vm2, _, _, _) = CreateSessionVm(HybridTwoClassTopology(), store2);
            vm2.ProcessorSchemeStore = schemeStore;

            Assert.IsTrue(await vm2.ApplyCpuProcessorPolicyForModeAsync(0x01));
            if (balancedHasProcessorPolicy)
            {
                Assert.AreEqual((45u, 45u), schemeStore.Get(BalancedScheme, EppClass1Guid));
                Assert.AreEqual((0u, 0u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.IsNotNull(store2.GetCurrent().Tuning.ProcessorPolicySnapshot);
            }
            else
            {
                Assert.AreEqual((33u, 66u), schemeStore.Get(BalancedScheme, EppClass1Guid));
                Assert.AreEqual((5u, 5u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.IsNull(store2.GetCurrent().Tuning.ProcessorPolicySnapshot);
            }
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    public void GameProfileConfigurationValidationAndPlanCreation_RejectInvalidAndRoundTripValidValues()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-game-cfg-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);

        try
        {
            using (var store1 = new ConfigurationService(configPath))
            {
                store1.Update(cfg =>
                {
                    cfg.Games.Profiles.Add(new GameProfile
                    {
                        DisplayName = "Valid Boundaries",
                        ExecutablePath = @"D:\Games\Valid\game.exe",
                        PowerMode = 0x05,
                        ApplyCpuProcessorPolicy = true,
                        CpuPCoreEpp = 0,
                        CpuECoreEpp = 100,
                        CpuSchedulingPolicy = 0,
                        CpuShortSchedulingPolicy = 5
                    });
                });
            }

            using var store2 = new ConfigurationService(configPath);
            var loaded = store2.GetCurrent().Games.Profiles.Single();
            Assert.IsTrue(loaded.ApplyCpuProcessorPolicy);
            Assert.AreEqual(0, loaded.CpuPCoreEpp);
            Assert.AreEqual(100, loaded.CpuECoreEpp);
            Assert.AreEqual(0, loaded.CpuSchedulingPolicy);
            Assert.AreEqual(5, loaded.CpuShortSchedulingPolicy);

            var (vm, _, _, _) = CreateSessionVm();
            foreach (Action<GameProfile> mutate in new Action<GameProfile>[]
            {
                p => p.CpuPCoreEpp = -1,
                p => p.CpuPCoreEpp = 101,
                p => p.CpuECoreEpp = -1,
                p => p.CpuECoreEpp = 101,
                p => p.CpuSchedulingPolicy = -1,
                p => p.CpuSchedulingPolicy = 6,
                p => p.CpuShortSchedulingPolicy = -1,
                p => p.CpuShortSchedulingPolicy = 6
            })
            {
                var invalidProfile = new GameProfile
                {
                    ExecutablePath = @"D:\Games\Invalid\game.exe",
                    PowerMode = 0x05,
                    ApplyCpuProcessorPolicy = true
                };
                mutate(invalidProfile);

                var invalidConfig = new PreySenseConfig { SchemaVersion = PreySenseConfig.CurrentSchemaVersion };
                invalidConfig.Games.Profiles.Add(invalidProfile);
                Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(invalidConfig));
                Assert.IsFalse(vm.TryCreateGameTuningPlan(invalidProfile, out _, out _));
            }
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void GameConfigWindow_ProcessorPolicyRoundTripsHybridAndNonHybridWithoutAdvancedExpander() => RunWithFrontendResources(() =>
    {
        var originalConfig = ConfigurationService.Instance.GetCurrent();
        try
        {
            using var vm = new MainViewModel(new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes })
            {
                CpuTopologyOverride = HybridTwoClassTopology()
            };

            var profile = new GameProfile
            {
                DisplayName = "Policy RoundTrip",
                ExecutablePath = @"D:\Games\Policy\game.exe",
                PowerMode = 0x05,
                ApplyCpuProcessorPolicy = false
            };
            vm.GameProfiles.Add(profile);

            var window = new GameConfigWindow(vm, profile) { ShowActivated = false, ShowInTaskbar = false };
            try
            {
                var policySwitch = (SettingSwitchRow)window.FindName("CpuProcessorPolicySwitch");
                var pCoreEppRow = (SettingSliderRow)window.FindName("RowPCoreEpp");
                var pCoreUnmodified = (CheckBox)window.FindName("CheckPCoreEppUnmodified");
                var eCorePanel = (FrameworkElement)window.FindName("ECoreEppPanel");
                var eCoreEppRow = (SettingSliderRow)window.FindName("RowECoreEpp");
                var eCoreUnmodified = (CheckBox)window.FindName("CheckECoreEppUnmodified");
                var schedulingPanel = (FrameworkElement)window.FindName("SchedulingPanel");
                var schedDropdown = (SettingDropdownRow)window.FindName("DropdownSchedulingPolicy");
                var shortSchedDropdown = (SettingDropdownRow)window.FindName("DropdownShortSchedulingPolicy");

                Assert.IsNull(window.FindName("ExpanderAdvancedScheduling"));
                Assert.AreEqual(LocalizationService.Get("PCore_EPP"), pCoreEppRow.Title);
                Assert.AreEqual(Visibility.Visible, eCorePanel.Visibility);
                Assert.AreEqual(Visibility.Visible, schedulingPanel.Visibility);
                Assert.AreNotEqual(true, policySwitch.IsChecked);
                Assert.AreEqual(1, schedDropdown.SelectedIndex); // Automatic (Default) = 5
                Assert.AreEqual(1, shortSchedDropdown.SelectedIndex);

                // Toggle section on -> scheduling defaults to Automatic (Default) (5).
                ((ToggleButton)policySwitch.FindName("InnerSwitch")).IsChecked = true;
                pCoreUnmodified.IsChecked = false;
                pCoreEppRow.Value = 15;
                eCoreUnmodified.IsChecked = false;
                eCoreEppRow.Value = 75;
                schedDropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2); // Prefer P-Cores
                shortSchedDropdown.SelectedIndex = 0; // Policy_Unmodified (null)

                window.CommitControlsToDraft();
                Assert.IsTrue(vm.SaveEditedGameProfile(profile, ((GameProfile)typeof(GameConfigWindow)
                    .GetField("_draft", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(window)!), out string err), err);

                var saved = vm.GameProfiles.Single();
                Assert.IsTrue(saved.ApplyCpuProcessorPolicy);
                Assert.AreEqual(15, saved.CpuPCoreEpp);
                Assert.AreEqual(75, saved.CpuECoreEpp);
                Assert.AreEqual(2, saved.CpuSchedulingPolicy);
                Assert.IsNull(saved.CpuShortSchedulingPolicy);

                // Reopening preserves explicit Policy_Unmodified (null) without reverting to 5.
                var reopened = new GameConfigWindow(vm, saved) { ShowActivated = false, ShowInTaskbar = false };
                try
                {
                    var reopenedSched = (SettingDropdownRow)reopened.FindName("DropdownSchedulingPolicy");
                    var reopenedShort = (SettingDropdownRow)reopened.FindName("DropdownShortSchedulingPolicy");
                    Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(2), reopenedSched.SelectedIndex);
                    Assert.AreEqual(0, reopenedShort.SelectedIndex);
                }
                finally
                {
                    reopened.Close();
                }

                // Non-hybrid topology uses CPU_EPP title, collapses E-core/Scheduling panels, and preserves saved hybrid values.
                vm.CpuTopologyOverride = SingleClassTopology();
                var nonHybrid = new GameConfigWindow(vm, saved) { ShowActivated = false, ShowInTaskbar = false };
                try
                {
                    var nhPCore = (SettingSliderRow)nonHybrid.FindName("RowPCoreEpp");
                    var nhECorePanel = (FrameworkElement)nonHybrid.FindName("ECoreEppPanel");
                    var nhSchedPanel = (FrameworkElement)nonHybrid.FindName("SchedulingPanel");
                    Assert.AreEqual(LocalizationService.Get("CPU_EPP"), nhPCore.Title);
                    Assert.AreEqual(Visibility.Collapsed, nhECorePanel.Visibility);
                    Assert.AreEqual(Visibility.Collapsed, nhSchedPanel.Visibility);
                    nhPCore.Value = 30;
                    nonHybrid.CommitControlsToDraft();
                    var nhDraft = (GameProfile)typeof(GameConfigWindow)
                        .GetField("_draft", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(nonHybrid)!;
                    Assert.AreEqual(30, nhDraft.CpuPCoreEpp);
                    Assert.AreEqual(75, nhDraft.CpuECoreEpp);
                    Assert.AreEqual(2, nhDraft.CpuSchedulingPolicy);
                    Assert.IsNull(nhDraft.CpuShortSchedulingPolicy);
                }
                finally
                {
                    nonHybrid.Close();
                }
            }
            finally
            {
                window.Close();
            }
        }
        finally
        {
            ConfigurationService.Instance.Save(originalConfig);
        }
    });

    [TestMethod]
    [TestCategory("UI")]
    public void QuickGamingWindow_AppliesTemporaryProcessorPolicyOverrideSavesAndRestoresOnExit() => RunWithFrontendResources(() =>
    {
        var originalConfig = ConfigurationService.Instance.GetCurrent();
        try
        {
            var schemeStore = new FakePowerSchemeStore(BalancedScheme);
            schemeStore.SeedAllStandardSettings(BalancedScheme, ac: 50, dc: 75);

            var config = new PreySenseConfig();
            config.Tuning.GpuBasePowerWatts = 85;
            foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
            {
                config.Tuning.FactoryDefaults[mode] = new()
                {
                    CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, GpuWatts = 140
                };
            }
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreEpp = 45;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;

            var hw = new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes };
            using MainViewModel vm = new MainViewModel(hw)
            {
                TuningConfigurationReader = () => config,
                ProcessorSchemeStore = schemeStore,
                CpuTopologyOverride = HybridTwoClassTopology(),
                DriverTuningExecutor = _ => new(true, "ok"),
                CpuBoostWriter = _ => true,
                GameBoostPolicyReader = () => new CpuBoostPolicySnapshot(BalancedScheme, 1, 1),
                GameBoostPolicyRestorer = _ => true
            };
            vm.GameModeSwitcher = mode =>
            {
                typeof(MainViewModel).GetField("_activePowerMode", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, mode);
                hw.SetPowerMode(mode);
                return Task.FromResult(true);
            };
            typeof(MainViewModel).GetField("_isHardwareTuningEnabled", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, true);
            WaitWithDispatcherPump(vm.GameModeSwitcher(0x01));
            Assert.IsTrue(WaitWithDispatcherPump(vm.ApplyCpuProcessorPolicyForModeAsync(0x01)));

            var game = new GameProfile
            {
                Id = "g-quick-procpol",
                DisplayName = "Quick Policy Game",
                ExecutablePath = @"D:\Games\Quick\game.exe",
                PowerMode = 0x05,
                ApplyCpuProcessorPolicy = false
            };
            vm.GameProfiles.Add(game);

            Assert.IsTrue(WaitWithDispatcherPump(
                vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext((uint)Environment.ProcessId, null, game.ExecutablePath))));

            var quickWindow = new QuickGamingWindow(vm, () => { }) { ShowActivated = false, ShowInTaskbar = false };
            try
            {
                quickWindow.Show();
                PumpDispatcher();
                Assert.IsNull(quickWindow.FindName("ExpanderAdvancedScheduling"));
                var policySwitch = (SettingSwitchRow)quickWindow.FindName("CpuProcessorPolicySwitch");
                var pCoreEppRow = (SettingSliderRow)quickWindow.FindName("RowPCoreEpp");
                var pCoreUnmodified = (CheckBox)quickWindow.FindName("CheckPCoreEppUnmodified");
                var schedDropdown = (SettingDropdownRow)quickWindow.FindName("DropdownSchedulingPolicy");
                var shortSchedDropdown = (SettingDropdownRow)quickWindow.FindName("DropdownShortSchedulingPolicy");
                var saveButton = (Button)quickWindow.FindName("Save");

                Assert.AreNotEqual(true, policySwitch.IsChecked);
                Assert.IsFalse(saveButton.IsEnabled);

                var applyMethod = typeof(QuickGamingWindow).GetMethod("Apply", BindingFlags.Instance | BindingFlags.NonPublic)!;
                var busyField = typeof(QuickGamingWindow).GetField("_busy", BindingFlags.Instance | BindingFlags.NonPublic)!;
                void WaitNotBusy()
                {
                    var deadline = Environment.TickCount64 + 5000;
                    while ((bool)busyField.GetValue(quickWindow)! && Environment.TickCount64 < deadline)
                    {
                        PumpDispatcher();
                        Thread.Sleep(5);
                    }
                    PumpDispatcher();
                }

                ((ToggleButton)policySwitch.FindName("InnerSwitch")).IsChecked = true;
                WaitNotBusy();
                quickWindow.UpdateLayout();
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(5), schedDropdown.SelectedIndex);
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(5), shortSchedDropdown.SelectedIndex);

                pCoreUnmodified.IsChecked = false;
                WaitNotBusy();
                pCoreEppRow.Value = 10;
                WaitNotBusy();

                Assert.HasCount(7, schedDropdown.ComboBox.Items);
                schedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2);
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(2), schedDropdown.ComboBox.SelectedIndex);
                WaitNotBusy();
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(2), schedDropdown.SelectedIndex);
                shortSchedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(4);
                WaitNotBusy();

                Assert.AreEqual((10u, 10u), schemeStore.Get(BalancedScheme, EppClass1Guid));
                Assert.AreEqual((2u, 2u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.AreEqual((4u, 4u), schemeStore.Get(BalancedScheme, ShortSchedulingGuid));
                Assert.IsTrue(saveButton.IsEnabled);

                // Policy_Unmodified is explicitly selectable on one dropdown without disturbing the other.
                schedDropdown.ComboBox.SelectedIndex = 0;
                WaitNotBusy();
                Assert.AreEqual(0, schedDropdown.SelectedIndex);
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(4), shortSchedDropdown.SelectedIndex);
                Assert.AreEqual((50u, 75u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.AreEqual((4u, 4u), schemeStore.Get(BalancedScheme, ShortSchedulingGuid));

                // Re-select Prefer P-Cores (2) before saving.
                schedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2);
                WaitNotBusy();
                Assert.AreEqual((2u, 2u), schemeStore.Get(BalancedScheme, SchedulingGuid));

                WaitWithDispatcherPump((Task)applyMethod.Invoke(quickWindow, [new MainViewModel.QuickTuningChange(), true, null])!);

                var saved = vm.GameProfiles.Single(p => p.Id == game.Id);
                Assert.IsTrue(saved.ApplyCpuProcessorPolicy);
                Assert.AreEqual(10, saved.CpuPCoreEpp);
                Assert.AreEqual(2, saved.CpuSchedulingPolicy);
                Assert.AreEqual(4, saved.CpuShortSchedulingPolicy);
            }
            finally
            {
                quickWindow.CloseImmediately(suppressFocusRestore: true);
                Assert.IsTrue(WaitWithDispatcherPump(vm.EndExclusiveGameSessionAsync()));
            }

            Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
            Assert.AreEqual((45u, 45u), schemeStore.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((5u, 5u), schemeStore.Get(BalancedScheme, SchedulingGuid));
        }
        finally
        {
            ConfigurationService.Instance.Save(originalConfig);
        }
    });
}
