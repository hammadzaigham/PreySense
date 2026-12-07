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
    private static readonly Guid MaxFreqClass0Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e100");
    private static readonly Guid MaxFreqClass1Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e101");
    private static readonly Guid EppClass0Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6863");
    private static readonly Guid EppClass1Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6864");
    private static readonly Guid BoostModeGuid = new("be337238-0d82-4146-a960-4f3749d470c7");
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
            Seed(scheme, MaxFreqClass0Guid, 0, 0);
            Seed(scheme, MaxFreqClass1Guid, 0, 0);
            Seed(scheme, EppClass0Guid, ac, dc);
            Seed(scheme, EppClass1Guid, ac, dc);
            Seed(scheme, BoostModeGuid, 2, 2);
            Seed(scheme, SchedulingGuid, 5, 5);
            Seed(scheme, ShortSchedulingGuid, 5, 5);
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
    public async Task GameOverrideTakesPrecedenceOverTargetPerformanceModePolicy_WhileInheritingModeEppAndBoost()
    {
        var (vm, config, store, _) = CreateSessionVm();
        config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
        config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4200;
        config.Tuning.Balanced.CpuECoreMaxFrequencyMhz = 3400;
        config.Tuning.Balanced.CpuPCoreEpp = 45;
        config.Tuning.Balanced.CpuECoreEpp = 70;
        config.Tuning.Balanced.CpuSchedulingPolicy = 5;
        config.Tuning.Balanced.ApplyCpuBoost = true;
        config.Tuning.Balanced.CpuBoostMode = 1;

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreMaxFrequencyMhz = 5100;
        config.Tuning.Turbo.CpuECoreMaxFrequencyMhz = 4100;
        config.Tuning.Turbo.CpuPCoreEpp = 25;
        config.Tuning.Turbo.CpuECoreEpp = 60;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;
        config.Tuning.Turbo.ApplyCpuBoost = true;
        config.Tuning.Turbo.CpuBoostMode = 2;

        Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        Assert.AreEqual((4200u, 4200u), store.Get(BalancedScheme, MaxFreqClass1Guid));
        Assert.AreEqual((45u, 45u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((1u, 1u), store.Get(BalancedScheme, BoostModeGuid));

        var game = new GameProfile
        {
            DisplayName = "Override Game",
            ExecutablePath = @"D:\Games\Override\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreMaxFrequencyMhz = 4700,
            CpuECoreMaxFrequencyMhz = 3600,
            CpuSchedulingPolicy = 2
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, game.ExecutablePath)));
        try
        {
            Assert.AreEqual((byte)0x05, vm.ActivePowerMode);
            Assert.AreEqual((4700u, 4700u), store.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((3600u, 3600u), store.Get(BalancedScheme, MaxFreqClass0Guid));
            Assert.AreEqual((25u, 25u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((60u, 60u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, BoostModeGuid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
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
        store.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 0, dc: 0);
        store.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3200, dc: 2800);
        store.Seed(BalancedScheme, EppClass0Guid, ac: 55, dc: 80);

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreMaxFrequencyMhz = 5000;
        config.Tuning.Turbo.CpuECoreMaxFrequencyMhz = 3800;
        config.Tuning.Turbo.CpuPCoreEpp = 20;
        config.Tuning.Turbo.CpuECoreEpp = 65;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;

        var inheritGame = new GameProfile
        {
            DisplayName = "Inherit Game",
            ExecutablePath = @"D:\Games\Inherit\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = false
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(inheritGame, new GameLaunchContext(1234, null, inheritGame.ExecutablePath)));
        Assert.AreEqual((5000u, 5000u), store.Get(BalancedScheme, MaxFreqClass1Guid));
        Assert.AreEqual((3800u, 3800u), store.Get(BalancedScheme, MaxFreqClass0Guid));
        Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((65u, 65u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());

        // Partial game override: set P-Core Max Frequency and Long-Running Scheduling, leave E-Core Max Frequency null.
        // Because Turbo has ApplyCpuProcessorPolicy = true, null fields inherit from Turbo instead of wiping Turbo's settings.
        var partialGame = new GameProfile
        {
            DisplayName = "Partial Game",
            ExecutablePath = @"D:\Games\Partial\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreMaxFrequencyMhz = 4600,
            CpuECoreMaxFrequencyMhz = null,
            CpuSchedulingPolicy = 2
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(partialGame, new GameLaunchContext(2345, null, partialGame.ExecutablePath)));
        try
        {
            Assert.AreEqual((4600u, 4600u), store.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((3800u, 3800u), store.Get(BalancedScheme, MaxFreqClass0Guid));
            Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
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
            Assert.AreEqual((4600u, 4600u), store.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((3200u, 2800u), store.Get(BalancedScheme, MaxFreqClass0Guid));
            Assert.AreEqual((55u, 80u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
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
        store.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 0, dc: 0);
        store.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3100, dc: 2700);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 66);
        store.Seed(BalancedScheme, EppClass0Guid, ac: 55, dc: 85);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        if (balancedHasProcessorPolicy)
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;
            config.Tuning.Balanced.CpuECoreMaxFrequencyMhz = 3500;
            config.Tuning.Balanced.CpuPCoreEpp = 45;
            config.Tuning.Balanced.CpuECoreEpp = 70;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;
            Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        }

        config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
        config.Tuning.Turbo.CpuPCoreMaxFrequencyMhz = 5200;
        config.Tuning.Turbo.CpuECoreMaxFrequencyMhz = 4000;
        config.Tuning.Turbo.CpuPCoreEpp = 20;
        config.Tuning.Turbo.CpuECoreEpp = 60;
        config.Tuning.Turbo.CpuSchedulingPolicy = 0;

        var game = new GameProfile
        {
            DisplayName = "Inherit Partial Game",
            ExecutablePath = @"D:\Games\InheritPartial\game.exe",
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreMaxFrequencyMhz = 4800,
            CpuECoreMaxFrequencyMhz = null,
            CpuSchedulingPolicy = 2
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, game.ExecutablePath)));
        Assert.AreEqual((4800u, 4800u), store.Get(BalancedScheme, MaxFreqClass1Guid));
        Assert.AreEqual((4000u, 4000u), store.Get(BalancedScheme, MaxFreqClass0Guid));
        Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((60u, 60u), store.Get(BalancedScheme, EppClass0Guid));
        Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));

        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);

        if (balancedHasProcessorPolicy)
        {
            Assert.AreEqual((4400u, 4400u), store.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((3500u, 3500u), store.Get(BalancedScheme, MaxFreqClass0Guid));
            Assert.AreEqual((45u, 45u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((70u, 70u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
        }
        else
        {
            Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((3100u, 2700u), store.Get(BalancedScheme, MaxFreqClass0Guid));
            Assert.AreEqual((33u, 66u), store.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((55u, 85u), store.Get(BalancedScheme, EppClass0Guid));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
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
                        CpuPCoreMaxFrequencyMhz = 0, // 0 = Unlimited
                        CpuSchedulingPolicy = 5
                    });
                    cfg.Games.Profiles.Add(new GameProfile
                    {
                        Id = "g-unmod",
                        DisplayName = "Unmodified Null",
                        ExecutablePath = @"D:\Games\Unmod\game.exe",
                        PowerMode = 0x05,
                        ApplyCpuProcessorPolicy = true,
                        CpuPCoreMaxFrequencyMhz = null,
                        CpuSchedulingPolicy = null
                    });
                });

                string json = File.ReadAllText(configPath);
                Assert.Contains("\"CpuSchedulingPolicy\": 5", json);
                Assert.Contains("\"CpuSchedulingPolicy\": null", json);
                Assert.Contains("\"CpuPCoreMaxFrequencyMhz\": 0", json);
                Assert.Contains("\"CpuPCoreMaxFrequencyMhz\": null", json);
            }

            using var store2 = new ConfigurationService(configPath);
            var profiles = store2.GetCurrent().Games.Profiles;
            var autoGame = profiles.Single(p => p.Id == "g-auto");
            var unmodGame = profiles.Single(p => p.Id == "g-unmod");

            Assert.AreEqual(5, autoGame.CpuSchedulingPolicy);
            Assert.AreEqual(0, autoGame.CpuPCoreMaxFrequencyMhz);
            Assert.IsNull(unmodGame.CpuSchedulingPolicy);
            Assert.IsNull(unmodGame.CpuPCoreMaxFrequencyMhz);

            var (vm, config, store, _) = CreateSessionVm();
            store.Seed(BalancedScheme, SchedulingGuid, ac: 2, dc: 4);
            store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 2, dc: 4);

            // 1) With Turbo policy disabled, Automatic (5) writes 5 while Unmodified (null) leaves Windows untouched.
            config.Tuning.Turbo.ApplyCpuProcessorPolicy = false;
            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(autoGame, new GameLaunchContext(1111, null, autoGame.ExecutablePath)));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
            Assert.AreEqual((2u, 4u), store.Get(BalancedScheme, SchedulingGuid));

            store.Writes.Clear();
            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(unmodGame, new GameLaunchContext(2222, null, unmodGame.ExecutablePath)));
            Assert.AreEqual((2u, 4u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.IsFalse(store.Writes.Any(w => w.Setting == SchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());

            // 2) With Turbo policy enabled (Scheduling = 2), Automatic (5) overrides Turbo while null inherits Turbo.
            config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
            config.Tuning.Turbo.CpuSchedulingPolicy = 2;

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(autoGame, new GameLaunchContext(3333, null, autoGame.ExecutablePath)));
            Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(unmodGame, new GameLaunchContext(4444, null, unmodGame.ExecutablePath)));
            Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
            Assert.AreEqual((2u, 4u), store.Get(BalancedScheme, SchedulingGuid));
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    public async Task SingleClassTopologyGameOverrideWritesOnlyCpuMaxFrequencyAndSkipsHybridSettings()
    {
        var (vm, config, store, _) = CreateSessionVm(SingleClassTopology());
        config.Tuning.Balanced.ApplyCpuProcessorPolicy = false;
        store.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 4200, dc: 3000);
        store.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 9999, dc: 9999);
        store.Seed(BalancedScheme, EppClass0Guid, ac: 40, dc: 70);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreMaxFrequencyMhz = 3800,
            CpuECoreMaxFrequencyMhz = 2900,
            CpuSchedulingPolicy = 2
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.AreEqual((3800u, 3800u), store.Get(BalancedScheme, MaxFreqClass0Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == MaxFreqClass1Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == SchedulingGuid));

        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        Assert.AreEqual((4200u, 3000u), store.Get(BalancedScheme, MaxFreqClass0Guid));
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task FailedActivationRollback_RestoresPreviousModeProcessorPolicy(bool balancedHasProcessorPolicy)
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 4500, dc: 3500);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);
        if (balancedHasProcessorPolicy)
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;
            Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));
        }

        // Simulate processor policy write failure on a later setting after MaxFreqClass1 was already written.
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
            CpuPCoreMaxFrequencyMhz = 4900,
            CpuSchedulingPolicy = 2
        };

        failGamePolicyWrite = true;
        Assert.IsFalse(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.IsFalse(vm.IsExclusiveGameSessionActive);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
        Assert.AreEqual(balancedHasProcessorPolicy ? (4400u, 4400u) : (4500u, 3500u), store.Get(BalancedScheme, MaxFreqClass1Guid));
        Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, SchedulingGuid));
        if (!balancedHasProcessorPolicy)
            Assert.IsNull(config.Tuning.ProcessorPolicySnapshot);
    }

    [TestMethod]
    public async Task InterruptedSessionRecovery_AndShutdownRestorePreviousModeProcessorPolicy()
    {
        var (vm, config, store, _) = CreateSessionVm();
        store.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 4500, dc: 3500);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
        config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;
        config.Tuning.Balanced.CpuSchedulingPolicy = 5;
        Assert.IsTrue(await vm.ApplyCpuProcessorPolicyForModeAsync(0x01));

        var game = new GameProfile
        {
            PowerMode = 0x05,
            ApplyCpuProcessorPolicy = true,
            CpuPCoreMaxFrequencyMhz = 4900,
            CpuSchedulingPolicy = 2
        };

        // 1) Failed restore leaves session in RecoveryRequired, then subsequent recovery restores Balanced policy.
        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
        Assert.AreEqual((4900u, 4900u), store.Get(BalancedScheme, MaxFreqClass1Guid));

        bool blockRestore = true;
        store.WriteHandler = (scheme, setting, ac, dc, backing) =>
        {
            if (blockRestore && setting == MaxFreqClass1Guid && ac == 4400)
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
        Assert.AreEqual((4400u, 4400u), store.Get(BalancedScheme, MaxFreqClass1Guid));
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
            schemeStore.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3200, dc: 2600);
            schemeStore.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 4500, dc: 3500);
            schemeStore.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
            schemeStore.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

            using (var store1 = new ConfigurationService(configPath))
            {
                if (balancedHasProcessorPolicy)
                {
                    store1.Update(cfg =>
                    {
                        cfg.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
                        cfg.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;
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
                    CpuPCoreMaxFrequencyMhz = 4900,
                    CpuSchedulingPolicy = 2
                };

                Assert.IsTrue(await vm1.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, null, null)));
                Assert.AreEqual((4900u, 4900u), schemeStore.Get(BalancedScheme, MaxFreqClass1Guid));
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
                Assert.AreEqual((4400u, 4400u), schemeStore.Get(BalancedScheme, MaxFreqClass1Guid));
                Assert.AreEqual((0u, 0u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.IsNotNull(store2.GetCurrent().Tuning.ProcessorPolicySnapshot);
            }
            else
            {
                Assert.AreEqual((4500u, 3500u), schemeStore.Get(BalancedScheme, MaxFreqClass1Guid));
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
                        CpuPCoreMaxFrequencyMhz = 0,
                        CpuECoreMaxFrequencyMhz = 4500,
                        CpuSchedulingPolicy = 5
                    });
                });
            }

            using var store2 = new ConfigurationService(configPath);
            var loaded = store2.GetCurrent().Games.Profiles.Single();
            Assert.IsTrue(loaded.ApplyCpuProcessorPolicy);
            Assert.AreEqual(0, loaded.CpuPCoreMaxFrequencyMhz);
            Assert.AreEqual(4500, loaded.CpuECoreMaxFrequencyMhz);
            Assert.AreEqual(5, loaded.CpuSchedulingPolicy);

            var (vm, _, _, _) = CreateSessionVm();
            foreach (Action<GameProfile> mutate in new Action<GameProfile>[]
            {
                p => p.CpuPCoreMaxFrequencyMhz = -1,
                p => p.CpuPCoreMaxFrequencyMhz = 10001,
                p => p.CpuECoreMaxFrequencyMhz = -1,
                p => p.CpuECoreMaxFrequencyMhz = 10001,
                p => p.CpuSchedulingPolicy = -1,
                p => p.CpuSchedulingPolicy = 6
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
    public void LegacyConfigMigration_StripsRetiredShortSchedulingAndGameBoostEppFields()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-legacy-mig-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);

        try
        {
            File.WriteAllText(configPath, """
                {
                  "SchemaVersion": 4,
                  "Tuning": {
                    "Turbo": {
                      "ApplyCpuProcessorPolicy": true,
                      "CpuPCoreMaxFrequencyMhz": 4800,
                      "CpuPCoreEpp": 20,
                      "CpuSchedulingPolicy": 2,
                      "CpuShortSchedulingPolicy": 4
                    }
                  },
                  "Games": {
                    "Profiles": [
                      {
                        "Id": "legacy-game",
                        "DisplayName": "Legacy Game",
                        "ExecutablePath": "D:\\Games\\Legacy\\game.exe",
                        "PowerMode": 5,
                        "ApplyCpuBoost": true,
                        "CpuBoostMode": 2,
                        "ApplyCpuProcessorPolicy": true,
                        "CpuPCoreEpp": 10,
                        "CpuECoreEpp": 30,
                        "CpuSchedulingPolicy": 2,
                        "CpuShortSchedulingPolicy": 3
                      }
                    ]
                  }
                }
                """);

            using var store = new ConfigurationService(configPath);
            var cfg = store.GetCurrent();
            Assert.AreEqual(4800, cfg.Tuning.Turbo.CpuPCoreMaxFrequencyMhz);
            Assert.AreEqual(20, cfg.Tuning.Turbo.CpuPCoreEpp);
            Assert.AreEqual(2, cfg.Tuning.Turbo.CpuSchedulingPolicy);
            Assert.IsNull(cfg.Tuning.Turbo.AdditionalSettings);
            Assert.AreEqual(2, cfg.Games.Profiles.Single().CpuSchedulingPolicy);

            string savedJson = File.ReadAllText(configPath);
            Assert.DoesNotContain("CpuShortSchedulingPolicy", savedJson);
            using var document = System.Text.Json.JsonDocument.Parse(savedJson);
            var profile = document.RootElement.GetProperty("Games").GetProperty("Profiles")[0];
            Assert.IsFalse(profile.TryGetProperty("ApplyCpuBoost", out _));
            Assert.IsFalse(profile.TryGetProperty("CpuBoostMode", out _));
            Assert.IsFalse(profile.TryGetProperty("CpuPCoreEpp", out _));
            Assert.IsFalse(profile.TryGetProperty("CpuECoreEpp", out _));
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void GameConfigWindow_ThreeControlProcessorPolicy_ShowsBaselinesZeroUnlimitedAndInheritance() => RunWithFrontendResources(() =>
    {
        var originalConfig = ConfigurationService.Instance.GetCurrent();
        try
        {
            var schemeStore = new FakePowerSchemeStore(BalancedScheme);
            schemeStore.SeedAllStandardSettings(BalancedScheme, ac: 50, dc: 75);
            schemeStore.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 0, dc: 0);
            schemeStore.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3600, dc: 2800);

            var config = new PreySenseConfig();
            config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
            config.Tuning.Turbo.CpuPCoreMaxFrequencyMhz = 4800;
            config.Tuning.Turbo.CpuECoreMaxFrequencyMhz = 3900;
            config.Tuning.Turbo.CpuSchedulingPolicy = 2;

            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4200;
            config.Tuning.Balanced.CpuECoreMaxFrequencyMhz = null;

            using var vm = new MainViewModel(new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes })
            {
                TuningConfigurationReader = () => config,
                ProcessorSchemeStore = schemeStore,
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
                Assert.IsNull(window.FindName("CpuBoostSwitch"));
                Assert.IsNull(window.FindName("CpuBoostDropdown"));
                Assert.IsNull(window.FindName("RowPCoreEpp"));
                Assert.IsNull(window.FindName("RowECoreEpp"));
                Assert.IsNull(window.FindName("DropdownShortSchedulingPolicy"));

                var policySwitch = (SettingSwitchRow)window.FindName("CpuProcessorPolicySwitch");
                var pCoreFreqRow = (SettingSliderRow)window.FindName("RowPCoreMaxFrequency");
                var eCoreFreqRow = (SettingSliderRow)window.FindName("RowECoreMaxFrequency");
                var schedulingPanel = (FrameworkElement)window.FindName("SchedulingPanel");
                var schedDropdown = (SettingDropdownRow)window.FindName("DropdownSchedulingPolicy");
                var perfModeDropdown = (SettingDropdownRow)window.FindName("PerfModeDropdown");

                Assert.AreEqual(LocalizationService.Get("PCore_Max_Frequency"), pCoreFreqRow.Title);
                Assert.AreEqual(Visibility.Visible, eCoreFreqRow.Visibility);
                Assert.AreEqual(Visibility.Visible, schedulingPanel.Visibility);
                Assert.AreNotEqual(true, policySwitch.IsChecked);

                // Unconfigured game controls display inherited values from Turbo without storing overrides.
                Assert.AreEqual(4800d, pCoreFreqRow.Value);
                Assert.AreEqual("4800 MHz", pCoreFreqRow.ValueText);
                Assert.AreEqual(string.Empty, pCoreFreqRow.StateText);
                Assert.IsFalse(pCoreFreqRow.CanReset);
                Assert.AreEqual(3900d, eCoreFreqRow.Value);
                Assert.AreEqual("3900 MHz", eCoreFreqRow.ValueText);
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(2), schedDropdown.SelectedIndex);
                Assert.AreEqual(string.Empty, schedDropdown.StateText);

                // Saving unchanged writes zero overrides.
                window.CommitControlsToDraft();
                var unchangedDraft = (GameProfile)typeof(GameConfigWindow)
                    .GetField("_draft", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(window)!;
                Assert.IsNull(unchangedDraft.CpuPCoreMaxFrequencyMhz);
                Assert.IsNull(unchangedDraft.CpuECoreMaxFrequencyMhz);
                Assert.IsNull(unchangedDraft.CpuSchedulingPolicy);

                // Enable section, set P-core freq to 0 (must display "Unlimited", never "0 MHz"), and set Scheduling to Automatic (5).
                ((ToggleButton)policySwitch.FindName("InnerSwitch")).IsChecked = true;
                pCoreFreqRow.Value = pCoreFreqRow.Maximum;
                Assert.AreEqual(LocalizationService.Get("Frequency_Unlimited"), pCoreFreqRow.ValueText);
                Assert.AreNotEqual("0 MHz", pCoreFreqRow.ValueText);
                Assert.IsTrue(pCoreFreqRow.CanReset);

                schedDropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(5);
                Assert.IsTrue(schedDropdown.CanReset);
                schedDropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2);
                Assert.IsNull(unchangedDraft.CpuSchedulingPolicy);
                Assert.IsFalse(schedDropdown.CanReset);
                schedDropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(5);

                // Changing Performance Mode to Balanced updates unconfigured E-core baseline to System Managed (3600 MHz),
                // without overwriting explicit P-core override (0 = Unlimited)!
                perfModeDropdown.ComboBox.SelectedItem = "Balanced";
                Assert.AreEqual(pCoreFreqRow.Maximum, pCoreFreqRow.Value);
                Assert.AreEqual(LocalizationService.Get("Frequency_Unlimited"), pCoreFreqRow.ValueText);
                Assert.AreEqual(3600d, eCoreFreqRow.Value);
                Assert.AreEqual(string.Empty, eCoreFreqRow.StateText);

                // Clicking per-control Reset on P-core restores it to null (Balanced's 4200 MHz).
                var pCoreResetBtn = (Button)pCoreFreqRow.FindName("BtnReset");
                pCoreResetBtn.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert.AreEqual(4200d, pCoreFreqRow.Value);
                Assert.IsFalse(pCoreFreqRow.CanReset);

                // Re-override P-core to 4500 MHz and save.
                pCoreFreqRow.Value = 4500;
                eCoreFreqRow.Value = 3200;
                window.CommitControlsToDraft();
                Assert.IsTrue(vm.SaveEditedGameProfile(profile, unchangedDraft, out string err), err);

                var saved = vm.GameProfiles.Single();
                Assert.IsTrue(saved.ApplyCpuProcessorPolicy);
                Assert.AreEqual(4500, saved.CpuPCoreMaxFrequencyMhz);
                Assert.AreEqual(3200, saved.CpuECoreMaxFrequencyMhz);
                Assert.AreEqual(5, saved.CpuSchedulingPolicy);

                // Non-hybrid topology uses Max_Frequency title, collapses E-core/Scheduling panels, and preserves saved hybrid values.
                vm.CpuTopologyOverride = SingleClassTopology();
                var nonHybrid = new GameConfigWindow(vm, saved) { ShowActivated = false, ShowInTaskbar = false };
                try
                {
                    var nhPCore = (SettingSliderRow)nonHybrid.FindName("RowPCoreMaxFrequency");
                    var nhECore = (SettingSliderRow)nonHybrid.FindName("RowECoreMaxFrequency");
                    var nhSchedPanel = (FrameworkElement)nonHybrid.FindName("SchedulingPanel");
                    Assert.AreEqual(LocalizationService.Get("Max_Frequency"), nhPCore.Title);
                    Assert.AreEqual(Visibility.Collapsed, nhECore.Visibility);
                    Assert.AreEqual(Visibility.Collapsed, nhSchedPanel.Visibility);
                    nhPCore.Value = 4300;
                    nonHybrid.CommitControlsToDraft();
                    var nhDraft = (GameProfile)typeof(GameConfigWindow)
                        .GetField("_draft", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(nonHybrid)!;
                    Assert.AreEqual(4300, nhDraft.CpuPCoreMaxFrequencyMhz);
                    Assert.AreEqual(3200, nhDraft.CpuECoreMaxFrequencyMhz);
                    Assert.AreEqual(5, nhDraft.CpuSchedulingPolicy);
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
    public void QuickGamingWindow_AppliesTemporaryThreeControlOverridesSavesAndRestoresOnExit() => RunWithFrontendResources(() =>
    {
        var originalConfig = ConfigurationService.Instance.GetCurrent();
        try
        {
            var schemeStore = new FakePowerSchemeStore(BalancedScheme);
            schemeStore.SeedAllStandardSettings(BalancedScheme, ac: 50, dc: 75);
            schemeStore.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 0, dc: 0);
            schemeStore.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3500, dc: 2800);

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
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;
            config.Tuning.Balanced.CpuPCoreEpp = 45;
            config.Tuning.Balanced.CpuSchedulingPolicy = 5;

            config.Tuning.Turbo.ApplyCpuProcessorPolicy = true;
            config.Tuning.Turbo.CpuPCoreMaxFrequencyMhz = 5100;
            config.Tuning.Turbo.CpuPCoreEpp = 20;
            config.Tuning.Turbo.CpuSchedulingPolicy = 0;

            var hw = new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes };
            using MainViewModel vm = new MainViewModel(hw)
            {
                TuningConfigurationReader = () => config,
                ProcessorSchemeStore = schemeStore,
                CpuTopologyOverride = HybridTwoClassTopology(),
                DriverTuningExecutor = _ => new(true, "ok")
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
                Assert.IsNull(quickWindow.FindName("CpuBoostSwitch"));
                Assert.IsNull(quickWindow.FindName("BoostRow"));
                Assert.IsNull(quickWindow.FindName("RowPCoreEpp"));
                Assert.IsNull(quickWindow.FindName("RowECoreEpp"));
                Assert.IsNull(quickWindow.FindName("DropdownShortSchedulingPolicy"));

                var policySwitch = (SettingSwitchRow)quickWindow.FindName("CpuProcessorPolicySwitch");
                var pCoreFreqRow = (SettingSliderRow)quickWindow.FindName("RowPCoreMaxFrequency");
                var schedDropdown = (SettingDropdownRow)quickWindow.FindName("DropdownSchedulingPolicy");
                var saveButton = (Button)quickWindow.FindName("Save");

                Assert.AreNotEqual(true, policySwitch.IsChecked);
                Assert.IsFalse(saveButton.IsEnabled);
                Assert.AreEqual(5100d, pCoreFreqRow.Value);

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
                Assert.AreEqual(MainViewModel.SchedulingPolicyToDropdownIndex(0), schedDropdown.SelectedIndex);

                pCoreFreqRow.Value = 4700;
                WaitNotBusy();
                Assert.AreEqual((4700u, 4700u), schemeStore.Get(BalancedScheme, MaxFreqClass1Guid));
                Assert.AreEqual((20u, 20u), schemeStore.Get(BalancedScheme, EppClass1Guid)); // Turbo EPP preserved!

                Assert.HasCount(6, schedDropdown.ComboBox.Items);
                schedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2);
                WaitNotBusy();
                Assert.AreEqual((2u, 2u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                schedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(0);
                WaitNotBusy();
                Assert.AreEqual((0u, 0u), schemeStore.Get(BalancedScheme, SchedulingGuid));
                Assert.IsFalse(schedDropdown.CanReset);
                schedDropdown.ComboBox.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(2);
                WaitNotBusy();
                Assert.IsTrue(saveButton.IsEnabled);

                WaitWithDispatcherPump((Task)applyMethod.Invoke(quickWindow, [new MainViewModel.QuickTuningChange(), true, null])!);

                var saved = vm.GameProfiles.Single(p => p.Id == game.Id);
                Assert.IsTrue(saved.ApplyCpuProcessorPolicy);
                Assert.AreEqual(4700, saved.CpuPCoreMaxFrequencyMhz);
                Assert.IsNull(saved.CpuECoreMaxFrequencyMhz);
                Assert.AreEqual(2, saved.CpuSchedulingPolicy);
            }
            finally
            {
                quickWindow.CloseImmediately(suppressFocusRestore: true);
                Assert.IsTrue(WaitWithDispatcherPump(vm.EndExclusiveGameSessionAsync()));
            }

            Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
            Assert.AreEqual((4400u, 4400u), schemeStore.Get(BalancedScheme, MaxFreqClass1Guid));
            Assert.AreEqual((45u, 45u), schemeStore.Get(BalancedScheme, EppClass1Guid));
            Assert.AreEqual((5u, 5u), schemeStore.Get(BalancedScheme, SchedulingGuid));
        }
        finally
        {
            ConfigurationService.Instance.Save(originalConfig);
        }
    });

    [TestMethod]
    [TestCategory("UI")]
    public void ModeSettingsWindow_SixControlsDisplayBaselineZeroUnlimitedAndResetWithoutSpuriousWrites() => RunWithFrontendResources(() =>
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-modesettings-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);
        try
        {
            var schemeStore = new FakePowerSchemeStore(BalancedScheme);
            schemeStore.SeedAllStandardSettings(BalancedScheme, ac: 35, dc: 65);
            schemeStore.Seed(BalancedScheme, MaxFreqClass1Guid, ac: 0, dc: 0);
            schemeStore.Seed(BalancedScheme, MaxFreqClass0Guid, ac: 3400, dc: 2800);
            schemeStore.Seed(BalancedScheme, BoostModeGuid, ac: 2, dc: 1);
            schemeStore.Seed(BalancedScheme, ShortSchedulingGuid, ac: 4, dc: 3);

            using var store = new ConfigurationService(configPath);
            store.Update(config =>
            {
                foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
                    config.Tuning.FactoryDefaults[mode] = new()
                    {
                        CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, CpuBoostMode = 1
                    };
            });
            var hw = new PolicyHardwareService { SupportedPowerModes = ProfileManager.AllModes };
            hw.SetPowerMode(0x01);

            using var vm = new MainViewModel(hw)
            {
                TuningConfigurationStore = store,
                ProcessorSchemeStore = schemeStore,
                CpuTopologyOverride = HybridTwoClassTopology()
            };
            typeof(MainViewModel).GetField("_isHardwareTuningEnabled", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, true);

            var window = new ModeSettingsWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false };
            try
            {
                Assert.IsNull(window.FindName("DropdownShortSchedulingPolicy"));
                Assert.IsNull(window.FindName("CheckPCoreEppUnmodified"));
                Assert.IsNull(window.FindName("CheckECoreEppUnmodified"));

                window.SyncFromViewModel();

                var pCoreFreq = (SettingSliderRow)window.FindName("RowPCoreMaxFrequency");
                var eCoreFreq = (SettingSliderRow)window.FindName("RowECoreMaxFrequency");
                var pCoreEpp = (SettingSliderRow)window.FindName("RowPCoreEpp");
                var eCoreEpp = (SettingSliderRow)window.FindName("RowECoreEpp");
                var boostDropdown = (SettingDropdownRow)window.FindName("DropdownCpuBoost");
                var schedDropdown = (SettingDropdownRow)window.FindName("DropdownSchedulingPolicy");

                // Unconfigured controls show resolved baseline numerically without creating overrides.
                Assert.AreEqual(pCoreFreq.Maximum, pCoreFreq.Value);
                Assert.AreEqual(LocalizationService.Get("Frequency_Unlimited"), pCoreFreq.ValueText);
                Assert.AreEqual(3400d, eCoreFreq.Value);
                Assert.AreEqual("3400 MHz", eCoreFreq.ValueText);
                Assert.AreEqual(35d, pCoreEpp.Value);
                Assert.AreEqual("35%", pCoreEpp.ValueText);
                Assert.AreEqual(2, boostDropdown.SelectedIndex);
                Assert.AreEqual(-1, schedDropdown.SelectedIndex);
                Assert.Contains(LocalizationService.Get("Tuning_Mixed_Policies"), schedDropdown.StateText);
                schedDropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(5);
                Assert.IsTrue(schedDropdown.CanReset);
                ((Button)schedDropdown.FindName("BtnReset")).RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert.AreEqual(-1, schedDropdown.SelectedIndex);
                Assert.IsFalse(pCoreFreq.CanReset);
                Assert.IsFalse(pCoreEpp.CanReset);
                Assert.IsEmpty(schemeStore.Writes);
                var boostSwitch = (RectangularSwitch)window.FindName("SwitchApplyCpuBoost");
                boostSwitch.IsChecked = true;
                boostDropdown.SelectedIndex = 3;
                Assert.IsTrue(boostDropdown.CanReset);
                boostDropdown.SelectedIndex = 2;
                Assert.IsFalse(boostDropdown.CanReset);
                typeof(ModeSettingsWindow).GetMethod("StoreCpuBoost", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(window, [vm]);
                typeof(ModeSettingsWindow).GetMethod("RefreshBoostControl", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(window, [vm]);
                Assert.IsFalse(boostDropdown.CanReset, "Storing a draft must leave the displayed Windows baseline unmodified.");
                vm.IsIntelEpoConflictDetected = false;
                vm.IntelEpoOverrideStatus = IntelEpoOverrideStatus.ActiveUpToDate;
                var epoBanner = (Border)window.FindName("IntelEpoConflictBanner");
                var visibilityBinding = epoBanner.GetBindingExpression(UIElement.VisibilityProperty);
                Assert.AreEqual(nameof(vm.ShowIntelEpoConflictWarning), visibilityBinding?.ParentBinding.Path.Path);
                Assert.IsFalse(vm.ShowIntelEpoConflictWarning);
                Assert.IsTrue(vm.CanRestoreIntelEpoOverride);

                // Changing P-core freq to 4500 sets override and enables Reset; Reset returns to null (Unlimited).
                pCoreFreq.Value = 4500;
                Assert.IsTrue(pCoreFreq.CanReset);
                Assert.AreEqual(string.Empty, pCoreFreq.StateText);
                Assert.Contains(LocalizationService.Get("Frequency_Unlimited"), pCoreFreq.ResetToolTip);

                var resetBtn = (Button)pCoreFreq.FindName("BtnReset");
                resetBtn.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert.AreEqual(pCoreFreq.Maximum, pCoreFreq.Value);
                Assert.AreEqual(LocalizationService.Get("Frequency_Unlimited"), pCoreFreq.ValueText);
                Assert.IsFalse(pCoreFreq.CanReset);
            }
            finally
            {
                window.Close();
            }
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    });

    [TestMethod]
    public void CpuTurboFrequencyLimits_MapBaseFrequenciesByClass_MapsHybridNonHybridAndFailures()
    {
        var hybridClasses = new Dictionary<int, byte>
        {
            [0] = 1, [1] = 1, [8] = 0, [9] = 0
        };
        var hybridMaxMhz = new Dictionary<int, int>
        {
            [0] = 2700, [1] = 2700, [8] = 2100, [9] = 2100
        };
        var (perfBase, effBase) = PreySense.Core.Hardware.CpuTurboFrequencyLimits.MapBaseFrequenciesByClass(hybridClasses, hybridMaxMhz, isHybrid: true);
        Assert.AreEqual(2700, perfBase);
        Assert.AreEqual(2100, effBase);

        var (nonHybridPerf, nonHybridEff) = PreySense.Core.Hardware.CpuTurboFrequencyLimits.MapBaseFrequenciesByClass(null, new Dictionary<int, int> { [0] = 3200 }, isHybrid: false);
        Assert.AreEqual(3200, nonHybridPerf);
        Assert.IsNull(nonHybridEff);

        var (missingPerf, missingEff) = PreySense.Core.Hardware.CpuTurboFrequencyLimits.MapBaseFrequenciesByClass(null, hybridMaxMhz, isHybrid: true);
        Assert.IsNull(missingPerf);
        Assert.IsNull(missingEff);
    }
}
