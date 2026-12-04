using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading.Tasks;
using System.Windows.Threading;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class PowerSourceModeAndGpuLimitTests
{
    private sealed class PowerSourceMockHardwareService : MockHardwareService
    {
        public PowerSourceKind PowerSource { get; set; } = PowerSourceKind.Ac;
        public List<byte> SetCalls { get; } = new();

        public override PowerSourceKind GetPowerSource() => PowerSource;

        public override bool SetPowerMode(byte mode)
        {
            if (!IsPowerModeSupported(mode))
                return false;
            SetCalls.Add(mode);
            return base.SetPowerMode(mode);
        }
    }

    [TestMethod]
    public void Phn16s71_AcAndBatteryModeAvailability_MatchesPredatorSense()
    {
        var allModes = ProfileManager.AllModes; // Eco, Quiet, Balanced, Performance, Turbo

        var acModes = ProfileManager.GetAvailableModes(allModes, PowerSourceKind.Ac);
        CollectionAssert.AreEqual(new byte[] { 0x06, 0x00, 0x01, 0x04, 0x05 }, acModes.ToArray());
        CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" },
            ProfileManager.BuildAvailableProfileNames(allModes, PowerSourceKind.Ac));

        var batteryModes = ProfileManager.GetAvailableModes(allModes, PowerSourceKind.Battery);
        CollectionAssert.AreEqual(new byte[] { 0x06, 0x00, 0x01 }, batteryModes.ToArray());
        CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced" },
            ProfileManager.BuildAvailableProfileNames(allModes, PowerSourceKind.Battery));
    }

    [TestMethod]
    public void ThreeModeNitroModel_WithoutEco_KeepsQuietAvailableOnBattery()
    {
        var threeModes = new byte[] { 0x00, 0x01, 0x04 };

        var acModes = ProfileManager.GetAvailableModes(threeModes, PowerSourceKind.Ac);
        CollectionAssert.AreEqual(new byte[] { 0x00, 0x01, 0x04 }, acModes.ToArray());

        var batteryModes = ProfileManager.GetAvailableModes(threeModes, PowerSourceKind.Battery);
        CollectionAssert.AreEqual(new byte[] { 0x00, 0x01 }, batteryModes.ToArray());
    }

    [TestMethod]
    public void AcPower_AllowsEcoAndCyclesAllFiveSupportedModes()
    {
        var hw = new PowerSourceMockHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes,
            PowerSource = PowerSourceKind.Ac
        };

        MainViewModel? vm = null;
        WpfTestApplication.Invoke(() =>
        {
            vm = new MainViewModel(hw);

            Assert.IsTrue(vm.IsEcoSupported);
            Assert.IsTrue(vm.IsEcoAvailable);
            Assert.IsTrue(vm.IsQuietAvailable);
            Assert.IsTrue(vm.IsBalancedAvailable);
            Assert.IsTrue(vm.IsPerformanceAvailable);
            Assert.IsTrue(vm.IsTurboAvailable);

            // Cycling on AC includes Eco: Eco -> Quiet -> Balanced -> Performance -> Turbo -> Eco
            Assert.AreEqual((byte)0x00, vm.CyclePerformanceMode(0x06));
            Assert.AreEqual((byte)0x01, vm.CyclePerformanceMode(0x00));
            Assert.AreEqual((byte)0x04, vm.CyclePerformanceMode(0x01));
            Assert.AreEqual((byte)0x05, vm.CyclePerformanceMode(0x04));
            Assert.AreEqual((byte)0x06, vm.CyclePerformanceMode(0x05));
        });

        try
        {
            // SetModeAsync must not sync-block on the WPF dispatcher thread (deadlock).
            vm!.SetModeAsync((byte)0x06).GetAwaiter().GetResult();
            WpfTestApplication.Invoke(() =>
            {
                CollectionAssert.Contains(hw.SetCalls, (byte)0x06);

                var game = new GameProfile { ExecutablePath = "test.exe", PowerMode = 0x06 };
                Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out _, out _));
                Assert.AreEqual((byte)0x06, game.PowerMode);
            });
        }
        finally
        {
            WpfTestApplication.Invoke(() => vm?.Dispose());
        }
    }

    [TestMethod]
    public void PowerSourceTransition_UpdatesAvailability_AndAppliesSavedProfile()
    {
        var hw = new PowerSourceMockHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes,
            PowerSource = PowerSourceKind.Ac
        };

        WpfTestApplication.Invoke(() =>
        {
            using var vm = new MainViewModel(hw);
            vm.AcPowerModeIndex = ProfileManager.SourceProfileIndex(0x04); // Performance
            vm.BatteryPowerModeIndex = ProfileManager.SourceProfileIndex(0x06); // Eco
            hw.SetCalls.Clear();

            var transition = typeof(MainViewModel).GetMethod("ApplyPowerSourceTransition", BindingFlags.NonPublic | BindingFlags.Instance)!;

            // Transition to Battery
            transition.Invoke(vm, [PowerSourceKind.Battery]);
            Assert.IsFalse(vm.IsAcConnected);
            Assert.IsTrue(vm.IsEcoAvailable);
            Assert.IsTrue(vm.IsQuietAvailable);
            Assert.IsFalse(vm.IsPerformanceAvailable);
            Assert.IsFalse(vm.IsTurboAvailable);
            CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced" }, vm.AvailableProfileNames.ToArray());

            // Transition back to AC
            transition.Invoke(vm, [PowerSourceKind.Ac]);
            Assert.IsTrue(vm.IsAcConnected);
            Assert.IsTrue(vm.IsEcoAvailable);
            Assert.IsTrue(vm.IsQuietAvailable);
            Assert.IsTrue(vm.IsPerformanceAvailable);
            Assert.IsTrue(vm.IsTurboAvailable);
            CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" }, vm.AvailableProfileNames.ToArray());
        });
    }

    [TestMethod]
    public void SettingsDropdowns_ExposeOnlySourceValidModes_AndMapIndicesCorrectly()
    {
        var hw = new PowerSourceMockHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes,
            PowerSource = PowerSourceKind.Ac
        };

        WpfTestApplication.Invoke(() =>
        {
            using var vm = new MainViewModel(hw);

            CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" }, vm.AcAvailableProfileNames.ToArray());
            CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced" }, vm.BatteryAvailableProfileNames.ToArray());

            vm.AcAvailableModeIndex = 4; // Turbo
            // Active-source preferences commit after asynchronous hardware confirmation.
            var frame = new DispatcherFrame();
            var timeout = new DispatcherTimer { Interval = TimeSpan.FromSeconds(4) };
            timeout.Tick += (_, _) => frame.Continue = false;
            vm.PropertyChanged += (_, args) =>
            {
                if (args.PropertyName == nameof(vm.AcPowerModeIndex) &&
                    vm.AcPowerModeIndex == ProfileManager.SourceProfileIndex(0x05))
                    frame.Continue = false;
            };
            timeout.Start();
            try
            {
                if (vm.AcPowerModeIndex != ProfileManager.SourceProfileIndex(0x05))
                    Dispatcher.PushFrame(frame);
            }
            finally { timeout.Stop(); }
            Assert.AreEqual(ProfileManager.SourceProfileIndex(0x05), vm.AcPowerModeIndex);

            vm.BatteryAvailableModeIndex = 2; // Balanced
            Assert.AreEqual(ProfileManager.SourceProfileIndex(0x01), vm.BatteryPowerModeIndex);
        });
    }

    [TestMethod]
    public void GpuPowerLimitAvailability_DistinguishesWhisperModeOnAc_FromBatteryAndSleep()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        var powerSourceField = typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var refreshTaskField = typeof(MainViewModel).GetField("_gpuPowerCapRefreshTask", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var publish = typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!;

        // 1. Unsupported when no GPU state and no known support
        powerSourceField.SetValue(vm, PowerSourceKind.Ac);
        Assert.AreEqual(GpuPowerLimitAvailability.Unsupported, vm.GetGpuPowerLimitAvailability(0x01));

        // 2. Pending while refresh task is in flight
        var tcs = new TaskCompletionSource();
        refreshTaskField.SetValue(vm, tcs.Task);
        Assert.AreEqual(GpuPowerLimitAvailability.Pending, vm.GetGpuPowerLimitAvailability(0x01));
        Assert.IsFalse(string.IsNullOrEmpty(vm.GetGpuPowerLimitUnavailableTooltip(0x01)));
        tcs.SetResult();
        refreshTaskField.SetValue(vm, null);

        // 3. Supported in Quiet on AC even if a higher-priority override (e.g. WhisperMode/Bank6/7) is present
        var whisperState = new GpuPowerCapState("gpu0", 140, 60_000, null, false, 5, 115_000, 60_000, 6);
        publish.Invoke(vm, [whisperState]);
        Assert.AreEqual(GpuPowerLimitAvailability.Supported, vm.GetGpuPowerLimitAvailability(0x00));
        Assert.IsNull(vm.GetGpuPowerLimitUnavailableTooltip(0x00));
        Assert.IsTrue(vm.HasHigherPriorityGpuOverride);

        // 4. Unavailable in Eco or on Battery (visible + disabled + tooltip)
        Assert.AreEqual(GpuPowerLimitAvailability.Unavailable, vm.GetGpuPowerLimitAvailability(0x06));
        Assert.IsFalse(string.IsNullOrEmpty(vm.GetGpuPowerLimitUnavailableTooltip(0x06)));

        powerSourceField.SetValue(vm, PowerSourceKind.Battery);
        Assert.AreEqual(GpuPowerLimitAvailability.Unavailable, vm.GetGpuPowerLimitAvailability(0x01));
        Assert.IsFalse(string.IsNullOrEmpty(vm.GetGpuPowerLimitUnavailableTooltip(0x01)));

        // 5. Returning to AC restores Supported state; dGPU asleep on AC is Unavailable (not Unsupported)
        powerSourceField.SetValue(vm, PowerSourceKind.Ac);
        Assert.AreEqual(GpuPowerLimitAvailability.Supported, vm.GetGpuPowerLimitAvailability(0x01));

        typeof(MainViewModel).GetMethod("UpdateGpuPowerCapState", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [null]);
        Assert.AreEqual(GpuPowerLimitAvailability.Unavailable, vm.GetGpuPowerLimitAvailability(0x01));
    }

    private sealed class SleepingGpuHardware : MockHardwareService, IHardwareService
    {
        public int PowerStateReads { get; private set; }
        public int? GetNvidiaDisplayPowerState()
        {
            PowerStateReads++;
            return 4;
        }
    }

    [TestMethod]
    public void SavedGpuCapChecksPassivePowerStateOnlyWhenConfigured()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var hardware = new SleepingGpuHardware();
        var config = new PreySenseConfig();
        vm.TuningConfigurationReader = () => config;
        typeof(MainViewModel).GetField("_hw", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, hardware);
        typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, PowerSourceKind.Ac);

        Assert.IsTrue(vm.ApplySavedDriverTuning(1).Success);
        Assert.AreEqual(0, hardware.PowerStateReads);

        config.Tuning.Balanced.ApplyGpuLimits = true;
        config.Tuning.Balanced.GpuPowerCapWatts = 100;
        Assert.IsTrue(vm.ApplySavedDriverTuning(1).Success);
        Assert.AreEqual((byte)1, hardware.CurrentPowerMode);
        Assert.AreEqual(1, hardware.PowerStateReads);
        Assert.AreEqual(100, config.Tuning.Balanced.GpuPowerCapWatts);
    }

    [TestMethod]
    public void ApplyModeGpuPowerCap_SkipsHardwareWritesOnBattery_WithoutThrowing()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, PowerSourceKind.Battery);

        var applyMethod = typeof(MainViewModel).GetMethod("ApplyModeGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance, [typeof(int?), typeof(byte), typeof(bool)])!;
        // Must not throw or attempt NVPCF hardware write on battery
        applyMethod.Invoke(vm, [100, (byte)0x06, true]);
        applyMethod.Invoke(vm, [null, (byte)0x01, true]);
    }
}
