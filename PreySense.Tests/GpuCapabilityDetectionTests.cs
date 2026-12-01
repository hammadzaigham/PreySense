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
    public void Evaluate_DdsOnly_NoBiosMux_HidesDgpuOnly()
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
        Assert.IsFalse(caps.DgpuOnly.IsVisible);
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
    public void Evaluate_StandardOptimus_NoBiosMuxNoDds_HidesAllModes()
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
        Assert.IsFalse(caps.Auto.IsVisible);
        Assert.IsFalse(caps.IgpuOnly.IsVisible);
        Assert.IsFalse(caps.Optimus.IsVisible);
        Assert.IsFalse(caps.AdvancedOptimus.IsVisible);
        Assert.IsFalse(caps.DgpuOnly.IsVisible);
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
        Assert.AreEqual(GpuModeAvailability.Unavailable, caps.IgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.DgpuOnly.Availability);
        Assert.AreEqual(GpuModeAvailability.Supported, caps.Auto.Availability);
    }

    [TestMethod]
    public void Evaluate_BiosDiscreteActive_ShowsAutoAndDgpuOnly_HidesHybridModes()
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
        Assert.IsFalse(caps.IgpuOnly.IsVisible);
        Assert.IsFalse(caps.Optimus.IsVisible);
        Assert.IsFalse(caps.AdvancedOptimus.IsVisible);
    }

    [TestMethod]
    public void Evaluate_IgpuOnlyActive_ShowsAutoAndIgpuOnly_HidesDdsAndDgpuOnly()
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
        Assert.IsFalse(caps.Optimus.IsVisible);
        Assert.IsFalse(caps.AdvancedOptimus.IsVisible);
        Assert.IsFalse(caps.DgpuOnly.IsVisible);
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
        Assert.IsFalse(vm.ShowDdsGpuTiles);
        Assert.IsFalse(vm.ShowIgpuOnlyTile);
        Assert.AreEqual(2, vm.GpuModeTileColumns);
        Assert.IsTrue(vm.IsGpuAutoActive);
        Assert.AreEqual("Automatic", vm.GpuMuxModeName);
        Assert.AreEqual(0, hw.SetGpuMuxModeCallCount);
        Assert.AreEqual(0, hw.DdsWrites);
    }

    [TestMethod]
    public async Task MainViewModel_RefreshGpuCapabilities_DetectsNoMuxNoDds_HidesGpuModeSection()
    {
        var hw = new CapabilityProbeHardware(
            biosMuxMode: null,
            isDdsAvailable: false,
            ddsStatus: null,
            nvidiaDisabled: false);

        var vm = CreateViewModel(hw);
        await vm.RefreshGpuCapabilitiesAsync();

        Assert.IsFalse(vm.IsGpuDetectionPending);
        Assert.IsFalse(vm.ShowGpuModeSection);
        Assert.IsFalse(vm.ShowAutoTile);
        Assert.IsFalse(vm.ShowIgpuOnlyTile);
        Assert.IsFalse(vm.ShowDdsGpuTiles);
        Assert.IsFalse(vm.ShowBiosDiscreteGpuTile);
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

    private sealed class CapabilityProbeHardware(
        int? biosMuxMode,
        bool isDdsAvailable,
        DdsStatus? ddsStatus,
        bool? nvidiaDisabled) : MockHardwareService, IHardwareService
    {
        public int DdsWrites { get; private set; }
        public new int? GetGpuMuxMode() => biosMuxMode;
        public new bool IsDdsAvailable => isDdsAvailable;
        public new bool IsDdsSupported() => ddsStatus?.IsSupported ?? false;
        public new DdsStatus? GetDdsStatus() => ddsStatus;
        public bool? ReadNvidiaDisplayDisabled() => nvidiaDisabled;
        public new (bool Success, string Message) SetDdsMode(DdsDisplayMode mode)
        {
            DdsWrites++;
            return (false, "unexpected write");
        }
    }
}
