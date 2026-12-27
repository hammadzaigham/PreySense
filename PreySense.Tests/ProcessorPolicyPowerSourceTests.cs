using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class ProcessorPolicyPowerSourceTests
{
    private static readonly Guid BalancedScheme = new("381b4222-f694-41f0-9685-ff5bb260df2e");
    private static readonly Guid AcOverlay = new("ded574b5-45a0-4f42-8737-46345c09c238");
    private static readonly Guid BatteryOverlay = new("961cc777-2547-4f9d-8174-7d86181b8a7a");
    private static readonly Guid MaxFreqClass1Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e101");
    private static readonly Guid MaxFreqClass0Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e100");

    private static readonly MethodInfo TransitionMethod =
        typeof(MainViewModel).GetMethod("ApplyPowerSourceTransition", BindingFlags.NonPublic | BindingFlags.Instance)!;

    private static CpuTopologyInfo HybridTwoClassTopology() =>
        new(
            TotalLogicalProcessors: 24,
            PhysicalCores: 16,
            EfficiencyClasses: Array.AsReadOnly<byte>([0, 1]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 8, [1] = 8 });

    private sealed class RecordingHardwareService : MockHardwareService, IHardwareService
    {
        public PowerSourceKind PowerSource { get; set; } = PowerSourceKind.Ac;
        public List<byte> SetCalls { get; } = [];
        public Func<byte, bool>? SetPowerModeGate { get; set; }
        public bool FailModeRead { get; set; }
        public int ModeReads { get; private set; }

        public bool TryGetPowerMode(out byte mode)
        {
            ModeReads++;
            mode = CurrentPowerMode;
            return !FailModeRead;
        }

        public override PowerSourceKind GetPowerSource() => PowerSource;

        public override bool SetPowerMode(byte mode)
        {
            if (SetPowerModeGate is not null && !SetPowerModeGate(mode))
                return false;
            if (!IsPowerModeSupported(mode))
                return false;
            SetCalls.Add(mode);
            return base.SetPowerMode(mode);
        }
    }

    private sealed class RecordingPowerSchemeStore : IPowerSchemeStore
    {
        private readonly object _gate = new();
        private readonly Dictionary<(Guid Scheme, Guid Setting), (uint Ac, uint Dc)> _values = new();
        private int _overlaySwitchesInFlight;

        public RecordingPowerSchemeStore(Guid initialOverlay)
        {
            EffectiveOverlay = initialOverlay;
            SeedOverlayAndBase(BalancedScheme, 0, 0);
            SeedOverlayAndBase(AcOverlay, 5000, 5000);
            SeedOverlayAndBase(BatteryOverlay, 3600, 3600);
        }

        public Guid EffectiveOverlay { get; set; }
        public List<string> Events { get; } = [];
        public List<(Guid Scheme, Guid Setting, uint Ac, uint Dc)> Writes { get; } = [];
        public int ConcurrentOverlapCount { get; private set; }

        public void BeginOverlaySwitch() => Interlocked.Increment(ref _overlaySwitchesInFlight);
        public void EndOverlaySwitch() => Interlocked.Decrement(ref _overlaySwitchesInFlight);

        private void SeedOverlayAndBase(Guid scheme, uint ac, uint dc)
        {
            _values[(scheme, MaxFreqClass1Guid)] = (ac, dc);
            _values[(scheme, MaxFreqClass0Guid)] = (ac, dc);
        }

        public void RecordEvent(string label)
        {
            lock (_gate)
                Events.Add(label);
        }

        public bool TryGetActiveScheme(out Guid scheme)
        {
            scheme = BalancedScheme;
            return true;
        }

        public bool TryGetEffectiveOverlayScheme(out Guid scheme)
        {
            lock (_gate)
            {
                if (Volatile.Read(ref _overlaySwitchesInFlight) > 0)
                    ConcurrentOverlapCount++;
                scheme = EffectiveOverlay;
                Events.Add($"read-overlay:{FormatScheme(scheme)}");
                return true;
            }
        }

        public bool TryReadAcDc(Guid scheme, Guid setting, out uint ac, out uint dc)
        {
            lock (_gate)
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
        }

        public bool TryWriteAcDc(Guid scheme, Guid setting, uint ac, uint dc)
        {
            lock (_gate)
            {
                if (Volatile.Read(ref _overlaySwitchesInFlight) > 0)
                    ConcurrentOverlapCount++;
                _values[(scheme, setting)] = (ac, dc);
                Writes.Add((scheme, setting, ac, dc));
                Events.Add($"write:{FormatScheme(scheme)}:{ac}");
                return true;
            }
        }

        public bool TryApplyActiveScheme(Guid scheme)
        {
            lock (_gate)
            {
                if (Volatile.Read(ref _overlaySwitchesInFlight) > 0)
                    ConcurrentOverlapCount++;
                Events.Add($"apply:{FormatScheme(scheme)}");
                return true;
            }
        }

        public bool IsIntelEpoActive() => false;

        private static string FormatScheme(Guid scheme)
        {
            if (scheme == BalancedScheme) return "base";
            if (scheme == AcOverlay) return "ac-overlay";
            if (scheme == BatteryOverlay) return "dc-overlay";
            return scheme.ToString("N");
        }
    }

    private static (MainViewModel Vm, RecordingHardwareService Hw, RecordingPowerSchemeStore Store, PreySenseConfig Config, PreySenseConfig OriginalConfig)
        CreateFixture(byte acMode = 0x01, byte batteryMode = 0x01)
    {
        var configStore = ConfigurationService.Instance;
        var original = configStore.GetCurrent();
        configStore.Update(cfg =>
        {
            cfg.Session.AcPowerMode = acMode;
            cfg.Session.BatteryPowerMode = batteryMode;
            cfg.Games.Profiles.Clear();
        });

        var hw = new RecordingHardwareService
        {
            SupportedPowerModes = ProfileManager.AllModes,
            PowerSource = PowerSourceKind.Ac
        };
        hw.SetPowerMode(acMode);
        hw.SetCalls.Clear();

        var store = new RecordingPowerSchemeStore(AcOverlay);
        var config = new PreySenseConfig();

        MainViewModel? vm = null;
        WpfTestApplication.Invoke(() =>
        {
            vm = new MainViewModel(hw)
            {
                ModeToastPresenter = (_, _) => { },
                TuningConfigurationReader = () => config,
                ProcessorSchemeStore = store,
                CpuTopologyOverride = HybridTwoClassTopology()
            };
        });

        return (vm!, hw, store, config, original);
    }

    private static void DisposeFixture(MainViewModel vm, PreySenseConfig originalConfig)
    {
        try { WpfTestApplication.Invoke(() => vm.Dispose()); }
        finally { ConfigurationService.Instance.Save(originalConfig); }
    }

    private static void TriggerTransition(MainViewModel vm, PowerSourceKind source) =>
        WpfTestApplication.Invoke(() => TransitionMethod.Invoke(vm, [source]));

    [TestMethod]
    public async Task FirmwareEchoDuringCooldownIsIgnoredAfterTheWriteReleasesTheGate()
    {
        var (vm, hw, _, _, original) = CreateFixture();
        try
        {
            await vm.SetModeAsync((byte)0);
            Assert.AreEqual((byte)0, hw.CurrentPowerMode);
            Assert.IsTrue(vm.IsModeSelectionPending());
            int reads = hw.ModeReads;
            await vm.ReconcilePowerModeChangeAsync(4);
            Assert.AreEqual(reads, hw.ModeReads);
        }
        finally { DisposeFixture(vm, original); }
    }

    [TestMethod]
    [DataRow(1, 6)]
    [DataRow(2, 0)]
    [DataRow(3, 1)]
    [DataRow(4, 4)]
    [DataRow(5, 5)]
    public async Task PredatorNumber_ReconcilesStaleDashboardModeWithoutRepeatingWrites(int digit, int expected)
    {
        byte requested = (byte)expected;
        var (vm, hw, _, _, original) = CreateFixture(acMode: requested == 1 ? (byte)0 : (byte)1);
        try
        {
            // A firmware change can be missed while local mode notifications are suppressed.
            WpfTestApplication.Invoke(() => vm.ActivePowerMode = requested);
            var actions = new List<HotkeyAction>();
            using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
            uint key = (uint)('0' + digit), scan = (uint)(digit + 1);
            Assert.IsTrue(hook.ProcessKeyEvent(0xFF, 0x75, true, false, 1, flags: 1));
            Assert.IsTrue(hook.ProcessKeyEvent(key, scan, true, false, 2));
            Assert.IsTrue(hook.ProcessKeyEvent(key, scan, true, false, 3));
            Assert.IsTrue(hook.ProcessKeyEvent(key, scan, false, true, 4));
            Assert.IsTrue(hook.ProcessKeyEvent(0xFF, 0x75, false, true, 5, flags: 1));
            byte mode = HotkeyConfig.PowerMode(actions.Single())!.Value;
            Assert.AreEqual(requested, mode);
            hw.FailModeRead = true;
            await vm.SetModeAsync(mode);
            Assert.IsEmpty(hw.SetCalls);
            Assert.IsFalse(vm.IsModeSelectionPending());
            hw.FailModeRead = false;
            await vm.SetModeAsync(mode);
            Assert.AreEqual(requested, hw.CurrentPowerMode);
            CollectionAssert.AreEqual(new[] { requested }, hw.SetCalls);
        }
        finally { DisposeFixture(vm, original); }
    }

    [TestMethod]
    [DataRow(false, 0, false)]
    [DataRow(true, 0, true)]
    [DataRow(false, 6, true)]
    public async Task QueuedMode_AppliesOnlyTheFinalSelectionIfNeeded(bool changedExternally, int target, bool expectWrite)
    {
        var (vm, hw, _, _, original) = CreateFixture();
        try
        {
            await vm.SetModeAsync((byte)1);
            Assert.IsEmpty(hw.SetCalls);
            Assert.IsFalse(vm.IsModeSelectionPending());
            await vm.SetModeAsync((byte)0);
            if (changedExternally)
                Assert.IsTrue(hw.SetPowerMode(1)); // External change during the two-second cooldown.
            hw.SetCalls.Clear();
            await vm.SetModeAsync((byte)4);
            await vm.SetModeAsync((byte)target);
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(7));
            while (vm.IsModeSelectionPending())
                await Task.Delay(25, timeout.Token);
            CollectionAssert.AreEqual(expectWrite ? new[] { (byte)target } : Array.Empty<byte>(), hw.SetCalls);
            Assert.AreEqual((byte)target, hw.CurrentPowerMode);
        }
        finally { DisposeFixture(vm, original); }
    }

    [TestMethod]
    public async Task SameModePowerSourceTransition_AppliesWindowsOverlayBeforeProcessorPolicy()
    {
        var (vm, hw, store, config, original) = CreateFixture(acMode: 0x01, batteryMode: 0x01);
        try
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4500;
            config.Tuning.Balanced.CpuECoreMaxFrequencyMhz = 3200;

            vm.WindowsPowerPolicyApplier = async (mode, source) =>
            {
                store.BeginOverlaySwitch();
                try
                {
                    store.RecordEvent($"overlay-start:{mode}:{source}");
                    await Task.Delay(35);
                    store.EffectiveOverlay = source == PowerSourceKind.Battery ? BatteryOverlay : AcOverlay;
                    store.RecordEvent($"overlay-end:{mode}:{source}");
                }
                finally { store.EndOverlaySwitch(); }
            };

            hw.PowerSource = PowerSourceKind.Battery;
            TriggerTransition(vm, PowerSourceKind.Battery);
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount, "Overlay and processor policy must never run concurrently.");
            int overlayStart = store.Events.IndexOf("overlay-start:1:Battery");
            int overlayEnd = store.Events.IndexOf("overlay-end:1:Battery");
            int readOverlay = store.Events.IndexOf("read-overlay:dc-overlay");
            int firstWrite = store.Events.FindIndex(e => e.StartsWith("write:", StringComparison.Ordinal));
            int applyBase = store.Events.IndexOf("apply:base");

            Assert.IsGreaterThanOrEqualTo(0, overlayStart);
            Assert.IsGreaterThan(overlayStart, overlayEnd);
            Assert.IsGreaterThan(overlayEnd, readOverlay, "Processor policy read the overlay before overlay selection completed.");
            Assert.IsGreaterThan(readOverlay, firstWrite);
            Assert.IsGreaterThan(firstWrite, applyBase);

            Assert.IsTrue(store.Writes.Any(w => w.Scheme == BalancedScheme && w.Setting == MaxFreqClass1Guid && w.Ac == 4500 && w.Dc == 4500));
            Assert.IsTrue(store.Writes.Any(w => w.Scheme == BatteryOverlay && w.Setting == MaxFreqClass1Guid && w.Ac == 4500 && w.Dc == 4500));
            Assert.IsFalse(store.Writes.Any(w => w.Scheme == AcOverlay));

            // Transition back to AC and verify overlay updates to AC before processor policy writes.
            store.Events.Clear();
            store.Writes.Clear();
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4800;

            hw.PowerSource = PowerSourceKind.Ac;
            TriggerTransition(vm, PowerSourceKind.Ac);
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount);
            int acOverlayStart = store.Events.IndexOf("overlay-start:1:Ac");
            int acOverlayEnd = store.Events.IndexOf("overlay-end:1:Ac");
            int acReadOverlay = store.Events.IndexOf("read-overlay:ac-overlay");
            int acFirstWrite = store.Events.FindIndex(e => e.StartsWith("write:", StringComparison.Ordinal));

            Assert.IsGreaterThanOrEqualTo(0, acOverlayStart);
            Assert.IsGreaterThan(acOverlayStart, acOverlayEnd);
            Assert.IsGreaterThan(acOverlayEnd, acReadOverlay);
            Assert.IsGreaterThan(acReadOverlay, acFirstWrite);
            Assert.IsTrue(store.Writes.Any(w => w.Scheme == AcOverlay && w.Setting == MaxFreqClass1Guid && w.Ac == 4800 && w.Dc == 4800));
            Assert.IsFalse(store.Writes.Any(w => w.Scheme == BatteryOverlay));
        }
        finally
        {
            DisposeFixture(vm, original);
        }
    }

    [TestMethod]
    public async Task ModeChangingPowerSourceTransition_AppliesWindowsOverlayBeforeProcessorPolicy()
    {
        var (vm, hw, store, config, original) = CreateFixture(acMode: 0x04, batteryMode: 0x06);
        try
        {
            config.Tuning.Eco.ApplyCpuProcessorPolicy = true;
            config.Tuning.Eco.CpuPCoreMaxFrequencyMhz = 3500;

            vm.WindowsPowerPolicyApplier = async (mode, source) =>
            {
                store.BeginOverlaySwitch();
                try
                {
                    store.RecordEvent($"overlay-start:{mode}:{source}");
                    await Task.Delay(30);
                    store.EffectiveOverlay = source == PowerSourceKind.Battery ? BatteryOverlay : AcOverlay;
                    store.RecordEvent($"overlay-end:{mode}:{source}");
                }
                finally { store.EndOverlaySwitch(); }
            };

            hw.PowerSource = PowerSourceKind.Battery;
            TriggerTransition(vm, PowerSourceKind.Battery);
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual((byte)0x06, vm.ActivePowerMode);
            Assert.AreEqual((byte)0x06, hw.CurrentPowerMode);
            Assert.AreEqual(0, store.ConcurrentOverlapCount);

            int overlayStart = store.Events.IndexOf("overlay-start:6:Battery");
            int overlayEnd = store.Events.IndexOf("overlay-end:6:Battery");
            int readOverlay = store.Events.IndexOf("read-overlay:dc-overlay");
            int writeOverlay = store.Events.IndexOf("write:dc-overlay:3500");

            Assert.IsGreaterThanOrEqualTo(0, overlayStart);
            Assert.IsGreaterThan(overlayStart, overlayEnd);
            Assert.IsGreaterThan(overlayEnd, readOverlay);
            Assert.IsGreaterThan(readOverlay, writeOverlay);
        }
        finally
        {
            DisposeFixture(vm, original);
        }
    }

    [TestMethod]
    public async Task SameModePowerSourceTransition_SerializesBehindInFlightModeSwitchGate()
    {
        var (vm, hw, store, config, original) = CreateFixture(acMode: 0x00, batteryMode: 0x01);
        try
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4000;

            var switchEntered = new ManualResetEventSlim(false);
            var releaseSwitch = new ManualResetEventSlim(false);

            hw.SetPowerModeGate = mode =>
            {
                if (mode == 0x01)
                {
                    switchEntered.Set();
                    Assert.IsTrue(releaseSwitch.Wait(TimeSpan.FromSeconds(5)), "Timed out waiting to release mode switch.");
                    store.RecordEvent("manual-hw-done");
                }
                return true;
            };

            vm.WindowsPowerPolicyApplier = async (mode, source) =>
            {
                store.BeginOverlaySwitch();
                try
                {
                    store.RecordEvent($"overlay-start:{mode}:{source}");
                    await Task.Delay(20);
                    store.EffectiveOverlay = source == PowerSourceKind.Battery ? BatteryOverlay : AcOverlay;
                    store.RecordEvent($"overlay-end:{mode}:{source}");
                }
                finally { store.EndOverlaySwitch(); }
            };

            // Start a manual switch to Balanced (0x01), which holds the mode switch gate while Balanced is pending.
            var manualSwitchTask = vm.SetModeAsync((byte)0x01);
            Assert.IsTrue(switchEntered.Wait(TimeSpan.FromSeconds(5)), "Manual mode switch did not enter hardware write.");

            // Trigger a Battery transition whose Battery profile is also Balanced (0x01).
            hw.PowerSource = PowerSourceKind.Battery;
            TriggerTransition(vm, PowerSourceKind.Battery);

            await Task.Delay(50);
            Assert.IsFalse(store.Events.Any(e => e.Contains("overlay-", StringComparison.Ordinal)),
                "Power-source transition must wait for the in-flight mode-switch gate before applying overlay/policy.");

            releaseSwitch.Set();
            await manualSwitchTask;
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount);
            int manualHwDone = store.Events.IndexOf("manual-hw-done");
            int firstApply = store.Events.IndexOf("apply:base");
            int batteryOverlayStart = store.Events.LastIndexOf("overlay-start:1:Battery");
            int batteryOverlayEnd = store.Events.LastIndexOf("overlay-end:1:Battery");
            int batteryRead = store.Events.LastIndexOf("read-overlay:dc-overlay");
            Assert.IsGreaterThanOrEqualTo(0, manualHwDone);
            Assert.IsGreaterThan(manualHwDone, firstApply);
            Assert.IsGreaterThan(firstApply, batteryOverlayStart, "Power-source transition overlay must run after the manual switch releases the gate.");
            Assert.IsGreaterThan(batteryOverlayStart, batteryOverlayEnd);
            Assert.IsGreaterThan(batteryOverlayEnd, batteryRead);
        }
        finally
        {
            DisposeFixture(vm, original);
        }
    }

    [TestMethod]
    public async Task RapidBatteryThenAcTransition_SkipsStaleBatteryProcessorPolicy_AndAppliesAcLast()
    {
        var (vm, hw, store, config, original) = CreateFixture(acMode: 0x01, batteryMode: 0x01);
        try
        {
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4300;

            var batteryOverlayEntered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var releaseBatteryOverlay = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

            vm.WindowsPowerPolicyApplier = async (mode, source) =>
            {
                store.BeginOverlaySwitch();
                try
                {
                    store.RecordEvent($"overlay-start:{mode}:{source}");
                    if (source == PowerSourceKind.Battery)
                    {
                        batteryOverlayEntered.TrySetResult();
                        await releaseBatteryOverlay.Task.WaitAsync(TimeSpan.FromSeconds(5));
                        store.EffectiveOverlay = BatteryOverlay;
                    }
                    else
                    {
                        store.EffectiveOverlay = AcOverlay;
                    }
                    store.RecordEvent($"overlay-end:{mode}:{source}");
                }
                finally { store.EndOverlaySwitch(); }
            };

            hw.PowerSource = PowerSourceKind.Battery;
            TriggerTransition(vm, PowerSourceKind.Battery);
            await batteryOverlayEntered.Task.WaitAsync(TimeSpan.FromSeconds(5));

            // Switch back to AC before Battery overlay completes.
            hw.PowerSource = PowerSourceKind.Ac;
            TriggerTransition(vm, PowerSourceKind.Ac);

            releaseBatteryOverlay.SetResult();
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount);
            Assert.IsFalse(store.Writes.Any(w => w.Scheme == BatteryOverlay),
                "Stale Battery transition must not write processor policy after power source returned to AC.");
            Assert.IsTrue(store.Writes.Any(w => w.Scheme == AcOverlay && w.Setting == MaxFreqClass1Guid && w.Ac == 4300));

            int batteryEnd = store.Events.IndexOf("overlay-end:1:Battery");
            int acStart = store.Events.IndexOf("overlay-start:1:Ac");
            int acEnd = store.Events.IndexOf("overlay-end:1:Ac");
            int acWrite = store.Events.IndexOf("write:ac-overlay:4300");
            Assert.IsGreaterThan(batteryEnd, acStart);
            Assert.IsGreaterThan(acStart, acEnd);
            Assert.IsGreaterThan(acEnd, acWrite);
        }
        finally
        {
            DisposeFixture(vm, original);
        }
    }

    [TestMethod]
    [DataRow((byte)0x01)] // AC profile differs from game mode (0x04)
    [DataRow((byte)0x04)] // AC profile matches game mode (0x04)
    public async Task ExclusiveGameSession_PreservesGameModeOnAc_AndYieldsOnBattery_WithOverlayOrdering(byte acProfileMode)
    {
        var (vm, hw, store, config, original) = CreateFixture(acMode: acProfileMode, batteryMode: 0x06);
        try
        {
            config.Tuning.Performance.ApplyCpuProcessorPolicy = true;
            config.Tuning.Performance.CpuPCoreMaxFrequencyMhz = 4900;
            config.Tuning.Eco.ApplyCpuProcessorPolicy = true;
            config.Tuning.Eco.CpuPCoreMaxFrequencyMhz = 3100;
            config.Tuning.Balanced.ApplyCpuProcessorPolicy = true;
            config.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4400;

            vm.DriverTuningExecutor = _ => new(true, "ok");
            vm.WindowsPowerPolicyApplier = async (mode, source) =>
            {
                store.BeginOverlaySwitch();
                try
                {
                    store.RecordEvent($"overlay-start:{mode}:{source}");
                    await Task.Delay(25);
                    store.EffectiveOverlay = source == PowerSourceKind.Battery ? BatteryOverlay : AcOverlay;
                    store.RecordEvent($"overlay-end:{mode}:{source}");
                }
                finally { store.EndOverlaySwitch(); }
            };

            var game = new GameProfile
            {
                ExecutablePath = "game.exe",
                PowerMode = 0x04,
                Enabled = true,
                ApplyCpuLimits = false,
                ApplyGpuLimits = false,
                ApplyFanOverride = false
            };

            Assert.IsTrue(await vm.StartExclusiveGameSessionAsync(game, new GameLaunchContext(4321, null, null)));
            Assert.IsTrue(vm.IsExclusiveGameSessionActive);
            Assert.AreEqual((byte)0x04, vm.ActivePowerMode);

            // AC transition during an active game must preserve the game's mode (0x04)
            // and apply Windows overlay before processor policy.
            store.Events.Clear();
            store.Writes.Clear();
            store.EffectiveOverlay = BatteryOverlay;
            config.Tuning.Performance.CpuPCoreMaxFrequencyMhz = 4700;
            hw.SetCalls.Clear();
            hw.PowerSource = PowerSourceKind.Ac;
            TriggerTransition(vm, PowerSourceKind.Ac);
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount);
            Assert.IsTrue(vm.IsExclusiveGameSessionActive);
            Assert.AreEqual((byte)0x04, vm.ActivePowerMode);
            Assert.IsEmpty(hw.SetCalls, "AC transition must not override active game's power mode.");

            int acOverlayStart = store.Events.IndexOf("overlay-start:4:Ac");
            int acOverlayEnd = store.Events.IndexOf("overlay-end:4:Ac");
            int acRead = store.Events.IndexOf("read-overlay:ac-overlay");
            int acWrite = store.Events.IndexOf("write:ac-overlay:4700");
            Assert.IsGreaterThanOrEqualTo(0, acOverlayStart);
            Assert.IsGreaterThan(acOverlayStart, acOverlayEnd);
            Assert.IsGreaterThan(acOverlayEnd, acRead);
            Assert.IsGreaterThan(acRead, acWrite);

            // Battery transition must end the game session, switch to Battery profile (Eco 0x06),
            // and apply Battery overlay before Eco processor policy.
            store.Events.Clear();
            store.Writes.Clear();
            hw.PowerSource = PowerSourceKind.Battery;
            TriggerTransition(vm, PowerSourceKind.Battery);
            await vm.LastPowerSourceTransitionTask;

            Assert.AreEqual(0, store.ConcurrentOverlapCount);
            Assert.IsFalse(vm.IsExclusiveGameSessionActive);
            Assert.AreEqual((byte)0x06, vm.ActivePowerMode);
            Assert.AreEqual((byte)0x06, hw.CurrentPowerMode);

            int dcOverlayStart = store.Events.IndexOf("overlay-start:6:Battery");
            int dcOverlayEnd = store.Events.IndexOf("overlay-end:6:Battery");
            int dcRead = store.Events.FindIndex(dcOverlayEnd + 1, e => e == "read-overlay:dc-overlay");
            int dcWrite = store.Events.IndexOf("write:dc-overlay:3100");
            Assert.IsGreaterThanOrEqualTo(0, dcOverlayStart);
            Assert.IsGreaterThan(dcOverlayStart, dcOverlayEnd);
            Assert.IsGreaterThan(dcOverlayEnd, dcRead);
            Assert.IsGreaterThan(dcRead, dcWrite);
        }
        finally
        {
            DisposeFixture(vm, original);
        }
    }
}
