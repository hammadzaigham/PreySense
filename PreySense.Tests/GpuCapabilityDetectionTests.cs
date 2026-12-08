using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading.Tasks;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
public class GpuCapabilityDetectionTests
{
    [TestMethod]
    public async Task MainViewModel_PassiveRefreshSkipsSleepingGpu_AndExplicitRefreshStillDiscoversIt()
    {
        var hw = new CapabilityProbeHardware(
            biosMuxMode: 1,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, false, DdsActiveMux.Optimus, 0, 0),
            nvidiaDisabled: false) { GpuAwake = false };
        var vm = CreateViewModel(hw);

        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.AreEqual(0, hw.DdsAvailabilityReads);
        Assert.AreEqual(0, hw.DdsStatusReads);
        Assert.IsNull(vm.IsDdsHardwareSupported);
        Assert.IsTrue(vm.IsOptimusTileEnabled);
        Assert.IsTrue(vm.IsIgpuOnlyTileEnabled);

        await vm.RefreshGpuCapabilitiesAsync();
        Assert.AreEqual(1, hw.DdsAvailabilityReads);
        Assert.AreEqual(1, hw.DdsStatusReads);
        Assert.IsTrue(vm.IsGpuOptimusActive);

        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.AreEqual(1, hw.DdsStatusReads);
        Assert.IsTrue(vm.IsGpuOptimusActive);

        hw.GpuAwake = true;
        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.AreEqual(2, hw.DdsStatusReads);
        Assert.AreEqual(0, hw.DdsWrites);
    }

    [TestMethod]
    public async Task PassiveGpuModeDiscoveryDoesNotWakeAndExplicitRefreshRecoversSelection()
    {
        var hw = new CapabilityProbeHardware(
            biosMuxMode: 1, isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, false, DdsActiveMux.Optimus, 0, 0),
            nvidiaDisabled: false) { GpuAwake = false };
        var vm = CreateViewModel(hw);

        await vm.RefreshGpuCapabilitiesAsync(passive: true);
        Assert.AreEqual(0, hw.DdsAvailabilityReads);
        Assert.AreEqual(0, hw.DdsStatusReads);
        Assert.IsTrue(vm.ShowGpuModeRefresh);
        Assert.IsFalse(vm.IsGpuAutoActive);
        Assert.IsFalse(vm.IsGpuOptimusActive);

        await vm.RefreshGpuCapabilitiesAsync();
        Assert.IsTrue(vm.IsGpuOptimusActive);
        Assert.IsFalse(vm.ShowGpuModeRefresh);
        Assert.AreEqual(1, hw.DdsStatusReads);
        Assert.AreEqual(0, hw.DdsWrites);
    }

    [TestMethod]
    public void Evaluate_Pending_DisablesModesWithoutHiding()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: true,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: null,
            isDdsAvailable: null,
            ddsStatus: null,
            wasDdsSupported: null,
            nvidiaDisplayDisabled: false);

        Assert.IsTrue(caps.IsPending);
        Assert.AreEqual(GpuModeAvailability.Pending, caps.Auto.Availability);
        Assert.AreEqual(GpuModeAvailability.Pending, caps.IgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Pending, caps.Optimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Pending, caps.AdvancedOptimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Pending, caps.DgpuOnly.Availability);
        Assert.IsTrue(caps.Auto.IsVisible);
        Assert.IsFalse(caps.Auto.IsEnabled);
        Assert.IsFalse(string.IsNullOrWhiteSpace(caps.Auto.Reason));
    }

    [TestMethod]
    public void Evaluate_DdsAndBiosMux_Hybrid_SupportsAllFiveModes()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: true,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, true, DdsActiveMux.Optimus, 0, 0),
            wasDdsSupported: true,
            nvidiaDisplayDisabled: false);

        Assert.IsTrue(caps.HasAnySupportedMode);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.Auto.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.IgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.Optimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.AdvancedOptimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.DgpuOnly.Availability);
        Assert.AreEqual("NVIDIA DDS + BIOS MUX", caps.DiagnosticsSummary);
    }

    [TestMethod]
    public void Evaluate_DdsOnly_NoBiosMux_DisablesDgpuOnlyWithoutHiding()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: false,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, true, DdsActiveMux.Optimus, 0, 0),
            wasDdsSupported: true,
            nvidiaDisplayDisabled: false);

        Assert.IsTrue(caps.Auto.IsVisible);
        Assert.IsTrue(caps.IgpuOnly.IsVisible);
        Assert.IsTrue(caps.Optimus.IsVisible);
        Assert.IsTrue(caps.AdvancedOptimus.IsVisible);
        Assert.AreEqual(GpuModeAvailability.Unsupported, caps.DgpuOnly.Availability);
        Assert.IsTrue(caps.DgpuOnly.IsVisible);
        Assert.IsFalse(caps.DgpuOnly.IsEnabled);
        Assert.IsFalse(string.IsNullOrWhiteSpace(caps.DgpuOnly.Reason));
        Assert.AreEqual("NVIDIA DDS (no BIOS MUX)", caps.DiagnosticsSummary);
    }

    [TestMethod]
    public void Evaluate_BiosMuxOnly_NoDds_ShowsAutoAndDgpuOnly_HidesDdsAndIgpuOnly()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: true,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(false, false, DdsActiveMux.Unknown, 0, 0),
            wasDdsSupported: null,
            nvidiaDisplayDisabled: false);

        Assert.AreEqual(GpuModeAvailability.Supported, caps.Auto.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.DgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Unsupported, caps.IgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Unsupported, caps.Optimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Unsupported, caps.AdvancedOptimus.Availability);
        Assert.AreEqual("BIOS MUX only (no DDS)", caps.DiagnosticsSummary);
    }

    [TestMethod]
    public void UnknownDdsStatusIsNotReportedAsUnsupported()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(false, false, false, true, true, null, null, false);
        Assert.IsNull(caps.IsDdsSupported);
        Assert.AreEqual("BIOS MUX; DDS support unconfirmed", caps.DiagnosticsSummary);
    }

    [TestMethod]
    public void Evaluate_StandardOptimus_NoBiosMuxNoDds_DisablesAllModesWithoutHiding()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: false,
            isDdsAvailable: false,
            ddsStatus: null,
            wasDdsSupported: null,
            nvidiaDisplayDisabled: false);

        Assert.IsFalse(caps.HasAnySupportedMode);
        Assert.IsTrue(caps.Auto.IsVisible);
        Assert.IsTrue(caps.IgpuOnly.IsVisible);
        Assert.IsTrue(caps.Optimus.IsVisible);
        Assert.IsTrue(caps.AdvancedOptimus.IsVisible);
        Assert.IsTrue(caps.DgpuOnly.IsVisible);
        Assert.IsFalse(caps.Auto.IsEnabled);
        Assert.IsFalse(caps.IgpuOnly.IsEnabled);
        Assert.IsFalse(caps.Optimus.IsEnabled);
        Assert.IsFalse(caps.AdvancedOptimus.IsEnabled);
        Assert.IsFalse(caps.DgpuOnly.IsEnabled);
        Assert.IsFalse(string.IsNullOrWhiteSpace(caps.Auto.Reason));
        Assert.AreEqual("No switchable display MUX", caps.DiagnosticsSummary);
    }

    [TestMethod]
    public void Evaluate_IgpuOnlyLaptop_NoNvidia_HidesAllModes()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: false,
            isDdsAvailable: false,
            ddsStatus: null,
            wasDdsSupported: null,
            nvidiaDisplayDisabled: null);

        Assert.IsFalse(caps.HasAnySupportedMode);
    }

    [TestMethod]
    public void Evaluate_DdsKmdError_MarksDdsModesUnavailableWithTooltip_KeepsDgpuOnlySupported()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: true,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, false, DdsActiveMux.Unknown, 9, 0),
            wasDdsSupported: true,
            nvidiaDisplayDisabled: false);

        Assert.IsTrue(caps.Optimus.IsVisible);
        Assert.IsFalse(caps.Optimus.IsEnabled);
        Assert.AreEqual(GpuModeAvailability.Unavailable, caps.Optimus.Availability);
        Assert.Contains("driver status 9", caps.Optimus.Reason ?? string.Empty);

        Assert.AreEqual(GpuModeAvailability.Unavailable, caps.AdvancedOptimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.IgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.DgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.Auto.Availability);
    }

    [TestMethod]
    public void KnownSelectionWithPreviousDriverErrorKeepsDdsControlsUsable()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: true,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(true, true, DdsActiveMux.Optimus, 9, 0),
            wasDdsSupported: true,
            nvidiaDisplayDisabled: false);

        Assert.AreEqual(GpuModeAvailability.Supported, caps.Optimus.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.AdvancedOptimus.Availability);
        Assert.AreEqual(9u, caps.DdsKmdResponse);
    }

    [TestMethod]
    public void Evaluate_BiosDiscreteActive_EnablesAutoAndDgpuOnly_DisablesHybridModes()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: true,
            isBiosMuxSupported: true,
            isDdsAvailable: false,
            ddsStatus: null,
            wasDdsSupported: null,
            nvidiaDisplayDisabled: null);

        Assert.IsTrue(caps.Auto.IsVisible);
        Assert.IsTrue(caps.DgpuOnly.IsVisible);
        Assert.IsTrue(caps.Auto.IsEnabled);
        Assert.IsTrue(caps.DgpuOnly.IsEnabled);
        Assert.IsTrue(caps.IgpuOnly.IsVisible);
        Assert.IsTrue(caps.Optimus.IsVisible);
        Assert.IsTrue(caps.AdvancedOptimus.IsVisible);
        Assert.IsFalse(caps.IgpuOnly.IsEnabled);
        Assert.IsFalse(caps.Optimus.IsEnabled);
        Assert.IsFalse(caps.AdvancedOptimus.IsEnabled);
        Assert.AreEqual(GpuModeAvailability.Unavailable, caps.IgpuOnly.Availability);
        Assert.IsFalse(string.IsNullOrWhiteSpace(caps.IgpuOnly.Reason));
    }

    [TestMethod]
    public void Evaluate_IgpuOnlyActive_EnablesAutoAndIgpuOnly_DisablesDdsAndDgpuOnly()
    {
        var caps = GpuModeCapabilityEvaluator.Evaluate(
            isPending: false,
            isSwitchInProgress: false,
            isBiosDiscreteActive: false,
            isBiosMuxSupported: true,
            isDdsAvailable: false,
            ddsStatus: null,
            wasDdsSupported: true,
            nvidiaDisplayDisabled: true);

        Assert.IsTrue(caps.Auto.IsVisible);
        Assert.IsTrue(caps.IgpuOnly.IsVisible);
        Assert.IsTrue(caps.Auto.IsEnabled);
        Assert.IsTrue(caps.IgpuOnly.IsEnabled);
        Assert.IsTrue(caps.Optimus.IsVisible);
        Assert.IsTrue(caps.AdvancedOptimus.IsVisible);
        Assert.IsTrue(caps.DgpuOnly.IsVisible);
        Assert.IsFalse(caps.Optimus.IsEnabled);
        Assert.IsFalse(caps.AdvancedOptimus.IsEnabled);
        Assert.IsFalse(caps.DgpuOnly.IsEnabled);
        Assert.AreEqual(GpuModeAvailability.Unavailable, caps.Optimus.Availability);
        Assert.IsFalse(string.IsNullOrWhiteSpace(caps.Optimus.Reason));
    }

    [TestMethod]
    public async Task MainViewModel_RefreshGpuCapabilities_DetectsBiosMuxOnly_AndDoesNotWriteHardware()
    {
        var hw = new CapabilityProbeHardware(
            biosMuxMode: 1,
            isDdsAvailable: true,
            ddsStatus: new DdsStatus(false, false, DdsActiveMux.Unknown, 0, 0),
            nvidiaDisabled: false);

        var vm = CreateViewModel(hw);
        await vm.RefreshGpuCapabilitiesAsync();

        Assert.IsFalse(vm.IsGpuDetectionPending);
        Assert.IsTrue(vm.ShowGpuModeSection);
        Assert.IsTrue(vm.ShowAutoTile);
        Assert.IsTrue(vm.ShowBiosDiscreteGpuTile);
        Assert.IsTrue(vm.ShowDdsGpuTiles);
        Assert.IsTrue(vm.ShowIgpuOnlyTile);
        Assert.IsTrue(vm.IsAutoTileEnabled);
        Assert.IsTrue(vm.IsBiosDiscreteTileEnabled);
        Assert.IsFalse(vm.IsOptimusTileEnabled);
        Assert.IsFalse(vm.IsAdvancedOptimusTileEnabled);
        Assert.IsFalse(vm.IsIgpuOnlyTileEnabled);
        Assert.IsFalse(string.IsNullOrWhiteSpace(vm.OptimusTileTooltip));
        Assert.IsFalse(string.IsNullOrWhiteSpace(vm.IgpuOnlyTileTooltip));
        Assert.AreEqual(5, vm.GpuModeTileColumns);
        Assert.IsTrue(vm.IsGpuAutoActive);
        Assert.AreEqual("Automatic", vm.GpuMuxModeName);
        Assert.AreEqual(0, hw.SetGpuMuxModeCallCount);
        Assert.AreEqual(0, hw.DdsWrites);
    }

    [TestMethod]
    public async Task MainViewModel_RefreshGpuCapabilities_DetectsNoMuxNoDds_DisablesAllTilesWithoutHiding()
    {
        var hw = new CapabilityProbeHardware(
            biosMuxMode: null,
            isDdsAvailable: false,
            ddsStatus: null,
            nvidiaDisabled: false);

        var vm = CreateViewModel(hw);
        await vm.RefreshGpuCapabilitiesAsync();

        Assert.IsFalse(vm.IsGpuDetectionPending);
        Assert.IsTrue(vm.ShowGpuModeSection);
        Assert.IsTrue(vm.ShowAutoTile);
        Assert.IsTrue(vm.ShowIgpuOnlyTile);
        Assert.IsTrue(vm.ShowDdsGpuTiles);
        Assert.IsTrue(vm.ShowBiosDiscreteGpuTile);
        Assert.AreEqual(5, vm.GpuModeTileColumns);
        Assert.IsFalse(vm.IsAutoTileEnabled);
        Assert.IsFalse(vm.IsIgpuOnlyTileEnabled);
        Assert.IsFalse(vm.IsOptimusTileEnabled);
        Assert.IsFalse(vm.IsAdvancedOptimusTileEnabled);
        Assert.IsFalse(vm.IsBiosDiscreteTileEnabled);
        Assert.IsFalse(vm.GpuCapabilities.HasAnySupportedMode);
        Assert.IsFalse(string.IsNullOrWhiteSpace(vm.AutoTileTooltip));
        Assert.AreEqual(0, hw.SetGpuMuxModeCallCount);
        Assert.AreEqual(0, hw.DdsWrites);
    }

    private static MainViewModel CreateViewModel(IHardwareService hardware)
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_hw", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, hardware);
        typeof(MainViewModel).GetField("_activeGpuMuxMode", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, -1);
        typeof(MainViewModel).GetField("<AvailableRefreshRates>k__BackingField", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new System.Collections.ObjectModel.ObservableCollection<string>());
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);
        vm.GpuChangeConfirmer = () => false;
        return vm;
    }

    [TestMethod]
    public async Task MainViewModel_DdsFailurePreservesWindowsAdapterStateAndIgpuAvailability()
    {
        var hardware = new CapabilityProbeHardware(1, true, null, false);
        var vm = CreateViewModel(hardware);
        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.IsFalse(vm.NvidiaDisplayDisabled);
        Assert.IsTrue(vm.IsIgpuOnlyTileEnabled);

        hardware.DeviceStateUnknown = true;
        hardware.GpuAwake = false;
        await vm.RefreshDisplayAndDdsStateAsync();
        Assert.IsNull(vm.NvidiaDisplayDisabled);
        Assert.IsTrue(vm.IsIgpuOnlyTileEnabled);
        Assert.AreEqual(1, hardware.DdsStatusReads);
    }

    private sealed class CapabilityProbeHardware(
        int? biosMuxMode,
        bool isDdsAvailable,
        DdsStatus? ddsStatus,
        bool? nvidiaDisabled) : MockHardwareService, IHardwareService
    {
        public int DdsWrites { get; private set; }
        public int DdsAvailabilityReads { get; private set; }
        public int DdsStatusReads { get; private set; }
        public bool GpuAwake { get; set; } = true;
        public bool DeviceStateUnknown { get; set; }
        public new bool IsNvidiaGpuAwake() => GpuAwake;
        public new int? GetGpuMuxMode() => biosMuxMode;
        public new bool IsDdsAvailable
        {
            get { DdsAvailabilityReads++; return isDdsAvailable; }
        }
        public new bool IsDdsSupported() => ddsStatus?.IsSupported ?? false;
        public new DdsStatus? GetDdsStatus()
        {
            DdsStatusReads++;
            return ddsStatus;
        }
        public bool? ReadNvidiaDisplayDisabled() => DeviceStateUnknown ? null : nvidiaDisabled;
        public bool HasSingleNvidiaDisplayAdapter() => nvidiaDisabled.HasValue;
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            DdsWrites++;
            return (false, "unexpected write");
        }
    }
}
