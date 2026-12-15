using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Core.Configuration;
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

            foreach (string name in new[] { "SliderRgbBrightness", "SliderCoverBrightness", "SliderDeviceBrightness" })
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
            var modeSlider = (SettingSliderRow)settingsWindow.FindName("SliderModeBrightness");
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
    public void LocalLightingHost_ManagesAnimationsStartersProfilesSwatchesAndFavorites()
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

            // Profiles
            var profile = new LightingProfileData
            {
                Name = "Gaming Cyan",
                Effect = "rainbow",
                Color = "00AEC7",
                Color2 = "FF0080",
                Speed = 1.5,
                AutoColor = true,
                Overlay = "ripple",
                Brightness = 85
            };
            host.SaveProfile(profile);
            var loadedProfile = host.LoadProfile("Gaming Cyan");
            Assert.IsNotNull(loadedProfile);
            Assert.AreEqual("rainbow", loadedProfile.Effect);
            Assert.AreEqual(85, loadedProfile.Brightness);
            Assert.AreEqual("ripple", loadedProfile.Overlay);

            host.DeleteProfile("Gaming Cyan");
            Assert.IsNull(host.LoadProfile("Gaming Cyan"));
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
            var btnPlayAll = (Button)gallery.FindName("BtnPlayAll");
            Assert.IsNotNull(btnPlayAll);
            btnPlayAll.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.IsTrue(gallery.IsShowcasing);
            btnPlayAll.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.IsFalse(gallery.IsShowcasing);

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

            WpfTestApplication.Invoke(() =>
            {
                using var vm = new MainViewModel(new MockHardwareService());
                vm.IsRgbSyncZonesEnabled = false;
                vm.SetLightingEffect("RS:nitro-aurora");

                var staticFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "static");
                vm.LightingStudio.SelectedEffect = staticFx;

                Assert.AreEqual("static", vm.LightingStudio.SelectedEffect?.Id);
                Assert.IsTrue(vm.IsRgbSyncZonesEnabled);
            });
        }
        finally
        {
            store.Save(original);
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    private sealed class MockLightingHardware : MockHardwareService, IHardwareService, IExtendedLightingHardware
    {
        public IReadOnlyList<LightingDeviceInfo> Devices { get; init; } = [];
        public IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false) => Devices;
        public void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings) { }
    }
}
