using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Reflection;
using System.Runtime.CompilerServices;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
public sealed class DisplayTargetingBaselineTests
{
    [TestMethod]
    public void ExplicitBindingRejectsDisconnectedReassignedAndSharedRoutes()
    {
        var external = new DisplayManager.PanelRoute(@"\\.\DISPLAY2", 10, 10, "external")
        {
            SourceAdapter = 17, SourceId = 2, TargetAdapter = 17, TargetId = 8, TargetAvailable = true
        };
        var binding = new DisplayRouteBinding("external", 17, 2, @"\\.\DISPLAY2", 17, 8);

        Assert.IsTrue(DisplayManager.IsExclusiveBinding([external], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { DevicePath = "replacement" }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { Source = @"\\.\DISPLAY1" }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { TargetAvailable = false }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external, external with
        {
            Source = @"\\.\DISPLAY3", DevicePath = null, TargetId = 9
        }], binding));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void InternalPolicySelectsPanelRegardlessOfActivePathOrder(bool externalFirst)
    {
        var panel = new DisplayManager.PanelRoute(@"\\.\DISPLAY2", 11, 11, "internal-panel");
        var external = new DisplayManager.PanelRoute(@"\\.\DISPLAY1", 5, 5, "external-monitor");
        DisplayManager.PanelRoute[] active = externalFirst ? [external, panel] : [panel, external];
        string? knownPanel = null;

        Assert.AreEqual(panel.Source, DisplayManager.SelectInternalSource(active, ref knownPanel));
        Assert.AreEqual(panel.DevicePath, knownPanel);
    }

    [TestMethod]
    public void InternalPolicyDoesNotFollowSourceNameWhenReassignedToExternalMonitor()
    {
        const string reusedSource = @"\\.\DISPLAY1";
        var panel = new DisplayManager.PanelRoute(reusedSource, 11, 11, "internal-panel");
        var external = new DisplayManager.PanelRoute(reusedSource, 10, 10, "external-monitor");
        string? knownPanel = null;

        Assert.AreEqual(reusedSource, DisplayManager.SelectInternalSource([panel], ref knownPanel));
        Assert.IsNull(DisplayManager.SelectInternalSource([external], ref knownPanel));
    }

    [TestMethod]
    public void InternalPolicyRefusesSharedSourceEvenWhenOtherTargetHasNoIdentity()
    {
        var panel = new DisplayManager.PanelRoute(@"\\.\DISPLAY1", 11, 11, "internal-panel");
        var unidentifiedClone = new DisplayManager.PanelRoute(@"\\.\display1", 5, 5, null);
        string? knownPanel = null;

        Assert.IsNull(DisplayManager.SelectInternalSource([panel, unidentifiedClone], ref knownPanel));
    }

    private static DisplayTarget MakeTarget(string path, string name, bool isInternal, string gpu, int currentRate, params int[] rates) =>
        new(new DisplayRouteBinding(path, 1, 1, isInternal ? @"\\.\DISPLAY1" : @"\\.\DISPLAY2", 1, isInternal ? 1u : 2u),
            name, isInternal, gpu, isInternal, currentRate, new ReadOnlyCollection<int>(new List<int>(rates)), DisplayWriteBlock.None);

    private static MainViewModel CreateViewModel()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        void Set(string field, object value) => typeof(MainViewModel).GetField(field, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, value);
        Set("_authoritativeSupportedRates", new List<int> { 240, 120, 60 });
        Set("_authoritativeCurrentRate", 240);
        Set("_dashboardDisplays", Array.Empty<DisplayTarget>());
        Set("<AvailableRefreshRates>k__BackingField", new ObservableCollection<string>());
        return vm;
    }

    [TestMethod]
    public void DashboardReusesOnlyACompleteUnambiguousPanelReading()
    {
        var panel = MakeTarget("internal", "Built-in", true, "Intel", 240, 60, 240);
        var monitor = MakeTarget("external", "Monitor", false, "NVIDIA", 144, 60, 144);
        Assert.AreSame(panel, MainViewModel.VerifiedPanelSnapshot([monitor, panel]));
        Assert.IsNull(MainViewModel.VerifiedPanelSnapshot([monitor]));
        Assert.IsNull(MainViewModel.VerifiedPanelSnapshot([panel, panel]));
        Assert.IsNull(MainViewModel.VerifiedPanelSnapshot([panel with { WriteBlock = DisplayWriteBlock.SharedSource }]));
        Assert.IsNull(MainViewModel.VerifiedPanelSnapshot([panel with { Binding = null }]));
        Assert.IsNull(MainViewModel.VerifiedPanelSnapshot([panel with { CurrentRate = 120 }]));
    }

    [TestMethod]
    public void StructurallyIdenticalSnapshotsPreserveCollectionAndSelectionInstances()
    {
        var vm = CreateViewModel();
        vm.SetRefreshRateUiActive(true);

        var snap1 = new[]
        {
            MakeTarget("internal-path", "Built-In Display", true, "Intel(R) Graphics", 240, 240, 120, 60),
            MakeTarget("external-path", "LG UltraGear", false, "NVIDIA RTX 5070 Ti", 144, 144, 120, 60)
        };
        vm.ApplyDisplayTargetsSnapshot(snap1);

        var initialCollection = vm.DashboardDisplays;
        var initialSelection = vm.DashboardDisplay;
        Assert.IsTrue(vm.ShowDashboardDisplaySelector);
        Assert.IsNotNull(initialSelection);

        int collectionChanges = 0;
        int selectionChanges = 0;
        vm.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(vm.DashboardDisplays)) collectionChanges++;
            if (args.PropertyName == nameof(vm.DashboardDisplay)) selectionChanges++;
        };

        var snap2 = new[]
        {
            MakeTarget("internal-path", "Built-In Display", true, "Intel(R) Graphics", 240, 240, 120, 60),
            MakeTarget("external-path", "LG UltraGear", false, "NVIDIA RTX 5070 Ti", 144, 144, 120, 60)
        };
        vm.ApplyDisplayTargetsSnapshot(snap2);

        Assert.AreSame(initialCollection, vm.DashboardDisplays);
        Assert.AreSame(initialSelection, vm.DashboardDisplay);
        Assert.AreEqual(0, collectionChanges);
        Assert.AreEqual(0, selectionChanges);
    }

    [TestMethod]
    public void SingleDisplayOperationLeavesSelectorEmptyAndResolvesActiveTarget()
    {
        var vm = CreateViewModel();
        vm.SetRefreshRateUiActive(true);

        var single = new[] { MakeTarget("internal-path", "Built-In Display", true, "Intel(R) Graphics", 240, 240, 120, 60) };
        vm.ApplyDisplayTargetsSnapshot(single);

        Assert.IsFalse(vm.ShowDashboardDisplaySelector);
        Assert.HasCount(0, vm.DashboardDisplays);
        Assert.IsNull(vm.DashboardDisplay);
        Assert.AreEqual("Intel(R) Graphics", vm.DashboardDisplayGpu);
        Assert.IsNotNull(vm.ActiveDisplayTarget);
        Assert.IsTrue(vm.ActiveDisplayTarget.IsInternal);
    }

    [TestMethod]
    public void HiddenDashboardDefersSelectorUpdatesAndAppliesLatestOnReopen()
    {
        var vm = CreateViewModel();
        vm.SetRefreshRateUiActive(true);

        var multi = new[]
        {
            MakeTarget("internal-path", "Built-In Display", true, "Intel(R) Graphics", 240, 240, 120, 60),
            MakeTarget("external-path", "LG UltraGear", false, "NVIDIA RTX 5070 Ti", 144, 144, 120, 60)
        };
        vm.ApplyDisplayTargetsSnapshot(multi);
        Assert.HasCount(2, vm.DashboardDisplays);

        int hiddenMutations = 0;
        vm.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is nameof(vm.DashboardDisplays) or nameof(vm.DashboardDisplay) or nameof(vm.ShowDashboardDisplaySelector))
                hiddenMutations++;
        };

        vm.SetRefreshRateUiActive(false);

        var singleDuringGame = new[] { MakeTarget("internal-path", "Built-In Display", true, "NVIDIA RTX 5070 Ti", 240, 240, 120, 100) };
        vm.ApplyDisplayTargetsSnapshot(singleDuringGame);
        var returnedToIntel = new[]
        {
            MakeTarget("internal-path", "Built-In Display", true, "Intel(R) Graphics", 240, 240, 120, 60),
            MakeTarget("external-path", "Dell Monitor", false, "NVIDIA RTX 5070 Ti", 120, 120, 60)
        };
        vm.ApplyDisplayTargetsSnapshot(returnedToIntel);

        Assert.AreEqual(0, hiddenMutations);

        vm.SetRefreshRateUiActive(true);
        Assert.IsTrue(vm.ShowDashboardDisplaySelector);
        Assert.AreEqual("Dell Monitor", vm.DashboardDisplays[1].Name);
        Assert.AreEqual("Intel(R) Graphics", vm.DashboardDisplayGpu);

        vm.SetRefreshRateUiActive(false);
        vm.ApplyDisplayTargetsSnapshot(singleDuringGame);
        vm.SetRefreshRateUiActive(true);
        Assert.IsFalse(vm.ShowDashboardDisplaySelector);
        Assert.HasCount(0, vm.DashboardDisplays);
        Assert.IsNull(vm.DashboardDisplay);
    }
}
