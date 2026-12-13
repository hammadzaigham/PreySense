using System.Collections.ObjectModel;
using System.Reflection;
using System.Runtime.CompilerServices;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
public class RefreshRateReadbackTests
{
    private static MainViewModel Create(DisplayHardware hardware)
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        void Set(string field, object value) => typeof(MainViewModel).GetField(field, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, value);
        Set("_hw", hardware);
        Set("_currentRefreshRate", 240);
        Set("_authoritativeCurrentRate", 240);
        Set("_authoritativeSupportedRates", new List<int> { 240, 120, 60 });
        Set("_refreshRateUiActive", true);
        Set("_dashboardDisplays", Array.Empty<DisplayTarget>());
        Set("<AvailableRefreshRates>k__BackingField", new ObservableCollection<string> { "240 Hz", "120 Hz", "60 Hz" });
        return vm;
    }

    [TestMethod]
    public async Task RejectedRequestRestoresTheActualSelection()
    {
        var vm = Create(new DisplayHardware { Accept = false });
        await vm.SetRefreshRateAsync(120);
        Assert.AreEqual(240, vm.CurrentRefreshRate);
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);
        Assert.Contains("rejected", vm.DiagnosticMessage);
    }

    [TestMethod]
    public async Task AcceptedButUnchangedHardwareIsReportedAsUnconfirmed()
    {
        var vm = Create(new DisplayHardware { Change = false });
        await vm.SetRefreshRateAsync(120);
        Assert.AreEqual(240, vm.CurrentRefreshRate);
        Assert.Contains("not confirmed", vm.DiagnosticMessage);
    }

    [TestMethod]
    public async Task ConfirmedRequestsUpdateTheLabelAndRunInOrder()
    {
        var hardware = new DisplayHardware();
        var vm = Create(hardware);
        await Task.WhenAll(vm.SetRefreshRateAsync(120), vm.SetRefreshRateAsync(60));
        CollectionAssert.AreEqual(new[] { 120, 60 }, hardware.Requests);
        Assert.AreEqual(60, vm.CurrentRefreshRate);
        Assert.AreEqual("60 Hz", vm.SelectedRefreshRateOption);
        Assert.AreEqual(60, vm.CurrentRefreshRate);
    }

    [TestMethod]
    public async Task ExceptionsDoNotLeaveAnOptimisticRefreshRate()
    {
        var vm = Create(new DisplayHardware { Throw = true });
        await vm.SetRefreshRateAsync(120);
        Assert.AreEqual(240, vm.CurrentRefreshRate);
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);
        Assert.Contains("Could not change refresh rate", vm.DiagnosticMessage);
    }

    [TestMethod]
    [DataRow(60, 1)]
    [DataRow(240, 0)]
    public async Task CachedSelectionChecksTheLiveRateBeforeSkippingAWrite(int liveRate, int expectedWrites)
    {
        var hardware = new DisplayHardware { Rate = liveRate };
        var vm = Create(hardware);
        await vm.SetRefreshRateAsync(240);
        Assert.HasCount(expectedWrites, hardware.Requests);
        Assert.AreEqual(240, hardware.Rate);
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);
    }

    [TestMethod]
    public async Task ManualPreviewCanRevertToTheActualPriorRate()
    {
        var hardware = new DisplayHardware { Rate = 60 };
        var vm = Create(hardware);
        await vm.PreviewRefreshRateAsync(120);
        Assert.IsTrue(vm.HasPendingRefreshRate);
        await vm.RevertRefreshRateAsync();
        Assert.IsFalse(vm.HasPendingRefreshRate);
        Assert.AreEqual("60 Hz", vm.SelectedRefreshRateOption);
        CollectionAssert.AreEqual(new[] { 120, 60 }, hardware.Requests);
    }

    [TestMethod]
    public async Task APreviewThatExpiresWithoutUserInputReverts()
    {
        var hardware = new DisplayHardware();
        var vm = Create(hardware);
        var completed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        vm.PropertyChanged += (_, change) =>
        {
            if (change.PropertyName == nameof(vm.HasPendingRefreshRate) && !vm.HasPendingRefreshRate)
                completed.TrySetResult();
        };
        await vm.PreviewRefreshRateAsync(120, TimeSpan.Zero);
        await completed.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.AreEqual(240, hardware.Rate);
    }

    [TestMethod]
    public async Task KeepingPreviewLeavesTheNewRate()
    {
        var hardware = new DisplayHardware();
        var vm = Create(hardware);
        await vm.PreviewRefreshRateAsync(120);
        vm.KeepRefreshRateCommand.Execute(null);
        await vm.RevertRefreshRateAsync();
        Assert.IsFalse(vm.HasPendingRefreshRate);
        Assert.AreEqual(120, hardware.Rate);
        CollectionAssert.AreEqual(new[] { 120 }, hardware.Requests);
    }

    [TestMethod]
    public async Task GracefulQuitDrainsPreviewAndRejectsLaterRateChanges()
    {
        var hardware = new DisplayHardware();
        var vm = Create(hardware);
        await vm.PreviewRefreshRateAsync(120);
        await vm.PrepareRefreshRateShutdownAsync();
        await vm.PreviewRefreshRateAsync(60);
        Assert.IsFalse(vm.HasPendingRefreshRate);
        Assert.AreEqual(240, hardware.Rate);
        CollectionAssert.AreEqual(new[] { 120, 240 }, hardware.Requests);
    }

    [TestMethod]
    public async Task RefreshOptionsRecoverAfterTemporaryPanelEnumerationFailure()
    {
        var hardware = new DisplayHardware { MissingRateReads = 2 };
        var vm = Create(hardware);
        var result = await Task.Run(vm.ReadRefreshRateOptionsWithRetry);
        CollectionAssert.AreEqual(new[] { 60, 120, 240 }, result.Rates);
        Assert.AreEqual(240, result.Current);
        Assert.AreEqual(3, hardware.RateListReads);
        Assert.HasCount(0, hardware.Requests);
    }

    [TestMethod]
    public void RebuiltOptionsNotifySelectionEvenWhenRefreshRateIsUnchanged()
    {
        var vm = Create(new DisplayHardware());
        vm.SelectedRefreshRateOption = "240 Hz";
        int notifications = 0;
        vm.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(vm.SelectedRefreshRateOption)) notifications++;
        };
        typeof(MainViewModel).GetMethod("ApplyRefreshRateOptions", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [new List<int> { 60, 240 }, 240, false]);
        CollectionAssert.AreEqual(new[] { "240 Hz", "60 Hz" }, vm.AvailableRefreshRates.ToArray());
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);
        Assert.AreEqual(1, notifications);
    }

    [TestMethod]
    public void HiddenDashboardDefersComboBoxCollectionMutationUntilShown()
    {
        var vm = Create(new DisplayHardware());
        vm.SelectedRefreshRateOption = "240 Hz";
        var apply = typeof(MainViewModel).GetMethod("ApplyRefreshRateOptions", BindingFlags.NonPublic | BindingFlags.Instance)!;

        vm.SetRefreshRateUiActive(false);
        apply.Invoke(vm, [new List<int> { 240, 120, 100 }, 240, false]);

        // Authoritative backend rate tracking updates; ComboBox-bound collection stays put while hidden.
        Assert.AreEqual(240, vm.CurrentRefreshRate);
        CollectionAssert.AreEqual(new[] { "240 Hz", "120 Hz", "60 Hz" }, vm.AvailableRefreshRates.ToArray());
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);

        vm.SetRefreshRateUiActive(true);
        CollectionAssert.AreEqual(new[] { "240 Hz", "120 Hz", "100 Hz" }, vm.AvailableRefreshRates.ToArray());
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);
    }

    [TestMethod]
    public void VisibleDashboardPreservesRefreshSelectionDuringDisplayReturn()
    {
        var vm = Create(new DisplayHardware());
        vm.SelectedRefreshRateOption = "240 Hz";
        var apply = typeof(MainViewModel).GetMethod("ApplyRefreshRateOptions", BindingFlags.NonPublic | BindingFlags.Instance)!;

        apply.Invoke(vm, [new List<int> { 240, 120, 100 }, 120, true]);

        Assert.AreEqual(120, vm.CurrentRefreshRate);
        CollectionAssert.AreEqual(new[] { "240 Hz", "120 Hz", "60 Hz" }, vm.AvailableRefreshRates.ToArray());
        Assert.AreEqual("240 Hz", vm.SelectedRefreshRateOption);

        apply.Invoke(vm, [new List<int> { 240, 144, 120, 60 }, 144, false]);

        CollectionAssert.AreEqual(new[] { "240 Hz", "144 Hz", "120 Hz", "60 Hz" }, vm.AvailableRefreshRates.ToArray());
        Assert.AreEqual("144 Hz", vm.SelectedRefreshRateOption);
    }

    [TestMethod]
    public async Task ExternalSelectionFlushesOnlyWhileVisibleAndAutoStillUsesInternalRates()
    {
        var hardware = new DisplayHardware { Rate = 60 };
        var vm = Create(hardware);
        var panel = new DisplayTarget(new("panel", 17, 1, "DISPLAY1", 17, 1), "Panel",
            true, "Intel", false, 60, [60, 240], DisplayWriteBlock.None);
        var external = new DisplayTarget(new("external", 17, 2, "DISPLAY2", 17, 2), "Monitor",
            false, "Intel", true, 120, [120, 144], DisplayWriteBlock.None);
        var targets = typeof(MainViewModel).GetField("_displayTargets", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var apply = typeof(MainViewModel).GetMethod("ApplyRefreshRateOptions", BindingFlags.NonPublic | BindingFlags.Instance)!;

        vm.SetRefreshRateUiActive(false);
        targets.SetValue(vm, new[] { external, panel });
        apply.Invoke(vm, [new List<int> { 60, 240 }, 60, false]);
        Assert.HasCount(0, vm.DashboardDisplays);
        vm.SetRefreshRateUiActive(true);
        Assert.AreSame(panel, vm.DashboardDisplay);
        vm.SelectDashboardDisplay(external);
        Assert.IsFalse(vm.ShowDashboardAutoRefresh);
        CollectionAssert.AreEqual(new[] { "144 Hz", "120 Hz" }, vm.AvailableRefreshRates.ToArray());

        var previewField = typeof(MainViewModel).GetField("_refreshRatePreview", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var preview = Activator.CreateInstance(previewField.FieldType, [120, 144, external.Binding, true]);
        previewField.SetValue(vm, preview);
        vm.HasPendingRefreshRate = true;
        typeof(MainViewModel).GetField("_isAutoRefreshRateEnabled", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, true);
        await (Task)typeof(MainViewModel).GetMethod("ApplyAutoRefreshAsync", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [true])!;
        CollectionAssert.AreEqual(new[] { 240 }, hardware.Requests);
        Assert.AreEqual("120 Hz", vm.SelectedRefreshRateOption);
        Assert.AreSame(preview, previewField.GetValue(vm));
    }

    [TestMethod]
    public async Task AutoRefreshWhileHiddenUsesAuthoritativeRatesNotFrozenUiCollection()
    {
        var hardware = new DisplayHardware { Rate = 60 };
        var vm = Create(hardware);
        var apply = typeof(MainViewModel).GetMethod("ApplyRefreshRateOptions", BindingFlags.NonPublic | BindingFlags.Instance)!;

        // UI still shows the pre-transition Intel list while authoritative rates collapse to NVIDIA's three.
        vm.SetRefreshRateUiActive(false);
        apply.Invoke(vm, [new List<int> { 240, 120, 100 }, 100, false]);
        CollectionAssert.AreEqual(new[] { "240 Hz", "120 Hz", "60 Hz" }, vm.AvailableRefreshRates.ToArray());

        typeof(MainViewModel).GetField("_isAutoRefreshRateEnabled", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, true);
        var applyAuto = (Task)typeof(MainViewModel)
            .GetMethod("ApplyAutoRefreshAsync", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [true])!;
        await applyAuto;

        Assert.Contains(240, hardware.Requests);
        Assert.DoesNotContain(60, hardware.Requests);
    }

    private sealed class DisplayHardware : MockHardwareService, IHardwareService
    {
        public bool Accept = true, Change = true, Throw;
        public int Rate = 240;
        public int MissingRateReads, RateListReads;
        public new List<int> GetSupportedRefreshRates() =>
            ++RateListReads <= MissingRateReads ? new() : new() { 60, 120, 240 };
        public List<int> Requests = new();
        public new int GetDisplayRefreshRate() => Rate;
        public new bool SetDisplayRefreshRate(int hz)
        {
            Requests.Add(hz);
            if (Throw) throw new InvalidOperationException("test rejection");
            if (Accept && Change) Rate = hz;
            return Accept;
        }
    }
}
