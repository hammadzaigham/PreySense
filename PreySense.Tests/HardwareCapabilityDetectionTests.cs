using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class HardwareCapabilityDetectionTests
{
    private sealed class CapabilityMockHardwareService : MockHardwareService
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
    public void ParseSupportedProfilesMask_NitroThreeModes_ExcludesEcoAndTurbo()
    {
        // Quiet (0x00 -> bit 0), Balanced (0x01 -> bit 1), Performance (0x04 -> bit 4) = 0x13
        var modes = ProfileManager.ParseSupportedProfilesMask(0x13);
        CollectionAssert.AreEqual(new byte[] { 0x00, 0x01, 0x04 }, modes.ToArray());

        var names = ProfileManager.BuildProfileNames(modes);
        CollectionAssert.AreEqual(new[] { "Quiet", "Balanced", "Performance" }, names);
    }

    [TestMethod]
    public void ParseSupportedProfilesMask_FiveModes_IncludesTurboInCanonicalOrder()
    {
        // Eco (bit 6), Quiet (bit 0), Balanced (bit 1), Performance (bit 4), Turbo (bit 5) = 0x73
        var modes = ProfileManager.ParseSupportedProfilesMask(0x73);
        CollectionAssert.AreEqual(new byte[] { 0x06, 0x00, 0x01, 0x04, 0x05 }, modes.ToArray());
    }

    [TestMethod]
    public void NitroThreeModes_MainViewModelHidesUnsupportedAndBlocksActivation()
    {
        var hw = new CapabilityMockHardwareService
        {
            SupportedPowerModes = new byte[] { 0x00, 0x01, 0x04 }
        };

        WpfTestApplication.Invoke(() =>
        {
            using var vm = new MainViewModel(hw);

            Assert.IsFalse(vm.IsEcoSupported);
            Assert.IsTrue(vm.IsQuietSupported);
            Assert.IsTrue(vm.IsBalancedSupported);
            Assert.IsTrue(vm.IsPerformanceSupported);
            Assert.IsFalse(vm.IsTurboSupported);

            CollectionAssert.AreEqual(new[] { "Quiet", "Balanced", "Performance" }, vm.SourceProfileNames.ToArray());

            // Cycling skips Eco and Turbo
            Assert.AreEqual((byte)0x01, vm.CyclePerformanceMode(0x00));
            Assert.AreEqual((byte)0x04, vm.CyclePerformanceMode(0x01));
            Assert.AreEqual((byte)0x00, vm.CyclePerformanceMode(0x04));

            // Attempting to activate unsupported Turbo (0x05) or Eco (0x06) must be a no-op
            vm.SetModeAsync((byte)0x05).GetAwaiter().GetResult();
            vm.SetModeAsync((byte)0x06).GetAwaiter().GetResult();
            Assert.IsEmpty(hw.SetCalls);
            Assert.AreEqual((byte)0x01, vm.ActivePowerMode);

            // Game tuning rejects unsupported mode
            var game = new GameProfile { ExecutablePath = "test.exe", PowerMode = 0x05 };
            Assert.IsFalse(vm.TryCreateGameTuningPlan(game, out _, out _));
        });
    }

    [TestMethod]
    public void FiveModeModel_CyclesAllFiveIncludingTurbo()
    {
        var hw = new CapabilityMockHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes
        };

        WpfTestApplication.Invoke(() =>
        {
            using var vm = new MainViewModel(hw);

            Assert.IsTrue(vm.IsEcoSupported);
            Assert.IsTrue(vm.IsTurboSupported);
            CollectionAssert.AreEqual(new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" }, vm.SourceProfileNames.ToArray());

            // On AC, all five firmware modes are available, including Eco
            Assert.AreEqual((byte)0x00, vm.CyclePerformanceMode(0x06));
            Assert.AreEqual((byte)0x01, vm.CyclePerformanceMode(0x00));
            Assert.AreEqual((byte)0x04, vm.CyclePerformanceMode(0x01));
            Assert.AreEqual((byte)0x05, vm.CyclePerformanceMode(0x04));
            Assert.AreEqual((byte)0x06, vm.CyclePerformanceMode(0x05));
        });
    }

    [TestMethod]
    public void BatteryPower_MarksPerformanceAndTurboTemporarilyUnavailable_NotUnsupported()
    {
        var hw = new CapabilityMockHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes,
            PowerSource = PowerSourceKind.Battery
        };

        MainViewModel? vm = null;
        WpfTestApplication.Invoke(() =>
        {
            vm = new MainViewModel(hw);

            // Quiet remains available on battery; Performance/Turbo are temporarily unavailable
            Assert.IsTrue(vm.IsQuietSupported);
            Assert.IsTrue(vm.IsPerformanceSupported);
            Assert.IsTrue(vm.IsTurboSupported);
            Assert.IsTrue(vm.IsQuietAvailable);
            Assert.IsFalse(vm.IsPerformanceAvailable);
            Assert.IsFalse(vm.IsTurboAvailable);
            Assert.IsTrue(vm.IsEcoAvailable);
            Assert.IsTrue(vm.IsBalancedAvailable);

            // Cycling on battery: Eco <-> Quiet <-> Balanced
            Assert.AreEqual((byte)0x00, vm.CyclePerformanceMode(0x06));
            Assert.AreEqual((byte)0x01, vm.CyclePerformanceMode(0x00));
            Assert.AreEqual((byte)0x06, vm.CyclePerformanceMode(0x01));

            byte fallback = ProfileManager.ResolveFallbackMode(0x05, vm.SupportedPowerModes, PowerSourceKind.Battery);
            Assert.AreEqual((byte)0x06, fallback);

            byte threeModeBatteryFallback = ProfileManager.ResolveFallbackMode(0x05, new byte[] { 0x00, 0x01, 0x04 }, PowerSourceKind.Battery);
            Assert.AreEqual((byte)0x00, threeModeBatteryFallback);
        });

        try
        {
            // Avoid sync-blocking SetModeAsync on the WPF dispatcher thread.
            vm!.SetModeAsync((byte)0x00).GetAwaiter().GetResult();
            vm.SetModeAsync((byte)0x04).GetAwaiter().GetResult();
            vm.SetModeAsync((byte)0x05).GetAwaiter().GetResult();
            WpfTestApplication.Invoke(() =>
            {
                CollectionAssert.Contains(hw.SetCalls, (byte)0x00);
                Assert.DoesNotContain((byte)0x04, hw.SetCalls);
                Assert.DoesNotContain((byte)0x05, hw.SetCalls);
            });
        }
        finally
        {
            WpfTestApplication.Invoke(() => vm?.Dispose());
        }
    }

    [TestMethod]
    public void KeyboardLightingCapability_DiscoversWithoutOpeningLightingWindow_AndNotifiesListeners()
    {
        var hw = new CapabilityMockHardwareService
        {
            KeyboardLightingCapabilityState = CapabilitySupportState.Detecting,
            IsRgbAvailable = false
        };

        WpfTestApplication.Invoke(() =>
        {
            using var vm = new MainViewModel(hw);

            Assert.AreEqual(CapabilitySupportState.Detecting, vm.KeyboardLightingCapabilityState);
            Assert.IsTrue(vm.IsKeyboardLightingDetecting);

            bool notified = false;
            vm.PropertyChanged += (_, e) =>
            {
                if (e.PropertyName == nameof(MainViewModel.KeyboardLightingCapabilityState))
                    notified = true;
            };

            hw.KeyboardLightingCapabilityState = CapabilitySupportState.Supported;
            hw.IsRgbAvailable = true;
            hw.RaiseCapabilitiesChanged();

            System.Windows.Threading.Dispatcher.CurrentDispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.Background);

            Assert.IsTrue(notified);
            Assert.AreEqual(CapabilitySupportState.Supported, vm.KeyboardLightingCapabilityState);
            Assert.IsFalse(vm.IsKeyboardLightingDetecting);
        });

        using var oem = new OemLightingController();
        Assert.AreEqual(CapabilitySupportState.Unknown, oem.DiscoveryState);
        Assert.IsEmpty(oem.CachedDevices);
        bool oemCompleted = false;
        oem.DiscoveryCompleted += (_, _) => oemCompleted = true;
        _ = oem.Discover();
        Assert.IsTrue(oemCompleted);
        Assert.IsTrue(oem.DiscoveryState is CapabilitySupportState.Supported or CapabilitySupportState.Unsupported);
    }
}
