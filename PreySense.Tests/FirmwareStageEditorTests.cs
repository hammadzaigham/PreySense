using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;
using PreySense.Core.Services;

namespace PreySense.Tests;

[TestClass]
public class FirmwareStageEditorTests
{
    [TestMethod]
    [TestCategory("UI")]
    public void SoftwareEditor_PreservesSeparateDemandsButOnlyDisplaysRpmGraphs()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
                var profile = FanCurveProfile.CreateDefault(1);
                profile.ControlMode = FanControlMode.Custom;
                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((ToggleButton)window.FindName("CustomOption")).IsChecked = true;
                SetField(window, "_loading", false);
                InvokePrivate(window, "SyncCurve");
                var graph = (WpfFanCurveControl)window.FindName("Curve");
                var tabs = (LabeledTabSwitcher)window.FindName("FanTabs");
                graph.SelectedIndex = 1;
                tabs.SelectedIndex = 1;
                Assert.AreEqual(1, graph.SelectedIndex);
                Assert.IsNotNull(profile.SoftwareCoolingPoints);

                Assert.IsNull(window.FindName("RowDuty"));
                graph.Values[1] = graph.Values[1] == 70 ? 71 : 70;
                int level = graph.Values[1];
                InvokePrivate(window, "OnCurveEdited");
                Assert.IsNotNull(profile.SoftwareCoolingPoints);
                Assert.AreEqual(level, profile.SoftwareCoolingPoints[1].Demand(true));
                Assert.AreNotEqual(level, profile.SoftwareCoolingPoints[1].Demand(false));
                tabs.SelectedIndex = 0;
                Assert.AreEqual(1, graph.SelectedIndex);
                Assert.AreNotEqual(level, graph.Values[1]);

                Assert.AreEqual(Visibility.Collapsed, ((FrameworkElement)window.FindName("CurveEditor")).Visibility);
                graph.UseRpmMode = true;
                graph.RenderAbsoluteRpm = true;
                graph.MaximumRpm = 6400;
                graph.Temperatures = [20, 47, 80];
                graph.Values = [1100, 1165, 4200];
                InvokePrivate(window, "UpdateEditor");
                RenderEditor((FrameworkElement)window.FindName("CurveEditor"), "software-absolute");
            }
            finally { window.Close(); }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void UnknownFanTable_UsesIndependentFixedSlidersAndCapturesFinalDraft()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var vm = new MainViewModel(new MockHardwareService());
            SetField(vm, "_manualFanBoost", true);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var profile = new FanCurveProfile { ControlMode = FanControlMode.Custom };
                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((RadioButton)window.FindName("CustomOption")).IsChecked = true;
                ((SettingDropdownRow)window.FindName("ProfileRow")).SelectedItem = ProfileManager.ModeToProfileName(1);
                SetField(window, "_loading", false);
                InvokePrivate(window, "SyncCurve");
                Assert.AreEqual(Visibility.Visible, ((FrameworkElement)window.FindName("ManualBoostEditor")).Visibility);
                foreach (string name in new[] { "CurveEditor", "FanTabs", "SoftwareCurveSettingsPanel" })
                    Assert.AreEqual(Visibility.Collapsed, ((FrameworkElement)window.FindName(name)).Visibility);

                var cpu = (SettingSliderRow)window.FindName("CpuBoost");
                var gpu = (SettingSliderRow)window.FindName("GpuBoost");
                var inner = (Slider)cpu.FindName("InnerSlider");
                foreach (var slider in new[] { inner, (Slider)gpu.FindName("InnerSlider") })
                {
                    Assert.AreSame(slider.FindResource(typeof(Slider)), slider.Style);
                    Assert.IsTrue(SliderDebounce.GetEnabled(slider));
                }
                SetField(window, "_loading", true);
                gpu.Value = 45;
                SetField(window, "_loading", false);
                foreach (int next in new[] { 5, 70, 30 })
                {
                    double previous = cpu.Value;
                    inner.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(previous, next, SliderDebounce.DraftValueChangedEvent));
                    SliderDebounce.QueueChange(inner, previous, next);
                    Assert.AreEqual($"{next}%", ((TextBlock)cpu.FindName("ValueTextBlock")).Text);
                    Assert.AreEqual("45%", ((TextBlock)gpu.FindName("ValueTextBlock")).Text);
                }
                Assert.AreEqual(30d, cpu.Value);
                Assert.IsNull(profile.WmiCpuBoostPercent);
                SliderDebounce.Flush(inner);
                Assert.AreEqual(30, profile.WmiCpuBoostPercent);
                Assert.AreEqual(45, profile.WmiGpuBoostPercent);
                Assert.AreEqual("30%", ((TextBlock)cpu.FindName("ValueTextBlock")).Text);
                if (Environment.GetEnvironmentVariable("PREYSENSE_FAN_EDITOR_CAPTURE") is { Length: > 0 })
                {
                    var originalTheme = ThemeManager.CurrentTheme;
                    try
                    {
                        ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                        RenderEditor((FrameworkElement)window.Content, "manual-boost", 560);
                        Assert.AreEqual("30%", ((TextBlock)cpu.FindName("ValueTextBlock")).Text);
                    }
                    finally { ThemeManager.Apply(originalTheme, persist: false); }
                }
            }
            finally { window.Close(); vm.Dispose(); }
        });
    }

    private sealed class FactoryBoostHardware : MockHardwareService, IHardwareService
    {
        public bool IsDirectEcBoostSupported => true;
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    [DataRow("factory-boost")]
    [DataRow("rom-boost")]
    [DataRow("clubman-boost")]
    public void SoftwareFactoryBoost_RespectsFactoryFloorAndSeparateTargets(string capture)
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            bool rom = capture != "factory-boost";
            var identity = capture switch
            {
                "rom-boost" => new FanReferenceIdentity("Predator PHN16-72", "V1.20", "1.15") { BoardProduct = "EQE_RTX" },
                "clubman-boost" => new FanReferenceIdentity("Predator PT314-51s", "V1.11", "1.08") { BoardProduct = "Clubman_TLM" },
                _ => new FanReferenceIdentity("Predator PH16-72", "V1.11", "1.05") { BoardProduct = "eTron_RTX" }
            };
            var vm = new MainViewModel(new FactoryBoostHardware { FanReferenceIdentity = identity, DirectEcFanTableVariant = 0 });
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(identity, directEcVariantBit: 0));
            SetField(vm, "_romBoost", rom);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var factory = vm.TryGetFactoryFanTable(1);
                var profile = FanCurveProfile.CreateDefault(1, factory);
                profile.RomCurve = capture switch
                {
                    "rom-boost" => CompalFanCurve.ForNeo(1, false),
                    "clubman-boost" => CompalFanCurve.ForClubman(1),
                    _ => null
                };
                IFanBoostReference reference = (IFanBoostReference?)profile.RomCurve ?? factory!;
                profile.ControlMode = FanControlMode.Custom;
                profile.SoftwareCoolingPoints = [.. new[] { 30, 45, 55, 65, 75, 85, 95 }
                    .Select((temp, i) => new SoftwareCoolingPoint { CpuTempC = temp, GpuTempC = temp,
                        CoolingPercent = new[] { 0, 20, 20, 30, 50, 80, 100 }[i] })];
                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((RadioButton)window.FindName("CustomOption")).IsChecked = true;
                ((SettingDropdownRow)window.FindName("ProfileRow")).SelectedItem = ProfileManager.ModeToProfileName(1);
                InvokePrivate(window, "SyncSoftwareCurveSettings");
                SetField(window, "_loading", false);
                InvokePrivate(window, "SyncCurve");
                var graph = (WpfFanCurveControl)window.FindName("Curve");
                Assert.AreEqual(Visibility.Visible, ((FrameworkElement)window.FindName("CurveEditor")).Visibility);
                Assert.AreEqual(Visibility.Collapsed, ((FrameworkElement)window.FindName("CustomMethodRow")).Visibility);
                Assert.IsTrue(graph.UseRpmMode);
                Assert.IsTrue(graph.RestrictBelowFactory);
                graph.SelectedIndex = 4;
                graph.SetPointValue(4, -100);
                InvokePrivate(window, "OnCurveEdited");
                var point = profile.SoftwareCoolingPoints[4];
                Assert.AreEqual(0, point.Demand(false));
                Assert.AreEqual(50, point.Demand(true));
                graph.SetPointValue(4, reference.EstimateTargetRpmAtTemperature(75, 60, false));
                InvokePrivate(window, "OnCurveEdited");
                Assert.AreEqual(60, point.Demand(false));
                Assert.AreEqual(50, point.Demand(true));
                for (int t = 0; t <= 100; t++)
                    Assert.IsGreaterThanOrEqualTo(reference.EstimateTargetRpmAtTemperature(t, 0, false), graph.RpmEvaluator!(t));
                if (Environment.GetEnvironmentVariable("PREYSENSE_FAN_EDITOR_CAPTURE") is { Length: > 0 })
                {
                    ((Expander)((Border)window.FindName("FanSettingsCard")).Child).IsExpanded = true;
                    var originalTheme = ThemeManager.CurrentTheme;
                    try
                    {
                        ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);
                        RenderEditor((FrameworkElement)window.Content, capture, 560);
                    }
                    finally { ThemeManager.Apply(originalTheme, persist: false); }
                }
            }
            finally { window.Close(); vm.Dispose(); }
        });
    }

    private static void RenderEditor(FrameworkElement editor, string name, int width = 500)
    {
        editor.Measure(new Size(width, double.PositiveInfinity));
        editor.Arrange(new Rect(0, 0, width, editor.DesiredSize.Height));
        editor.UpdateLayout();
        int height = (int)Math.Ceiling(editor.ActualHeight);
        Assert.IsGreaterThanOrEqualTo(360, height);
        var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
            width, height, 96, 96, System.Windows.Media.PixelFormats.Pbgra32);
        bitmap.Render(editor);
        if (Environment.GetEnvironmentVariable("PREYSENSE_FAN_EDITOR_CAPTURE") is { Length: > 0 } folder)
        {
            var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
            encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
            using var output = System.IO.File.Create(System.IO.Path.Combine(folder, name + ".png"));
            encoder.Save(output);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void CompassFactoryPreviewShowsReadOnlyFanCurvesAndKeepsTheEditorIndependent()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
                var card = (Border)window.FindName("CompassReferenceCard");
                var table = (SettingDropdownRow)window.FindName("CompassTableRow");
                var sensor = (LabeledTabSwitcher)window.FindName("CompassFanTabs");
                var preview = (WpfFanCurveControl)window.FindName("CompassReferenceCurve");
                var editor = (WpfFanCurveControl)window.FindName("Curve");
                Assert.IsFalse(window.UpdateCompassReference(new("Predator PHN16S-71", "V1.20", "1.05")));
                Assert.AreEqual(Visibility.Collapsed, card.Visibility);
                Assert.IsTrue(window.UpdateCompassReference(new("Predator PHN16-71", "V1.20", "1.05")));
                Assert.AreEqual(Visibility.Visible, card.Visibility);
                Assert.AreEqual(5, table.Items.Count);
                CollectionAssert.AreEqual(
                    ProfileManager.SourceProfileNames.Select(LocalizationService.Get).ToArray(),
                    table.Items.Cast<string>().ToArray());
                Assert.AreEqual(15, preview.FactoryTemperatures[0]);
                Assert.IsFalse(preview.IsHitTestVisible);
                Assert.IsFalse(editor.UseRpmMode);

                table.ComboBox.SelectedIndex = ProfileManager.SourceProfileIndex(0x04);
                sensor.SelectedIndex = 1;
                Assert.AreEqual(82, preview.FactoryTemperatures[^1]);
                Assert.AreEqual(4500, preview.FactoryRpms[^1]);
                Assert.IsEmpty(editor.FactoryRpms);

                ((Expander)card.Child).IsExpanded = true;
                card.Measure(new Size(500, 500));
                card.Arrange(new Rect(new Point(), card.DesiredSize));
                var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
                    500, 500, 96, 96, System.Windows.Media.PixelFormats.Pbgra32);
                bitmap.Render(card);
                Assert.AreEqual(200d, preview.ActualHeight);
            }
            finally { window.Close(); }
        });
    }

    [TestMethod]
    public void ResetTable_EncodesOriginalFactoryBytesExactly()
    {
        foreach (var factory in FactoryFanReference.AllTables)
        {
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
            Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
            CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(factory), encoded);
        }
    }

    [TestMethod]
    public void InsertStage_InterpolatesOneEntryAndPreservesExistingStages()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[0].CpuRiseC = 60;
        stages[0].GpuRiseC = 54;
        stages[1].CpuRiseC = 70;
        stages[1].GpuRiseC = 62;
        stages[1].CpuTargetRpm = 1800;
        stages[1].GpuTargetRpm = 1850;
        stages[2].CpuTargetRpm = 2350;
        stages[2].GpuTargetRpm = 2350;
        var later = stages[2];

        Assert.AreEqual(2, FanCurveWindow.InsertNativeStage(stages, factory, false, 65, 3, 4));
        Assert.HasCount(11, stages);
        Assert.AreEqual((65, 58), (stages[1].CpuRiseC, stages[1].GpuRiseC));
        Assert.AreEqual((70, 62), (stages[2].CpuRiseC, stages[2].GpuRiseC));
        Assert.AreEqual((2075, 2100), (stages[2].CpuTargetRpm, stages[2].GpuTargetRpm));
        Assert.AreEqual((62, 55, 4), (stages[2].CpuFallC, stages[2].GpuFallC, stages[2].TransitionCounter));
        Assert.AreSame(later, stages[3]);

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(factory)[^11..], encoded[^11..]);
    }

    [TestMethod]
    public void InsertStage_AtCapacityLeavesAllRowsIntact()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        for (int index = 0; index < 10; index++)
            stages[index].CpuRiseC = stages[index].GpuRiseC = 40 + index * 5;
        var original = stages.ToArray();

        Assert.AreEqual(-1, FanCurveWindow.InsertNativeStage(stages, factory, true, 43, 3, 255));
        CollectionAssert.AreEqual(original, stages.ToArray());
    }

    [TestMethod]
    public void LinkedTargets_StopTogetherAndKeepTheFactoryDifference()
    {
        Assert.AreEqual((6350, 6400), FanCurveWindow.NativeTargetsForLevel(100, 6350, 6400));
        Assert.AreEqual((0, 50), FanCurveWindow.NativeTargetsForLevel(0, 6800, 6400, 0, 50));
        Assert.AreEqual((1800, 2200), FanCurveWindow.NativeTargetsForLevel(50, 3600, 4400));
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FanCurveWindow_FirmwareMode_OmitsGlobalHysteresisSlider()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
                Assert.IsNull(window.FindName("NativeCurveSettingsPanel"),
                    "Firmware mode must not expose a global settings panel.");
                Assert.IsNull(window.FindName("NativeGlobalHystSlider"),
                    "Global Firmware Temperature Hysteresis slider must be removed.");
                var softwarePanel = window.FindName("SoftwareCurveSettingsPanel") as StackPanel;
                var softwareSlider = window.FindName("HysteresisSlider") as Slider;
                var responseSlider = window.FindName("FanResponseSlider") as Slider;
                var delaySlider = window.FindName("DecreaseDelaySlider") as Slider;
                var linkedToggle = window.FindName("NativeLinkedTargets") as ToggleButton;

                Assert.IsNotNull(softwarePanel);
                Assert.IsNotNull(softwareSlider);
                Assert.IsNotNull(responseSlider);
                Assert.IsNull(delaySlider, "Software Fan Speed Decrease Delay slider must be removed.");
                Assert.IsNull(linkedToggle);
                Assert.IsTrue(IsLogicalDescendant(softwareSlider, softwarePanel));
                Assert.IsTrue(IsLogicalDescendant(responseSlider, softwarePanel));
                Assert.AreEqual(0d, softwareSlider.Minimum);
                Assert.AreEqual(5d, softwareSlider.Maximum);
                Assert.AreEqual(0d, responseSlider.Minimum);
                Assert.AreEqual(2d, responseSlider.Maximum);
                Assert.AreEqual(1d, responseSlider.Value);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeEcStageEditorWindow_TransitionDelaySlider_EncodesDecodesAndUpdatesDelayColumn()
    {
        Assert.AreEqual(0, NativeEcStageEditorWindow.DecodeDelaySeconds(0));
        Assert.AreEqual(0, NativeEcStageEditorWindow.DecodeDelaySeconds(255));
        Assert.AreEqual(1, NativeEcStageEditorWindow.DecodeDelaySeconds(1));
        Assert.AreEqual(254, NativeEcStageEditorWindow.DecodeDelaySeconds(254));
        Assert.AreEqual(0xFF, NativeEcStageEditorWindow.EncodeDelayCounter(0));
        Assert.AreEqual(1, NativeEcStageEditorWindow.EncodeDelayCounter(1));
        Assert.AreEqual(254, NativeEcStageEditorWindow.EncodeDelayCounter(254));

        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var factory = FactoryFanReference.GetTable(1);
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
            stages[0].TransitionCounter = 255;
            stages[1].TransitionCounter = 12;

            var window = new NativeEcStageEditorWindow(stages, factory);
            try
            {
                window.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));

                var slider = window.FindName("NativeTransitionDelaySlider") as Slider;
                var delayText = window.FindName("NativeTransitionDelayText") as TextBlock;
                var stageList = window.FindName("NativeStageList") as ListBox;

                Assert.IsNotNull(slider);
                Assert.IsNotNull(delayText);
                Assert.IsNotNull(stageList);

                Assert.AreEqual(0d, slider.Minimum);
                Assert.AreEqual(254d, slider.Maximum);
                Assert.AreEqual(0d, slider.Value);
                Assert.AreEqual(LocalizationService.Get("Off"), delayText.Text);
                Assert.AreEqual(LocalizationService.Get("Off"), GetRowCounterText(stageList, 0));
                Assert.AreEqual("12s", GetRowCounterText(stageList, 1));

                slider.Value = 15;
                Assert.AreEqual("15s", delayText.Text);
                Assert.AreEqual("15s", GetRowCounterText(stageList, 0));

                slider.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(
                    15d, 42d, SliderDebounce.DraftValueChangedEvent));
                Assert.AreEqual("42s", delayText.Text);
                Assert.AreEqual("42s", GetRowCounterText(stageList, 0));

                var internalStages = (List<NativeEcStageConfig>)typeof(NativeEcStageEditorWindow)
                    .GetField("_stages", BindingFlags.NonPublic | BindingFlags.Instance)!
                    .GetValue(window)!;
                Assert.AreEqual(15, internalStages[0].TransitionCounter,
                    "Draft drag updates must refresh UI immediately without committing the stage value early.");

                slider.Value = 0;
                Assert.AreEqual(LocalizationService.Get("Off"), delayText.Text);
                Assert.AreEqual(LocalizationService.Get("Off"), GetRowCounterText(stageList, 0));
                Assert.AreEqual(255, internalStages[0].TransitionCounter);
            }
            finally
            {
                window.Close();
            }
        });
    }

    private static bool IsLogicalDescendant(DependencyObject child, DependencyObject ancestor)
    {
        for (DependencyObject? current = child; current is not null; current = LogicalTreeHelper.GetParent(current))
        {
            if (ReferenceEquals(current, ancestor))
                return true;
        }
        return false;
    }

    private static T? FindLogicalAncestor<T>(DependencyObject child) where T : DependencyObject
    {
        for (DependencyObject? current = LogicalTreeHelper.GetParent(child); current is not null; current = LogicalTreeHelper.GetParent(current))
        {
            if (current is T match)
                return match;
        }
        return null;
    }

    private static string? GetRowCounterText(ListBox stageList, int index)
    {
        var items = stageList.ItemsSource as Array;
        Assert.IsNotNull(items);
        object item = items.GetValue(index)!;
        return item.GetType().GetProperty("CounterText")!.GetValue(item) as string;
    }

    [TestMethod]
    public void NativePlot_PreservesDistinctCpuAndGpuTemperatures()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[0].CpuRiseC = 58;
        stages[0].GpuRiseC = 51;
        stages[1].CpuRiseC = 68;
        stages[1].GpuRiseC = FactoryFanReference.DisabledTransitionCelsius;

        var points = FanCurveWindow.NativePlot(stages, factory);

        Assert.AreEqual(0, points[0].Stage);
        Assert.AreEqual(-1, points[0].CpuTemperature);
        Assert.IsTrue(points[0].IsLeadIn);
        Assert.AreEqual(1, points[1].Stage);
        Assert.AreEqual(58, points[1].CpuTemperature);
        Assert.AreEqual(51, points[1].EffectiveGpuTemperature);
        Assert.AreEqual(2, points[2].Stage);
        Assert.AreEqual(68, points[2].CpuTemperature);
        Assert.AreEqual(-1, points[2].EffectiveGpuTemperature);
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_MouseDrag_UsesSelectedFanChannel()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var graph = new NativeFanStageGraph { Width = 480, Height = 260 };
            graph.Measure(new Size(480, 260));
            graph.Arrange(new Rect(0, 0, 480, 260));

            NativeFanPlotPoint[] stages =
            [
                new(-1, -1, 1600, 1600),
                new(1, 55, 2200, 2600, 48),
                new(2, 75, 3600, 3600, 75)
            ];
            graph.Update(stages, stages, maximumRpm: 6800, selected: 1);

            (int Stage, int Temp, bool Gpu, int CpuRpm, int GpuRpm, int Delta)? lastDrag = null;
            graph.StageDragged += (s, t, g, c, gp, d) => lastDrag = (s, t, g, c, gp, d);

            // Click and drag GPU point (at 48°C, 2600 RPM) without Shift
            graph.IsGpu = true;
            Point gpuPos = graph.Position(stages[1], gpu: true);
            Assert.IsTrue(graph.BeginDragAt(gpuPos));
            Assert.IsTrue(graph.MoveDragTo(new Point(gpuPos.X + 20, gpuPos.Y - 30)));
            graph.EndDrag();
            Assert.IsNotNull(lastDrag);
            Assert.AreEqual(1, lastDrag.Value.Stage);
            Assert.IsTrue(lastDrag.Value.Gpu);
            Assert.IsGreaterThan(48, lastDrag.Value.Temp);
            Assert.IsLessThan(55, lastDrag.Value.Temp); // relative to GpuTemperature (48), not CpuTemperature (55)
            Assert.IsGreaterThan(0, lastDrag.Value.Delta);

            // Click and drag CPU point (at 55°C, 2200 RPM) without Shift
            lastDrag = null;
            graph.IsGpu = false;
            Point cpuPos = graph.Position(stages[1], gpu: false);
            Assert.IsTrue(graph.BeginDragAt(cpuPos));
            Assert.IsTrue(graph.MoveDragTo(new Point(cpuPos.X - 30, cpuPos.Y + 25)));
            graph.EndDrag();
            Assert.IsNotNull(lastDrag);
            Assert.AreEqual(1, lastDrag.Value.Stage);
            Assert.IsFalse(lastDrag.Value.Gpu);
            Assert.IsLessThan(55, lastDrag.Value.Temp);
            Assert.IsLessThan(0, lastDrag.Value.Delta);

            // Identical coordinates still edit only the selected fan.
            Point overlapPos = graph.Position(stages[2], gpu: false);
            lastDrag = null;
            Assert.IsTrue(graph.BeginDragAt(overlapPos));
            Assert.IsTrue(graph.MoveDragTo(new Point(overlapPos.X + 20, overlapPos.Y - 20)));
            graph.EndDrag();
            Assert.IsNotNull(lastDrag);
            Assert.IsFalse(lastDrag.Value.Gpu);

            graph.IsGpu = true;
            lastDrag = null;
            Assert.IsTrue(graph.BeginDragAt(overlapPos));
            Assert.IsTrue(graph.MoveDragTo(new Point(overlapPos.X + 20, overlapPos.Y - 20)));
            graph.EndDrag();
            Assert.IsNotNull(lastDrag);
            Assert.IsTrue(lastDrag.Value.Gpu);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_ZeroTemperatureOverlapSupportsEitherDrag()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var graph = new NativeFanStageGraph { Width = 480, Height = 260 };
            graph.Measure(new Size(480, 260));
            graph.Arrange(new Rect(0, 0, 480, 260));
            NativeFanPlotPoint[] stages = [new(0, -1, 1200, 1500), new(1, 0, 1200, 1500)];
            graph.Update(stages, [], maximumRpm: 6800, selected: 0);

            (int Stage, int Temperature, int Delta) lastDrag = default;
            graph.StageDragged += (stage, temperature, _, _, _, delta) => lastDrag = (stage, temperature, delta);
            foreach (bool gpu in new[] { false, true })
            {
                graph.IsGpu = gpu;
                Assert.AreEqual(graph.Position(stages[0], gpu), graph.Position(stages[1], gpu));
                var leadIn = graph.HandlePosition(stages[0], gpu);
                var transition = graph.HandlePosition(stages[1], gpu);
                Assert.IsLessThan(transition.X, leadIn.X);

                Assert.IsTrue(graph.BeginDragAt(leadIn));
                Assert.IsFalse(graph.MoveDragTo(leadIn + new Vector(25, 0), snapOverride: false));
                Assert.IsTrue(graph.MoveDragTo(leadIn + new Vector(25, -25), snapOverride: false));
                Assert.AreEqual(0, lastDrag.Stage);
                Assert.AreEqual(-1, lastDrag.Temperature);
                Assert.IsGreaterThan(0, lastDrag.Delta);
                graph.EndDrag();

                Assert.IsTrue(graph.BeginDragAt(transition));
                Assert.IsTrue(graph.MoveDragTo(transition + new Vector(25, 0), snapOverride: false));
                Assert.AreEqual(1, lastDrag.Stage);
                Assert.IsGreaterThan(0, lastDrag.Temperature);
                Assert.AreEqual(0, lastDrag.Delta);
                graph.EndDrag();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void FanCurveWindow_FirmwareDrag_PreservesAsymmetryUntilCoolingLevelChanges()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var store = ConfigurationService.Instance;
            var originalConfig = store.GetCurrent();
            var hw = DispatchProxy.Create<IHardwareService, NoOpHardwareProxy>();
            var vm = new MainViewModel(hw);
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.BundledFallback);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var table = vm.TryGetFactoryFanTable(1) ?? FactoryFanReference.GetTable(1, 0);
                var profile = FanCurveProfile.CreateDefault(1, table);
                profile.ControlMode = FanControlMode.Custom;
                profile.CustomMethod = CustomFanControlMethod.NativeEc;
                var stages = profile.NativeStages!;
                stages[0].CpuRiseC = 58;
                stages[0].GpuRiseC = 50;
                stages[1].CpuRiseC = 72;
                stages[1].GpuRiseC = 66;
                stages[1].CpuFallC = 55;
                stages[1].GpuFallC = 47;
                stages[1].CpuTargetRpm = 2200;
                stages[1].GpuTargetRpm = 2000;

                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                var graph = (NativeFanStageGraph)window.FindName("NativeStageGraph")!;
                var tabs = (LabeledTabSwitcher)window.FindName("NativeFanTabs")!;

                graph.Measure(new Size(480, 260));
                graph.Arrange(new Rect(0, 0, 480, 260));
                InvokePrivate(window, "SyncNativeStageEditor", table);
                Assert.AreEqual((2200, 2000), (stages[1].CpuTargetRpm, stages[1].GpuTargetRpm));

                tabs.SelectedIndex = 1;
                Assert.IsTrue(graph.IsGpu);
                var plot = FanCurveWindow.NativePlot(stages, table)[1];
                Point gpuStart = graph.Position(plot, gpu: true);
                Assert.IsTrue(graph.BeginDragAt(gpuStart));
                Assert.IsTrue(graph.MoveDragTo(new Point(gpuStart.X + 20, gpuStart.Y)));
                graph.EndDrag();
                Assert.AreEqual(58, stages[0].CpuRiseC);
                Assert.IsGreaterThan(50, stages[0].GpuRiseC);
                Assert.AreEqual((2200, 2000), (stages[1].CpuTargetRpm, stages[1].GpuTargetRpm));

                tabs.SelectedIndex = 0;
                Assert.IsFalse(graph.IsGpu);
                Assert.IsNull(window.FindName("NativeCoolingLevelRow"));
                window.DragNativeStage(1, stages[0].CpuRiseC, false, 2200, 2000, 2900);
                Assert.AreEqual(FanCurveWindow.NativeTargetsForLevel(75, table.MaxCpuRpm, table.MaxGpuRpm),
                    (stages[1].CpuTargetRpm, stages[1].GpuTargetRpm));
                var editor = (FrameworkElement)window.FindName("NativeEcEditor");
                editor.Visibility = Visibility.Visible;
                RenderEditor(editor, "firmware");

                // 5. Stage ordering & hysteresis preserved when dragging past next stage
                window.DragNativeStage(1, 95, gpu: false, stages[1].CpuTargetRpm, stages[1].GpuTargetRpm, 0);
                Assert.AreEqual(stages[1].CpuRiseC - 1, stages[0].CpuRiseC);
                Assert.IsLessThanOrEqualTo(stages[0].CpuRiseC, stages[1].CpuFallC);

                window.DragNativeStage(1, 95, gpu: true, stages[1].CpuTargetRpm, stages[1].GpuTargetRpm, 0);
                Assert.AreEqual(stages[1].GpuRiseC - 1, stages[0].GpuRiseC);
                Assert.IsLessThanOrEqualTo(stages[0].GpuRiseC, stages[1].GpuFallC);

                // 6. Lead-in (Stage == 0) is draggable vertically; protected terminal stages (index >= stages.Count) cannot be dragged
                var leadInPlot = FanCurveWindow.NativePlot(stages, table)[0];
                Assert.AreEqual(0, leadInPlot.Stage);
                Assert.IsTrue(leadInPlot.IsLeadIn);
                Assert.IsTrue(graph.BeginDragAt(graph.Position(leadInPlot, gpu: false)));
                graph.EndDrag();
                var protectedBefore = (stages[^1].CpuRiseC, stages[^1].GpuRiseC, stages[^1].CpuTargetRpm, stages[^1].GpuTargetRpm);
                window.DragNativeStage(stages.Count, 99, gpu: false, stages[^1].CpuTargetRpm, stages[^1].GpuTargetRpm, 500);
                Assert.AreEqual(protectedBefore, (stages[^1].CpuRiseC, stages[^1].GpuRiseC, stages[^1].CpuTargetRpm, stages[^1].GpuTargetRpm));
            }
            finally
            {
                window.Close();
                vm.Dispose();
                store.Update(cfg =>
                {
                    cfg.Fans = originalConfig.Fans;
                    cfg.Session = originalConfig.Session;
                });
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    [DataRow(false)]
    [DataRow(true)]
    public void DiscoveryFirmwareEditorRepairsLegacyProfileAndEncodesBothEditPaths(bool advanced)
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var store = ConfigurationService.Instance;
            var originalConfig = store.GetCurrent();
            var hw = DispatchProxy.Create<IHardwareService, NoOpHardwareProxy>();
            var vm = new MainViewModel(hw);
            var identity = new FanReferenceIdentity("Predator PH16-71", "V1.16", "1.06")
                { BoardProduct = "Discovery_RTX" };
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(identity, directEcVariantBit: 1));
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var factory = vm.TryGetFactoryFanTable(1)!;
                Assert.AreSame(NativeFanTableLayout.Discovery, factory.Layout);
                var profile = FanCurveProfile.CreateDefault(1, factory);
                profile.ControlMode = FanControlMode.Custom;
                profile.CustomMethod = CustomFanControlMethod.NativeEc;
                profile.NativeStages!.RemoveAt(DiscoveryFanReference.StageCount - 1);
                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                InvokePrivate(window, "EnsureNativeAuthoritativeTable");
                var stages = profile.NativeStages!;
                Assert.HasCount(DiscoveryFanReference.StageCount, stages);

                if (advanced)
                {
                    var editor = new NativeEcStageEditorWindow(stages, factory);
                    try
                    {
                        editor.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                        ((ListBox)editor.FindName("NativeStageList")!).SelectedIndex = 1;
                        var rpm = (SettingValueRow)editor.FindName("NativeCpuRpmRow")!;
                        rpm.Value = 3000;
                        // Use the actual editor commit handler rather than changing the model directly.
                        typeof(NativeEcStageEditorWindow).GetMethod("NativeStageField_Committed",
                            BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(editor, [rpm, EventArgs.Empty]);
                        editor.CommitAndSave();
                        profile.NativeStages = editor.SavedStages!.Select(stage => stage.Copy()).ToList();
                    }
                    finally { editor.Close(); }
                }
                else
                {
                    window.DragNativeStage(1, stages[0].CpuRiseC, false, 3000, stages[1].GpuTargetRpm, 0);
                }

                Assert.AreEqual(3000, profile.NativeStages![1].CpuTargetRpm);
                Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(profile, factory, out byte[] encoded, out string? error), error);
                var expected = DiscoveryFanReference.GetRawSlot(5);
                System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(16, 2), 3000);
                CollectionAssert.AreEqual(expected, encoded);
            }
            finally
            {
                window.Close();
                vm.Dispose();
                store.Update(cfg =>
                {
                    cfg.Fans = originalConfig.Fans;
                    cfg.Session = originalConfig.Session;
                });
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    [DataRow(false)]
    [DataRow(true)]
    public void DiscoveryFirmwareSaveAndApplyPathPersistsAndApplies120BytePayload(bool advanced)
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var store = ConfigurationService.Instance;
            var originalConfig = store.GetCurrent();
            var hw = new CapturingDiscoveryHardwareService();
            var vm = new MainViewModel(hw);
            var identity = new FanReferenceIdentity("Predator PH16-71", "V1.16", "1.06")
                { BoardProduct = "Discovery_RTX" };
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(identity, directEcVariantBit: 1));
            SetField(vm, "_fanCapabilitiesProbed", true);
            SetField(vm, "_activePowerMode", (byte)1);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var factory = vm.TryGetFactoryFanTable(1)!;
                var legacyStages = FanCurveProfile.CreateDefaultNativeStages(factory);
                legacyStages.RemoveAt(DiscoveryFanReference.StageCount - 1);
                store.Update(cfg =>
                {
                    cfg.Fans = new FanConfig { CustomMethod = (int)CustomFanControlMethod.NativeEc };
                    cfg.Fans.Balanced.ControlMode = (int)FanControlMode.Custom;
                    cfg.Fans.Balanced.NativeStages = legacyStages.Select(s => s.Copy()).ToArray();
                });
                store.Reload();

                SetField(window, "_mode", (byte)1);
                InvokePrivate(window, "LoadProfile");
                var profile = (FanCurveProfile)typeof(FanCurveWindow).GetField("_profile", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(window)!;
                Assert.HasCount(DiscoveryFanReference.StageCount, profile.NativeStages!);

                if (advanced)
                {
                    var editor = new NativeEcStageEditorWindow(profile.NativeStages!, factory);
                    try
                    {
                        editor.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                        ((ListBox)editor.FindName("NativeStageList")!).SelectedIndex = 1;
                        var rpm = (SettingValueRow)editor.FindName("NativeCpuRpmRow")!;
                        rpm.Value = 3000;
                        typeof(NativeEcStageEditorWindow).GetMethod("NativeStageField_Committed",
                            BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(editor, [rpm, EventArgs.Empty]);
                        editor.CommitAndSave();
                        profile.NativeStages = editor.SavedStages!.Select(stage => stage.Copy()).ToList();
                        InvokePrivate(window, "FinishNativeStageEdit");
                    }
                    finally { editor.Close(); }
                }
                else
                {
                    window.DragNativeStage(1, profile.NativeStages![0].CpuRiseC, false, 3000, profile.NativeStages![1].GpuTargetRpm, 0);
                }

                var saveTask = (System.Threading.Tasks.Task)typeof(FanCurveWindow)
                    .GetMethod("SaveAllAsync", BindingFlags.NonPublic | BindingFlags.Instance)!
                    .Invoke(window, null)!;
                var frame = new System.Windows.Threading.DispatcherFrame();
                saveTask.ContinueWith(_ => frame.Continue = false, System.Threading.Tasks.TaskScheduler.Default);
                System.Windows.Threading.Dispatcher.PushFrame(frame);
                saveTask.GetAwaiter().GetResult();

                store.Reload();
                var persisted = store.GetCurrent().Fans.Balanced.NativeStages!;
                Assert.HasCount(DiscoveryFanReference.StageCount, persisted);
                Assert.AreEqual(3000, persisted[1].CpuTargetRpm);

                Assert.IsTrue(hw.SetAutoFanModeCalled);
                Assert.AreEqual((byte)1, hw.AppliedMode);
                Assert.IsNotNull(hw.AppliedTableBytes);
                Assert.HasCount(DiscoveryFanReference.TableSizeBytes, hw.AppliedTableBytes);
                var expected = DiscoveryFanReference.GetRawSlot(5);
                System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(16, 2), 3000);
                CollectionAssert.AreEqual(expected, hw.AppliedTableBytes);
            }
            finally
            {
                window.Close();
                vm.Dispose();
                store.Update(cfg =>
                {
                    cfg.Fans = originalConfig.Fans;
                    cfg.Session = originalConfig.Session;
                });
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeEcStageEditorWindow_ActiveStageIndicator_UpdatesLiveWithoutResettingSelection()
    {
        WpfTestApplication.Invoke(() =>
        {
            WpfTestApplication.EnsureFrontendResources();
            var factory = FactoryFanReference.GetTable(1);
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
            int? liveStage = 1;
            var window = new NativeEcStageEditorWindow(stages, factory, () => liveStage);
            try
            {
                window.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)window.FindName("NativeStageList")!;
                stageList.SelectedIndex = 2;

                Assert.IsTrue((bool)stageList.Items[1].GetType().GetProperty("IsActive")!.GetValue(stageList.Items[1])!);
                Assert.IsFalse((bool)stageList.Items[0].GetType().GetProperty("IsActive")!.GetValue(stageList.Items[0])!);

                liveStage = 3;
                InvokePrivate(window, "UpdateActiveStageIndicator");

                Assert.AreEqual(2, stageList.SelectedIndex, "Live active-stage refresh must preserve the selected stage.");
                Assert.IsFalse((bool)stageList.Items[1].GetType().GetProperty("IsActive")!.GetValue(stageList.Items[1])!);
                Assert.IsTrue((bool)stageList.Items[3].GetType().GetProperty("IsActive")!.GetValue(stageList.Items[3])!);
                RenderEditor((FrameworkElement)window.Content, "advanced", 680);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    public void TryEncodeNativeStages_NormalizesUnusedTrailingStages_AndReportsSpecificValidationErrors()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);

        // Exact reproduction: Stage 4 is the last reachable stage with 3670/3660 RPM and disabled rising thresholds,
        // while unused trailing Stages 5..10 retain factory 3600/3600 RPM.
        stages[4].CpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
        stages[4].GpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
        stages[4].CpuTargetRpm = 3670;
        stages[4].GpuTargetRpm = 3660;
        for (int i = 5; i <= 10; i++)
        {
            stages[i].CpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
            stages[i].GpuRiseC = FactoryFanReference.DisabledTransitionCelsius;
            stages[i].CpuTargetRpm = 3600;
            stages[i].GpuTargetRpm = 3600;
        }

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded, out string? error), error);
        Assert.IsNull(error);
        Assert.IsTrue(FactoryFanReference.TryDecodeLiveXramTable(encoded, factory.WmiMode, factory.VariantBit, out var decoded, out string? decodeError), decodeError);
        Assert.IsNotNull(decoded);
        Assert.AreEqual(3670, decoded.Stages[4].CpuTargetRpm);
        Assert.AreEqual(3660, decoded.Stages[4].GpuTargetRpm);
        for (int i = 5; i <= 10; i++)
        {
            Assert.AreEqual(3670, decoded.Stages[i].CpuTargetRpm);
            Assert.AreEqual(3660, decoded.Stages[i].GpuTargetRpm);
            Assert.AreEqual(FactoryFanReference.DisabledTransitionCelsius, decoded.Stages[i].CpuRiseC);
            Assert.AreEqual(FactoryFanReference.DisabledTransitionCelsius, decoded.Stages[i].GpuRiseC);
        }
        Assert.AreEqual(factory.Stages[11].CpuTargetRpm, decoded.Stages[11].CpuTargetRpm);
        Assert.AreEqual(factory.Stages[11].GpuTargetRpm, decoded.Stages[11].GpuTargetRpm);

        // Reachable decreasing RPM ordering must still be rejected with a specific ordering error.
        var badOrder = FanCurveProfile.CreateDefaultNativeStages(factory);
        badOrder[2].CpuTargetRpm = 3000;
        badOrder[3].CpuTargetRpm = 2000;
        Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(badOrder, factory, out _, out string? orderError));
        StringAssert.Contains(orderError, "ordering");

        // Out-of-range RPM must be rejected with a specific RPM error.
        var badRpm = FanCurveProfile.CreateDefaultNativeStages(factory);
        badRpm[4].CpuTargetRpm = factory.MaxCpuRpm + 500;
        Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(badRpm, factory, out _, out string? rpmError));
        StringAssert.Contains(rpmError, "RPM");
    }

    public class NoOpHardwareProxy : DispatchProxy
    {
        protected override object? Invoke(MethodInfo? method, object?[]? args) =>
            method!.ReturnType == typeof(void)
                ? null
                : method.ReturnType.IsValueType
                    ? Activator.CreateInstance(method.ReturnType)
                    : null;
    }

    public sealed class CapturingDiscoveryHardwareService : IHardwareService
    {
        public bool SetAutoFanModeCalled { get; private set; }
        public byte? AppliedMode { get; private set; }
        public byte[]? AppliedTableBytes { get; private set; }

        public bool IsNativeFanTableSupported => true;
        public FanReferenceIdentity GetFanReferenceIdentity() =>
            new("Predator PH16-71", "V1.16", "1.06") { BoardProduct = "Discovery_RTX" };
        public bool TryGetPowerMode(out byte mode) { mode = 1; return true; }
        public bool TryReadEcFanTableVariant(out int variantBit, out string? detail) { variantBit = 1; detail = "Group 1"; return true; }
        public bool SetFanMode(byte cpuMode, byte gpuMode)
        {
            if (cpuMode == 0 && gpuMode == 0) SetAutoFanModeCalled = true;
            return true;
        }
        public bool TryApplyNativeEcFanTable(byte mode, ReadOnlySpan<byte> tableBytes, out string detail)
        {
            AppliedMode = mode;
            AppliedTableBytes = tableBytes.ToArray();
            detail = "Applied";
            return true;
        }

        public PowerSourceKind GetPowerSource() => PowerSourceKind.Ac;
        public byte CurrentPowerMode => 1;
        public bool SetPowerMode(byte mode) => true;
        public event EventHandler<byte>? PowerModeChanged { add { } remove { } }
        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) => true;
        public int GetBatteryChargeLimit() => 1;
        public bool SetBatteryChargeLimit(int limitMode) => true;
        public int? GetGpuMuxMode() => 1;
        public bool SetGpuMuxMode(int muxMode) => true;
        public bool IsBiosDiscreteGpuActive => false;
        public bool IsDdsAvailable => false;
        public bool IsDdsSupported() => false;
        public PreySense.Gpu.DdsStatus? GetDdsStatus() => null;
        public bool HasDdsBlockers() => false;
        public (bool Success, string Message) SetDdsMode(PreySense.Gpu.DdsDisplayMode mode) => (false, string.Empty);
        public void SetRgbAllZones(System.Drawing.Color z1, System.Drawing.Color z2, System.Drawing.Color z3, System.Drawing.Color z4) { }
        public void SetRgbAllZones(System.Drawing.Color z1, System.Drawing.Color z2, System.Drawing.Color z3, System.Drawing.Color z4, byte brightness) { }
        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte speedOrDirection) { }
        public void SetCoverLogoLighting(int mode, System.Drawing.Color color, byte brightness, byte speed, bool enabled = true) { }
        public bool SetLcdOverdrive(bool enable) => true;
        public void SetKbdBacklightTimeoutSeconds(int seconds) { }
        public int GetUsbChargingLevel() => 0;
        public void SetUsbChargingLevel(int percent) { }
        public int GetDisplayRefreshRate() => 240;
        public bool SetDisplayRefreshRate(int hz) => true;
        public List<int> GetSupportedRefreshRates() => [60, 240];
    }

    private static void SetField(object target, string name, object? value) =>
        target.GetType().GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);

    private static void InvokePrivate(object target, string name, params object?[] args) =>
        target.GetType().GetMethod(name, BindingFlags.NonPublic | BindingFlags.Instance,
            args.Select(a => a!.GetType()).ToArray())!.Invoke(target, args);
}
