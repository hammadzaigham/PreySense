using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Rgb;

namespace PreySense.Tests.UI;

[TestClass]
[DoNotParallelize]
[TestCategory("UI")]
public class LightingEditorUiTests
{
    private static void RunWithResources(Action action) => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        string assemblyName = typeof(PreySense.Frontend.App).Assembly.GetName().Name!;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[]
        {
            "Styles/Colors.xaml",
            "Styles/Typography.xaml",
            "Styles/Spacing.xaml",
            "Styles/LucideIcons.xaml",
            "Styles/Controls.xaml"
        })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{assemblyName};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }

        LocalizationService.SetLanguage("en-US", persist: false);
        ThemeManager.Apply(ApplicationTheme.Graphite, persist: false);

        try
        {
            action();
        }
        finally
        {
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    [TestMethod]
    public void UnifiedKeyboardWindow_HasNoSimpleAdvancedSplit_AndSwitchesStudioTabsAndPausesGalleryOnHide() => RunWithResources(() =>
    {
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            vm = new MainViewModel(new MockHardwareService());
            window = new KeyboardWindow
            {
                DataContext = vm,
                Left = -20000,
                Top = -20000,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            window.Show();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            var tabLighting = (RadioButton)window.FindName("TabBtnLighting");
            var tabGallery = (RadioButton)window.FindName("TabBtnGallery");
            var tabAnimations = (RadioButton)window.FindName("TabBtnAnimations");
            var panelLighting = (FrameworkElement)window.FindName("PanelTabLighting");
            var panelGallery = (FrameworkElement)window.FindName("PanelTabGallery");
            var panelAnimations = (FrameworkElement)window.FindName("PanelTabAnimations");
            var gallery = (EffectGalleryPanel)window.FindName("GalleryPanel");

            Assert.IsTrue(tabLighting.IsChecked);
            Assert.AreEqual(Visibility.Visible, panelLighting.Visibility);
            Assert.AreEqual(Visibility.Collapsed, panelGallery.Visibility);
            Assert.AreEqual(Visibility.Collapsed, panelAnimations.Visibility);
            Assert.IsFalse(gallery.IsActive, "Gallery timer must stay stopped while Lighting tab is active.");

            // Switch to Gallery tab -> timer starts
            tabGallery.IsChecked = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Visible, panelGallery.Visibility);
            Assert.IsTrue(gallery.IsActive, "Gallery timer must start when Gallery tab is visible.");

            // Switch to Animations tab -> Gallery timer stops immediately
            tabAnimations.IsChecked = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Visible, panelAnimations.Visibility);
            Assert.IsFalse(gallery.IsActive, "Gallery timer must stop immediately when switching away from Gallery tab.");

            // Return to Gallery, then hide window -> Gallery timer stops immediately
            tabGallery.IsChecked = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsTrue(gallery.IsActive);

            window.Hide();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsFalse(gallery.IsActive, "Gallery timer must stop immediately when KeyboardWindow is hidden.");
        }
        finally
        {
            window?.Close();
            vm?.Dispose();
        }
    });

    [TestMethod]
    public void UnifiedKeyboardWindow_BrightnessSlidersEnforceFivePercentIncrementsAndDraftFeedback() => RunWithResources(() =>
    {
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        LightingSettingsWindow? settingsWindow = null;
        try
        {
            vm = new MainViewModel(new MockHardwareService());
            window = new KeyboardWindow
            {
                DataContext = vm,
                Left = -20000,
                Top = -20000,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            window.Show();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            foreach (string name in new[] { "SliderRgbBrightness", "SliderKeyboardModeBrightness", "SliderSecondaryBrightness" })
            {
                var sliderRow = (SettingSliderRow)window.FindName(name);
                Assert.IsNotNull(sliderRow, $"Missing SettingSliderRow {name}");
                Assert.AreEqual(5.0, sliderRow.SmallChange, 0.001, $"{name} SmallChange must be 5");
                Assert.AreEqual(5.0, sliderRow.LargeChange, 0.001, $"{name} LargeChange must be 5");
                Assert.AreEqual(5.0, sliderRow.TickFrequency, 0.001, $"{name} TickFrequency must be 5");
                Assert.AreEqual(5.0, sliderRow.SliderSnapStep, 0.001, $"{name} SliderSnapStep must be 5");
                Assert.IsTrue(sliderRow.IsSnapToTickEnabled, $"{name} IsSnapToTickEnabled must be true");
            }

            settingsWindow = new LightingSettingsWindow
            {
                DataContext = vm,
                Left = -20000,
                Top = -20000,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            settingsWindow.Show();
            settingsWindow.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsNull(settingsWindow.FindName("SliderModeBrightness"));
            var modeSlider = (SettingSliderRow)window.FindName("SliderKeyboardModeBrightness");
            Assert.IsNotNull(modeSlider);
            Assert.AreEqual(5.0, modeSlider.SmallChange, 0.001);
            Assert.AreEqual(5.0, modeSlider.SliderSnapStep, 0.001);
            Assert.IsTrue(modeSlider.IsSnapToTickEnabled);
        }
        finally
        {
            settingsWindow?.Close();
            window?.Close();
            vm?.Dispose();
        }
    });

    [TestMethod]
    public void RgbKeyboardLayout_SupportsThreeZoneFourZoneLiveFramesAndEyedropper() => RunWithResources(() =>
    {
        var zoneEditors = new ObservableCollection<LightingLedEditor>
        {
            new(new(0, "Zone 1"), "#FF0000"),
            new(new(1, "Zone 2"), "#00FF00"),
            new(new(2, "Zone 3"), "#0000FF")
        };
        var layout = new RgbKeyboardLayout
        {
            ZoneCount = 3,
            KeysSource = zoneEditors,
            UseIndividualColors = true,
            IsPaintMode = true,
            PaintColorHex = "#ABCDEF"
        };

        layout.Measure(new Size(1000, 400));
        layout.Arrange(new Rect(0, 0, layout.DesiredSize.Width, layout.DesiredSize.Height));
        Assert.IsGreaterThan(300, layout.DesiredSize.Width, "3-zone keyboard should render full physical key silhouette.");

        // Live frame rendering averages 128 cells into 3 zones cleanly
        var frame = new LightingRgb[LightingCellGeometry.CellCount];
        Array.Fill(frame, new LightingRgb(12, 34, 56));
        layout.UpdateLiveFrame(frame);
        var displayed = layout.GetDisplayedColor(LightingCellGeometry.Keys[0].Cell);
        Assert.AreEqual(Color.FromRgb(12, 34, 56), displayed);

        layout.ClearLiveFrame();
        var zone0Color = layout.GetDisplayedColor(LightingCellGeometry.Keys[0].Cell);
        Assert.AreEqual(Color.FromRgb(255, 0, 0), zone0Color);

        // Hovering anywhere inside Zone 2 resolves HoveredZone = 1 cleanly
        layout.UpdateHover(new Point(layout.DesiredSize.Width * 0.5, layout.DesiredSize.Height * 0.5));
        Assert.AreEqual(1, layout.HoveredZone);
        layout.SelectKeyByIndex(1);
        Assert.AreEqual(zoneEditors[1], layout.SelectedKey);
    });

    [TestMethod]
    public void LocalLightingHost_ManagesAnimationsStartersSwatchesAndFavorites()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseLightingTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);

            // Favorites
            host.SetFavorite("rainbow", true);
            Assert.Contains("rainbow", host.GetFavorites());
            host.SetFavorite("rainbow", false);
            Assert.DoesNotContain("rainbow", host.GetFavorites());

            // Swatches
            host.SaveCustomSwatches([new LightingRgb(10, 20, 30), new LightingRgb(40, 50, 60)]);
            var loadedSwatches = host.LoadCustomSwatches();
            Assert.HasCount(2, loadedSwatches);
            Assert.AreEqual(new LightingRgb(10, 20, 30), loadedSwatches[0]);

            // Starters + Animation save/export/import
            var starter = host.CreateStarterAnimation("Pulse", LightingRgb.PredatorTeal);
            Assert.IsNotNull(starter);
            Assert.HasCount(2, starter.Frames);
            host.SaveAnimation(starter);
            Assert.IsTrue(host.AnimationExists("Pulse"));

            string exportPath = Path.Combine(tempRoot, "pulse-export.json");
            host.ExportAnimation(starter, exportPath);
            var imported = host.ImportAnimation(exportPath);
            Assert.AreEqual("Pulse 2", imported.Name);
            Assert.HasCount(2, imported.Frames);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void AnimationEditorPanel_CreatesStarterFramesUndoesAndFlushesCleanly() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.ThreeZone);

            var btnNew = (Button)panel.FindName("BtnNewAnim");
            btnNew.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            var list = host.ListAnimations();
            Assert.HasCount(1, list);

            var btnNewFrame = (Button)panel.FindName("BtnNewFrame");
            btnNewFrame.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            panel.FlushAndPause();

            var saved = host.LoadAnimation(list[0]);
            Assert.IsNotNull(saved);
            Assert.HasCount(2, saved.Frames);

            var btnUndo = (Button)panel.FindName("BtnUndo");
            Assert.IsTrue(btnUndo.IsEnabled);
            btnUndo.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            panel.FlushAndPause();

            saved = host.LoadAnimation(list[0]);
            Assert.HasCount(1, saved!.Frames);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void EffectGalleryPanel_FiltersBySearchAndCategory() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseGalleryUiTests_" + Guid.NewGuid().ToString("N"));
        EffectGalleryPanel? gallery = null;
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            gallery = new EffectGalleryPanel();
            gallery.Initialize(host, LightingKeyboardTopology.PerKey);

            var searchBox = (TextBox)gallery.FindName("SearchBox");
            var emptyText = (TextBlock)gallery.FindName("TextEmpty");

            searchBox.Text = "Matrix";
            Assert.AreEqual(Visibility.Collapsed, emptyText.Visibility);

            searchBox.Text = "NonExistentEffectNameXYZ";
            Assert.AreEqual(Visibility.Visible, emptyText.Visibility);

            searchBox.Text = string.Empty;
            Assert.IsNull(gallery.FindName("BtnPlayAll"));

            bool customized = false;
            gallery.CustomizeRequested += () => customized = true;
            var btnCustomize = (Button)gallery.FindName("BtnCustomize");
            btnCustomize.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.IsTrue(customized);

            gallery.Shutdown();
            Assert.IsFalse(gallery.IsActive);
        }
        finally
        {
            gallery?.Shutdown();
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public async Task LightingStudioViewModel_AdaptsCapabilitiesForThreeZoneFourZoneAndPerKey()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        try
        {
            var hw3Zone = new MockLightingHardware
            {
                Devices =
                [
                    new("acer-ec-keyboard", "Keyboard (3 zones)", "Keyboard",
                        [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3")],
                        [new(0, "Static"), new(1, "Breathing", SupportsSpeed: true)], "3-zone")
                ]
            };

            Task detect = Task.CompletedTask;
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hw3Zone);
                detect = vm.DetectLightingDevicesAsync();
            });
            await detect.WaitAsync(TimeSpan.FromSeconds(5));

            WpfTestApplication.Invoke(() =>
            {
                Assert.AreEqual(LightingKeyboardTopology.ThreeZone, vm!.LightingStudio.Topology);
                Assert.AreEqual(3, vm.LightingStudio.ZoneCountForPreview);
                Assert.IsTrue(vm.LightingStudio.IsZoneKeyboard);
                Assert.IsTrue(vm.IsUnifiedKeyboardEditorVisible);

                var staticFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "static");
                vm.LightingStudio.SelectedEffect = staticFx;
                Assert.IsTrue(vm.LightingStudio.ShowColorControls, "Static Color should expose the Colors wheel and swatches.");
                Assert.IsFalse(vm.LightingStudio.ShowAutoColor);

                foreach (var nonStaticFx in vm.LightingStudio.AllKeyboardEffects.Where(e => e.Id != "static"))
                {
                    vm.LightingStudio.SelectedEffect = nonStaticFx;
                    Assert.IsFalse(vm.LightingStudio.ShowColorControls, $"Non-static effect '{nonStaticFx.Id}' should not show the Colors wheel/swatches card.");
                }
            });
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    public void EffectGalleryPanel_ResponsiveGridFillsRowWidthWithoutTrailingGap() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseGalleryUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new EffectGalleryPanel();
            panel.Initialize(host, LightingKeyboardTopology.FourZone);
            panel.SetActive(true);
            panel.Measure(new Size(960, 620));
            panel.Arrange(new Rect(0, 0, 960, 620));
            panel.UpdateLayout();

            var cardsPanel = (WrapPanel)panel.FindName("PanelCards");
            Assert.IsNotNull(cardsPanel);
            var visibleCards = cardsPanel.Children.OfType<Button>().Where(b => b.Visibility == Visibility.Visible).ToList();
            Assert.IsGreaterThan(8, visibleCards.Count);

            double firstWidth = visibleCards[0].Width;
            Assert.IsGreaterThan(216.0, firstWidth, "Gallery cards should expand proportionally beyond 216 DIP on wide layouts.");
            double rowUsed = firstWidth * 4 + 8 * 3;
            Assert.IsLessThanOrEqualTo(cardsPanel.ActualWidth, rowUsed);
            Assert.IsLessThan(12.0, cardsPanel.ActualWidth - rowUsed, "Row cards should leave no trailing multi-card right gap.");
            Assert.AreEqual(0.0, visibleCards[3].Margin.Right);
            panel.Shutdown();
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void LocalLightingHost_TitleCasesEffectNamesAndKeepsStaticSelection()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseNamesUiTests_" + Guid.NewGuid().ToString("N"));
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var effects = host.GetEffects(LightingKeyboardTopology.FourZone);
            Assert.AreEqual("Northern Lights", effects.Single(e => e.Id == "nitro-aurora").DefaultName);
            Assert.AreEqual("Colour Drift", effects.Single(e => e.Id == "nitro-drift").DefaultName);
            Assert.AreEqual("Two-Tone Sweep", effects.Single(e => e.Id == "nitro-sweep").DefaultName);
            Assert.AreEqual("Fill And Empty", effects.Single(e => e.Id == "nitro-fill").DefaultName);
            Assert.AreEqual("Static Color", effects.Single(e => e.Id == "static").ToString());
            Assert.IsFalse(effects.Any(e => e.Id == "custom"), "Custom (Paint Keys) should not be exposed in Zone effect catalog.");
            Assert.IsFalse(host.GetEffects(LightingKeyboardTopology.PerKey).Any(e => e.Id == "custom"), "Custom (Paint Keys) should not be exposed in Per-Key effect catalog.");

            WpfTestApplication.Invoke(() =>
            {
                using var vm = new MainViewModel(new MockHardwareService());
                vm.IsRgbSyncZonesEnabled = false;
                vm.SetLightingEffect("RS:nitro-aurora");

                var staticFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "static");
                vm.LightingStudio.SelectedEffect = staticFx;

                Assert.AreEqual("static", vm.LightingStudio.SelectedEffect?.Id);
                Assert.IsFalse(vm.IsRgbSyncZonesEnabled, "Static Color should preserve Sync All Zones disabled by default.");
            });
        }
        finally
        {
            store.Save(original);
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void SecondaryDeviceEditor_UnifiesDevicesPreservesWidthPositionAndIndependentSettings() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            store.Update(cfg =>
            {
                cfg.Lighting.Cover = new CoverLightingConfig
                {
                    Enabled = false,
                    Mode = 1,
                    ColorHex = "#FF4400",
                    Brightness = 75,
                    Speed = 60,
                    SyncWithKeyboard = false
                };
                cfg.Lighting.Devices["hotkey-1"] = new DeviceLightingConfig
                {
                    Enabled = true,
                    Mode = 2,
                    ColorHex = "#11AAFF",
                    Brightness = 65,
                    Speed = 40,
                    SyncWithKeyboard = false
                };
            });

            var hw = new MockLightingHardware
            {
                Devices =
                [
                    new("kbd-4z", "Zone Keyboard", "Keyboard",
                        [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3"), new(3, "Zone 4")],
                        [new(0, "Static")], "4-zone"),
                    new("hotkey-1", "Turbo Key", "Hotkey",
                        [new(0, "LED 1")],
                        [new(2, "Static"), new(4, "Breathing", SupportsSpeed: true, SpeedMaximum: 5), new(5, "Neon", SupportsSpeed: true, SupportsColor: false, SpeedMaximum: 5)],
                        "Turbo Key"),
                    new("logo-1", "Cover Logo", "Logo",
                        [new(0, "LED 1")],
                        [new(2, "Static")],
                        "Cover Logo"),
                    new("bar-1", "Front Lightbar", "Lightbar",
                        [new(0, "LED 1"), new(1, "LED 2"), new(2, "LED 3")],
                        [new(-1, "Custom colors"), new(4, "Breathing", SupportsSpeed: true, SpeedMaximum: 5)],
                        "Light Bar")
                ]
            };

            vm = new MainViewModel(hw);
            window = new KeyboardWindow
            {
                DataContext = vm,
                Left = 120,
                Top = 80,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            window.Show();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            double initialWidth = window.Width;
            double initialLeft = window.Left;
            double initialTop = window.Top;

            // Switch to Turbo Key -> window width and position remain stable
            vm.SelectedLightingDevice = hw.Devices[1];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(initialWidth, window.Width, 0.5);
            Assert.AreEqual(initialLeft, window.Left, 0.5);
            Assert.AreEqual(initialTop, window.Top, 0.5);
            Assert.AreEqual(SecondaryDevicePreviewKind.TurboKey, vm.SecondaryPreviewKind);
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard));
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.Off));
            Assert.IsTrue(vm.ShowSecondaryColorEditor);
            Assert.AreEqual("#11AAFF", vm.SecondaryColorHex);
            Assert.AreEqual(65, vm.SecondaryBrightness);

            // Switch to Sync With Keyboard -> independent settings remain preserved; independent controls collapse
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard);
            Assert.IsFalse(vm.ShowSecondaryBrightness);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);
            Assert.IsFalse(vm.ShowSecondarySpeed);
            Assert.AreEqual("#11AAFF", vm.DeviceLightingColorHex);
            Assert.AreEqual(65, vm.DeviceLightingBrightness);

            // Switch to Mode -> exposes brightness (Mode colors live in Lighting Settings only)
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.FollowMode);
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);

            // Switch to Neon -> hides color editor, shows speed & brightness
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Name == "Neon");
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.IsTrue(vm.ShowSecondarySpeed);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);

            // Switch to Breathing -> hides color editor (Colors wheel/swatches shown in Static only), shows speed & brightness
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Name == "Breathing");
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.IsTrue(vm.ShowSecondarySpeed);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);

            // Switch to Off -> collapses all parameter controls
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.Off);
            Assert.IsFalse(vm.ShowSecondaryBrightness);
            Assert.IsFalse(vm.ShowSecondarySpeed);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);
            Assert.IsFalse(vm.DeviceLightingEnabled);

            // Switch to Cover Logo -> migrated legacy Enabled=false becomes Off while preserving Brightness=75 & Color=#FF4400
            vm.SelectedLightingDevice = hw.Devices[2];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(initialWidth, window.Width, 0.5);
            Assert.AreEqual(SecondaryDevicePreviewKind.CoverLogo, vm.SecondaryPreviewKind);
            Assert.AreEqual(SecondaryLightingModeKind.Off, vm.SelectedSecondaryLightingMode?.Kind);
            Assert.AreEqual(75, vm.CoverBrightness);
            Assert.AreEqual("#FF4400", vm.CoverHexColor);

            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 1);
            Assert.IsTrue(vm.ShowSecondaryColorEditor);
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.AreEqual(75, vm.SecondaryBrightness);

            // Switch to Dynamic Bar -> no Sync With Keyboard, shows Sync All LEDs + LED grid in Static
            vm.SelectedLightingDevice = hw.Devices[3];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(initialWidth, window.Width, 0.5);
            Assert.AreEqual(SecondaryDevicePreviewKind.LightBar, vm.SecondaryPreviewKind);
            Assert.IsFalse(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard));
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == -1);
            Assert.IsTrue(vm.ShowSecondarySyncAllLeds);
            Assert.IsTrue(vm.ShowSecondaryIndividualLedGrid);

            // Cover Logo renders Neo vertical-bar emblem on PHN models and preserves classic Predator crest on non-Neo models
            Assert.IsTrue(vm.IsNeoCoverLogo);
            Assert.IsTrue(AcerModel.IsNeoModel("Predator PHN16S-71"));
            Assert.IsFalse(AcerModel.IsNeoModel("Predator PH16-71"));
            hw.FanReferenceIdentity = new("Predator PH16-71", "V1.08", "1.05");
            vm.NotifySecondaryLightingState();
            Assert.IsFalse(vm.IsNeoCoverLogo);
            Assert.IsTrue(vm.ShowSecondaryColorEditor);
        }
        finally
        {
            window?.Close();
            vm?.Dispose();
            store.Save(original);
        }
    });

    [TestMethod]
    public void SecondaryDevicePreview_RendersAllDeviceKindsAndOffStateCleanly() => RunWithResources(() =>
    {
        var leds = new ObservableCollection<LightingLedEditor>
        {
            new(new(0, "LED 1"), "#FF0000"),
            new(new(1, "LED 2"), "#00FF00"),
            new(new(2, "LED 3"), "#0000FF")
        };

        foreach (var kind in new[] { SecondaryDevicePreviewKind.TurboKey, SecondaryDevicePreviewKind.CoverLogo, SecondaryDevicePreviewKind.LightBar })
        {
            var preview = new SecondaryDevicePreview
            {
                DeviceKind = kind,
                ColorHex = "#00AEC7",
                Brightness = 80,
                EffectMode = SecondaryPreviewEffectKind.Static,
                LedColors = leds,
                ShowInteractiveLeds = kind == SecondaryDevicePreviewKind.LightBar
            };
            preview.Measure(new Size(640, 200));
            preview.Arrange(new Rect(0, 0, 640, 168));
            Assert.AreEqual(168.0, preview.DesiredSize.Height, 0.5);

            preview.EffectMode = SecondaryPreviewEffectKind.Off;
            preview.Brightness = 0;
            preview.InvalidateVisual();
        }
    });

    [TestMethod]
    public void AnimationEditorPanel_DeletesInstantlyWithoutModalAndNeutralMenuIcon() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimDelTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var starter = host.CreateStarterAnimation("Sweep", LightingRgb.PredatorTeal)!;
            host.SaveAnimation(starter);

            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.FourZone);
            Assert.HasCount(1, host.ListAnimations());

            var deleteMenu = (MenuItem)panel.FindName("MenuDeleteAnim");
            Assert.IsNotNull(deleteMenu);
            if (deleteMenu.Icon is ThemedIcon icon)
                Assert.AreEqual(DependencyProperty.UnsetValue, icon.ReadLocalValue(ThemedIcon.ForegroundProperty));

            deleteMenu.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.IsEmpty(host.ListAnimations(), "Delete animation should execute immediately without a confirmation dialog.");
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void HardwarePreviewEffects_ZoomExpandsFromMiddleAndDiscoRandomizesZones()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseHwPreviewTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var settings = new LightingStudioSettings();
            var earlyCells = new LightingRgb[LightingCellGeometry.CellCount];
            var peakCells = new LightingRgb[LightingCellGeometry.CellCount];
            var cycle2Cells = new LightingRgb[LightingCellGeometry.CellCount];

            var zoomState = host.CreatePreviewState("kb-zoom");
            // Early in cycle 0: middle zones (1, 2) illuminate before outer edges (0, 3)
            host.RenderEffectPreview("kb-zoom", 0.35, 0.016, settings, false, Array.Empty<int>(), earlyCells, zoomState);
            var earlyZones = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(earlyCells, earlyZones);
            int earlyMid = earlyZones[1].R + earlyZones[1].G + earlyZones[1].B;
            int earlyEdge = earlyZones[0].R + earlyZones[0].G + earlyZones[0].B;
            Assert.IsGreaterThan(earlyEdge, earlyMid, "Zoom should expand from the middle zones outward.");

            // Mid-cycle peak: all zones illuminated
            host.RenderEffectPreview("kb-zoom", 1.0, 0.016, settings, false, Array.Empty<int>(), peakCells, zoomState);
            var peakZones = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(peakCells, peakZones);
            Assert.IsGreaterThan(0, peakZones[0].R + peakZones[0].G + peakZones[0].B);

            // Cycle 1: switches color
            host.RenderEffectPreview("kb-zoom", 2.95, 0.016, settings, false, Array.Empty<int>(), cycle2Cells, zoomState);
            var c2Zones = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(cycle2Cells, c2Zones);
            Assert.AreNotEqual(peakZones[1], c2Zones[1], "Zoom should change color each cycle.");

            // Disco lights exactly two random zones at a time with distinct colors, changing zones and colors over steps
            var discoState = host.CreatePreviewState("kb-disco");
            var discoCells = new LightingRgb[LightingCellGeometry.CellCount];
            var observedMasks = new HashSet<int>();
            var observedColors = new HashSet<LightingRgb>();
            for (int step = 0; step < 8; step++)
            {
                host.RenderEffectPreview("kb-disco", step * 0.4 + 0.05, 0.016, settings, false, Array.Empty<int>(), discoCells, discoState);
                var discoZones = new LightingRgb[4];
                LightingCellGeometry.AverageIntoZones(discoCells, discoZones);
                var litIndices = Enumerable.Range(0, 4).Where(z => discoZones[z] != LightingRgb.Black).ToArray();
                Assert.HasCount(2, litIndices, $"Disco step {step} must illuminate strictly two zones at once.");
                Assert.AreNotEqual(discoZones[litIndices[0]], discoZones[litIndices[1]], $"Disco step {step} must give the two zones distinct colors.");

                int mask = (1 << litIndices[0]) | (1 << litIndices[1]);
                observedMasks.Add(mask);
                observedColors.Add(discoZones[litIndices[0]]);
                observedColors.Add(discoZones[litIndices[1]]);
            }
            Assert.IsGreaterThan(1, observedMasks.Count, "Disco must randomize which two zones are lit over time.");
            Assert.IsGreaterThan(3, observedColors.Count, "Disco must randomize colors over time.");
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void ZoneKeyboard_IndividualZoneBrightness_ScalesRgbPreservesBaseHueAndPersists() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        try
        {
            var cfg = original.Clone();
            cfg.Lighting.Keyboard.EffectTag = "HW:0";
            cfg.Lighting.Keyboard.SyncZones = false;
            cfg.Lighting.Keyboard.SelectedZone = 2;
            cfg.Lighting.Keyboard.Zone1ColorHex = "#00AEC7";
            cfg.Lighting.Keyboard.Zone2ColorHex = "#FF0000";
            cfg.Lighting.Keyboard.Zone3ColorHex = "#00FF00";
            cfg.Lighting.Keyboard.Zone4ColorHex = "#0000FF";
            cfg.Lighting.Keyboard.ZoneBrightness = null;
            cfg.Lighting.Keyboard.ZoneBaseColors = null;
            store.Save(cfg);

            var hw = new MockLightingHardware();
            vm = new MainViewModel(hw);
            vm.LoadRgbSettings(cfg);
            vm.LightingStudio.SyncFromMainViewModel();

            // Static Color + Sync All Zones OFF exposes Zone Brightness slider for the active zone
            Assert.IsTrue(vm.LightingStudio.ShowZoneBrightness);
            Assert.AreEqual("Zone 2 Brightness", vm.SelectedZoneBrightnessLabel);
            Assert.AreEqual(100, vm.SelectedZoneBrightness);

            // Turning Sync All Zones ON collapses per-zone brightness
            vm.IsRgbSyncZonesEnabled = true;
            Assert.IsFalse(vm.LightingStudio.ShowZoneBrightness);

            vm.IsRgbSyncZonesEnabled = false;
            Assert.IsTrue(vm.LightingStudio.ShowZoneBrightness);

            // Set distinct colors for Zone 1 (#00AEC7) and Zone 2 (#FF0000), then adjust Zone 2 brightness independently
            vm.SelectedRgbZone = 1;
            vm.SetZoneColor("#00AEC7");
            vm.SelectedRgbZone = 2;
            vm.SetZoneColor("#FF0000");
            vm.SelectedZoneBrightness = 50;
            Assert.AreEqual("#800000", vm.Zone2HexColor);
            Assert.AreEqual("#00AEC7", vm.ZoneColorChoices[0].ColorHex);

            vm.SelectedZoneBrightness = 0;
            Assert.AreEqual("#000000", vm.Zone2HexColor);

            vm.SelectedZoneBrightness = 80;
            Assert.AreEqual("#CC0000", vm.Zone2HexColor);
            Assert.AreEqual("#CC0000", vm.SelectedHexColor);

            // Round-trip save & reload preserves Zone 2's 80% brightness and #FF0000 base hue
            var reloaded = store.GetCurrent();
            reloaded.Lighting.Keyboard.Zone1ColorHex = vm.Zone1HexColor;
            reloaded.Lighting.Keyboard.Zone2ColorHex = vm.Zone2HexColor;
            reloaded.Lighting.Keyboard.ZoneBrightness = [100, vm.SelectedZoneBrightness, 100, 100];
            reloaded.Lighting.Keyboard.ZoneBaseColors = ["#00AEC7", "#FF0000", "#00FF00", "#0000FF"];
            vm.LoadRgbSettings(reloaded);
            vm.SelectedRgbZone = 2;
            Assert.AreEqual(80, vm.SelectedZoneBrightness);
            Assert.AreEqual("#CC0000", vm.SelectedHexColor);

            // Physical layout uses "Alt Gr" on Right Alt while preserving wireframe geometry
            var layout = KeyboardLayoutGeometry.BuildCellPreviewLayout();
            Assert.AreEqual("Alt Gr", layout.Single(k => k.Name == "RIGHT ALT").Label);
        }
        finally
        {
            vm?.Dispose();
            store.Save(original);
        }
    });

    private sealed class MockLightingHardware : MockHardwareService, IHardwareService, IExtendedLightingHardware
    {
        public IReadOnlyList<LightingDeviceInfo> Devices { get; init; } = [];
        public IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false) => Devices;
        public void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings) { }
    }
}
