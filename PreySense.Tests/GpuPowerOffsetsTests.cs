using PreySense.Core.Driver;

namespace PreySense.Tests;

[TestClass]
public class GpuPowerOffsetsTests
{
    [TestMethod]
    [DoNotParallelize]
    public void SavedRuntimeLimitsAreReadFreshWhileUnsavedEditsArePreserved()
    {
        string directory = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "PreySenseLimits-" + Guid.NewGuid().ToString("N"));
        System.IO.Directory.CreateDirectory(directory);
        var store = new PreySense.Core.Configuration.ConfigurationService(System.IO.Path.Combine(directory, "preysense.json"));
        try
        {
            var vm = (PreySense.Frontend.ViewModels.MainViewModel)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(PreySense.Frontend.ViewModels.MainViewModel));
            var drafts = new Dictionary<int, int?>();
            typeof(PreySense.Frontend.ViewModels.MainViewModel).GetField("_gpuRuntimeLimits", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!.SetValue(vm, drafts);
            vm.TuningConfigurationStore = store;
            store.Update(cfg =>
            {
                cfg.Tuning.Balanced.GpuRuntimeLimitWatts = 140;
            });
            Assert.AreEqual(140, vm.GpuRuntimeLimitForModeIndex(2));
            store.Update(cfg => cfg.Tuning.Balanced.GpuRuntimeLimitWatts = 145);
            Assert.AreEqual(145, vm.GpuRuntimeLimitForModeIndex(2));
            vm.StoreGpuRuntimeLimit(2, 150);
            Assert.AreEqual(150, vm.GpuRuntimeLimitForModeIndex(2));
            store.Update(cfg => cfg.Tuning.Balanced.GpuRuntimeLimitWatts = 155);
            Assert.AreEqual(150, vm.GpuRuntimeLimitForModeIndex(2), "Newly saved values must not overwrite an unsaved editor draft.");
        }
        finally
        {
            System.IO.Directory.Delete(directory, recursive: true);
        }
    }

    [TestMethod]
    public void PlatformBudgetIsIndependentOfGpuCeiling()
    {
        var value = new GpuPowerOffsets(35, 20);
        Assert.IsTrue(value.IsValid);
        Assert.AreEqual(140, value.NominalReferenceWatts(85));

    }

    [TestMethod]
    public void ByteFieldsRejectOverflowRatherThanWrapping()
    {
        Assert.IsTrue(new GpuPowerOffsets(255, 25, 255).IsValid);
        Assert.IsFalse(new GpuPowerOffsets(255, 26).IsValid);
        Assert.IsFalse(new GpuPowerOffsets(256, 15).IsValid);
        Assert.IsFalse(new GpuPowerOffsets(50, 256).IsValid);
        Assert.IsFalse(new GpuPowerOffsets(-1, 15).IsValid);
    }

    [TestMethod]
    public void LegacyProfilesRetainTheExistingSplit()
    {
        Assert.AreEqual(new GpuPowerOffsets(0, 0), GpuPowerOffsets.FromLegacyTarget(85, 85));
        Assert.AreEqual(new GpuPowerOffsets(15, 0), GpuPowerOffsets.FromLegacyTarget(100, 85));
        Assert.AreEqual(new GpuPowerOffsets(30, 15), GpuPowerOffsets.FromLegacyTarget(130, 85));
        Assert.IsTrue(GpuPowerOffsets.FromLegacyTarget(999, 85).IsValid);
    }

    [TestMethod]
    public void ModeGpuPowerControlExposesOneWattSlider()
    {
        string root = Root();
        string xaml = System.IO.File.ReadAllText(System.IO.Path.Combine(root, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        Assert.Contains("GPU Power Limit", xaml);
        Assert.Contains("SwitchApplyGpuLimits", xaml);
        Assert.Contains("BorderGpuPowerLimit", xaml);
        Assert.Contains("<controls:SettingSliderRow x:Name=\"RowGpuPowerCap\" Title=\"GPU Power Limit\"", xaml);
        Assert.DoesNotContain("RowGpuFactoryPower", xaml);
        Assert.DoesNotContain("SliderPlatformPowerOffset", xaml);
        Assert.DoesNotContain("SliderGpuDelta", xaml);
        Assert.DoesNotContain("SliderGpuDynamicBoost", xaml);
    }

    [TestMethod]
    public void OldCapsBelowFiveWattsAreClamped()
    {
        var profile = new PreySense.Core.Configuration.ModeTuningConfig { GpuPowerCapWatts = 3 };
        Assert.AreEqual(5, profile.GpuPowerCapWatts);
    }

    [TestMethod]
    public void PublishGpuPowerCapRange_NotifiesOnSameAdapterEnforcedOrCapChange()
    {
        var vm = (PreySense.Frontend.ViewModels.MainViewModel)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(PreySense.Frontend.ViewModels.MainViewModel));
        typeof(PreySense.Frontend.ViewModels.MainViewModel).GetField("_dispatcher", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!
            .SetValue(vm, System.Windows.Threading.Dispatcher.CurrentDispatcher);
        var publish = typeof(PreySense.Frontend.ViewModels.MainViewModel).GetMethod("PublishGpuPowerCapRange", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!;

        int notifications = 0;
        vm.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(PreySense.Frontend.ViewModels.MainViewModel.GpuPowerCapState))
                notifications++;
        };

        var initial = new PreySense.Gpu.GpuPowerCapState("gpu0", 140, 140000, null, false);
        var updated = new PreySense.Gpu.GpuPowerCapState("gpu0", 140, 95000, 95000, true);
        publish.Invoke(vm, [initial]);
        publish.Invoke(vm, [updated]);

        Assert.AreEqual(updated, vm.GpuPowerCapState);
        Assert.AreEqual(2, notifications);
    }

    [TestMethod]
    public void ModeSettingsWindow_SubscribesToGpuPowerCapStateChanges()
    {
        string cs = System.IO.File.ReadAllText(System.IO.Path.Combine(Root(), "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml.cs"));
        Assert.Contains("nameof(MainViewModel.GpuPowerCapState)", cs);
    }

    private static string Root()
    {
        var directory = new System.IO.DirectoryInfo(AppContext.BaseDirectory);
        while (directory is not null && !System.IO.File.Exists(System.IO.Path.Combine(directory.FullName, "PreySense.slnx")))
            directory = directory.Parent;
        return directory?.FullName ?? throw new InvalidOperationException("Solution root not found");
    }


}
