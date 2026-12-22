using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Xml.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class GameTuningTests
{
    private sealed class CurveHardware : MockHardwareService, IHardwareService
    {
        public bool IsDirectEcBoostSupported => true;
        public int? NvidiaPowerState { get; init; }
        public DdsStatus? LiveDdsStatus { get; init; }
        public int DdsReadCount { get; private set; }
        int? IHardwareService.GetNvidiaDisplayPowerState() => NvidiaPowerState;
        DdsStatus? IHardwareService.GetDdsStatus()
        {
            DdsReadCount++;
            return LiveDdsStatus;
        }
    }

    private static (MainViewModel Vm, PreySenseConfig Config, Action<byte> Select) Create(CurveHardware? hardware = null)
    {
        var config = new PreySenseConfig();
        config.Tuning.GpuBasePowerWatts = 85;
        foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
            config.Tuning.FactoryDefaults[mode] = new()
            {
                CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56,
                GpuWatts = 140
            };
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        hardware ??= new CurveHardware();
        void Set(string name, object value) => typeof(MainViewModel).GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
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
        void Select(byte mode) { Set("_activePowerMode", mode); hardware.SetPowerMode(mode); }
        Select(1);
        vm.TuningConfigurationReader = () => config;
        vm.GameModeSwitcher = mode => { Select(mode); return Task.FromResult(true); };
        return (vm, config, Select);
    }

    private static GameProfile Game() => new()
    {
        PowerMode = 5, ApplyCpuLimits = true, CpuPl1Watts = 65, CpuPl2Watts = 95, TauSeconds = 28,
        ApplyGpuLimits = true, GpuPowerCapWatts = 150, ApplyCpuProcessorPolicy = true, CpuPCoreMaxFrequencyMhz = 4500
    };

    private static GameProfile GameWithoutGpuCap()
    {
        var game = Game();
        game.ApplyGpuLimits = false;
        return game;
    }

    [TestMethod]
    [DataRow(1, false, true, false, null)]
    [DataRow(0, false, false, false, "Intel Graphics")]
    [DataRow(2, false, true, false, "NVIDIA GPU")]
    [DataRow(2, false, true, true, "NVIDIA GPU")]
    [DataRow(1, true, false, false, "NVIDIA GPU")]
    [DataRow(1, false, false, true, "Intel Graphics")]
    public void AutomaticReturnProtectionUsesKnownPolicyAndTopology(int selection, bool biosDiscrete,
        bool expected, bool requireNvidiaPanel, string? panelGpu)
    {
        var (vm, _, _) = Create();
        vm.InternalPanelGpuReader = () => panelGpu;
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(vm, selection);
        typeof(MainViewModel).GetField("_isBiosDiscreteGpuActive", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(vm, biosDiscrete);
        Assert.AreEqual(expected, vm.MayNeedAutomaticDisplayReturn(requireNvidiaPanel));
    }

    [TestMethod]
    [DataRow(2, 1, false, true, false, 1)]
    [DataRow(2, 1, true, true, true, 1)]
    [DataRow(2, 1, false, false, true, 1)]
    [DataRow(2, 4, false, true, true, 0)]
    [DataRow(1, 1, true, true, true, 0)]
    public async Task ManualSwitchSkipsTheReturnGuardOnlyWithConfirmedLiveForcedDgpu(
        int cachedMode, int powerState, bool automatic, bool hasLiveStatus, bool protect, int reads)
    {
        var hardware = new CurveHardware
        {
            NvidiaPowerState = powerState,
            LiveDdsStatus = hasLiveStatus ? new(true, automatic, DdsActiveMux.dGPU, 0, 0) : null
        };
        var (vm, _, _) = Create(hardware);
        vm.InternalPanelGpuReader = () => "NVIDIA GPU";
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(vm, cachedMode);

        Assert.AreEqual(protect, await vm.NeedsManualDisplayReturnProtectionAsync());
        Assert.AreEqual(reads, hardware.DdsReadCount);
    }

    [TestMethod]
    public void GameSnapshotDoesNotAdoptUnownedGpuPowerCapReadback()
    {
        var (vm, config, _) = Create();
        typeof(MainViewModel).GetProperty(nameof(MainViewModel.GpuPowerCapState))!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 140, 95_000, 95_000, false));
        Assert.IsNull(vm.CaptureGlobalTuningSnapshot().GpuPowerLimitWatts);
        config.Tuning.Balanced.GpuPowerCapWatts = 100;
        Assert.AreEqual(100, vm.CaptureGlobalTuningSnapshot().GpuPowerLimitWatts);
        typeof(MainViewModel).GetField("_ownedGpuPowerCap", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 140, 90_000, 90_000, true));
        Assert.AreEqual(90, vm.CaptureGlobalTuningSnapshot().GpuPowerLimitWatts);
    }

    [TestMethod]
    public async Task RestoringGameSessionDoesNotReapplyGameFanOverride()
    {
        var (vm, _, _) = Create();
        var coordinator = (GameSessionCoordinator)typeof(MainViewModel)
            .GetField("_exclusiveGameSession", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm)!;
        var game = GameWithoutGpuCap();
        game.ApplyFanOverride = true;
        game.FanMode = FanControlMode.Max;
        Assert.IsTrue(coordinator.TryBegin(game, 1234, null, null, new GlobalTuningSnapshot()));
        coordinator.CompleteActivation();
        Assert.IsTrue(vm.GetActiveGameFanOverride().ApplyOverride);
        Assert.IsTrue(await coordinator.RestoreAsync(() =>
        {
            Assert.IsFalse(vm.GetActiveGameFanOverride().ApplyOverride);
            return Task.FromResult(true);
        }, endSession: true));
    }

    [TestMethod]
    public async Task QuickTuningOnlyAppliesToTheCurrentSessionAndKeepsItsSnapshot()
    {
        var (vm, config, _) = Create();
        var coordinator = (GameSessionCoordinator)typeof(MainViewModel)
            .GetField("_exclusiveGameSession", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm)!;
        var game = GameWithoutGpuCap();
        game.ApplyCpuProcessorPolicy = false;
        var original = new GlobalTuningSnapshot { PowerMode = 1, CpuPl1Watts = 45 };
        var writes = new List<int>();
        vm.DriverTuningExecutor = request => { writes.Add(request.Pl1); return new(true, "ok"); };
        Assert.IsTrue(coordinator.TryBegin(game, 1234, null, null, original));
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(game));
        coordinator.CompleteActivation();
        Assert.IsTrue(vm.TryGetQuickTuningSession(out long generation, out _));
        string saved = JsonSerializer.Serialize(config);

        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(CpuPl1Watts: 70)));
        Assert.AreEqual(70, vm.GetQuickTuningState(generation)?.CpuPl1Watts);
        Assert.AreEqual(original, coordinator.CapturedGlobalConfig);
        Assert.AreEqual(saved, JsonSerializer.Serialize(config));

        coordinator.RequestEnd();
        Assert.IsNotNull(await vm.ApplyQuickTuningAsync(generation, new(CpuPl1Watts: 75)));
        CollectionAssert.AreEqual(new[] { 65, 70 }, writes);
    }

    [TestMethod]
    [DoNotParallelize]
    [DataRow(ModeKeyBehavior.ToggleTurbo, 5)]
    [DataRow(ModeKeyBehavior.TogglePerformance, 4)]
    public async Task ModeKeyDuringExclusiveGamePreservesToggleHistory(ModeKeyBehavior behavior, int mode)
    {
        var (vm, _, select) = Create();
        var flags = BindingFlags.Instance | BindingFlags.NonPublic;
        var type = typeof(MainViewModel);
        var dispatcher = WpfTestApplication.Ensure().Dispatcher;
        var coordinator = (GameSessionCoordinator)type.GetField("_exclusiveGameSession", flags)!.GetValue(vm)!;
        var history = type.GetField("_modeBeforeModeKey", flags)!;
        var lastKey = type.GetField("_lastPhysicalModeKeyUtc", flags)!;
        var store = ConfigurationService.Instance;
        var originalBehavior = store.GetCurrent().General.ModeKeyBehavior;
        try
        {
            store.Update(cfg => cfg.General.ModeKeyBehavior = behavior);
            await dispatcher.InvokeAsync(() =>
            {
                type.GetField("_dispatcher", flags)!.SetValue(vm, dispatcher);
                type.GetField("_lastModeKeyBehavior", flags)!.SetValue(vm, behavior);
                history.SetValue(vm, (byte)0);
                select((byte)mode);
                Assert.IsTrue(coordinator.TryBegin(GameWithoutGpuCap(), 1234, null, null,
                    new GlobalTuningSnapshot { PowerMode = (byte)mode }));
                coordinator.CompleteActivation();
                vm.HandleModeKeyPressed();
            });
            // Drain the queued Mode Key callback before inspecting its state.
            await dispatcher.InvokeAsync(() =>
            {
                Assert.AreEqual<byte?>((byte)0, (byte?)history.GetValue(vm));
                Assert.AreEqual((byte)mode, vm.ActivePowerMode);
                Assert.AreEqual(default(DateTime), (DateTime)lastKey.GetValue(vm)!);
            }, System.Windows.Threading.DispatcherPriority.Background);
        }
        finally
        {
            coordinator.End();
            store.Update(cfg => cfg.General.ModeKeyBehavior = originalBehavior);
        }
    }

    [TestMethod]
    public async Task ManualModeDoesNotDisplaceGameAndBatteryExitUsesAvailableMode()
    {
        var (vm, _, select) = Create();
        select(5);
        var game = GameWithoutGpuCap();
        game.PowerMode = 4;
        game.ApplyCpuProcessorPolicy = false;
        vm.DriverTuningExecutor = _ => new(true, "ok");
        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new(1234, null, null)));
        await vm.SetModeAsync((byte)1);
        Assert.AreEqual((byte)4, vm.ActivePowerMode);
        typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, PowerSourceKind.Battery);
        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync(), vm.GameModeStatus);
        Assert.IsTrue(vm.IsModeAvailable(vm.ActivePowerMode));
        Assert.IsFalse(vm.TryGetQuickTuningSession(out _, out _));
    }

    [TestMethod]
    public async Task DisabledProfileCannotActivateAutomaticTuning()
    {
        var (vm, _, _) = Create();
        var game = new GameProfile
        {
            ExecutablePath = Path.Combine(Environment.SystemDirectory, "cmd.exe"),
            LaunchArguments = "/d /c exit 0",
            PowerMode = 5,
            Enabled = false,
            ApplyCpuLimits = true,
            ApplyFanOverride = true,
            FanMode = FanControlMode.Max
        };
        var launch = new GameLauncher().Launch(game);
        Assert.IsTrue(launch.Success, launch.ErrorMessage);
        var context = new PreySense.Frontend.Services.GameLaunchContext(launch.ProcessId ?? 1234, null, game.ExecutablePath);
        vm.DriverTuningExecutor = _ => throw new AssertFailedException("Disabled profiles must not write power limits.");

        Assert.IsFalse(await vm.StartExclusiveGameSessionAsync(game, context));
        Assert.IsFalse(vm.TryGetQuickTuningSession(out _, out _));
        Assert.AreEqual((byte)1, vm.ActivePowerMode);
    }

    [TestMethod]
    public async Task GameFanModeUsesSharedCustomCurveAndRestoresPreGameMode()
    {
        var (vm, _, _) = Create();
        var game = new GameProfile { PowerMode = 5, ApplyFanOverride = true, FanMode = FanControlMode.Max };
        var context = new PreySense.Frontend.Services.GameLaunchContext(1234, null, null);
        vm.DriverTuningExecutor = _ => new(true, "ok");
        typeof(MainViewModel).GetField("_runningFanProfile", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(vm, new FanCurveProfile { ControlMode = FanControlMode.Auto });

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, context));
        try
        {
            Assert.IsTrue(vm.TryGetQuickTuningSession(out long generation, out _));
            Assert.AreEqual(FanControlMode.Max, vm.GetQuickTuningState(generation)?.FanMode);
            Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(FanMode: FanControlMode.Custom)));
            Assert.AreEqual(FanControlMode.Custom, vm.GetQuickTuningState(generation)?.FanMode);
            Assert.AreEqual(FanControllerState.WaitingForCpuTemperature, vm.GetFanControlDiagnostics().State);
        }
        finally
        {
            Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        }
        Assert.AreEqual(FanControllerState.FirmwareAuto, vm.GetFanControlDiagnostics().State);
    }

    [TestMethod]
    public void NewGamesDefaultToTurboAndSavedModesRemainIntact()
    {
        Assert.AreEqual((byte)5, new GameProfile().PowerMode);
        Assert.AreEqual((byte)5, JsonSerializer.Deserialize<GameProfile>("{}")!.PowerMode);
        Assert.AreEqual((byte)1, JsonSerializer.Deserialize<GameProfile>("{\"PowerMode\":1}")!.PowerMode);
    }

    [TestMethod]
    public void GameListAlwaysReservesFiveRows()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        Assert.AreEqual(162d, vm.GameListHeight);
    }

    [TestMethod]
    public async Task InvalidOrUncalibratedOverridesFailBeforeAnyReadOrWrite()
    {
        var (vm, config, _) = Create();
        vm.GameModeSwitcher = _ => throw new AssertFailedException("No mode writes before preflight.");
        var game = Game(); game.CpuPl2Watts = 5;
        Assert.IsFalse(await vm.ApplyGameProfileWithOverridesAsync(game));
        game = Game(); config.Tuning.FactoryDefaults.Clear();
        Assert.IsFalse(await vm.ApplyGameProfileWithOverridesAsync(game));
        Assert.IsFalse(vm.TryCreateGameTuningPlan(new() { PowerMode = 3 }, out _, out _));
    }

    [TestMethod]
    [DataRow((byte)1)]
    [DataRow((byte)5)]
    [DataRow((byte)6)]
    public async Task GameExitRestoresCpuWithoutChangingSavedProfiles(byte finalMode)
    {
        var (vm, config, select) = Create();
        string saved = JsonSerializer.Serialize(config.Tuning);
        var writes = new List<string>();
        vm.DriverTuningExecutor = request => { writes.Add(request.Pl1 == 65 ? "apply" : "cpu restore"); return new(true, "ok"); };
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()), vm.GameModeStatus);
        if (finalMode != 1) select(finalMode); // Manual/AC change, or original game mode still active.
        await vm.RestoreModeAfterGameAsync();
        CollectionAssert.AreEqual(new[] { "apply", "cpu restore" }, writes);
        Assert.AreEqual(finalMode == 5 ? (byte)1 : finalMode, vm.ActivePowerMode);
        Assert.AreEqual(saved, JsonSerializer.Serialize(config.Tuning));
    }

    [TestMethod]
    public async Task PartialApplyFailureRollsBackAndDoesNotCommitAGameSession()
    {
        var (vm, _, _) = Create();
        var writes = new List<string>();
        vm.DriverTuningExecutor = request =>
        {
            writes.Add(request.Pl1 == 65 ? "apply-fail" : "restore");
            return new(request.Pl1 != 65, "simulated CPU failure after GPU staging");
        };
        Assert.IsFalse(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()));
        CollectionAssert.AreEqual(new[] { "apply-fail", "restore" }, writes);
        Assert.AreEqual((byte)1, vm.ActivePowerMode);
        var session = vm.GameModeSession;
        Assert.IsNull(session.End(5));
    }

    [TestMethod]
    public void BoostRestorePreservesNewerIndependentUserEdits()
    {
        Guid scheme = Guid.NewGuid();
        var original = new CpuBoostPolicySnapshot(scheme, 4, 2);
        Assert.AreEqual(original, WindowsCpuBoostPolicy.MergeTemporaryRestore(original, new(scheme, 0, 0), 0));
        Assert.AreEqual(new CpuBoostPolicySnapshot(scheme, 6, 2),
            WindowsCpuBoostPolicy.MergeTemporaryRestore(original, new(scheme, 6, 0), 0));
    }

    [TestMethod]
    public void GameOverridesRoundTripAndCopiesKeepUnsavedEditsOutOfTheWatcher()
    {
        var game = Game();
        var copy = game.Copy(); copy.CpuPl1Watts = 100;
        Assert.AreEqual(65, game.CpuPl1Watts);
        var loaded = JsonSerializer.Deserialize<GameProfile>(JsonSerializer.Serialize(game))!;
        Assert.AreEqual(65, loaded.CpuPl1Watts);
        Assert.AreEqual(150, loaded.GpuPowerCapWatts);
        Assert.AreEqual(4500, loaded.CpuPCoreMaxFrequencyMhz);
        Assert.IsTrue(loaded.ApplyCpuLimits && loaded.ApplyGpuLimits && loaded.ApplyCpuProcessorPolicy);
    }

    [TestMethod]
    public async Task PendingRestoreFailureCannotBeOverwrittenByAnotherGame()
    {
        var (vm, _, _) = Create();
        bool allowRestore = false;
        vm.DriverTuningExecutor = req => new(req.Pl1 == 65 || allowRestore, "restore blocked");
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()));
        Assert.IsFalse(await vm.RestoreModeAfterGameAsync());
        Assert.IsFalse(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()));
        allowRestore = true;
        Assert.IsTrue(await vm.RestoreModeAfterGameAsync());
    }

    [TestMethod]
    public async Task ReapplyingTrackedGameRestoresBeforeTakingNewSnapshotsAndShutdownUndoesIt()
    {
        var (vm, _, _) = Create();
        vm.DriverTuningExecutor = _ => new(true, "ok");
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()));
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(GameWithoutGpuCap()), "Resume/reapply must not snapshot its own override.");
        await vm.PrepareGameModeShutdownAsync();
        Assert.AreEqual((byte)1, vm.ActivePowerMode);
    }

    [TestMethod]
    public void GamesUiUsesVirtualizedGridAndHidesPaths()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var document = XDocument.Load(Path.Combine(root, "PreySense.Frontend", "Views", "GamesWindow.xaml"));
        Assert.AreEqual("NoResize", document.Root!.Attribute("ResizeMode")!.Value);
        Assert.IsFalse(document.Descendants().Attributes().Any(a => a.Value.Contains("ExecutablePath")));
        var grid = document.Descendants().Single(e => e.Name.LocalName == "ItemsControl" && e.Attributes().Any(a => a.Name.LocalName == "Name" && a.Value == "GameRowsControl"));
        Assert.AreEqual("True", grid.Attribute("VirtualizingPanel.IsVirtualizing")!.Value);
        Assert.AreEqual("Recycling", grid.Attribute("VirtualizingPanel.VirtualizationMode")!.Value);
        Assert.IsTrue(grid.Descendants().Any(e => e.Name.LocalName == "UniformGrid"));
        var card = grid.Descendants().Single(e => e.Name.LocalName == "PortraitGameCard");
        Assert.AreEqual("LaunchCard_Click", (string?)card.Attribute("LaunchRequested"));
        Assert.AreEqual("ConfigureCard_Click", (string?)card.Attribute("ConfigureRequested"));
        Assert.AreEqual("ToggleFavorite_Click", (string?)card.Attribute("FavoriteRequested"));
    }

    [TestMethod]
    public void GamesControlsMatchModeOrderTypesAndTauLadder()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var document = XDocument.Load(Path.Combine(root, "PreySense.Frontend", "Views", "GameConfigWindow.xaml"));
        string source = document.ToString();
        Assert.Contains("Name=\"CpuBoostSwitch\"", source);
        Assert.Contains("Name=\"DropdownCpuBoost\"", source);
        Assert.DoesNotContain("Name=\"RowPCoreEpp\"", source);
        Assert.DoesNotContain("Name=\"RowECoreEpp\"", source);
        Assert.DoesNotContain("Name=\"DropdownShortSchedulingPolicy\"", source);
        Assert.DoesNotContain("Name=\"DropdownSchedulingPolicy\"", source);
        Assert.Contains("Name=\"RowPCoreMaxFrequency\"", source);
        Assert.Contains("Name=\"RowECoreMaxFrequency\"", source);
        foreach (string view in new[] { "GameConfigWindow.xaml", "ModeSettingsWindow.xaml", "QuickGamingWindow.xaml" })
        {
            var xaml = XDocument.Load(Path.Combine(root, "PreySense.Frontend", "Views", view));
            Assert.AreEqual(2, xaml.Descendants().Count(e => e.Name.LocalName == "CpuPowerLimitSliderRow"), view);
            if (view == "ModeSettingsWindow.xaml") continue;
            var overrides = xaml.Descendants().Where(e => e.Name.LocalName == "SettingSwitchRow")
                .Select(e => (string?)e.Attribute("Title"))
                .Where(title => title?.StartsWith("{loc:Translate Game_Override_", StringComparison.Ordinal) == true)
                .ToArray();
            CollectionAssert.AreEqual(new[]
            {
                "{loc:Translate Game_Override_CPU_Boost}",
                "{loc:Translate Game_Override_CPU_Limits}",
                "{loc:Translate Game_Override_CPU_Frequency}",
                "{loc:Translate Game_Override_GPU_Limit}",
                "{loc:Translate Game_Override_Fan_Control}"
            }, overrides, view);
        }
        var sliders = document.Descendants().Where(e => e.Name.LocalName == "Slider").ToArray();
        CollectionAssert.AreEqual(new[] { "11" }, sliders.Select(e => (string)e.Attribute("Maximum")!).ToArray());
        var cap = document.Descendants().Single(e => e.Name.LocalName == "SettingSliderRow" && e.Attributes().Any(a => a.Name.LocalName == "Name" && a.Value == "GpuPowerSlider"));
        Assert.AreEqual("{loc:Translate GPU_Power_Limit}", (string?)cap.Attribute("Title"));
        Assert.AreEqual("5", (string?)cap.Attribute("Minimum"));
        Assert.AreEqual(449, PreySense.Core.Driver.CpuPowerLimitConfiguration.TauSecondsForIndex(11));
        Assert.AreEqual("∞", PreySense.Core.Driver.CpuPowerLimitConfiguration.FormatTauSelection(449));
    }

    [TestMethod]
    public void GameGpuCap_FollowsSelectedModeUntilExplicitlyOverridden()
    {
        var (vm, config, _) = Create();
        config.Tuning.Performance.GpuPowerCapWatts = 180;
        config.Tuning.Turbo.GpuPowerCapWatts = 150;
        var game = new GameProfile { PowerMode = 5, ApplyGpuLimits = false, GpuPowerCapWatts = 130 };

        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out var plan, out string status), status);
        Assert.IsTrue(plan.Apply.ManageGpuPowerCap);
        Assert.AreEqual(150, plan.Apply.GpuPowerCapWatts);
        Assert.AreEqual(150, vm.GetGameGpuCapTarget(game));
        Assert.IsFalse(plan.Apply.AllowGpuWake);
        config.Tuning.Turbo.GpuPowerCapWatts = 95;
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out plan, out status), status);
        Assert.AreEqual(95, plan.Apply.GpuPowerCapWatts);
        game.ApplyGpuLimits = true;
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out plan, out status), status);
        Assert.AreEqual(130, plan.Apply.GpuPowerCapWatts);
        Assert.IsTrue(plan.Apply.AllowGpuWake);
        Assert.IsTrue(plan.Restore.ManageGpuPowerCap);
        Assert.AreEqual(95, plan.Restore.GpuPowerCapWatts);
        game.ApplyGpuLimits = false;
        game.PowerMode = 4;
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out plan, out status), status);
        Assert.AreEqual(180, plan.Apply.GpuPowerCapWatts);
        config.Tuning.Performance.GpuPowerCapWatts = null;
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out plan, out status), status);
        Assert.IsNull(plan.Apply.GpuPowerCapWatts);
        Assert.IsTrue(plan.Apply.ManageGpuPowerCap);
    }

    [TestMethod]
    public void GameResume_ReappliesInheritedLimitsAndNeverWritesTheSliderFallback()
    {
        var (vm, config, _) = Create();
        var saved = config.Tuning.Turbo;
        saved.ApplyCpuLimits = true;
        saved.GpuPowerCapWatts = 125;
        var state = new MainViewModel.QuickTuningState(5, false, 55, 80, 28, false, 140, false, FanControlMode.Auto);
        var request = vm.GameResumePowerLimits(state, saved);
        Assert.IsTrue(request.ApplyCpuLimits);
        Assert.AreEqual(125, request.GpuPowerCapWatts);
        Assert.IsFalse(request.AllowGpuWake);
        saved.GpuPowerCapWatts = null;
        saved.ApplyCpuLimits = false;
        request = vm.GameResumePowerLimits(state, saved);
        Assert.IsNull(request.GpuPowerCapWatts);
        Assert.IsFalse(request.ApplyCpuLimits);
        request = vm.GameResumePowerLimits(state with { ApplyGpuLimits = true, GpuPowerLimitWatts = 105 }, saved);
        Assert.AreEqual(105, request.GpuPowerCapWatts);
    }

    [TestMethod]
    public async Task QuickTuning_InheritsModeProfileUpdatesOnModeSwitchAndAvoidsFiveWattGpuBug()
    {
        var (vm, config, _) = Create();
        config.Tuning.Turbo.ApplyCpuLimits = true;
        config.Tuning.Turbo.CpuPl1Watts = 60;
        config.Tuning.Turbo.CpuPl2Watts = 90;
        config.Tuning.Turbo.TauSeconds = 56;
        config.Tuning.Turbo.GpuPowerCapWatts = 125;
        config.Tuning.Turbo.CpuBoostMode = 2;

        config.Tuning.Balanced.ApplyCpuLimits = true;
        config.Tuning.Balanced.CpuPl1Watts = 35;
        config.Tuning.Balanced.CpuPl2Watts = 65;
        config.Tuning.Balanced.TauSeconds = 28;
        config.Tuning.Balanced.GpuPowerCapWatts = 95;
        config.Tuning.Balanced.CpuBoostMode = 1;

        typeof(MainViewModel).GetProperty("GpuPowerCapState")!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 140, null, null, true, 5));

        var coordinator = (GameSessionCoordinator)typeof(MainViewModel)
            .GetField("_exclusiveGameSession", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm)!;
        var game = new GameProfile
        {
            Id = "g-inherit",
            DisplayName = "Inherit Game",
            PowerMode = 5,
            ApplyCpuLimits = false,
            ApplyGpuLimits = false,
            ApplyCpuProcessorPolicy = false
        };
        var original = new GlobalTuningSnapshot
        {
            PowerMode = 1,
            CpuPl1Watts = 45,
            CpuPl2Watts = 80,
            CpuTauSeconds = 56
        };
        vm.DriverTuningExecutor = _ => new(true, "ok");

        Assert.IsTrue(coordinator.TryBegin(game, 1234, null, null, original));
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(game));
        coordinator.CompleteActivation();
        Assert.IsTrue(vm.TryGetQuickTuningSession(out long generation, out _));

        var turboState = vm.GetQuickTuningState(generation)!;
        Assert.IsFalse(turboState.ApplyCpuLimits);
        Assert.IsFalse(turboState.ApplyGpuLimits);
        Assert.IsFalse(turboState.ApplyCpuProcessorPolicy);
        Assert.AreEqual(60, turboState.CpuPl1Watts);
        Assert.AreEqual(90, turboState.CpuPl2Watts);
        Assert.AreEqual(125, turboState.GpuPowerLimitWatts);

        // Switching performance mode updates all inherited values to Balanced's saved profile.
        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(PowerMode: 1)));
        var balancedState = vm.GetQuickTuningState(generation)!;
        Assert.AreEqual((byte)1, balancedState.PowerMode);
        Assert.IsFalse(balancedState.ApplyCpuLimits);
        Assert.IsFalse(balancedState.ApplyGpuLimits);
        Assert.IsFalse(balancedState.ApplyCpuProcessorPolicy);
        Assert.AreEqual(35, balancedState.CpuPl1Watts);
        Assert.AreEqual(65, balancedState.CpuPl2Watts);
        Assert.AreEqual(95, balancedState.GpuPowerLimitWatts);
    }

    [TestMethod]
    public async Task QuickTuning_OverrideToggleInitializesFromInheritedRestoresOnDisableAndValidatesGpuRange()
    {
        var (vm, config, _) = Create();
        config.Tuning.Turbo.ApplyCpuLimits = true;
        config.Tuning.Turbo.CpuPl1Watts = 55;
        config.Tuning.Turbo.CpuPl2Watts = 85;
        config.Tuning.Turbo.TauSeconds = 56;
        config.Tuning.Turbo.GpuPowerCapWatts = 115;

        typeof(MainViewModel).GetProperty("GpuPowerCapState")!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 140, null, null, true, 45));

        var coordinator = (GameSessionCoordinator)typeof(MainViewModel)
            .GetField("_exclusiveGameSession", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(vm)!;
        var game = new GameProfile
        {
            Id = "g-toggle",
            DisplayName = "Toggle Game",
            PowerMode = 5,
            TauSeconds = 28,
            ApplyCpuLimits = false,
            ApplyGpuLimits = false,
            ApplyCpuProcessorPolicy = false
        };
        var original = new GlobalTuningSnapshot
        {
            PowerMode = 1,
            CpuPl1Watts = 45,
            CpuPl2Watts = 80,
            CpuTauSeconds = 56
        };
        var driverRequests = new List<MainViewModel.DriverTuningRequest>();
        vm.DriverTuningExecutor = r => { driverRequests.Add(r); return new(true, "ok"); };

        Assert.IsTrue(coordinator.TryBegin(game, 1234, null, null, original));
        Assert.IsTrue(await vm.ApplyGameProfileWithOverridesAsync(game));
        coordinator.CompleteActivation();
        Assert.IsTrue(vm.TryGetQuickTuningSession(out long generation, out _));

        // Enabling CPU Limits initializes from inherited (55 / 85 W).
        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(ApplyCpuLimits: true)));
        var enabledCpu = vm.GetQuickTuningState(generation)!;
        Assert.IsTrue(enabledCpu.ApplyCpuLimits);
        Assert.AreEqual(55, enabledCpu.CpuPl1Watts);
        Assert.AreEqual(85, enabledCpu.CpuPl2Watts);
        Assert.AreEqual(56, enabledCpu.CpuTauSeconds);
        Assert.AreEqual(55, driverRequests[^1].Pl1);

        // Modifying CPU limits updates override.
        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(CpuPl1Watts: 70, CpuPl2Watts: 100)));
        Assert.AreEqual(70, vm.GetQuickTuningState(generation)!.CpuPl1Watts);

        // Disabling CPU Limits restores to selected mode's saved profile (55 / 85 W).
        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(ApplyCpuLimits: false)));
        var disabledCpu = vm.GetQuickTuningState(generation)!;
        Assert.IsFalse(disabledCpu.ApplyCpuLimits);
        Assert.AreEqual(55, disabledCpu.CpuPl1Watts);
        Assert.AreEqual(85, disabledCpu.CpuPl2Watts);
        Assert.AreEqual(55, driverRequests[^1].Pl1);

        // Out-of-range GPU power limit (5 W when hardware minimum is 45 W) is rejected before applying.
        Assert.IsNotNull(await vm.ApplyQuickTuningAsync(generation, new(ApplyGpuLimits: true, GpuPowerLimitWatts: 5)));
        Assert.IsFalse(vm.GetQuickTuningState(generation)!.ApplyGpuLimits);

        // Valid GPU override applies and disables back to saved mode cap (115 W).
        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(ApplyGpuLimits: true, GpuPowerLimitWatts: 100)));
        Assert.IsTrue(vm.GetQuickTuningState(generation)!.ApplyGpuLimits);
        Assert.AreEqual(100, vm.GetQuickTuningState(generation)!.GpuPowerLimitWatts);

        Assert.IsNull(await vm.ApplyQuickTuningAsync(generation, new(ApplyGpuLimits: false)));
        Assert.IsFalse(vm.GetQuickTuningState(generation)!.ApplyGpuLimits);
        Assert.AreEqual(115, vm.GetQuickTuningState(generation)!.GpuPowerLimitWatts);
        Assert.AreEqual(115, driverRequests[^1].GpuPowerCapWatts);
    }

}
