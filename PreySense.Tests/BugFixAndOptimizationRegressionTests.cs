using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;
using PreySense.Overlay;

namespace PreySense.Tests;

[TestClass]
public class BugFixAndOptimizationRegressionTests
{
    [TestMethod]
    public void EtwFpsMonitor_SwitchingFromDxgiToDxgKrnlPid_RecordsFirstFrameAndSamplesFps()
    {
        using var monitor = new EtwFpsMonitor();
        long now = Stopwatch.GetTimestamp();
        long freq = Stopwatch.Frequency;

        var record = typeof(EtwFpsMonitor).GetMethod("RecordPresentTimestamp", BindingFlags.Instance | BindingFlags.NonPublic)!;

        // First PID (100) uses DXGI present events
        monitor.TargetPid = 100;
        record.Invoke(monitor, [100, true, now - freq / 2]);
        record.Invoke(monitor, [100, true, now - freq / 4]);
        Assert.IsTrue(double.IsFinite(monitor.SampleFps()));

        // Switch to second PID (200) which only emits DxgKrnl flip events (e.g. Vulkan)
        monitor.TargetPid = 200;
        record.Invoke(monitor, [200, false, now - freq / 10]);
        record.Invoke(monitor, [200, false, now]);

        double fps = monitor.SampleFps();
        Assert.IsTrue(double.IsFinite(fps) && fps > 0, "DxgKrnl frames for new PID must not be ignored after a DXGI PID.");
    }

    private sealed class OneWaySource
    {
        public bool Enabled { get; set; } = true;
        public double Cutoff { get; set; } = 10;
    }

    [TestMethod]
    public void SettingSwitchRow_And_SettingSliderRow_PreserveOuterOneWayBindings()
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try
            {
                var source = new OneWaySource();

                var switchRow = new SettingSwitchRow { DataContext = source };
                BindingOperations.SetBinding(switchRow, SettingSwitchRow.IsCheckedProperty,
                    new Binding(nameof(OneWaySource.Enabled)) { Mode = BindingMode.OneWay });
                Assert.IsTrue(switchRow.IsChecked.GetValueOrDefault());

                var innerSwitch = (RectangularSwitch)switchRow.FindName("InnerSwitch")!;
                innerSwitch.SetCurrentValue(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty, false);
                Assert.IsNotNull(BindingOperations.GetBindingExpression(switchRow, SettingSwitchRow.IsCheckedProperty),
                    "Toggling InnerSwitch must not overwrite an outer OneWay binding.");

                source.Enabled = true;
                BindingOperations.GetBindingExpression(switchRow, SettingSwitchRow.IsCheckedProperty)!.UpdateTarget();
                Assert.IsTrue(switchRow.IsChecked.GetValueOrDefault());

                var sliderRow = new SettingSliderRow { DataContext = source, Minimum = 0, Maximum = 30 };
                BindingOperations.SetBinding(sliderRow, SettingSliderRow.ValueProperty,
                    new Binding(nameof(OneWaySource.Cutoff)) { Mode = BindingMode.OneWay });
                var innerSlider = (Slider)sliderRow.FindName("InnerSlider")!;
                innerSlider.SetCurrentValue(System.Windows.Controls.Primitives.RangeBase.ValueProperty, 20d);
                Assert.AreEqual(20d, sliderRow.Value, 0.001);
                Assert.IsNotNull(BindingOperations.GetBindingExpression(sliderRow, SettingSliderRow.ValueProperty),
                    "Moving InnerSlider must not overwrite an outer OneWay binding.");
            }
            catch (Exception ex) { failure = ex; }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(10)));
        if (failure is not null) throw new AssertFailedException($"OneWay binding preservation failed: {failure}", failure);
    }

    [TestMethod]
    public void PreySenseConfig_Clone_DeepCopiesAllSectionsIndependently()
    {
        var original = new PreySenseConfig();
        original.Tuning.Turbo.CpuPl1Watts = 95;
        original.Tuning.FactoryDefaults["Turbo"] = new ModeTuningConfig { CpuPl1Watts = 85 };
        original.Fans.Balanced.SoftwareCoolingPoints = [new SoftwareCoolingPoint { CpuTempC = 55, GpuTempC = 50, CoolingPercent = 35 }];
        original.Lighting.PowerModeColors["5"] = "#112233";
        original.Lighting.Devices["kbd"] = new DeviceLightingConfig
        {
            ColorHex = "#445566",
            LedColors = new Dictionary<int, string> { [0] = "#778899" }
        };
        original.Overlay.Slots.Add(new OverlaySlotConfig { CpuMetric = "Temperature", GpuMetric = "Temperature" });
        original.Games.Profiles.Add(new GameProfile { ExecutablePath = @"C:\Games\test.exe", PowerMode = 5, ApplyCpuProcessorPolicy = true, CpuPCoreMaxFrequencyMhz = 4500 });

        var clone = original.Clone();
        clone.Tuning.Turbo.CpuPl1Watts = 50;
        clone.Tuning.FactoryDefaults["Turbo"].CpuPl1Watts = 45;
        clone.Fans.Balanced.SoftwareCoolingPoints![0].CoolingPercent = 90;
        clone.Lighting.PowerModeColors["5"] = "#FFFFFF";
        clone.Lighting.Devices["kbd"].LedColors[0] = "#000000";
        clone.Overlay.Slots[0].CpuMetric = "None";
        clone.Games.Profiles[0].ApplyCpuProcessorPolicy = false;
        clone.Games.Profiles[0].CpuPCoreMaxFrequencyMhz = 3800;

        Assert.AreEqual(95, original.Tuning.Turbo.CpuPl1Watts);
        Assert.AreEqual(85, original.Tuning.FactoryDefaults["Turbo"].CpuPl1Watts);
        Assert.AreEqual(35, original.Fans.Balanced.SoftwareCoolingPoints![0].CoolingPercent);
        Assert.AreEqual("#112233", original.Lighting.PowerModeColors["5"]);
        Assert.AreEqual("#778899", original.Lighting.Devices["kbd"].LedColors[0]);
        Assert.AreNotEqual("None", original.Overlay.Slots[0].CpuMetric);
        Assert.IsTrue(original.Games.Profiles[0].ApplyCpuProcessorPolicy);
        Assert.AreEqual(4500, original.Games.Profiles[0].CpuPCoreMaxFrequencyMhz);
    }

    [TestMethod]
    public void FanStage_EnforceStrictlyIncreasing_HandlesHighClusterWithoutCollidingAt126()
    {
        int[] temps = [124, 125, 125, 126];
        FanStage.EnforceStrictlyIncreasing(temps);
        CollectionAssert.AreEqual(new[] { 123, 124, 125, 126 }, temps);
    }

    [TestMethod]
    public void ExecuteDriverTuning_ReturnsFailureResultWithoutThrowing_WhenUnavailableOrInvalid()
    {
        using var vm = new MainViewModel(new MockHardwareService());
        var execute = typeof(MainViewModel).GetMethod("ExecuteDriverTuning", BindingFlags.Instance | BindingFlags.NonPublic)!;

        // Invalid power mode -> returns failure result without throwing
        var invalidMode = (MainViewModel.DriverTuningResult)execute.Invoke(vm, [new MainViewModel.DriverTuningRequest(99, 65, 95, 28, ApplyCpuLimits: true)])!;
        Assert.IsFalse(invalidMode.Success);
        Assert.IsFalse(string.IsNullOrWhiteSpace(invalidMode.Status));

        // No CPU limits enabled -> returns failure result without throwing
        var noLimits = (MainViewModel.DriverTuningResult)execute.Invoke(vm, [new MainViewModel.DriverTuningRequest(1, 65, 95, 28, ApplyCpuLimits: false)])!;
        Assert.IsFalse(noLimits.Success);

        // Out-of-range limits -> returns failure result without throwing
        var outOfRange = (MainViewModel.DriverTuningResult)execute.Invoke(vm, [new MainViewModel.DriverTuningRequest(1, 2, 95, 28, ApplyCpuLimits: true)])!;
        Assert.IsFalse(outOfRange.Success);

        // Executor failure -> returns DriverTuningResult(false, ...) gracefully without throwing
        vm.DriverTuningExecutor = _ => new MainViewModel.DriverTuningResult(false, "Driver unavailable");
        var executorFailure = (MainViewModel.DriverTuningResult)execute.Invoke(vm, [new MainViewModel.DriverTuningRequest(1, 65, 95, 28, ApplyCpuLimits: true)])!;
        Assert.IsFalse(executorFailure.Success);
        Assert.AreEqual("Driver unavailable", executorFailure.Status);
    }

    [TestMethod]
    public void GameExecutableDedup_NormalizesCaseAndRelativePathsAgainstPrimaryExe()
    {
        string primary = GameProfileStore.NormalizeExecutablePath(@"C:\Games\Sample\..\Sample\game.exe");
        string candidate = GameProfileStore.NormalizeExecutablePath(@"c:\games\sample\GAME.EXE");
        Assert.IsTrue(string.Equals(primary, candidate, StringComparison.OrdinalIgnoreCase));
    }
}

[TestClass]
[DoNotParallelize]
public class MainViewModelPersistenceRegressionTests
{
    [TestMethod]
    public async Task FinalSessionSnapshotSupersedesAnOlderQueuedSave()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var vm = new MainViewModel(new MockHardwareService());
            var queued = typeof(MainViewModel).GetField("_sessionPersistChain", BindingFlags.Instance | BindingFlags.NonPublic)!;
            bool finalValue = vm.IsBatteryLimitEnabled;
            using var release = new ManualResetEventSlim();
            queued.SetValue(vm, Task.Run(() =>
            {
                release.Wait();
                store.Update(cfg => cfg.Battery.ChargeLimitEnabled = !finalValue);
            }));
            Task shutdown = Task.Run(vm.Dispose);
            var closed = typeof(MainViewModel).GetField("_sessionPersistenceClosed", BindingFlags.Instance | BindingFlags.NonPublic)!;
            bool entered = SpinWait.SpinUntil(() => (bool)closed.GetValue(vm)!, TimeSpan.FromSeconds(2));
            release.Set();
            await shutdown;
            Assert.IsTrue(entered);
            Assert.AreEqual(finalValue, store.Reload().Battery.ChargeLimitEnabled);
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    public async Task ToggleBatteryLimitAsync_PersistsImmediatelyToConfiguration()
    {
        var store = ConfigurationService.Instance;
        var originalBattery = store.GetCurrent().Battery.Clone();
        try
        {
            store.Update(cfg => cfg.Battery.ChargeLimitEnabled = false);
            var hw = new MockHardwareService();
            hw.SetBatteryChargeLimit(0);
            using var vm = new MainViewModel(hw);
            Assert.IsFalse(vm.IsBatteryLimitEnabled);

            await vm.ToggleBatteryLimitAsync();

            Assert.IsTrue(vm.IsBatteryLimitEnabled);
            Assert.AreEqual(80, vm.BatteryLimitPercent);
            Assert.AreEqual(1, hw.GetBatteryChargeLimit());
            vm.DrainSessionPersistence();
            Assert.IsTrue(store.Reload().Battery.ChargeLimitEnabled);
        }
        finally
        {
            store.Update(cfg => cfg.Battery = originalBattery);
        }
    }

    [TestMethod]
    public void SaveEditedGameProfile_PreservesDateAddedAndLastPlayedTimestamps()
    {
        var store = ConfigurationService.Instance;
        var originalGames = store.GetCurrent().Games.Clone();
        try
        {
            var added = new DateTimeOffset(2026, 1, 15, 10, 0, 0, TimeSpan.Zero);
            var played = new DateTimeOffset(2026, 11, 30, 22, 30, 0, TimeSpan.Zero);
            var original = new GameProfile
            {
                Id = "g-ts-test",
                DisplayName = "Timestamp Game",
                ExecutablePath = @"C:\Games\tsgame.exe",
                DateAddedUtc = added,
                LastPlayedUtc = played
            };
            var staleDraft = new GameProfile
            {
                Id = "g-ts-test",
                DisplayName = "Timestamp Game Edited",
                ExecutablePath = @"C:\Games\tsgame.exe",
                DateAddedUtc = null,
                LastPlayedUtc = null
            };

            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();
            vm.GameProfiles.Add(original);

            Assert.IsTrue(vm.SaveEditedGameProfile(original, staleDraft, out string error), error);
            var saved = vm.GameProfiles.Single(p => p.Id == "g-ts-test");
            Assert.AreEqual("Timestamp Game Edited", saved.DisplayName);
            Assert.AreEqual(added, saved.DateAddedUtc);
            Assert.AreEqual(played, saved.LastPlayedUtc);
        }
        finally
        {
            store.Update(cfg => cfg.Games = originalGames);
        }
    }

    private sealed class FailingBatteryHardwareService : MockHardwareService, IHardwareService
    {
        bool IHardwareService.SetBatteryChargeLimit(int limitMode) => false;
    }

    [TestMethod]
    public async Task ToggleBatteryLimitAsync_DoesNotMutateStateOrConfig_WhenHardwareRejects()
    {
        var store = ConfigurationService.Instance;
        var originalBattery = store.GetCurrent().Battery.Clone();
        try
        {
            store.Update(cfg => cfg.Battery.ChargeLimitEnabled = false);
            var hw = new FailingBatteryHardwareService();
            using var vm = new MainViewModel(hw);
            bool propertyNotified = false;
            vm.PropertyChanged += (_, e) =>
            {
                if (e.PropertyName == nameof(MainViewModel.IsBatteryLimitEnabled))
                    propertyNotified = true;
            };

            await vm.ToggleBatteryLimitAsync();

            Assert.IsFalse(vm.IsBatteryLimitEnabled);
            Assert.AreEqual(100, vm.BatteryLimitPercent);
            Assert.IsTrue(propertyNotified);
            vm.DrainSessionPersistence();
            Assert.IsFalse(store.Reload().Battery.ChargeLimitEnabled);
        }
        finally
        {
            store.Update(cfg => cfg.Battery = originalBattery);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void MainWindow_BatteryTelemetryCard_OpensDetailsWithoutFirmwareWattageTooltip()
    {
        string xamlPath = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "PreySense.Frontend", "MainWindow.xaml"));
        string xaml = File.ReadAllText(xamlPath);
        StringAssert.Contains(xaml, "Click=\"BatteryDetails_Click\"");
        StringAssert.Contains(xaml, "Height=\"Auto\" Click=\"BatteryDetails_Click\"");
        Assert.DoesNotContain("BatteryPowerSourceTooltip", xaml);
        Assert.DoesNotContain("ToolTip=\"{Binding BatteryStateText", xaml);
        StringAssert.Contains(xaml, "Text=\"{Binding BatteryInletText, Mode=OneWay}\"");
        Assert.DoesNotContain("Dashboard.BatteryPowerState", xaml);
    }

    private sealed class SubsetModesHardwareService : MockHardwareService, IHardwareService
    {
        IReadOnlyList<byte> IHardwareService.GetSupportedPowerModes() => [0x06, 0x01, 0x04];
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FanCurveWindow_EmptyFanSettingsCardIsCollapsed_AndProfileRowFiltersSupportedModes()
    {
        WpfTestApplication.Invoke(() =>
        {
            var hw = new SubsetModesHardwareService();
            using var vm = new MainViewModel(hw);
            var window = new PreySense.Frontend.Views.FanCurveWindow { DataContext = vm };
            try
            {
                var profileRow = (PreySense.Frontend.Controls.SettingDropdownRow)window.FindName("ProfileRow");
                var card = (System.Windows.Controls.Border)window.FindName("FanSettingsCard");
                var customMethod = (System.Windows.UIElement)window.FindName("CustomMethodRow");
                var softwarePanel = (System.Windows.UIElement)window.FindName("SoftwareCurveSettingsPanel");
                var coolBoost = (System.Windows.UIElement)window.FindName("CoolBoostSwitch");

                customMethod.Visibility = System.Windows.Visibility.Collapsed;
                softwarePanel.Visibility = System.Windows.Visibility.Collapsed;
                coolBoost.Visibility = System.Windows.Visibility.Collapsed;
                var updateVis = typeof(PreySense.Frontend.Views.FanCurveWindow)
                    .GetMethod("UpdateFanSettingsVisibility", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);
                updateVis?.Invoke(window, null);

                Assert.AreEqual(System.Windows.Visibility.Collapsed, card.Visibility);
                var items = profileRow.ItemsSource as string[];
                Assert.IsNotNull(items);
                CollectionAssert.AreEqual(new[] { "Eco", "Balanced", "Performance" }, items);
            }
            finally
            {
                window.Close();
            }
        });
    }
}
