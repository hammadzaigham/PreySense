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
    public void GpuTilesUseFourColumnsInHybridAndTwoInBiosDiscreteMode()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        vm.ActiveGpuMuxMode = 1;
        Assert.IsTrue(vm.ShowDdsGpuTiles);
        Assert.AreEqual(4, vm.GpuModeTileColumns);
        vm.ActiveGpuMuxMode = 2;
        Assert.AreEqual(4, vm.GpuModeTileColumns);
        vm.IsBiosDiscreteGpuActive = true;
        Assert.IsFalse(vm.ShowDdsGpuTiles);
        Assert.AreEqual(2, vm.GpuModeTileColumns);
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
        var reader = HardwareOperationGate.TryEnterTelemetry();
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
    public async Task FailedBackgroundStatusReadPreservesSelectionWithoutWriting()
    {
        var hardware = new UnavailableDds();
        var vm = CreateDdsViewModel(hardware);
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
            Assert.IsFalse(vm.ShowDdsGpuTiles);
            Assert.AreEqual(2, vm.GpuModeTileColumns);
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

}
