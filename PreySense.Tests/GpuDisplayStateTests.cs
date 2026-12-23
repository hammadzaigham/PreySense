using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows.Threading;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class GpuDisplayStateTests
{
    [TestMethod]
    public void InternalDisplaySelectsOnlyQualifiedDisplayPortAliasesAndRejectsClones()
    {
        string? known = null;
        const string internalPath = "known-laptop-panel";
        const string externalPath = "external-monitor";
        var external = new PreySense.Helpers.DisplayManager.PanelRoute("external", 10, 10, externalPath);
        var mobileAlias = new PreySense.Helpers.DisplayManager.PanelRoute("panel", 10, 11, internalPath);
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalSource([external], ref known));
        Assert.AreEqual("panel", PreySense.Helpers.DisplayManager.SelectInternalSource([external, mobileAlias], ref known));
        Assert.AreEqual("panel", PreySense.Helpers.DisplayManager.SelectInternalSource([external, mobileAlias with { BaseTechnology = 10 }], ref known));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalSource([mobileAlias, external with { Source = "panel" }], ref known));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalSource([external with { BaseTechnology = 10 }], ref known));
    }

    [TestMethod]
    public void InternalDisplayPortAliasRequiresOneUniqueMatchToAnEmbeddedPanelsEdid()
    {
        var panel = new PreySense.Helpers.DisplayManager.PanelRoute("intel", 11, 11, "embedded");
        var alias = new PreySense.Helpers.DisplayManager.PanelRoute("nvidia", 10, 10, "nvidia-alias");
        var other = new PreySense.Helpers.DisplayManager.PanelRoute("external", 10, 10, "external");
        static string? Edid(string path) => path switch
        {
            "embedded" or "nvidia-alias" or "duplicate-edid" => "panel-edid",
            "external" => "external-edid",
            _ => null
        };

        Assert.AreEqual("nvidia", PreySense.Helpers.DisplayManager.SelectInternalAlias([alias, other], [panel, alias, other], Edid));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalAlias([other], [panel, other], Edid));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalAlias([alias], [alias], Edid));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalAlias([alias, other with { DevicePath = "duplicate-edid" }], [panel], Edid));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalAlias([alias, other with { DevicePath = null }], [panel], Edid));
        Assert.IsNull(PreySense.Helpers.DisplayManager.SelectInternalAlias([alias, other with { Source = "nvidia" }], [panel], Edid));
    }

    [TestMethod]
    public void RefreshRatesUseCurrentResolutionAndDisplayFormat()
    {
        var current = new PreySense.Helpers.DisplayManager.DEVMODE
        {
            dmPelsWidth = 3840, dmPelsHeight = 2160, dmBitsPerPel = 32, dmDisplayFrequency = 60
        };
        var candidate = current;
        candidate.dmDisplayFrequency = 120;
        Assert.IsTrue(PreySense.Helpers.DisplayManager.IsSameDisplayMode(current, candidate));
        candidate.dmPelsWidth = 1920;
        candidate.dmPelsHeight = 1080;
        Assert.IsFalse(PreySense.Helpers.DisplayManager.IsSameDisplayMode(current, candidate));
        candidate = current;
        candidate.dmDisplayOrientation = 1;
        Assert.IsFalse(PreySense.Helpers.DisplayManager.IsSameDisplayMode(current, candidate));
    }
    [TestMethod]
    public void GpuTilesAlwaysUseFiveColumnsAndDisableUnsupportedModesInBiosDiscreteMode()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        vm.ActiveGpuMuxMode = 1;
        Assert.IsTrue(vm.ShowDdsGpuTiles);
        Assert.AreEqual(5, vm.GpuModeTileColumns);
        vm.ActiveGpuMuxMode = 2;
        Assert.AreEqual(5, vm.GpuModeTileColumns);
        vm.IsBiosDiscreteGpuActive = true;
        Assert.IsTrue(vm.ShowDdsGpuTiles);
        Assert.IsFalse(vm.IsOptimusTileEnabled);
        Assert.IsFalse(vm.IsAdvancedOptimusTileEnabled);
        Assert.AreEqual(5, vm.GpuModeTileColumns);
    }

    [TestMethod]
    public void AutomaticSelectionAndPhysicalDisplayRoutingAreDifferentStates()
    {
        var autoIgpu = new DdsStatus(true, true, DdsActiveMux.Optimus, 0, 0);
        var autoDgpu = autoIgpu with { ActiveMux = DdsActiveMux.dGPU };
        Assert.IsTrue(autoIgpu.Matches(DdsDisplayMode.Automatic));
        Assert.IsTrue(autoDgpu.Matches(DdsDisplayMode.Automatic));
        Assert.IsFalse(autoDgpu.Matches(DdsDisplayMode.NvidiaGpuOnly));
    }

    [TestMethod]
    public void UnknownManualRouteClearsThePreviouslyConfirmedGpuSelection()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var apply = typeof(MainViewModel).GetMethod("ApplyDdsStatus", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var manual = new DdsStatus(true, false, DdsActiveMux.dGPU, 0, 0);
        apply.Invoke(vm, [manual]);
        Assert.IsTrue(vm.IsGpuNvidiaOnlyActive);
        apply.Invoke(vm, [manual with { ActiveMux = DdsActiveMux.Unknown }]);
        Assert.AreEqual(-1, vm.ActiveGpuMuxMode);
        Assert.AreEqual("—", vm.GpuMuxModeName);
    }

    [TestMethod]
    public void UnconfirmedOrFailedDriverStatesNeverMatchARequestedMode()
    {
        var status = new DdsStatus(true, false, DdsActiveMux.dGPU, 0, 0);
        Assert.IsTrue(status.Matches(DdsDisplayMode.NvidiaGpuOnly));
        Assert.IsFalse(status.Matches(DdsDisplayMode.Optimus));
        Assert.IsFalse((status with { KmdResponse = 1 }).Matches(DdsDisplayMode.NvidiaGpuOnly));
        Assert.IsFalse((status with { IsSupported = false }).Matches(DdsDisplayMode.NvidiaGpuOnly));
        Assert.IsFalse((status with { IsAutomatic = true, ActiveMux = DdsActiveMux.Unknown }).Matches(DdsDisplayMode.Automatic));
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task DisplaySwitchWaitsForSensorReadsAndPreventsNewOnes()
    {
        using var reader = HardwareOperationGate.TryEnterTelemetry(1000);
        Assert.IsNotNull(reader);
        var switching = HardwareOperationGate.EnterDisplaySwitchAsync();
        Assert.IsFalse(switching.IsCompleted);
        reader.Dispose();
        using (await switching)
            Assert.IsNull(HardwareOperationGate.TryEnterTelemetry());
        // Disposing an old read lease twice must not unlock someone else's work.
        reader.Dispose();
        using var resumed = HardwareOperationGate.TryEnterTelemetry();
        Assert.IsNotNull(resumed);
        Assert.IsNull(HardwareOperationGate.TryEnterTelemetry());
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task RejectedGpuSwitchKeepsTheConfirmedSelection()
    {
        var hardware = new RejectingDds();
        var vm = CreateDdsViewModel(hardware);
        await vm.SetGpuMuxModeAsync(2);
        Assert.AreEqual(1, hardware.Requests);
        Assert.AreEqual(1, vm.ActiveGpuMuxMode);
        Assert.IsTrue(vm.IsGpuAutoActive);
        Assert.IsFalse(vm.IsGpuNvidiaOnlyActive);
        Assert.Contains("blocked by test driver", vm.DiagnosticMessage);
    }

    [TestMethod]
    [DoNotParallelize]
    [DataRow(DdsActiveMux.Optimus)]
    [DataRow(DdsActiveMux.dGPU)]
    public async Task AlreadyAutomaticLiveDriverState_DoesNotCommitOrRefreshAdapters(DdsActiveMux route)
    {
        var hardware = new RecordingDds(new(true, true, route, 0, 0));
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = CreateDdsViewModel(hardware);
            await vm.SetGpuMuxModeAsync(1);
            Assert.AreEqual(0, hardware.Requests);
            Assert.AreEqual(1, hardware.StatusReads);
            Assert.AreEqual(0, hardware.SupportReads);
            Assert.AreEqual(0, hardware.AdapterRefreshes);
            Assert.IsTrue(vm.IsGpuAutoActive);
            Assert.IsFalse(vm.IsBusy);
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task CachedAutomaticSelection_DoesNotSkipARequiredLiveDriverChange()
    {
        var hardware = new RecordingDds(new(true, false, DdsActiveMux.Optimus, 0, 0));
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = CreateDdsViewModel(hardware);
            await vm.SetGpuMuxModeAsync(1);
            Assert.AreEqual(1, hardware.Requests);
            Assert.AreEqual(2, hardware.StatusReads, "One live preflight and one required post-commit confirmation.");
            Assert.AreEqual(0, hardware.SupportReads);
            Assert.AreEqual(1, hardware.AdapterRefreshes);
            Assert.IsTrue(vm.IsGpuAutoActive);
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    public void StatusReadFailuresHaveApiSpecificDescriptions()
    {
        Assert.AreEqual("general NVIDIA API failure", NvidiaDdsService.DescribeStatusReadFailure(1));
        Assert.AreEqual("access denied in NVIDIA API", NvidiaDdsService.DescribeStatusReadFailure(9));
        Assert.AreEqual("unclassified NVIDIA API failure", NvidiaDdsService.DescribeStatusReadFailure(123));
    }

    [TestMethod]
    [DataRow(false, false, 1, "Optimus")]
    [DataRow(false, true, 0, "iGPU Only")]
    [DataRow(true, false, 0, "dGPU Only")]
    public async Task StartupDiscoveryReadsActualSleepingGpuSelectionAndRespectsDeviceState(
        bool biosDiscrete, bool disabled, int statusReads, string mode)
    {
        var hardware = new StartupDds(biosDiscrete, disabled);
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);

        await vm.RefreshGpuCapabilitiesAsync();

        Assert.AreEqual(statusReads, hardware.StatusReads);
        Assert.AreEqual(0, hardware.WakeChecks);
        Assert.AreEqual(mode, vm.GpuMuxModeName);
        Assert.IsFalse(vm.IsGpuDetectionPending);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task StartupDiscoveryRecoversTransientDriverFailureWithoutAssumingAutomatic()
    {
        var hardware = new StartupDds(biosDiscrete: false, disabled: false) { TransientStatusReads = 1 };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        vm.ActiveGpuMuxMode = -1;

        using var telemetry = HardwareOperationGate.TryEnterTelemetry();
        Assert.IsNotNull(telemetry);
        using var policy = await GpuDisplayPolicyGate.EnterAsync();
        var discovery = vm.RefreshGpuCapabilitiesAsync();
        Assert.IsTrue(vm.IsGpuDetectionPending);
        Assert.IsFalse(discovery.IsCompleted);
        Assert.AreEqual(0, hardware.StatusReads);
        Assert.IsFalse(vm.IsGpuAutoActive);
        policy.Dispose();
        // Discovery must finish even while an independent sensor reader holds the hardware gate.
        await discovery.WaitAsync(TimeSpan.FromSeconds(5));

        Assert.AreEqual(2, hardware.StatusReads);
        Assert.IsTrue(vm.IsGpuOptimusActive);
        Assert.IsTrue(vm.IsIgpuOnlyTileEnabled);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task SupersededDisplayNotificationSkipsPanelEnumerationAfterPolicyGate()
    {
        var hardware = new StartupDds(biosDiscrete: false, disabled: false);
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        using var policy = await GpuDisplayPolicyGate.EnterAsync();
        int reads = hardware.PanelReads;
        var first = vm.RefreshDisplayAndDdsStateAsync();
        var latest = vm.RefreshDisplayAndDdsStateAsync();
        policy.Dispose();
        await Task.WhenAll(first, latest).WaitAsync(TimeSpan.FromSeconds(5));
        Assert.AreEqual(reads + 1, hardware.PanelReads);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task DisplayNotificationReadsDdsWithoutWaitingForTelemetryGate()
    {
        var hardware = new StartupDds(biosDiscrete: false, disabled: false);
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);

        using var telemetry = HardwareOperationGate.TryEnterTelemetry(1000);
        Assert.IsNotNull(telemetry);
        using var policy = await GpuDisplayPolicyGate.EnterAsync();
        int initialReads = hardware.StatusReads;
        var refresh = vm.RefreshDisplayAndDdsStateAsync();
        Assert.IsFalse(refresh.IsCompleted);
        Assert.AreEqual(initialReads, hardware.StatusReads);
        policy.Dispose();
        await refresh.WaitAsync(TimeSpan.FromSeconds(5));

        Assert.AreEqual(initialReads + 1, hardware.StatusReads);
        Assert.IsTrue(vm.IsGpuOptimusActive);
    }

    [TestMethod]
    public async Task StartupDiscoverySeparatesVerifiedFirmwareAutomaticFromUnconfirmedDds()
    {
        var hardware = new StartupDds(biosDiscrete: false, disabled: false)
        {
            TransientStatusReads = int.MaxValue
        };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);

        await vm.RefreshGpuCapabilitiesAsync();

        Assert.IsFalse(vm.IsGpuAutoActive);
        Assert.AreEqual("—", vm.GpuMuxModeName);
        Assert.IsFalse(vm.IsGpuDetectionPending);

        hardware.DdsAvailable = false;
        await vm.RefreshGpuCapabilitiesAsync();

        Assert.IsTrue(vm.IsGpuAutoActive);
        Assert.AreEqual("Automatic", vm.GpuMuxModeName);
    }

    private sealed class StartupDds(bool biosDiscrete, bool disabled) : MockHardwareService, IHardwareService
    {
        public int PanelReads;
        List<int> IHardwareService.GetSupportedRefreshRates() { PanelReads++; return [60]; }
        int IHardwareService.GetDisplayRefreshRate() => 60;
        public int StatusReads, WakeChecks, TransientStatusReads;
        public bool DdsAvailable = true;
        public new bool IsDdsAvailable => DdsAvailable;
        public new bool IsBiosDiscreteGpuActive => biosDiscrete;
        public bool? ReadNvidiaDisplayDisabled() => disabled;
        public new bool IsNvidiaGpuAwake() { WakeChecks++; return false; }
        public new DdsStatus? GetDdsStatus() => ++StatusReads <= TransientStatusReads
            ? null
            : new(true, false, DdsActiveMux.Optimus, 0, 0);
    }

    [TestMethod]
    public async Task OlderDisplayReadCannotOverwriteNewerRateOptions()
    {
        var hardware = new ReorderedDisplayReads();
        var vm = CreateDdsViewModel(hardware);
        vm.SetRefreshRateUiActive(true);
        var first = vm.RefreshDisplayAndDdsStateAsync();
        try
        {
            await hardware.FirstEntered.Task.WaitAsync(TimeSpan.FromSeconds(3));
            await vm.RefreshDisplayAndDdsStateAsync().WaitAsync(TimeSpan.FromSeconds(3));
        }
        finally
        {
            hardware.ReleaseFirst.TrySetResult();
        }
        await first.WaitAsync(TimeSpan.FromSeconds(3));
        Assert.AreEqual(120, vm.CurrentRefreshRate);
        CollectionAssert.AreEqual(new[] { "120 Hz" }, vm.AvailableRefreshRates.ToArray());
    }

    private sealed class ReorderedDisplayReads : MockHardwareService, IHardwareService
    {
        public readonly TaskCompletionSource FirstEntered = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public readonly TaskCompletionSource ReleaseFirst = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private int _reads;

        int IHardwareService.GetDisplayRefreshRate() => 120;

        List<int> IHardwareService.GetSupportedRefreshRates()
        {
            if (Interlocked.Increment(ref _reads) != 1)
                return [120];
            FirstEntered.TrySetResult();
            ReleaseFirst.Task.GetAwaiter().GetResult();
            return [120, 60];
        }
    }

    [TestMethod]
    public async Task DisplayNotificationDeferredDuringSwitchIsReplayedAfterCompletion()
    {
        var hardware = new UnavailableDds();
        var vm = CreateDdsViewModel(hardware);
        var flags = BindingFlags.NonPublic | BindingFlags.Instance;
        var switchInProgress = typeof(MainViewModel).GetField("_gpuSwitchInProgress", flags)!;
        var complete = typeof(MainViewModel).GetMethod("CompleteGpuSwitchAndFlushPendingDisplayRefresh", flags)!;

        switchInProgress.SetValue(vm, 1);
        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.AreEqual(0, hardware.Reads);
        complete.Invoke(vm, null);
        for (int i = 0; i < 100 && Volatile.Read(ref hardware.Reads) == 0; i++)
            await Task.Delay(20);
        Assert.AreEqual(1, Volatile.Read(ref hardware.Reads));
    }

    [TestMethod]
    public async Task FailedBackgroundStatusReadPreservesSelectionWithoutWriting()
    {
        var hardware = new UnavailableDds();
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_lastDdsStatus", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new DdsStatus(true, true, DdsActiveMux.Optimus, 0, 0));
        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.AreEqual(1, hardware.Reads);
        Assert.AreEqual(0, hardware.SupportReads);
        Assert.AreEqual(0, hardware.Writes);
        Assert.IsTrue(vm.IsGpuAutoActive);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public async Task FirmwareDiscreteIsHighlightedOnlyWhenLiveDdsCannotReportTheMode(bool liveDds)
    {
        var hardware = new FirmwareDiscreteDds(liveDds ? new(true, true, DdsActiveMux.dGPU, 0, 0) : null);
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        await vm.RefreshDisplayAndDdsStateAsync();

        Assert.AreEqual(!liveDds, vm.IsBiosDiscreteGpuActive);
        Assert.AreEqual(liveDds, vm.IsGpuAutoActive);
        Assert.AreEqual(liveDds ? "Automatic" : "dGPU Only", vm.GpuMuxModeName);
        Assert.AreEqual(liveDds ? 0 : 1, hardware.FirmwareReads);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task AutoDetectsFirmwareDiscreteEvenBeforeTheDisplayRefresh()
    {
        var hardware = new FirmwareDiscreteDds(null);
        var vm = CreateDdsViewModel(hardware);

        await vm.SetGpuMuxModeAsync((int)DdsDisplayMode.Automatic);

        Assert.IsTrue(vm.IsBiosDiscreteGpuActive);
        Assert.AreEqual(1, hardware.FirmwareReads);
        Assert.AreEqual(0, hardware.DdsWrites);
        Assert.AreEqual(0, hardware.SetGpuMuxModeCallCount, "A restart must be confirmed before staging a firmware change.");
    }

    private sealed class FirmwareDiscreteDds(DdsStatus? status) : MockHardwareService, IHardwareService
    {
        public int FirmwareReads, DdsWrites;
        public new DdsStatus? GetDdsStatus() => status;
        public new int? GetGpuMuxMode()
        {
            FirmwareReads++;
            return PreySense.Helpers.AcerWmi.GpuMux.Discrete;
        }
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            DdsWrites++;
            return (false, "unexpected DDS write");
        }
    }

    private sealed class UnavailableDds : MockHardwareService, IHardwareService
    {
        public int Reads, SupportReads, Writes;
        public new DdsStatus? GetDdsStatus() { Reads++; return null; }
        public new bool IsDdsSupported() { SupportReads++; return false; }
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        { Writes++; return (false, "unexpected write"); }
    }

    private static MainViewModel CreateDdsViewModel(IHardwareService hardware)
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_hw", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, hardware);
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, 1);
        typeof(MainViewModel).GetField("<AvailableRefreshRates>k__BackingField", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new System.Collections.ObjectModel.ObservableCollection<string>());
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, WpfTestApplication.Ensure().Dispatcher);
        vm.GpuChangeConfirmer = () => false;
        return vm;
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnlyRoutesThroughOptimusBeforeDisablingAndAutoRestoresNvidia()
    {
        var hardware = new RecordingDds(new(true, true, DdsActiveMux.dGPU, 0, 0));
        hardware.NvidiaDisabled = false;
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = CreateDdsViewModel(hardware);
            vm.NvidiaDisplayDisabled = false;
            Assert.IsTrue(vm.ShowIgpuOnlyTile);
            Assert.AreEqual(5, vm.GpuModeTileColumns);

            await vm.SetGpuMuxModeAsync("igpu");
            Assert.IsTrue(vm.IsGpuIgpuOnlyActive);
            Assert.IsTrue(vm.ShowDdsGpuTiles);
            Assert.IsFalse(vm.IsOptimusTileEnabled);
            Assert.IsFalse(vm.IsAdvancedOptimusTileEnabled);
            Assert.AreEqual(5, vm.GpuModeTileColumns);
            Assert.AreEqual("iGPU Only", vm.GpuMuxModeName);

            await vm.SetGpuMuxModeAsync(1);
            Assert.IsTrue(vm.IsGpuAutoActive);
            Assert.IsFalse(hardware.NvidiaDisabled ?? true);
            CollectionAssert.AreEqual(new[] { "Optimus", "Disable", "Enable", "Automatic" }, hardware.Changes);
        }
        finally { store.Save(original); }
    }

    private sealed class RecordingDds(DdsStatus status) : MockHardwareService, IHardwareService
    {
        public int Requests, StatusReads, SupportReads, AdapterRefreshes;
        public bool? NvidiaDisabled;
        public List<string> Changes { get; } = new();
        public bool? ReadNvidiaDisplayDisabled() => NvidiaDisabled;
        public bool SetNvidiaDisplayEnabled(bool enabled)
        {
            Changes.Add(enabled ? "Enable" : "Disable");
            NvidiaDisabled = !enabled;
            return true;
        }
        public new DdsStatus? GetDdsStatus() { StatusReads++; return status; }
        public new bool IsDdsSupported() { SupportReads++; return status.IsSupported; }
        public void RefreshGpuAdapter() => AdapterRefreshes++;
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            Requests++;
            Changes.Add(mode.ToString());
            status = new(true, mode == DdsDisplayMode.Automatic,
                mode == DdsDisplayMode.NvidiaGpuOnly ? DdsActiveMux.dGPU : DdsActiveMux.Optimus, 0, 0);
            return (true, "applied");
        }
    }

    private sealed class RejectingDds : MockHardwareService, IHardwareService
    {
        public int Requests;
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            Requests++;
            return (false, "blocked by test driver");
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnlyToAuto_WaitsForDelayedDdsAndAdapterReadiness_EvenWithBiosMux()
    {
        var hardware = new DelayedRestoreDds(
            nullStatusReadsBeforeReady: 2,
            kmdErrorReadsBeforeReady: 2,
            adapterRefreshesBeforeValid: 2,
            biosMuxMode: PreySense.Helpers.AcerWmi.GpuMux.Automatic);
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = CreateDdsViewModel(hardware);
            vm.NvidiaRestorePollMaxAttempts = 10;
            vm.NvidiaRestorePollDelayMs = 5;
            vm.GpuAdapterRefreshMaxAttempts = 5;
            vm.GpuModeConfirmMaxAttempts = 5;
            vm.NvidiaDisplayDisabled = true;

            await vm.SetGpuMuxModeAsync((int)DdsDisplayMode.Automatic);

            Assert.IsTrue(vm.IsGpuAutoActive);
            Assert.IsFalse(vm.IsGpuIgpuOnlyActive);
            Assert.AreEqual("Automatic", vm.GpuMuxModeName);
            Assert.AreEqual(GpuModeAvailability.Supported, vm.GpuCapabilities.Optimus.Availability);
            Assert.AreEqual(GpuModeAvailability.Supported, vm.GpuCapabilities.AdvancedOptimus.Availability);
            Assert.IsNull(vm.OptimusTileTooltip);
            Assert.AreEqual(1, hardware.SetDdsAutoCount);
            Assert.AreEqual(2, hardware.AdapterRefreshAttempts);
            Assert.AreEqual("GPU mode set to Automatic.", vm.DiagnosticMessage);
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnlyToAuto_BackgroundReconciliationRecoversTelemetryAndDdsAfterInitialTimeout()
    {
        var hardware = new DelayedRestoreDds(
            nullStatusReadsBeforeReady: 3,
            kmdErrorReadsBeforeReady: 1,
            adapterRefreshesBeforeValid: 1,
            biosMuxMode: PreySense.Helpers.AcerWmi.GpuMux.Automatic);
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        TelemetryCoordinator.Reset();
        try
        {
            int gpuTemp = 48;
            int gpuRpm = 1800;
            TelemetryCoordinator.ConfigureMetricSampler((_, _) => TelemetrySnapshot.Empty with
            {
                IsValid = true,
                GpuTemp = hardware.AdapterReady ? gpuTemp : null,
                GpuRpm = hardware.AdapterReady ? gpuRpm : 0,
                TimestampTicks = System.Diagnostics.Stopwatch.GetTimestamp(),
                ThermalTimestampTicks = System.Diagnostics.Stopwatch.GetTimestamp()
            });

            var vm = CreateDdsViewModel(hardware);
            typeof(MainViewModel).GetField("_mainWindowTelemetryVisible", BindingFlags.NonPublic | BindingFlags.Instance)!
                .SetValue(vm, true);
            vm.GpuTemperatureText = "—";
            vm.GpuFanText = "0 RPM";
            TelemetryCoordinator.SnapshotAvailable += snapshot => vm.ApplyMainWindowTelemetry(snapshot);
            TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, true);

            // Force initial poll window (1 attempt) to time out so background reconciliation runs.
            vm.NvidiaRestorePollMaxAttempts = 1;
            vm.NvidiaRestorePollDelayMs = 5;
            vm.GpuAdapterRefreshMaxAttempts = 3;
            vm.GpuModeConfirmMaxAttempts = 5;
            vm.GpuReconcileMaxAttempts = 10;
            vm.GpuReconcileDelayMs = 10;
            vm.NvidiaDisplayDisabled = true;

            await vm.SetGpuMuxModeAsync((int)DdsDisplayMode.Automatic);
            if (vm.LastGpuReconcileTask is { } reconcileTask)
                await reconcileTask;

            Assert.IsTrue(vm.IsGpuAutoActive);
            Assert.AreEqual(GpuModeAvailability.Supported, vm.GpuCapabilities.Optimus.Availability);
            Assert.AreEqual(PreySense.Core.Services.TemperatureDisplay.Current.Format(48), vm.GpuTemperatureText);
            Assert.AreEqual(48, vm.GpuTemperatureC);
            Assert.AreEqual("1800 RPM", vm.GpuFanText);
        }
        finally
        {
            TelemetryCoordinator.Reset();
            store.Save(original);
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnlyToAuto_ReportsActualFailureWhenDdsNeverRecovers()
    {
        var hardware = new DelayedRestoreDds(
            nullStatusReadsBeforeReady: 100,
            kmdErrorReadsBeforeReady: 0,
            adapterRefreshesBeforeValid: 1,
            biosMuxMode: PreySense.Helpers.AcerWmi.GpuMux.Automatic);
        var store = PreySense.Core.Configuration.ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = CreateDdsViewModel(hardware);
            // Seed prior DDS support as happens before entering iGPU Only.
            typeof(MainViewModel).GetField("_wasDdsSupported", BindingFlags.NonPublic | BindingFlags.Instance)!
                .SetValue(vm, true);
            vm.NvidiaRestorePollMaxAttempts = 1;
            vm.NvidiaRestorePollDelayMs = 5;
            vm.GpuAdapterRefreshMaxAttempts = 1;
            vm.GpuReconcileMaxAttempts = 2;
            vm.GpuReconcileDelayMs = 5;
            vm.NvidiaDisplayDisabled = true;

            await vm.SetGpuMuxModeAsync((int)DdsDisplayMode.Automatic);
            if (vm.LastGpuReconcileTask is { } reconcileTask)
                await reconcileTask;

            Assert.Contains("did not become ready", vm.DiagnosticMessage);
            Assert.AreEqual(0, hardware.SetDdsAutoCount);
            Assert.AreEqual(GpuModeAvailability.Unavailable, vm.GpuCapabilities.Optimus.Availability);
            Assert.AreNotEqual(GpuModeAvailability.Unsupported, vm.GpuCapabilities.Optimus.Availability);
        }
        finally { store.Save(original); }
    }

    private sealed class DelayedRestoreDds(
        int nullStatusReadsBeforeReady,
        int kmdErrorReadsBeforeReady,
        int adapterRefreshesBeforeValid,
        int? biosMuxMode) : MockHardwareService, IHardwareService
    {
        private int _statusReads;
        private DdsStatus _liveStatus = new(true, false, DdsActiveMux.Optimus, 0, 0);
        public bool? NvidiaDisabled = true;
        public int SetDdsAutoCount;
        public int AdapterRefreshAttempts;
        public bool AdapterReady { get; private set; }

        public new int? GetGpuMuxMode() => biosMuxMode;
        public bool? ReadNvidiaDisplayDisabled() => NvidiaDisabled;
        public bool SetNvidiaDisplayEnabled(bool enabled)
        {
            NvidiaDisabled = !enabled;
            return true;
        }
        public new DdsStatus? GetDdsStatus()
        {
            _statusReads++;
            if (_statusReads <= nullStatusReadsBeforeReady)
                return null;
            if (_statusReads <= nullStatusReadsBeforeReady + kmdErrorReadsBeforeReady)
                return new DdsStatus(true, false, DdsActiveMux.Unknown, 9, 0);
            return _liveStatus;
        }
        public bool TryRefreshGpuAdapter()
        {
            AdapterRefreshAttempts++;
            AdapterReady = AdapterRefreshAttempts >= adapterRefreshesBeforeValid;
            return AdapterReady;
        }
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            if (mode == DdsDisplayMode.Automatic) SetDdsAutoCount++;
            _liveStatus = new(true, mode == DdsDisplayMode.Automatic,
                mode == DdsDisplayMode.NvidiaGpuOnly ? DdsActiveMux.dGPU : DdsActiveMux.Optimus, 0, 0);
            return (true, "applied");
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnly_ReleasesHardwareGateDuringConfirmationAndRevalidatesStateAfter()
    {
        var hardware = new BlockerDuringConfirmationDds(new(true, true, DdsActiveMux.dGPU, 0, 0));
        var vm = CreateDdsViewModel(hardware);
        vm.NvidiaDisplayDisabled = false;
        bool gateAvailableDuringDialog = false;

        vm.GpuChangeRequestConfirmer = _ =>
        {
            using var telemetryLease = HardwareOperationGate.TryEnterTelemetry();
            gateAvailableDuringDialog = telemetryLease != null;
            // Simulate NVIDIA becoming disabled or unavailable while the user is reading the prompt.
            hardware.NvidiaDisabled = true;
            return true;
        };

        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsTrue(gateAvailableDuringDialog, "HardwareOperationGate must be released while confirmation dialog is open.");
        Assert.IsTrue(vm.IsGpuIgpuOnlyActive);
        Assert.IsEmpty(hardware.Changes, "Re-validation after confirmation must abort before switching or disabling NVIDIA.");
        Assert.AreEqual("iGPU Only is already active.", vm.DiagnosticMessage);
    }

    [TestMethod]
    [DoNotParallelize]
    public async Task IgpuOnly_CancellationLeavesStateConsistentWithoutDisablingNvidia()
    {
        var hardware = new BlockerDuringConfirmationDds(new(true, true, DdsActiveMux.dGPU, 0, 0));
        var vm = CreateDdsViewModel(hardware);
        vm.NvidiaDisplayDisabled = false;
        vm.GpuChangeRequestConfirmer = _ => false;

        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsFalse(vm.IsGpuIgpuOnlyActive);
        Assert.IsFalse(hardware.NvidiaDisabled ?? true);
        Assert.IsEmpty(hardware.Changes);
        Assert.IsFalse(vm.IsBusy);
    }

    [TestMethod]
    public void NvapiThermal_Reset_And_NvidiaGpuControl_ReleaseResources_AreIdempotent()
    {
        NvapiThermal.Reset();
        NvapiThermal.Reset();
        NvidiaGpuControl.Shared.ReleaseResources();
        NvidiaGpuControl.Shared.ReleaseResources();
        Assert.IsFalse(NvidiaGpuControl.Shared.IsValid);
    }

    [TestMethod]
    [DataRow(true, 1)]
    [DataRow(false, 0)]
    public void ReadGpuDisplayState_CanKeepCachedPolicyDuringPassiveTopologyCheck(bool allowKnownPolicyProbe, int expectedReads)
    {
        var hardware = new SleepingPassiveDds();
        var vm = CreateDdsViewModel(hardware);
        var cachedDds = new DdsStatus(true, true, DdsActiveMux.Optimus, 0, 0);
        typeof(MainViewModel).GetField("_lastDdsStatus", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, cachedDds);

        var readMethod = typeof(MainViewModel).GetMethod("ReadGpuDisplayState", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var result = ((bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled))readMethod.Invoke(vm, [true, allowKnownPolicyProbe])!;

        Assert.AreEqual(0, hardware.WakeChecks);
        Assert.AreEqual(expectedReads, hardware.SupportChecks);
        Assert.AreEqual(expectedReads, hardware.StatusReads);
        Assert.IsFalse(result.biosDiscrete);
        Assert.AreEqual(cachedDds with { IsAutomatic = !allowKnownPolicyProbe }, result.dds);
        Assert.IsFalse(result.nvidiaDisabled);
    }

    [TestMethod]
    [DataRow(1, 1, 1)]
    [DataRow(4, 0, 0)]
    public async Task DashboardPolicyRefreshRespectsPassivePowerAndExternalAutomaticSelection(
        int powerState, int expectedReads, int expectedSelection)
    {
        var hardware = new SleepingPassiveDds
        {
            DisplayPowerState = powerState,
            LiveStatus = new(true, true, DdsActiveMux.Optimus, 0, 0)
        };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, 0);
        await vm.RefreshGpuCapabilitiesAsync(passive: true, requireAwake: true);
        Assert.AreEqual(expectedReads, hardware.StatusReads);
        Assert.AreEqual(expectedSelection, vm.ActiveGpuMuxMode);
    }

    [TestMethod]
    public async Task BootRecoveryDetectsBiosDgpuOnlyAfterTransientBootFailure()
    {
        var hardware = new DelayedBootHardware
        {
            BiosDiscreteAfterAttempt = 6,
            BiosMuxMode = null,
            DdsAvailable = false
        };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);

        await vm.RefreshGpuCapabilitiesAsync();
        Assert.IsFalse(vm.IsBiosDiscreteGpuActive);
        Assert.AreEqual("—", vm.GpuMuxModeName);

        await vm.RecoverBootGpuDiscoveryAsync([0, 0, 0]);
        Assert.IsTrue(vm.IsBiosDiscreteGpuActive);
        Assert.AreEqual("dGPU Only", vm.GpuMuxModeName);
    }

    [TestMethod]
    public async Task BootRecoveryDetectsActiveDdsMuxModeAfterTransientServiceDelay()
    {
        var hardware = new DelayedBootHardware
        {
            BiosMuxMode = 1,
            DdsAvailableAfterAttempt = 2,
            LiveDdsStatus = new(true, true, DdsActiveMux.Optimus, 0, 0)
        };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, -1);

        await vm.RecoverBootGpuDiscoveryAsync([0, 0, 0]);
        Assert.IsFalse(vm.IsBiosDiscreteGpuActive);
        Assert.AreEqual(1, vm.ActiveGpuMuxMode);
        Assert.AreEqual("Automatic", vm.GpuMuxModeName);
    }

    [TestMethod]
    public async Task BootRecoveryDefersWhileGameExitTransitionIsActive()
    {
        var hardware = new DelayedBootHardware
        {
            BiosMuxMode = 1,
            DdsAvailableAfterAttempt = 1,
            LiveDdsStatus = new(true, true, DdsActiveMux.Optimus, 0, 0)
        };
        var vm = CreateDdsViewModel(hardware);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, -1);
        typeof(MainViewModel).GetField("_gameExitRestoreInProgress", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, 1);

        await vm.RecoverBootGpuDiscoveryAsync([0, 0]);
        Assert.AreEqual(0, hardware.DdsStatusReads);
        Assert.AreEqual(-1, vm.ActiveGpuMuxMode);
    }

    private sealed class DelayedBootHardware : MockHardwareService, IHardwareService
    {
        public int TopologyReads;
        public int DdsStatusReads;
        public int? BiosMuxMode { get; init; } = 1;
        public int BiosDiscreteAfterAttempt { get; init; } = int.MaxValue;
        public int DdsAvailableAfterAttempt { get; init; } = int.MaxValue;
        public bool DdsAvailable { get; init; }
        public DdsStatus? LiveDdsStatus { get; init; }

        public new bool IsBiosDiscreteGpuActive => ++TopologyReads >= BiosDiscreteAfterAttempt;
        public new int? GetGpuMuxMode() => BiosMuxMode;
        public bool? ReadNvidiaDisplayDisabled() => false;
        public new bool IsDdsAvailable => DdsAvailable || DdsStatusReads + 1 >= DdsAvailableAfterAttempt;
        public new DdsStatus? GetDdsStatus()
        {
            DdsStatusReads++;
            return DdsStatusReads >= DdsAvailableAfterAttempt ? LiveDdsStatus : null;
        }
    }

    private sealed class SleepingPassiveDds : MockHardwareService, IHardwareService
    {
        public int? DisplayPowerState { get; init; } = 4;
        public DdsStatus LiveStatus { get; init; } = new(true, false, DdsActiveMux.Optimus, 0, 0);
        public int? GetNvidiaDisplayPowerState() => DisplayPowerState;
        public int WakeChecks, SupportChecks, StatusReads;
        public new bool IsBiosDiscreteGpuActive => false;
        public bool? ReadNvidiaDisplayDisabled() => false;
        public new bool IsNvidiaGpuAwake() { WakeChecks++; return false; }
        public new bool IsDdsAvailable { get { SupportChecks++; return true; } }
        public new DdsStatus? GetDdsStatus() { StatusReads++; return LiveStatus; }
    }

    private sealed class BlockerDuringConfirmationDds(DdsStatus status) : MockHardwareService, IHardwareService
    {
        public bool? NvidiaDisabled = false;
        public bool Blockers = false;
        public List<string> Changes { get; } = new();
        public bool? ReadNvidiaDisplayDisabled() => NvidiaDisabled;
        public bool SetNvidiaDisplayEnabled(bool enabled)
        {
            Changes.Add(enabled ? "Enable" : "Disable");
            NvidiaDisabled = !enabled;
            return true;
        }
        public new DdsStatus? GetDdsStatus() => status;
        public new bool HasDdsBlockers() => Blockers;
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            Changes.Add(mode.ToString());
            status = new(true, mode == DdsDisplayMode.Automatic,
                mode == DdsDisplayMode.NvidiaGpuOnly ? DdsActiveMux.dGPU : DdsActiveMux.Optimus, 0, 0);
            return (true, "applied");
        }
    }

}
