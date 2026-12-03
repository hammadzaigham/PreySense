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
            Assert.Contains(LocalizationService.Get("Fan_LeadIn_Label"), readout);
            Assert.DoesNotContain("°C", readout, "Stage 0 lead-in readout must not display an invented temperature.");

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
                // CPU/GPU RPM ceiling words (0x087F..0x0882) editable within [MinimumExperimentalCeilingRpm..factory.MaxRpm].
                stageList.SelectedIndex = 11;
                Assert.IsFalse(cpuRise.IsEnabled || cpuFall.IsEnabled || gpuRise.IsEnabled || gpuFall.IsEnabled);
                Assert.IsFalse(delay.IsEnabled);
                Assert.IsTrue(cpuRpm.IsEnabled && cpuRpm.IsValueEnabled);
                Assert.IsTrue(gpuRpm.IsEnabled && gpuRpm.IsValueEnabled);
                Assert.AreEqual(NativeEcFanTableController.MinimumExperimentalCeilingRpm, cpuRpm.Minimum);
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
        Assert.IsFalse(compass.HasVerifiedReference);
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

    private static void EnsureFrontendResources()
    {
        var app = Application.Current;
        if (app is null || app.Resources.MergedDictionaries.Count > 0)
            return;
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
        {
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
            });
        }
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
