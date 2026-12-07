using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class NativeLeadInAndStagePermissionsTests
{
    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_LeadInStage0_RendersDragsVerticallyOnlyAndRejectsRemoval()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var graph = new NativeFanStageGraph { Width = 480, Height = 260 };
            graph.Measure(new Size(480, 260));
            graph.Arrange(new Rect(0, 0, 480, 260));

            NativeFanPlotPoint[] stages =
            [
                new(0, -1, 1600, 1500),
                new(1, 55, 2200, 2400, 50),
                new(2, 75, 3600, 3600, 75)
            ];
            graph.Update(stages, stages, maximumRpm: 6800, selected: 0);

            Assert.IsTrue(stages[0].IsLeadIn);
            Point leadInPos = graph.Position(stages[0], gpu: false);
            Assert.AreEqual(46d, leadInPos.X, 0.01, "Stage 0 lead-in handle must sit on the left plot edge without inventing a temperature.");

            string readout = NativeFanStageGraph.FormatPointReadout(stages[0], gpu: false, stages[0].CpuRpm);
            Assert.AreEqual($"{PreySense.Core.Services.TemperatureDisplay.Current.Format(WpfFanCurveControl.MinCelsius)} · {stages[0].CpuRpm:N0} RPM", readout,
                "Stage 0 uses the normal point readout at the visual 0°C handle (no Initial label).");
            Assert.DoesNotContain(LocalizationService.Get("Fan_LeadIn_Label"), readout);

            // Render with Stage 0 selected and active to verify visual path has no runtime errors.
            graph.SetActiveStage(0);
            var bitmap = new RenderTargetBitmap(480, 260, 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(graph);

            // Drag Stage 0 horizontally + vertically -> only RPM changes, temperature stays -1.
            (int Stage, int Temp, bool Gpu, int CpuRpm, int GpuRpm, int Delta)? lastDrag = null;
            int? selectedStage = null;
            int? removedStage = null;
            graph.StageDragged += (s, t, g, c, gp, d) => lastDrag = (s, t, g, c, gp, d);
            graph.StageSelected += s => selectedStage = s;
            graph.StageRemoved += s => removedStage = s;

            Assert.IsTrue(graph.BeginDragAt(leadInPos));
            Assert.AreEqual(0, selectedStage);

            // Horizontal-only movement must not trigger a vertical lead-in drag.
            Assert.IsFalse(graph.MoveDragTo(new Point(leadInPos.X + 40, leadInPos.Y)));
            Assert.IsNull(lastDrag);

            // Vertical movement emits Stage 0 with temperature == -1 and positive RPM delta.
            Assert.IsTrue(graph.MoveDragTo(new Point(leadInPos.X + 40, leadInPos.Y - 30)));
            graph.EndDrag();
            Assert.IsNotNull(lastDrag);
            Assert.AreEqual(0, lastDrag.Value.Stage);
            Assert.AreEqual(-1, lastDrag.Value.Temp);
            Assert.IsGreaterThan(0, lastDrag.Value.Delta);

            // Delete key must NOT remove Stage 0.
            var presentationSource = new System.Windows.Interop.HwndSource(new System.Windows.Interop.HwndSourceParameters("test") { Width = 10, Height = 10 });
            try
            {
                var deleteArgs = new KeyEventArgs(Keyboard.PrimaryDevice, presentationSource, 0, Key.Delete)
                {
                    RoutedEvent = UIElement.KeyDownEvent
                };
                graph.RaiseEvent(deleteArgs);
                Assert.IsNull(removedStage, "Delete key must not remove Stage 0 lead-in.");

                // Right arrow moves from Stage 0 to Stage 1.
                selectedStage = null;
                var rightArgs = new KeyEventArgs(Keyboard.PrimaryDevice, presentationSource, 0, Key.Right)
                {
                    RoutedEvent = UIElement.KeyDownEvent
                };
                graph.RaiseEvent(rightArgs);
                Assert.AreEqual(1, selectedStage);

                // Up arrow on Stage 0 adjusts RPM by +50 with temperature == -1.
                lastDrag = null;
                var upArgs = new KeyEventArgs(Keyboard.PrimaryDevice, presentationSource, 0, Key.Up)
                {
                    RoutedEvent = UIElement.KeyDownEvent
                };
                graph.RaiseEvent(upArgs);
                Assert.IsNotNull(lastDrag);
                Assert.AreEqual(0, lastDrag.Value.Stage);
                Assert.AreEqual(-1, lastDrag.Value.Temp);
                Assert.AreEqual(50, lastDrag.Value.Delta);
            }
            finally
            {
                presentationSource.Dispose();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void FanCurveWindow_DragNativeStage0_UpdatesLeadInRpmAndLeavesTemperaturesIntact()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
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
                stages[0].CpuFallC = 0;
                stages[0].GpuFallC = 0;
                stages[0].CpuTargetRpm = 1600;
                stages[0].GpuTargetRpm = 1500;

                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                SetField(window, "_selectedNativeStage", 0);

                InvokePrivate(window, "SyncNativeStageEditor", table);
                Assert.AreEqual(0, (int)GetField(window, "_selectedNativeStage")!,
                    "SyncNativeStageEditor must allow Stage 0 to remain selected.");

                // Drag Stage 0 vertically by +1000 RPM.
                window.DragNativeStage(0, -1, gpu: false, 1600, 1500, 1000);
                Assert.AreEqual(58, stages[0].CpuRiseC);
                Assert.AreEqual(50, stages[0].GpuRiseC);
                Assert.AreEqual(0, stages[0].CpuFallC);
                Assert.AreEqual(0, stages[0].GpuFallC);
                Assert.IsGreaterThan(1600, stages[0].CpuTargetRpm);
                Assert.IsGreaterThan(1500, stages[0].GpuTargetRpm);

                // Delta == 0 preserves exact startCpu/startGpu without touching temperatures.
                window.DragNativeStage(0, -1, gpu: false, 1750, 1650, 0);
                Assert.AreEqual((1750, 1650), (stages[0].CpuTargetRpm, stages[0].GpuTargetRpm));
                Assert.AreEqual((58, 50), (stages[0].CpuRiseC, stages[0].GpuRiseC));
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
    public void NativeEcStageEditorWindow_EnforcesLayoutFieldPermissions()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var factory = FactoryFanReference.GetTable(1);
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
            // Add Stage 11 terminal ceiling row to verify terminal protection as well.
            stages.Add(new NativeEcStageConfig
            {
                CpuRiseC = 127,
                CpuFallC = 90,
                GpuRiseC = 127,
                GpuFallC = 90,
                CpuTargetRpm = factory.MaxCpuRpm,
                GpuTargetRpm = factory.MaxGpuRpm,
                TransitionCounter = 255
            });

            var window = new NativeEcStageEditorWindow(stages, factory, layout: NativeFanTableLayout.Neo16S);
            try
            {
                window.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)window.FindName("NativeStageList")!;
                var cpuRise = (SettingValueRow)window.FindName("NativeCpuRiseRow")!;
                var cpuFall = (SettingValueRow)window.FindName("NativeCpuFallRow")!;
                var gpuRise = (SettingValueRow)window.FindName("NativeGpuRiseRow")!;
                var gpuFall = (SettingValueRow)window.FindName("NativeGpuFallRow")!;
                var cpuRpm = (SettingValueRow)window.FindName("NativeCpuRpmRow")!;
                var gpuRpm = (SettingValueRow)window.FindName("NativeGpuRpmRow")!;
                var delay = (Slider)window.FindName("NativeTransitionDelaySlider")!;

                // Stage 0 (LeadIn): Rise, RPM, Delay editable; Fall constrained/disabled.
                Assert.AreEqual(0, stageList.SelectedIndex);
                Assert.IsTrue(cpuRise.IsEnabled && cpuRise.IsValueEnabled);
                Assert.IsTrue(gpuRise.IsEnabled && gpuRise.IsValueEnabled);
                Assert.IsFalse(cpuFall.IsEnabled || cpuFall.IsValueEnabled, "Stage 0 CPU Fall must be disabled.");
                Assert.IsFalse(gpuFall.IsEnabled || gpuFall.IsValueEnabled, "Stage 0 GPU Fall must be disabled.");
                Assert.IsTrue(cpuRpm.IsEnabled && cpuRpm.IsValueEnabled);
                Assert.IsTrue(gpuRpm.IsEnabled && gpuRpm.IsValueEnabled);
                Assert.IsTrue(delay.IsEnabled);

                // Attempting to commit a protected Stage 0 Fall field must not mutate the underlying stage.
                var internalStages = (List<NativeEcStageConfig>)GetField(window, "_stages")!;
                int originalCpuFall = internalStages[0].CpuFallC;
                cpuFall.Value = 42;
                InvokePrivate(window, "NativeStageField_Committed", cpuFall, EventArgs.Empty);
                Assert.AreEqual(originalCpuFall, internalStages[0].CpuFallC, "Protected Stage 0 CPU Fall must not mutate on commit.");

                // Stage 1 (Normal): all fields editable.
                stageList.SelectedIndex = 1;
                Assert.IsTrue(cpuRise.IsEnabled && cpuFall.IsEnabled && gpuRise.IsEnabled && gpuFall.IsEnabled);
                Assert.IsTrue(cpuRpm.IsEnabled && gpuRpm.IsEnabled && delay.IsEnabled);

                // Stage 11 (Terminal on live-validated Neo16S): structural thresholds & delay protected;
                // CPU/GPU RPM ceiling words (0x087F..0x0882) editable within [MinSafeCustomCeilingRpm..factory.MaxRpm].
                stageList.SelectedIndex = 11;
                Assert.IsFalse(cpuRise.IsEnabled || cpuFall.IsEnabled || gpuRise.IsEnabled || gpuFall.IsEnabled);
                Assert.IsFalse(delay.IsEnabled);
                Assert.IsTrue(cpuRpm.IsEnabled && cpuRpm.IsValueEnabled);
                Assert.IsTrue(gpuRpm.IsEnabled && gpuRpm.IsValueEnabled);
                Assert.AreEqual(NativeEcFanTableController.MinSafeCustomCeilingRpm, cpuRpm.Minimum);
                Assert.AreEqual(factory.MaxCpuRpm, cpuRpm.Maximum);

                int originalTerminalRise = internalStages[11].CpuRiseC;
                cpuRise.Value = 80;
                InvokePrivate(window, "NativeStageField_Committed", cpuRise, EventArgs.Empty);
                Assert.AreEqual(originalTerminalRise, internalStages[11].CpuRiseC, "Protected Stage 11 structural rise threshold must not mutate on commit.");

                cpuRpm.Value = 4500;
                InvokePrivate(window, "NativeStageField_Committed", cpuRpm, EventArgs.Empty);
                Assert.AreEqual(4500, internalStages[11].CpuTargetRpm, "Validated Stage 11 CPU Custom ceiling must update on commit.");

                // Verify TryEncodeNativeStages encodes ONLY bytes 127..130 and rejects unsafe ceilings.
                byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factory);
                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
                    FanCurveProfile.CreateDefaultNativeStages(factory), factory, out byte[] customCeilTable, out string? err,
                    customCpuCeilingRpm: 4500, customGpuCeilingRpm: 4600), err);
                CollectionAssert.AreEqual(factoryBytes[121..127], customCeilTable[121..127], "Stage 11 structural prefix must remain verbatim.");
                Assert.AreEqual(factoryBytes[131], customCeilTable[131], "Stage 11 filter byte must remain verbatim.");
                Assert.AreEqual(4500, (customCeilTable[127] << 8) | customCeilTable[128]);
                Assert.AreEqual(4600, (customCeilTable[129] << 8) | customCeilTable[130]);

                Assert.IsTrue(NativeEcFanTableController.MatchesTerminalStructure(customCeilTable, factoryBytes));
                customCeilTable[131] ^= 1;
                Assert.IsFalse(NativeEcFanTableController.MatchesTerminalStructure(customCeilTable, factoryBytes));

                var aboveCeiling = FanCurveProfile.CreateDefaultNativeStages(factory);
                aboveCeiling[0].CpuTargetRpm = 4600;
                Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(
                    aboveCeiling, factory, out _, out var ceilingError, customCpuCeilingRpm: 4500));
                StringAssert.Contains(ceilingError!, "configured");

                Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(
                    FanCurveProfile.CreateDefaultNativeStages(factory), factory, out _, out _, customCpuCeilingRpm: 2000));

                var zeroCpu = FanCurveProfile.CreateDefaultNativeStages(factory);
                foreach (var stage in zeroCpu)
                    stage.CpuTargetRpm = 0;
                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
                    zeroCpu, factory, out byte[] zeroTable, out string? zeroError, customCpuCeilingRpm: 0), zeroError);
                Assert.AreEqual(0, (zeroTable[127] << 8) | zeroTable[128]);
                Assert.AreEqual(factory.MaxGpuRpm, (zeroTable[129] << 8) | zeroTable[130]);
                Assert.IsTrue(NativeEcFanTableController.MatchesTerminalStructure(zeroTable, factoryBytes));
                Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(
                    zeroCpu, factory, out _, out _, customCpuCeilingRpm: -1));
                Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(
                    FanCurveProfile.CreateDefaultNativeStages(factory), factory, out _, out _, customCpuCeilingRpm: 0));
                Assert.IsFalse(NativeEcFanTableController.TryEncodeNativeStages(
                    FanCurveProfile.CreateDefaultNativeStages(factory), factory, out _, out _, customCpuCeilingRpm: factory.MaxCpuRpm + 100));
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FanCurveWindow_Ph1673ReadOnlyPreview_DisplaysVerifiedModeAndFlagsUnverifiedModes()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
                var card = (Border)window.FindName("CompassReferenceCard")!;
                var table = (SettingDropdownRow)window.FindName("CompassTableRow")!;
                var sensor = (LabeledTabSwitcher)window.FindName("CompassFanTabs")!;
                var preview = (WpfFanCurveControl)window.FindName("CompassReferenceCurve")!;
                var note = (TextBlock)window.FindName("CompassReferenceNote")!;

                // PH16-73 (ZPC EC 1.05): read-only factory preview enabled.
                Assert.IsTrue(window.UpdateCompassReference(new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05")));
                Assert.AreEqual(Visibility.Visible, card.Visibility);
                // Should default to verified Turbo (0x05).
                Assert.AreEqual(ProfileManager.SourceProfileIndex(0x05), table.SelectedIndex);
                Assert.AreEqual(Visibility.Visible, preview.Visibility);
                Assert.IsNotEmpty(preview.FactoryTemperatures);
                Assert.IsNotEmpty(preview.FactoryRpms);
                Assert.IsNotNull(preview.LeadInFactoryRpm);
                Assert.Contains("Verified Turbo", note.Text);

                // Switch to GPU tab on verified Turbo mode.
                sensor.SelectedIndex = 1;
                Assert.AreEqual(Visibility.Visible, preview.Visibility);
                Assert.IsNotEmpty(preview.FactoryTemperatures);

                // Switch to Balanced (0x01), which is unverified on PH16-73 -> must hide curve and explain unverified mapping.
                table.ComboBox.SelectedIndex = ProfileManager.SourceProfileIndex(0x01);
                Assert.AreEqual(Visibility.Collapsed, preview.Visibility);
                Assert.IsEmpty(preview.FactoryTemperatures);
                Assert.IsEmpty(preview.FactoryRpms);
                Assert.Contains("Unverified mode mapping", note.Text);

                // Switching to PHN16-71 Compass preserves existing Compass preview behavior.
                sensor.SelectedIndex = 0;
                Assert.IsTrue(window.UpdateCompassReference(new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05")));
                Assert.AreEqual(Visibility.Visible, card.Visibility);
                Assert.AreEqual(ProfileManager.SourceProfileIndex(0x01), table.SelectedIndex);
                Assert.AreEqual(Visibility.Visible, preview.Visibility);
                Assert.AreEqual(15, preview.FactoryTemperatures[0]);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    public void MainViewModel_ProbeFanCapabilities_ReadsPh1673VariantWithoutEnablingProductionWrites()
    {
        var ph1673 = new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05");
        var initial = FanReferenceResolver.Resolve(ph1673);
        Assert.IsTrue(initial.SupportsDirectEcVariantSelector);
        Assert.IsTrue(initial.HasReadOnlyPreview);
        Assert.IsFalse(initial.HasVerifiedReference);

        var compass = FanReferenceResolver.Resolve(new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05"));
        Assert.IsFalse(compass.SupportsDirectEcVariantSelector);
        Assert.IsTrue(compass.HasReadOnlyPreview);
        Assert.IsTrue(compass.HasVerifiedReference);
        Assert.IsNotNull(compass.TryGetReadOnlyPreview(0x01));

        var hw = new MockHardwareService
        {
            FanReferenceIdentity = ph1673,
            DirectEcFanTableVariant = 1,
            DirectEcFanTableDetail = "EC XRAM[0x054E].0 = 1 (mock PH16-73)"
        };
        using var vm = new MainViewModel(hw);
        vm.EnsureFanCapabilitiesProbedAsync().GetAwaiter().GetResult();

        var resolved = vm.GetFanReferenceResolution();
        Assert.AreEqual(1, resolved.VariantBit);
        Assert.AreEqual(FanVariantSource.DirectEcXramSelector, resolved.VariantSource);
        Assert.IsTrue(resolved.HasReadOnlyPreview);
        Assert.IsFalse(resolved.HasVerifiedReference, "PH16-73 must not gain production write eligibility from variant discovery.");
        Assert.IsFalse(vm.GetFanControlDiagnostics().RpmEditorAvailable);

        var turboPreview = resolved.TryGetReadOnlyPreview(0x05);
        Assert.IsNotNull(turboPreview);
        Assert.IsTrue(turboPreview.IsModeMappingVerified);
        Assert.AreEqual(1, turboPreview.VariantBit);
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeEcStageEditorWindow_Phn16s71_DisplaysAll12Stages_From11Or12StageInput_AndFitsWithoutScrolling()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var factory = FactoryFanReference.GetTable(1, variantBit: 0);

            // 1) Initialized from saved 11-stage list (Stages 0..10) + Stage 11 custom ceilings
            var elevenStages = FanCurveProfile.CreateDefaultNativeStages(factory);
            Assert.HasCount(11, elevenStages);
            var window11 = new NativeEcStageEditorWindow(
                elevenStages,
                factory,
                layout: NativeFanTableLayout.Neo16S,
                customCpuCeilingRpm: 5200,
                customGpuCeilingRpm: 4900);
            try
            {
                window11.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)window11.FindName("NativeStageList")!;
                Assert.AreEqual(12, stageList.Items.Count, "PHN16S-71 must display all 12 stages (0..11) from an 11-stage saved list.");
                Assert.AreEqual(LocalizationService.Format("Native_Stage_Row_Format", 0), GetRowProp(stageList, 0, "StageLabel"));
                Assert.AreEqual(LocalizationService.Format("Native_Stage_Row_Format", 11), GetRowProp(stageList, 11, "StageLabel"));
                Assert.AreEqual("5,200", GetRowProp(stageList, 11, "CpuRpmText"));
                Assert.AreEqual("4,900", GetRowProp(stageList, 11, "GpuRpmText"));

                // Verify layout fits all 12 stage rows visibly without scrolling/clipping at normal display scaling (e.g., 1920x1200 @ 150% -> 752 DIP work area).
                var root = (FrameworkElement)window11.Content;
                root.Measure(new Size(680, double.PositiveInfinity));
                double desiredHeight = root.DesiredSize.Height;
                Assert.IsLessThanOrEqualTo(752d, desiredHeight,
                    $"NativeEcStageEditorWindow desired height ({desiredHeight:F1} DIP) must fit without scrolling at normal display scaling.");
                root.Arrange(new Rect(0, 0, 680, Math.Min(752d, desiredHeight)));
                root.UpdateLayout();

                var editorScroll = (ScrollViewer)window11.FindName("EditorScrollViewer")!;
                Assert.AreEqual(0d, editorScroll.ScrollableHeight, 0.5, "Outer ScrollViewer must not require vertical scrolling for 12 stages.");

                var listScroll = FindVisualDescendant<ScrollViewer>(stageList);
                Assert.IsNotNull(listScroll);
                Assert.AreEqual(0d, listScroll.ScrollableHeight, 0.5, "Stage list must show all 12 stages (0..11) without internal scrolling.");

                var stage11Item = (ListBoxItem)stageList.ItemContainerGenerator.ContainerFromIndex(11)!;
                Assert.IsNotNull(stage11Item, "Stage 11 row container must be realized.");
                Assert.IsGreaterThan(0d, stage11Item.ActualHeight, "Stage 11 row must have visible non-zero height.");
                Point stage11Bottom = stage11Item.TranslatePoint(new Point(0, stage11Item.ActualHeight), stageList);
                Assert.IsLessThanOrEqualTo(stageList.ActualHeight + 1d, stage11Bottom.Y,
                    "Stage 11 row must not be clipped below NativeStageList bounds.");
            }
            finally
            {
                window11.Close();
            }

            // 2) Initialized from a 12-stage list (Stages 0..11)
            var twelveStages = FanCurveProfile.CreateDefaultNativeStages(factory);
            twelveStages.Add(new NativeEcStageConfig
            {
                CpuRiseC = 127,
                CpuFallC = 127,
                GpuRiseC = 127,
                GpuFallC = 127,
                CpuTargetRpm = factory.MaxCpuRpm,
                GpuTargetRpm = factory.MaxGpuRpm,
                TransitionCounter = 255
            });
            var window12 = new NativeEcStageEditorWindow(
                twelveStages,
                factory,
                layout: NativeFanTableLayout.Neo16S,
                customCpuCeilingRpm: 0,
                customGpuCeilingRpm: 5800);
            try
            {
                window12.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)window12.FindName("NativeStageList")!;
                Assert.AreEqual(12, stageList.Items.Count, "PHN16S-71 must display all 12 stages (0..11) from a 12-stage list.");
                Assert.AreEqual("0", GetRowProp(stageList, 11, "CpuRpmText"));
                Assert.AreEqual("5,800", GetRowProp(stageList, 11, "GpuRpmText"));

                window12.CommitAndSave();
                Assert.IsNotNull(window12.SavedStages);
                Assert.HasCount(11, window12.SavedStages, "Saving from a 12-stage input must still emit the 11 writable cooling stages (0..10).");
                Assert.AreEqual(0, window12.SavedCustomCpuCeilingRpm);
                Assert.AreEqual(5800, window12.SavedCustomGpuCeilingRpm);
            }
            finally
            {
                window12.Close();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void NativeEcStageEditorWindow_Stage11_IndependentCpuGpuCeilings_SaveReopenAndReset()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var store = ConfigurationService.Instance;
            var originalConfig = store.GetCurrent();
            try
            {
                // Verify both variant 0 (6800/6400) and variant 1 (4850/4900) factory max bounds.
                var factoryV1 = FactoryFanReference.GetTable(1, variantBit: 1);
                var v1Window = new NativeEcStageEditorWindow(
                    FanCurveProfile.CreateDefaultNativeStages(factoryV1),
                    factoryV1,
                    layout: NativeFanTableLayout.Neo16S);
                try
                {
                    v1Window.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                    var list = (ListBox)v1Window.FindName("NativeStageList")!;
                    list.SelectedIndex = 11;
                    var cpuRpm = (SettingValueRow)v1Window.FindName("NativeCpuRpmRow")!;
                    var gpuRpm = (SettingValueRow)v1Window.FindName("NativeGpuRpmRow")!;
                    Assert.AreEqual(0d, cpuRpm.Minimum);
                    Assert.AreEqual((double)factoryV1.MaxCpuRpm, cpuRpm.Maximum);
                    Assert.AreEqual(0d, gpuRpm.Minimum);
                    Assert.AreEqual((double)factoryV1.MaxGpuRpm, gpuRpm.Maximum);
                }
                finally
                {
                    v1Window.Close();
                }

                // Full Save -> Reopen -> Reset round-trip on variant 0 (6800/6400).
                var factory = FactoryFanReference.GetTable(1, variantBit: 0);
                var profile = FanCurveProfile.CreateDefault(1, factory);
                profile.ControlMode = FanControlMode.Custom;
                profile.CustomMethod = CustomFanControlMethod.NativeEc;

                // Open editor, independently edit Stage 11 CPU (0 RPM) and GPU (5100 RPM), and verify structural fields stay read-only.
                var editor = new NativeEcStageEditorWindow(
                    profile.NativeStages!,
                    factory,
                    layout: NativeFanTableLayout.Neo16S,
                    customCpuCeilingRpm: profile.NativeCustomCpuCeilingRpm,
                    customGpuCeilingRpm: profile.NativeCustomGpuCeilingRpm);
                try
                {
                    editor.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                    var stageList = (ListBox)editor.FindName("NativeStageList")!;
                    var cpuRise = (SettingValueRow)editor.FindName("NativeCpuRiseRow")!;
                    var cpuFall = (SettingValueRow)editor.FindName("NativeCpuFallRow")!;
                    var gpuRise = (SettingValueRow)editor.FindName("NativeGpuRiseRow")!;
                    var gpuFall = (SettingValueRow)editor.FindName("NativeGpuFallRow")!;
                    var cpuRpm = (SettingValueRow)editor.FindName("NativeCpuRpmRow")!;
                    var gpuRpm = (SettingValueRow)editor.FindName("NativeGpuRpmRow")!;
                    var delay = (Slider)editor.FindName("NativeTransitionDelaySlider")!;

                    stageList.SelectedIndex = 11;
                    Assert.IsFalse(cpuRise.IsEnabled || cpuFall.IsEnabled || gpuRise.IsEnabled || gpuFall.IsEnabled);
                    Assert.IsFalse(delay.IsEnabled);
                    Assert.IsTrue(cpuRpm.IsEnabled && cpuRpm.IsValueEnabled);
                    Assert.IsTrue(gpuRpm.IsEnabled && gpuRpm.IsValueEnabled);
                    Assert.AreEqual(0d, cpuRpm.Minimum);
                    Assert.AreEqual(6800d, cpuRpm.Maximum);
                    Assert.AreEqual(0d, gpuRpm.Minimum);
                    Assert.AreEqual(6400d, gpuRpm.Maximum);

                    // Zero out normal CPU targets so 0 RPM CPU ceiling encodes cleanly alongside 5100 RPM GPU ceiling.
                    var internalStages = (List<NativeEcStageConfig>)GetField(editor, "_stages")!;
                    for (int i = 0; i < 11; i++)
                        internalStages[i].CpuTargetRpm = 0;

                    cpuRpm.Value = 0;
                    gpuRpm.Value = 5100;
                    InvokePrivate(editor, "NativeStageField_Committed", cpuRpm, EventArgs.Empty);
                    Assert.AreEqual(0, internalStages[11].CpuTargetRpm);
                    Assert.AreEqual(5100, internalStages[11].GpuTargetRpm);

                    // Draft delay event on protected Stage 11 must not alter delay text.
                    delay.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(0d, 30d, SliderDebounce.DraftValueChangedEvent));
                    Assert.AreEqual(LocalizationService.Get("Off"), GetRowProp(stageList, 11, "CounterText"));

                    editor.CommitAndSave();
                    Assert.AreEqual(0, editor.SavedCustomCpuCeilingRpm);
                    Assert.AreEqual(5100, editor.SavedCustomGpuCeilingRpm);
                    profile.NativeStages = editor.SavedStages!.Select(s => s.Copy()).ToList();
                    profile.NativeCustomCpuCeilingRpm = editor.SavedCustomCpuCeilingRpm;
                    profile.NativeCustomGpuCeilingRpm = editor.SavedCustomGpuCeilingRpm;
                }
                finally
                {
                    editor.Close();
                }

                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
                    profile.NativeStages,
                    factory,
                    out byte[] encoded,
                    out string? encodeError,
                    profile.NativeCustomCpuCeilingRpm,
                    profile.NativeCustomGpuCeilingRpm), encodeError);
                Assert.AreEqual(0, (encoded[127] << 8) | encoded[128]);
                Assert.AreEqual(5100, (encoded[129] << 8) | encoded[130]);

                // Persist and reload from ConfigurationService, then reopen editor.
                FanCurveStorage.Save(1, profile);
                var reloaded = FanCurveStorage.Load(1, factory);
                Assert.AreEqual(0, reloaded.NativeCustomCpuCeilingRpm);
                Assert.AreEqual(5100, reloaded.NativeCustomGpuCeilingRpm);

                var reopened = new NativeEcStageEditorWindow(
                    reloaded.NativeStages!,
                    factory,
                    layout: NativeFanTableLayout.Neo16S,
                    customCpuCeilingRpm: reloaded.NativeCustomCpuCeilingRpm,
                    customGpuCeilingRpm: reloaded.NativeCustomGpuCeilingRpm);
                try
                {
                    reopened.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                    var stageList = (ListBox)reopened.FindName("NativeStageList")!;
                    Assert.AreEqual(12, stageList.Items.Count);
                    Assert.AreEqual("0", GetRowProp(stageList, 11, "CpuRpmText"));
                    Assert.AreEqual("5,100", GetRowProp(stageList, 11, "GpuRpmText"));
                }
                finally
                {
                    reopened.Close();
                }

                // Reset restores factory ceilings (null overrides -> 6800/6400 in reopened editor).
                var resetProfile = FanCurveProfile.CreateDefault(1, factory);
                resetProfile.ControlMode = FanControlMode.Custom;
                resetProfile.CustomMethod = CustomFanControlMethod.NativeEc;
                resetProfile.NativeCustomCpuCeilingRpm = null;
                resetProfile.NativeCustomGpuCeilingRpm = null;
                FanCurveStorage.Save(1, resetProfile);

                var afterReset = FanCurveStorage.Load(1, factory);
                Assert.IsNull(afterReset.NativeCustomCpuCeilingRpm);
                Assert.IsNull(afterReset.NativeCustomGpuCeilingRpm);

                var resetEditor = new NativeEcStageEditorWindow(
                    afterReset.NativeStages!,
                    factory,
                    layout: NativeFanTableLayout.Neo16S,
                    customCpuCeilingRpm: afterReset.NativeCustomCpuCeilingRpm,
                    customGpuCeilingRpm: afterReset.NativeCustomGpuCeilingRpm);
                try
                {
                    resetEditor.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                    var stageList = (ListBox)resetEditor.FindName("NativeStageList")!;
                    Assert.AreEqual(12, stageList.Items.Count);
                    Assert.AreEqual($"{factory.MaxCpuRpm:N0}", GetRowProp(stageList, 11, "CpuRpmText"));
                    Assert.AreEqual($"{factory.MaxGpuRpm:N0}", GetRowProp(stageList, 11, "GpuRpmText"));
                }
                finally
                {
                    resetEditor.Close();
                }
            }
            finally
            {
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
    public void NativeEcStageEditorWindow_OtherModels_RetainModelSpecificStageCounts()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();

            // Compass (PHN16-71 ZGRJ): 11 stages (0..10), not hardcoded 12.
            var compassStages = Enumerable.Range(0, NativeFanTableLayout.Compass.RecordCount)
                .Select(i => new NativeEcStageConfig { CpuRiseC = 40 + i * 5, GpuRiseC = 40 + i * 5, CpuTargetRpm = 1500 + i * 300, GpuTargetRpm = 1500 + i * 300, TransitionCounter = 255 })
                .ToList();
            var compassWindow = new NativeEcStageEditorWindow(compassStages, factory: null, layout: NativeFanTableLayout.Compass);
            try
            {
                compassWindow.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)compassWindow.FindName("NativeStageList")!;
                Assert.AreEqual(11, stageList.Items.Count, "Compass (11-stage hardware) must retain 11 stages without padding to 12.");
                Assert.AreEqual(LocalizationService.Format("Native_Stage_Row_Format", 10), GetRowProp(stageList, 10, "StageLabel"));
            }
            finally
            {
                compassWindow.Close();
            }

            // Emira (PH16-73 ZPC): 11 stages (0..10), terminal Stage 10 protected.
            var emiraStages = Enumerable.Range(0, NativeFanTableLayout.Emira.RecordCount)
                .Select(i => new NativeEcStageConfig { CpuRiseC = i == 10 ? 127 : 40 + i * 5, GpuRiseC = i == 10 ? 127 : 40 + i * 5, CpuTargetRpm = 1800 + i * 400, GpuTargetRpm = 1800 + i * 400, TransitionCounter = 255 })
                .ToList();
            var emiraWindow = new NativeEcStageEditorWindow(emiraStages, factory: null, layout: NativeFanTableLayout.Emira);
            try
            {
                emiraWindow.RaiseEvent(new RoutedEventArgs(FrameworkElement.LoadedEvent));
                var stageList = (ListBox)emiraWindow.FindName("NativeStageList")!;
                Assert.AreEqual(11, stageList.Items.Count, "Emira (11-stage hardware) must retain 11 stages without padding to 12.");
                stageList.SelectedIndex = 10;
                var cpuRpm = (SettingValueRow)emiraWindow.FindName("NativeCpuRpmRow")!;
                var gpuRpm = (SettingValueRow)emiraWindow.FindName("NativeGpuRpmRow")!;
                Assert.IsFalse(cpuRpm.IsEnabled || cpuRpm.IsValueEnabled, "Emira Stage 10 terminal ceiling must remain protected.");
                Assert.IsFalse(gpuRpm.IsEnabled || gpuRpm.IsValueEnabled, "Emira Stage 10 terminal ceiling must remain protected.");
            }
            finally
            {
                emiraWindow.Close();
            }
        });
    }

    private static string? GetRowProp(ListBox stageList, int index, string propertyName)
    {
        var items = stageList.ItemsSource as Array;
        Assert.IsNotNull(items);
        object item = items.GetValue(index)!;
        return item.GetType().GetProperty(propertyName)!.GetValue(item) as string;
    }

    private static T? FindVisualDescendant<T>(DependencyObject root) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T match)
                return match;
            if (FindVisualDescendant<T>(child) is T nested)
                return nested;
        }
        return null;
    }

    private static void EnsureFrontendResources()
    {
        var app = Application.Current;
        if (app is null || app.TryFindResource("WindowContentMargin") is not null)
            return;
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
        {
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
            });
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeEcStageEditorWindow_ChangingStage11Ceiling_ImmediatelyUpdatesNormalStageRange_AndGraphExcludesStage11()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var factory = FactoryFanReference.GetTable(1, variantBit: 0);
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);

            // Firmware graph must show Stage 0 + enabled normal stages only (never Stage 11).
            var plot = FanCurveWindow.NativePlot(stages, factory);
            Assert.IsTrue(plot.Any(p => p.IsLeadIn), "Stage 0 lead-in point must appear at left edge of Firmware graph.");
            Assert.IsFalse(plot.Any(p => p.Stage < 0 || p.Stage >= 11), "Stage 11 must not appear as a point on the Firmware graph.");

            var editor = new NativeEcStageEditorWindow(stages, factory, () => null);
            try
            {
                editor.Measure(new Size(640, 720));
                editor.Arrange(new Rect(0, 0, 640, 720));
                editor.UpdateLayout();
                InvokePrivate(editor, "RefreshStageList", 0);

                var list = (System.Windows.Controls.ListBox)editor.FindName("NativeStageList")!;
                var cpuRpm = (SettingValueRow)editor.FindName("NativeCpuRpmRow")!;
                var gpuRpm = (SettingValueRow)editor.FindName("NativeGpuRpmRow")!;

                // Lower Stage 11 ceilings independently to 3800 CPU / 3200 GPU.
                list.SelectedIndex = 11;
                cpuRpm.Value = 3800;
                gpuRpm.Value = 3200;
                typeof(NativeEcStageEditorWindow)
                    .GetMethod("NativeStageField_Committed", BindingFlags.Instance | BindingFlags.NonPublic)!
                    .Invoke(editor, [cpuRpm, EventArgs.Empty]);

                // Immediately selecting normal Stage 5 must reflect the new permitted ceilings (3800 / 3200).
                list.SelectedIndex = 5;
                Assert.AreEqual(3800d, cpuRpm.Maximum, "CPU normal-stage max must immediately follow Stage 11 CPU ceiling.");
                Assert.AreEqual(3200d, gpuRpm.Maximum, "GPU normal-stage max must immediately follow Stage 11 GPU ceiling.");
                Assert.IsLessThanOrEqualTo(3800d, cpuRpm.Value, "Existing normal-stage CPU RPM above new ceiling must be clamped.");
                Assert.IsLessThanOrEqualTo(3200d, gpuRpm.Value, "Existing normal-stage GPU RPM above new ceiling must be clamped.");
            }
            finally
            {
                editor.Close();
            }
        });
    }

    private static void SetField(object target, string name, object? value) =>
        target.GetType().GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(target, value);

    private static object? GetField(object target, string name) =>
        target.GetType().GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(target);

    private static void InvokePrivate(object target, string name, params object[] args) =>
        target.GetType().GetMethod(name, BindingFlags.Instance | BindingFlags.NonPublic,
            args.Select(a => a.GetType()).ToArray())!.Invoke(target, args);

    private class NoOpHardwareProxy : DispatchProxy
    {
        protected override object? Invoke(MethodInfo? targetMethod, object?[]? args)
        {
            if (targetMethod is null || targetMethod.ReturnType == typeof(void)) return null;
            if (targetMethod.ReturnType == typeof(Task)) return Task.CompletedTask;
            if (targetMethod.ReturnType.IsGenericType && targetMethod.ReturnType.GetGenericTypeDefinition() == typeof(Task<>))
            {
                var t = targetMethod.ReturnType.GetGenericArguments()[0];
                var defaultVal = t.IsValueType ? Activator.CreateInstance(t) : null;
                return typeof(Task).GetMethod(nameof(Task.FromResult))!.MakeGenericMethod(t).Invoke(null, [defaultVal]);
            }
            return targetMethod.ReturnType.IsValueType ? Activator.CreateInstance(targetMethod.ReturnType) : null;
        }
    }
}
