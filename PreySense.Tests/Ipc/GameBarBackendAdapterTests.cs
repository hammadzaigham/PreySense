using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Ipc;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests.Ipc;

[TestClass]
public class GameBarBackendAdapterTests
{
    private sealed class FakeGameBarHost : IGameBarHost
    {
        public event EventHandler<string>? GameBarStateInvalidated;

        public GameBarStateSnapshot State { get; set; } = new()
        {
            PerformanceMode = 0x01,
            PerformanceModeName = "Balanced",
            CpuPl1Watts = 45,
            CpuPl2Watts = 80,
            CpuTauSeconds = 56,
            CpuBoostMode = 1,
            GpuPowerLimitWatts = 115,
            FanMode = FanControlMode.Auto,
            ManualCpuFanDutyPercent = 50,
            ManualGpuFanDutyPercent = 50,
            IsOverlayVisible = false,
            ActiveSession = new GameBarActiveSession { IsActive = false }
        };

        public GameBarCapabilities Capabilities { get; set; } = new() { GpuMaxWatts = 140 };

        public List<string> Calls { get; } = new();

        public void RaiseInvalidated(string reason) => GameBarStateInvalidated?.Invoke(this, reason);

        public GameBarStateSnapshot CaptureGameBarStateSnapshot() => State;
        public GameBarCapabilities CaptureGameBarCapabilities() => Capabilities;
        public GameBarActiveSession CaptureGameBarActiveSession() => State.ActiveSession;

        public Task SetPerformanceModeFromGameBarAsync(byte mode, CancellationToken cancellationToken)
        {
            Calls.Add($"Mode:{mode}");
            State = State with { PerformanceMode = mode, PerformanceModeName = ProfileManager.ModeToProfileName(mode) };
            return Task.CompletedTask;
        }

        public Task SetCpuPowerLimitsFromGameBarAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken)
        {
            Calls.Add($"Cpu:{pl1Watts}/{pl2Watts}/{tauSeconds}");
            State = State with { CpuPl1Watts = pl1Watts, CpuPl2Watts = pl2Watts, CpuTauSeconds = tauSeconds };
            return Task.CompletedTask;
        }

        public Task SetCpuBoostFromGameBarAsync(int boostMode, CancellationToken cancellationToken)
        {
            Calls.Add($"Boost:{boostMode}");
            State = State with { CpuBoostMode = boostMode };
            return Task.CompletedTask;
        }

        public Task SetGpuPowerLimitFromGameBarAsync(int? watts, CancellationToken cancellationToken)
        {
            Calls.Add($"Gpu:{watts}");
            State = State with { GpuPowerLimitWatts = watts };
            return Task.CompletedTask;
        }

        public Task SetFanModeFromGameBarAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken)
        {
            Calls.Add($"Fan:{fanMode}:{cpuDutyPercent}:{gpuDutyPercent}");
            State = State with
            {
                FanMode = fanMode,
                IsMaxFanEnabled = fanMode == FanControlMode.Max,
                ManualCpuFanDutyPercent = cpuDutyPercent ?? State.ManualCpuFanDutyPercent,
                ManualGpuFanDutyPercent = gpuDutyPercent ?? State.ManualGpuFanDutyPercent
            };
            return Task.CompletedTask;
        }

        public Task SetOverlayVisibilityFromGameBarAsync(bool visible, CancellationToken cancellationToken)
        {
            Calls.Add($"Overlay:{visible}");
            State = State with { IsOverlayVisible = visible };
            return Task.CompletedTask;
        }

        public Task SaveActiveGameProfileFromGameBarAsync(CancellationToken cancellationToken)
        {
            Calls.Add("SaveActiveGameProfile");
            State = State with
            {
                ActiveSession = State.ActiveSession with { HasSavedProfile = true, HasTemporaryOverrides = false }
            };
            return Task.CompletedTask;
        }

        public Task RestoreSavedGameProfileFromGameBarAsync(CancellationToken cancellationToken)
        {
            Calls.Add("RestoreSavedGameProfile");
            State = State with
            {
                ActiveSession = State.ActiveSession with { HasTemporaryOverrides = false }
            };
            return Task.CompletedTask;
        }

        public Task RestoreGlobalConfigFromGameBarAsync(CancellationToken cancellationToken)
        {
            Calls.Add("RestoreGlobalConfig");
            State = State with
            {
                PerformanceMode = 0x01,
                ActiveSession = State.ActiveSession with { HasTemporaryOverrides = false }
            };
            return Task.CompletedTask;
        }
    }

    [TestMethod]
    public async Task Adapter_DelegatesCommands_ValidatesInputs_AndPublishesStateChanged()
    {
        var host = new FakeGameBarHost();
        using var adapter = new GameBarBackendAdapter(host, subscribeOverlayBridge: false);

        GameBarStateChangedEvent? lastEvent = null;
        adapter.StateChanged += (_, evt) => lastEvent = evt;

        var s1 = await adapter.SetPerformanceModeAsync(0x05, CancellationToken.None);
        Assert.AreEqual((byte)0x05, s1.PerformanceMode);

        var s2 = await adapter.SetCpuPowerLimitsAsync(65, 95, 28, CancellationToken.None);
        Assert.AreEqual(65, s2.CpuPl1Watts);
        Assert.AreEqual(95, s2.CpuPl2Watts);
        Assert.AreEqual(28, s2.CpuTauSeconds);

        var s3 = await adapter.SetCpuBoostAsync(2, CancellationToken.None);
        Assert.AreEqual(2, s3.CpuBoostMode);

        var s4 = await adapter.SetGpuPowerLimitAsync(120, CancellationToken.None);
        Assert.AreEqual(120, s4.GpuPowerLimitWatts);

        var s5 = await adapter.SetMaxFanAsync(true, CancellationToken.None);
        Assert.AreEqual(FanControlMode.Max, s5.FanMode);
        Assert.IsTrue(s5.IsMaxFanEnabled);

        var s6 = await adapter.SetOverlayVisibilityAsync(true, CancellationToken.None);
        Assert.IsTrue(s6.IsOverlayVisible);

        await adapter.SaveActiveGameProfileAsync(CancellationToken.None);
        await adapter.RestoreSavedGameProfileAsync(CancellationToken.None);
        await adapter.RestoreGlobalConfigAsync(CancellationToken.None);

        host.RaiseInvalidated("PerformanceModeChanged");
        Assert.IsNotNull(lastEvent);
        Assert.AreEqual("PerformanceModeChanged", lastEvent.Reason);

        await Assert.ThrowsExactlyAsync<ArgumentOutOfRangeException>(() => adapter.SetPerformanceModeAsync(0x03, CancellationToken.None));
        await Assert.ThrowsExactlyAsync<ArgumentOutOfRangeException>(() => adapter.SetCpuPowerLimitsAsync(100, 50, 28, CancellationToken.None));
        await Assert.ThrowsExactlyAsync<ArgumentOutOfRangeException>(() => adapter.SetCpuBoostAsync(9, CancellationToken.None));
        await Assert.ThrowsExactlyAsync<ArgumentOutOfRangeException>(() => adapter.SetGpuPowerLimitAsync(250, CancellationToken.None));
    }

    [TestMethod]
    public async Task MainViewModel_TemporarySessionOverridesDoNotOverwriteGlobalOrSavedProfile()
    {
        var config = new PreySenseConfig();
        foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
            config.Tuning.FactoryDefaults[mode] = new() { CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, GpuWatts = 140 };

        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var hardware = new MockHardwareService();
        void Set(string name, object value) => typeof(MainViewModel).GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
        Set("_hw", hardware);
        Set("_modeSwitchGate", new SemaphoreSlim(1, 1));
        Set("_modeSwitchLock", new object());
        Set("_fanControlGate", new object());
        Set("_fanFollower", new FanCurveFollower());
        Set("_gameModeSession", new GameModeSession());
        Set("_exclusiveGameSession", new ExclusiveGameSession());
        Set("_isHardwareTuningEnabled", true);
        Set("_pendingHardwareMode", (byte)0xFF);
        Set("_activePowerMode", (byte)0x01);
        Set("_pl1Watts", 45);
        Set("_pl2Watts", 80);
        Set("_tauSeconds", 56);
        Set("_cpuBoostMode", 1);

        vm.TuningConfigurationReader = () => config;
        vm.GameModeSwitcher = mode => { Set("_activePowerMode", mode); hardware.SetPowerMode(mode); return Task.FromResult(true); };
        vm.GameBoostPolicyReader = () => new(Guid.NewGuid(), 1, 1);
        vm.GameBoostPolicyRestorer = _ => true;
        vm.CpuBoostWriter = _ => true;
        vm.DriverTuningExecutor = _ => new(true, "ok");

        var game = new GameProfile
        {
            Id = "game-1",
            DisplayName = "Test Game",
            ExecutablePath = @"D:\Games\Test\test.exe",
            PowerMode = 5,
            ApplyCpuLimits = true,
            CpuPl1Watts = 65,
            CpuPl2Watts = 95,
            TauSeconds = 28,
            ApplyCpuBoost = true,
            CpuBoostMode = 2
        };

        Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(1234, DateTime.UtcNow, game.ExecutablePath)));
        Assert.IsTrue(vm.CaptureGameBarActiveSession().IsActive);
        Assert.IsFalse(vm.CaptureGameBarActiveSession().HasTemporaryOverrides);

        // Apply temporary override via Game Bar host API.
        await vm.SetCpuPowerLimitsFromGameBarAsync(75, 110, 56, CancellationToken.None);
        Assert.IsTrue(vm.CaptureGameBarActiveSession().HasTemporaryOverrides);
        Assert.AreEqual(65, game.CpuPl1Watts); // Saved profile untouched.

        // Exit game session: restores captured global config (Balanced, 45/80/56) and clears temporary overrides.
        Assert.IsTrue(await vm.EndExclusiveGameSessionAsync());
        Assert.IsFalse(vm.CaptureGameBarActiveSession().IsActive);
        Assert.AreEqual((byte)0x01, vm.ActivePowerMode);
        Assert.AreEqual(45, vm.Pl1Watts);
        Assert.AreEqual(80, vm.Pl2Watts);
        Assert.AreEqual(56, vm.TauSeconds);
    }
}
