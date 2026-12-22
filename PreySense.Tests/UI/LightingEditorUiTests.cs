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
    public void ColorEditorPanel_SecondarySlotEditsOnlySecondaryColorAndSwitchesBackToPrimary() => RunWithResources(() =>
    {
        var editor = new ColorEditorPanel { ShowSecondaryColor = true };
        var primary = new LightingRgb(0, 199, 100);
        var secondary = new LightingRgb(255, 64, 32);
        editor.SetColors(primary, secondary, false);
        var edits = new List<(int Slot, LightingRgb Color)>();
        editor.ColorChanged += (slot, color) => edits.Add((slot, color));
        ((RadioButton)editor.FindName("SecondaryColorSlot")).IsChecked = true;
        Assert.AreEqual(secondary, editor.ActiveColor);
        editor.ApplyPickedColor(Color.FromRgb(12, 34, 56));
        Assert.AreEqual(primary, editor.Color1);
        Assert.AreEqual(new LightingRgb(12, 34, 56), editor.Color2);
        Assert.AreEqual((1, new LightingRgb(12, 34, 56)), edits.Single());

        editor.ShowSecondaryColor = false;
        Assert.AreEqual(primary, editor.ActiveColor);
        Assert.AreEqual(Visibility.Collapsed, ((FrameworkElement)editor.FindName("ColorSlotSelector")).Visibility);
        Assert.HasCount(1, edits, "Changing visible slots must not emit a hardware color edit.");
    });

    [TestMethod]
    public void ColorEditorPanel_EffectColorCountPreservesSlotsAndCollapsesUnsupportedControls() => RunWithResources(() =>
    {
        var editor = new ColorEditorPanel { ShowSecondaryColor = true, ColorSlotCount = 4 };
        var first = new LightingRgb(1, 2, 3);
        var second = new LightingRgb(4, 5, 6);
        var third = new LightingRgb(7, 8, 9);
        var fourth = new LightingRgb(10, 11, 12);
        editor.SetColors(first, second, false);
        editor.SetExtendedColors(third, fourth);
        var lastSlot = -1;
        editor.ColorChanged += (slot, _) => lastSlot = slot;
        var fourthButton = (RadioButton)editor.FindName("FourthColorSlot");
        Assert.AreEqual(Visibility.Visible, fourthButton.Visibility);
        fourthButton.IsChecked = true;
        editor.ApplyPickedColor(Color.FromRgb(22, 33, 44));
        Assert.AreEqual(3, lastSlot);
        Assert.AreEqual(first, editor.Color1);
        Assert.AreEqual(second, editor.Color2);
        Assert.AreEqual(third, editor.Color3);
        Assert.AreEqual(new LightingRgb(22, 33, 44), editor.Color4);
        editor.ColorSlotCount = 3;
        Assert.AreEqual(Visibility.Visible, ((RadioButton)editor.FindName("ThirdColorSlot")).Visibility);
        Assert.AreEqual(Visibility.Collapsed, fourthButton.Visibility);
        editor.ColorSlotCount = 2;
        Assert.AreEqual(Visibility.Collapsed, ((RadioButton)editor.FindName("ThirdColorSlot")).Visibility);
        Assert.AreEqual(Visibility.Collapsed, fourthButton.Visibility);
        Assert.AreEqual(first, editor.ActiveColor);
        editor.ColorSlotCount = 4;
        Assert.AreEqual(Visibility.Visible, fourthButton.Visibility);
        Assert.AreEqual(new LightingRgb(22, 33, 44), editor.Color4);

        // R/G/B inputs stay synchronized with active color and hex box.
        var boxRed = (TextBox)editor.FindName("BoxRed");
        var boxGreen = (TextBox)editor.FindName("BoxGreen");
        var boxBlue = (TextBox)editor.FindName("BoxBlue");
        var boxHex = (TextBox)editor.FindName("BoxHex");
        Assert.AreEqual(editor.ActiveColor.R.ToString(), boxRed.Text);
        Assert.AreEqual(editor.ActiveColor.G.ToString(), boxGreen.Text);
        Assert.AreEqual(editor.ActiveColor.B.ToString(), boxBlue.Text);

        boxRed.Text = "18";
        boxGreen.Text = "171";
        boxBlue.Text = "205";
        Assert.AreEqual("#12ABCD", boxHex.Text);
        Assert.AreEqual(new LightingRgb(18, 171, 205), editor.ActiveColor);

        ((System.Windows.Controls.Primitives.RepeatButton)editor.FindName("BtnRedUp")).RaiseEvent(
            new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
        ((System.Windows.Controls.Primitives.RepeatButton)editor.FindName("BtnBlueDown")).RaiseEvent(
            new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
        Assert.AreEqual(new LightingRgb(19, 171, 204), editor.ActiveColor);
        Assert.AreEqual("#13ABCC", boxHex.Text);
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
            var galleryCards = (WrapPanel)gallery.FindName("PanelCards");

            Assert.IsTrue(tabLighting.IsChecked);
            Assert.AreEqual(Visibility.Visible, panelLighting.Visibility);
            Assert.AreEqual(Visibility.Collapsed, panelGallery.Visibility);
            Assert.AreEqual(Visibility.Collapsed, panelAnimations.Visibility);
            Assert.IsFalse(gallery.IsActive, "Gallery timer must stay stopped while Lighting tab is active.");
            Assert.IsEmpty(galleryCards.Children, "Gallery cards must stay deferred until the Gallery tab is opened.");

            // Switch to Gallery tab -> lazy-initializes cards and starts timer
            tabGallery.IsChecked = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Visible, panelGallery.Visibility);
            Assert.IsNotEmpty(galleryCards.Children, "Gallery cards must populate when switching to Gallery tab.");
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

        // Lasso starting from outside the layout bounds (deck edge padding) still selects zones cleanly
        var selected = new ObservableCollection<LightingLedEditor>();
        layout.SelectedKeys = selected;
        layout.SelectKeysInRectangle(new Rect(-10, -10, layout.DesiredSize.Width * 0.6, layout.DesiredSize.Height + 20), Array.Empty<LightingLedEditor>());
        Assert.IsGreaterThanOrEqualTo(2, selected.Count, "Lasso started from the outer deck edges must select intersected zones.");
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
    public void AnimationEditorPanel_ZoneKeyboardUpdatesZoneColorFromBrushColorChanged() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.FourZone);

            var btnNew = (Button)panel.FindName("BtnNewAnim");
            btnNew.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            var list = host.ListAnimations();
            Assert.HasCount(1, list);

            var animKeyboard = (RgbKeyboardLayout)panel.FindName("AnimKeyboard");
            var brushEditor = (ColorEditorPanel)panel.FindName("BrushEditor");
            animKeyboard.Measure(new Size(800, 300));
            animKeyboard.Arrange(new Rect(0, 0, 800, 300));

            var paintedZone = animKeyboard.PaintKeyAt(new Point(40, 80), erase: false);
            Assert.IsNotNull(paintedZone);

            var updatedColor = Color.FromRgb(0xFF, 0x22, 0x33);
            brushEditor.ApplyPickedColor(updatedColor);
            panel.FlushAndPause();

            Assert.AreEqual(updatedColor, animKeyboard.GetDisplayedColor(LightingCellGeometry.Keys[0].Cell));

            var saved = host.LoadAnimation(list[0]);
            Assert.IsNotNull(saved);
            var cells = saved.Frames[0].ToCells();
            foreach (var cell in LightingCellGeometry.Keys.Where(k => LightingCellGeometry.ZoneOf(k.Cell, 4) == 0).Select(k => k.Cell))
                Assert.AreEqual(new LightingRgb(0xFF, 0x22, 0x33), cells[cell]);
            foreach (var cell in LightingCellGeometry.Keys.Where(k => LightingCellGeometry.ZoneOf(k.Cell, 4) == 3).Select(k => k.Cell))
                Assert.AreEqual(LightingRgb.Black, cells[cell]);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void AnimationEditorPanel_FramesSummaryCapitalizesFramesAndScrollsHorizontallyWithMouseWheel() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.FourZone);

            var btnNew = (Button)panel.FindName("BtnNewAnim");
            btnNew.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            var btnNewFrame = (Button)panel.FindName("BtnNewFrame");
            for (int i = 0; i < 13; i++)
                btnNewFrame.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));

            var textSummary = (TextBlock)panel.FindName("TextSummary");
            StringAssert.Contains(textSummary.Text, "14 Frames");

            panel.Measure(new Size(640, 900));
            panel.Arrange(new Rect(0, 0, 640, 900));
            panel.UpdateLayout();

            var stripScroll = (ScrollViewer)panel.FindName("StripScroll");
            Assert.IsGreaterThan(0.0, stripScroll.ScrollableWidth, "14 frames should exceed viewport width so horizontal scroll is active.");

            var args = new System.Windows.Input.MouseWheelEventArgs(System.Windows.Input.Mouse.PrimaryDevice, Environment.TickCount, -120)
            {
                RoutedEvent = UIElement.PreviewMouseWheelEvent,
                Source = stripScroll
            };
            stripScroll.RaiseEvent(args);
            panel.UpdateLayout();

            Assert.IsTrue(args.Handled);
            Assert.IsGreaterThan(0.0, stripScroll.HorizontalOffset);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void AnimationEditorPanel_TypingOverlayPopulatesUpdatesHostAndSyncs() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new AnimationEditorPanel();
            string? raisedOverlay = "unset";
            panel.OverlayEffectChanged += id => raisedOverlay = id;

            panel.Initialize(host, LightingKeyboardTopology.FourZone);

            var comboOverlay = (ComboBox)panel.FindName("ComboAnimTypingOverlay");
            var zoneItems = comboOverlay.Items.OfType<LightingEffectDescriptor>().ToList();
            Assert.AreEqual("__NONE__", zoneItems[0].Id);
            Assert.IsTrue(zoneItems.Any(i => i.Id == "nitro-type-flash"));
            Assert.IsTrue(zoneItems.Any(i => i.Id == "nitro-type-ripple"));
            Assert.AreEqual("__NONE__", ((LightingEffectDescriptor)comboOverlay.SelectedItem!).Id);

            comboOverlay.SelectedItem = zoneItems.Single(i => i.Id == "nitro-type-ripple");
            Assert.AreEqual("nitro-type-ripple", host.Settings.OverlayEffectId);
            Assert.AreEqual("nitro-type-ripple", raisedOverlay);

            host.SetOverlayEffect("nitro-type-flash");
            panel.SyncOverlayFromHost();
            Assert.AreEqual("nitro-type-flash", ((LightingEffectDescriptor)comboOverlay.SelectedItem!).Id);

            panel.UpdateTopology(LightingKeyboardTopology.PerKey);
            var perKeyItems = comboOverlay.Items.OfType<LightingEffectDescriptor>().ToList();
            Assert.AreEqual("__NONE__", perKeyItems[0].Id);
            Assert.IsFalse(perKeyItems.Any(i => i.Id == "nitro-type-flash"));
            Assert.IsGreaterThan(1, perKeyItems.Count);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void AnimationEditorPanel_DragReorderMovesFramesAcrossIndicesAndSupportsUndo() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.PerKey);

            ((Button)panel.FindName("BtnNewAnim")).RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            var boxHold = (TextBox)panel.FindName("BoxHoldSeconds");
            var btnNewFrame = (Button)panel.FindName("BtnNewFrame");
            var btnUndo = (Button)panel.FindName("BtnUndo");

            void SetHold(string val)
            {
                boxHold.Text = val;
                boxHold.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            }

            SetHold("0.10");
            btnNewFrame.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            SetHold("0.20");
            btnNewFrame.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            SetHold("0.30");

            string animName = host.ListAnimations()[0];
            var dropIndicator = (Border)panel.FindName("FrameDropIndicator");
            Assert.AreEqual(Visibility.Collapsed, dropIndicator.Visibility);

            panel.MoveFrame(0, 2);
            panel.FlushAndPause();
            var reordered = host.LoadAnimation(animName)!;
            CollectionAssert.AreEqual(new[] { 0.20, 0.30, 0.10 }, reordered.Frames.Select(f => f.Hold).ToArray());

            panel.MoveFrame(2, 1);
            panel.FlushAndPause();
            reordered = host.LoadAnimation(animName)!;
            CollectionAssert.AreEqual(new[] { 0.20, 0.10, 0.30 }, reordered.Frames.Select(f => f.Hold).ToArray());

            btnUndo.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            panel.FlushAndPause();
            reordered = host.LoadAnimation(animName)!;
            CollectionAssert.AreEqual(new[] { 0.20, 0.30, 0.10 }, reordered.Frames.Select(f => f.Hold).ToArray());
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void AnimationEditorPanel_PlayingFrameOutlineStarterAndSelectedFrameActions() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimUiTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            Assert.IsFalse(host.StarterNames.Contains("Waterfall"), "Waterfall should be removed from animation starters.");

            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.FourZone);

            ((Button)panel.FindName("BtnNewAnim")).RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            var btnMoveEarlier = (Button)panel.FindName("BtnMoveFrameEarlier");
            var btnMoveLater = (Button)panel.FindName("BtnMoveFrameLater");
            var menuApplyTimesAll = (MenuItem)panel.FindName("MenuApplyTimesAll");
            Assert.IsFalse(btnMoveEarlier.IsEnabled);
            Assert.IsFalse(btnMoveLater.IsEnabled);
            Assert.IsFalse(menuApplyTimesAll.IsEnabled);

            ((Button)panel.FindName("BtnNewFrame")).RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            ((Button)panel.FindName("BtnNewFrame")).RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.IsTrue(btnMoveEarlier.IsEnabled);
            Assert.IsFalse(btnMoveLater.IsEnabled);
            Assert.IsTrue(menuApplyTimesAll.IsEnabled);

            var btnFrameMenu = (Button)panel.FindName("BtnFrameMenu");
            var frameMenu = btnFrameMenu.ContextMenu!;
            Assert.HasCount(2, frameMenu.Items);
            Assert.AreSame(panel.FindName("MenuShiftCopy"), frameMenu.Items[0]);
            Assert.AreSame(menuApplyTimesAll, frameMenu.Items[1]);

            var comboMusic = (ComboBox)panel.FindName("ComboMusicSync");
            comboMusic.SelectedIndex = 1; // Beat
            var summary = (TextBlock)panel.FindName("TextSummary");
            StringAssert.Contains(summary.Text, "One Frame per Beat");

            var btnPlay = (System.Windows.Controls.Primitives.ToggleButton)panel.FindName("BtnPlayAnim");
            comboMusic.SelectedIndex = 0; // None (time-based playback)
            btnPlay.IsChecked = true;

            var strip = (StackPanel)panel.FindName("PanelStrip");
            var accent = (Brush)panel.FindResource("AccentBrush");
            var subtle = (Brush)panel.FindResource("BorderSubtleBrush");

            Assert.AreSame(accent, ((Border)strip.Children[0]).BorderBrush);
            Assert.AreSame(subtle, ((Border)strip.Children[1]).BorderBrush);

            var renderFrame = new PreySense.Lighting.Frame();
            var settings = new PreySense.Lighting.EffectSettings();
            PreySense.Lighting.Effects.Animation.Render(renderFrame, new PreySense.Lighting.EffectContext(0.0, 0.0, 0.01, settings, null, Array.Empty<int>()));
            PreySense.Lighting.Effects.Animation.Render(renderFrame, new PreySense.Lighting.EffectContext(0.55, 0.55, 0.55, settings, null, Array.Empty<int>()));
            Assert.AreEqual(1, host.ActiveAnimationFrameIndex);

            panel.TickPlayPreview();
            Assert.AreSame(subtle, ((Border)strip.Children[0]).BorderBrush);
            Assert.AreSame(accent, ((Border)strip.Children[1]).BorderBrush);

            panel.PausePlayback();
            Assert.AreNotEqual(true, btnPlay.IsChecked, "PausePlayback must reset the Play toggle cleanly.");
            btnPlay.IsChecked = true;
            Assert.IsTrue(btnPlay.IsChecked.GetValueOrDefault(), "Play toggle must re-arm after PausePlayback.");
        }
        finally
        {
            PreySense.Lighting.Effects.Animation.Show(null);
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

            var btnEditAsAnimation = (Button)gallery.FindName("BtnEditAsAnimation");
            Assert.IsNotNull(btnEditAsAnimation);
            Assert.IsNull(gallery.FindName("BtnCustomize"));
            Assert.IsFalse(btnEditAsAnimation.IsEnabled, "Initial 'mode' selection must not fall back to the first editable card.");
            gallery.HighlightActiveEffect("pat-dissolve");
            Assert.IsTrue(btnEditAsAnimation.IsEnabled);
            gallery.HighlightActiveEffect("reactive");
            Assert.IsFalse(btnEditAsAnimation.IsEnabled);
            gallery.HighlightActiveEffect("mode");
            Assert.IsFalse(btnEditAsAnimation.IsEnabled, "'mode' must keep Edit as Animation disabled.");
            gallery.HighlightActiveEffect("non-existent-effect-id");
            Assert.IsFalse(btnEditAsAnimation.IsEnabled, "Unknown effect IDs must not fall back to an editable card.");
            gallery.HighlightActiveEffect(null);
            Assert.IsFalse(btnEditAsAnimation.IsEnabled);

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

                foreach (string colorEditableId in new[] { "nitro-type-ripple", "nitro-type-flash" })
                {
                    var fx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == colorEditableId);
                    vm.LightingStudio.SelectedEffect = fx;
                    Assert.IsTrue(vm.LightingStudio.ShowColorControls, $"'{colorEditableId}' should expose the Colors wheel and swatches.");
                    Assert.IsFalse(vm.LightingStudio.ShowPaintActions, $"'{colorEditableId}' should not show Fill All / Clear actions.");
                    Assert.IsTrue(vm.LightingStudio.ShowAutoColor, $"'{colorEditableId}' should expose Auto Color below Typing Effect Overlay.");
                }

                var heatFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-type-heat");
                vm.LightingStudio.SelectedEffect = heatFx;
                Assert.IsTrue(vm.LightingStudio.ShowAutoColor, "Zone Heat must expose Auto Color.");
                Assert.IsTrue(vm.LightingStudio.ShowColorControls, "Zone Heat exposes Colors card to host Auto Color switch.");
                Assert.IsFalse(vm.LightingStudio.ShowPrimaryColor);
                Assert.IsFalse(vm.LightingStudio.ShowSecondaryColor);

                var sweep = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-sweep");
                vm.LightingStudio.SelectedEffect = sweep;
                Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor);
                Assert.IsTrue(vm.LightingStudio.ShowSecondaryColor);
                Assert.IsTrue(vm.LightingStudio.ShowAutoColor);
                Assert.IsFalse(vm.LightingStudio.ShowPaintActions);

                vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-forest");
                Assert.IsFalse(vm.LightingStudio.ShowColorControls, "Fixed-palette Forest Light must not offer ineffective color controls.");

                // Typing Effect Overlays own their own color & Auto Color controls in the gear popup, leaving main controls untouched.
                vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == "nitro-type-heat");
                Assert.IsFalse(vm.LightingStudio.ShowColorControls, "Main Colors card must remain unaffected by Zone Heat overlay.");
                Assert.IsFalse(vm.LightingStudio.ShowAutoColor, "Main Auto Color switch must remain unaffected by Zone Heat overlay.");
                Assert.IsTrue(vm.LightingStudio.ShowOverlaySettingsButton, "Zone Heat typing overlay should show overlay settings button for Auto Color.");
                Assert.IsTrue(vm.LightingStudio.ShowOverlayAutoColor);
                Assert.IsFalse(vm.LightingStudio.ShowOverlayPrimaryColor, "Zone Heat typing overlay must not show a color wheel.");

                foreach (string colorOverlayId in new[] { "nitro-type-flash", "nitro-type-ripple" })
                {
                    vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == colorOverlayId);
                    Assert.IsFalse(vm.LightingStudio.ShowColorControls, $"'{colorOverlayId}' overlay must not hijack the main Colors card.");
                    Assert.IsFalse(vm.LightingStudio.ShowAutoColor, $"'{colorOverlayId}' overlay must not hijack main Auto Color.");
                    Assert.IsTrue(vm.LightingStudio.ShowOverlaySettingsButton);
                    Assert.IsTrue(vm.LightingStudio.ShowOverlayPrimaryColor, $"'{colorOverlayId}' overlay must expose Color in popup.");
                    Assert.IsTrue(vm.LightingStudio.ShowOverlayAutoColor, $"'{colorOverlayId}' overlay must expose Auto Color in popup.");
                }
                vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == "__NONE__");
                Assert.IsFalse(vm.LightingStudio.ShowOverlaySettingsButton);

                foreach (var typingOrMusicFx in vm.LightingStudio.AllKeyboardEffects.Where(e =>
                             e.UsesKeys || e.UsesAudio || e.Category is LightingCategoryIds.Typing or LightingCategoryIds.Music))
                {
                    vm.LightingStudio.SelectedEffect = typingOrMusicFx;
                    Assert.IsFalse(vm.LightingStudio.ShowSpeedControl, $"Typing/music effect '{typingOrMusicFx.Id}' must not show Animation Speed.");
                }

                vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-aurora");
                Assert.IsTrue(vm.LightingStudio.ShowSoftwareSpeedControl, "Animated software effects should still show Animation Speed.");
            });
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    public void KeyboardWindow_SwitchingBetweenModeAndStatic_TogglesColorAndSwatchCard() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            var cfg = original.Clone();
            cfg.Lighting.Keyboard.EffectTag = "MODE";
            store.Save(cfg);

            vm = new MainViewModel(new MockHardwareService());
            vm.LoadRgbSettings(cfg);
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

            var cardColor = (Border)window.FindName("CardColorEditor");
            var colRight = (ColumnDefinition)window.FindName("ColEditorRight");
            var studioColor = (ColorEditorPanel)window.FindName("StudioColorEditor");
            var swatches = (WrapPanel)studioColor.FindName("PanelSwatches");
            var combo = (ComboBox)window.FindName("ComboSoftwareSelect");
            var previewHeaderRow = (Grid)window.FindName("PreviewHeaderRow");
            var btnPaintMode = (System.Windows.Controls.Primitives.ToggleButton)window.FindName("BtnPaintMode");

            Assert.AreEqual(Visibility.Collapsed, btnPaintMode.Visibility);
            double headerHeightWithoutPaintTools = previewHeaderRow.ActualHeight;
            Assert.AreEqual(Visibility.Collapsed, cardColor.Visibility, "Mode should start with Colors card collapsed.");
            Assert.AreEqual(0.0, colRight.Width.Value, 0.1);

            var staticFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "static");
            var modeFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "mode");

            combo.SelectedItem = staticFx;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            // Draft changes on SliderZoneBrightness must not break ValueText updates when switching zones
            var zoneBriSlider = (SettingSliderRow)window.FindName("SliderZoneBrightness");
            var zoneBriText = (TextBlock)zoneBriSlider.FindName("ValueTextBlock");
            vm.IsRgbSyncZonesEnabled = false;
            vm.SelectedZoneColorIndex = 0;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            zoneBriSlider.PreviewValueText("35%");
            Assert.AreEqual("35%", zoneBriText.Text);
            vm.SelectedZoneBrightness = 40;
            Assert.AreEqual("40%", zoneBriText.Text);
            vm.SelectedZoneColorIndex = 1;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(100, vm.SelectedZoneBrightness);
            Assert.AreEqual("100%", zoneBriText.Text, "Switching to another zone must update SliderZoneBrightness text after draft preview.");

            Assert.IsFalse(vm.LightingStudio.IsModeSelected);
            Assert.AreEqual(Visibility.Visible, btnPaintMode.Visibility);
            Assert.AreEqual(headerHeightWithoutPaintTools, previewHeaderRow.ActualHeight, 0.1, "Preview header height must not shift when Paint/Erase tools appear.");
            Assert.IsTrue(vm.LightingStudio.ShowColorControls);
            Assert.AreEqual(Visibility.Visible, cardColor.Visibility, "Switching from Mode to Static Color must reveal the Colors/Swatches card.");
            Assert.IsTrue(colRight.Width.IsStar);
            Assert.AreEqual(2, Grid.GetColumn(cardColor));
            Assert.AreEqual(0, Grid.GetRow(cardColor));
            Assert.IsGreaterThanOrEqualTo(10, swatches.Children.Count, "Swatches wrap panel must remain populated in Static Color.");
            var cardEffect = (Border)window.FindName("CardEffectEditor");
            var paintActions = (FrameworkElement)studioColor.FindName("PanelColorActions");
            Assert.AreEqual(cardEffect.ActualHeight, cardColor.ActualHeight, 1.0, "Effect and Colors cards should stay the same height.");
            double actionsBottom = paintActions.TranslatePoint(new Point(0, paintActions.ActualHeight), studioColor).Y;
            Assert.AreEqual(studioColor.ActualHeight, actionsBottom, 1.0, "Fill All / Clear actions should anchor to the bottom of Colors card without trailing whitespace.");

            combo.SelectedItem = modeFx;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Collapsed, cardColor.Visibility);

            Assert.IsTrue(studioColor.ShowAutoColor || !vm.LightingStudio.ShowAutoColor);
            var btnOverlaySettings = (Button)window.FindName("BtnOverlaySettings");
            var overlayColor = (ColorEditorPanel)window.FindName("OverlayColorEditor");
            vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-forest");
            vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == "nitro-type-heat");
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Collapsed, cardColor.Visibility);
            Assert.IsFalse(studioColor.ShowAutoColor);
            Assert.AreEqual(Visibility.Visible, btnOverlaySettings.Visibility);
            Assert.IsTrue(btnOverlaySettings.IsEnabled);
            Assert.IsFalse(overlayColor.ShowPrimaryColor);
            Assert.IsTrue(overlayColor.ShowAutoColor);

            vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == "nitro-type-flash");
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Collapsed, cardColor.Visibility, "Main Colors card belongs only to main effect.");
            Assert.IsFalse(studioColor.ShowAutoColor, "Main Auto Color switch belongs only to main effect.");
            Assert.AreEqual(Visibility.Visible, btnOverlaySettings.Visibility);
            Assert.IsTrue(btnOverlaySettings.IsEnabled);
            Assert.IsTrue(overlayColor.ShowPrimaryColor);
            Assert.IsTrue(overlayColor.ShowAutoColor);
            vm.IsOverlayAutoColor = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsFalse(vm.LightingStudio.ShowOverlayPrimaryColor, "Overlay Auto Color ON must hide color wheel inside overlay popup.");
            vm.IsOverlayAutoColor = false;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsTrue(vm.LightingStudio.ShowOverlayPrimaryColor);
            vm.LightingStudio.SelectedOverlay = vm.LightingStudio.OverlayEffects.First(o => o.Id == "__NONE__");
            Assert.AreEqual(Visibility.Visible, btnOverlaySettings.Visibility);
            Assert.IsFalse(btnOverlaySettings.IsEnabled);

            combo.SelectedItem = staticFx;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(Visibility.Visible, cardColor.Visibility);

            // Switching to Forest Light disables interactive keyboard selection and prevents click from breaking the animation
            var preview = (RgbKeyboardLayout)window.FindName("PreviewKeyboard");
            var previewDeckBorder = (Border)window.FindName("PreviewDeckBorder");
            Assert.IsNotNull(previewDeckBorder);
            previewDeckBorder.RaiseEvent(new System.Windows.Input.MouseButtonEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, System.Windows.Input.MouseButton.Left)
            {
                RoutedEvent = UIElement.MouseLeftButtonDownEvent,
                Source = previewDeckBorder
            });
            preview.RaiseEvent(new System.Windows.Input.MouseButtonEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, System.Windows.Input.MouseButton.Left)
            {
                RoutedEvent = UIElement.MouseLeftButtonUpEvent,
                Source = preview
            });
            var forestFx = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-forest");
            combo.SelectedItem = forestFx;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            Assert.IsFalse(preview.IsInteractive, "Animated effects must disable PreviewKeyboard selection/drag interaction.");
            Assert.IsNull(vm.SelectedLightingKey);
            preview.RaiseEvent(new System.Windows.Input.MouseButtonEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, System.Windows.Input.MouseButton.Left)
            {
                RoutedEvent = UIElement.MouseLeftButtonDownEvent,
                Source = preview
            });
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsNull(vm.SelectedLightingKey, "Clicking PreviewKeyboard during Forest Light must not select a key/zone.");
            Assert.AreEqual("RS:nitro-forest", vm.LightingEffectTag);
        }
        finally
        {
            window?.Close();
            vm?.Dispose();
            store.Save(original);
        }
    });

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
            Assert.AreEqual("Custom Animation", effects.Single(e => e.Id == "animation").DefaultName);
            Assert.IsTrue(host.StarterNames.Contains("Rainbow Drift"), "Starter names should expose title-cased Rainbow Drift.");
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
            var secondaryHeader = (StackPanel)window.FindName("SecondaryPreviewHeader");
            Assert.IsFalse(secondaryHeader.Children.OfType<Border>().Any(), "Secondary device header must not show a mode badge pill.");
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard));
            Assert.IsFalse(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.Off), "Off must live on header toggle button, not inside mode dropdown.");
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

            // Switch to Breathing on Turbo Key -> shows color editor, speed & brightness
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Name == "Breathing");
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.IsTrue(vm.ShowSecondarySpeed);
            Assert.IsTrue(vm.ShowSecondaryColorEditor);

            // Switch to Off via header button -> blanks/dims preview while preserving selected mode & parameters
            vm.IsSecondaryLightingOff = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsFalse(vm.DeviceLightingEnabled);
            Assert.AreEqual(SecondaryPreviewEffectKind.Off, vm.SecondaryPreviewEffect);
            Assert.AreEqual(0, vm.SecondaryPreviewBrightness);
            Assert.AreEqual("Breathing", vm.SelectedSecondaryLightingMode?.Name);
            vm.IsSecondaryLightingOff = false;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsTrue(vm.DeviceLightingEnabled);
            Assert.AreEqual(SecondaryPreviewEffectKind.Breathing, vm.SecondaryPreviewEffect);

            // Switch to Cover Logo -> migrated legacy Enabled=false turns Off toggle ON while preserving Brightness=75 & Color=#FF4400
            vm.SelectedLightingDevice = hw.Devices[2];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(initialWidth, window.Width, 0.5);
            Assert.AreEqual(SecondaryDevicePreviewKind.CoverLogo, vm.SecondaryPreviewKind);
            Assert.AreEqual(LocalizationService.Get("Cover_Logo"), vm.SecondaryDeviceTitle);
            Assert.IsFalse(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.Off));
            Assert.IsTrue(vm.IsSecondaryLightingOff);
            Assert.IsFalse(vm.IsSecondaryLightingEnabled);
            Assert.IsFalse(vm.IsCoverLightingEnabled);
            Assert.AreEqual(SecondaryPreviewEffectKind.Off, vm.SecondaryPreviewEffect);
            Assert.AreEqual(75, vm.CoverBrightness);
            Assert.AreEqual("#FF4400", vm.CoverHexColor);

            vm.IsSecondaryLightingOff = false;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 1);
            Assert.IsFalse(vm.IsSecondaryLightingOff);
            Assert.AreEqual(SecondaryPreviewEffectKind.Static, vm.SecondaryPreviewEffect);
            Assert.IsTrue(vm.ShowSecondaryColorEditor);
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.AreEqual(75, vm.SecondaryBrightness);

            // Cover Logo Breathing does not take a color (hides color editor) and shows speed & brightness
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 2);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);
            Assert.IsTrue(vm.ShowSecondaryBrightness);
            Assert.IsTrue(vm.ShowSecondarySpeed);

            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 1);

            // Switch to Dynamic Bar -> exposes Sync With Keyboard, software effects, colors for animated modes, Sync All LEDs + LED grid in Static
            vm.SelectedLightingDevice = hw.Devices[3];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(initialWidth, window.Width, 0.5);
            Assert.AreEqual(SecondaryDevicePreviewKind.LightBar, vm.SecondaryPreviewKind);
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard));
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SoftwareEffect));
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == -1);
            Assert.IsTrue(vm.ShowSecondarySyncAllLeds);
            Assert.IsTrue(vm.ShowSecondaryIndividualLedGrid);
            Assert.IsTrue(vm.ShowLightBarGradientAction);

            // Neo model flag tracks PHN vs PH models for rear lightbar style (while Cover Logo always uses the 6-bar Predator lid emblem)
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
    public void SecondaryDeviceSync_MatchesHardwareEffectsFallsBackToNeonAndStreamsSoftware() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            var hw = new MockLightingHardware
            {
                Devices =
                [
                    new("kbd-perkey", "Acer USB keyboard (0117)", "Keyboard",
                        Enumerable.Range(0, 26).Select(i => new LightingLedInfo(i, ((char)('A' + i)).ToString())).ToArray(),
                        [
                            new(-1, "Static / individual keys"),
                            new(2, "Breathing", SupportsSpeed: true),
                            new(3, "Wave", SupportsSpeed: true, DirectionFlags: 0x0eu),
                            new(8, "Neon", SupportsSpeed: true)
                        ],
                        "PerKey"),
                    new("hotkey-1", "Turbo Key", "Hotkey",
                        [new(0, "LED 1")],
                        [new(2, "Static"), new(4, "Breathing", SupportsSpeed: true, SpeedMaximum: 5), new(5, "Neon", SupportsSpeed: true, SupportsColor: false, SpeedMaximum: 5)],
                        "Turbo Key"),
                    new("acer-hid-logo-83", "Cover Logo", "Logo",
                        [new(0, "LED 1")],
                        [new(2, "Static"), new(4, "Breathing", SupportsSpeed: true, SpeedMaximum: 5), new(5, "Neon", SupportsSpeed: true, SupportsColor: false, SpeedMaximum: 5)],
                        "Cover Logo"),
                    new("bar-1", "Rear Lightbar", "Lightbar",
                        [new(0, "LED 1"), new(1, "LED 2"), new(2, "LED 3")],
                        [
                            new(-1, "Custom colors"),
                            new(1, "Breathing", SupportsSpeed: true, SpeedMaximum: 5),
                            new(2, "Neon", SupportsSpeed: true, SupportsColor: false, SpeedMaximum: 5),
                            new(4, "Wave", SupportsSpeed: true, DirectionFlags: 0x0eu, SpeedMaximum: 5),
                            new(5, "Ripple", SupportsSpeed: true, DirectionFlags: 2u, SpeedMaximum: 5)
                        ],
                        "Light Bar")
                ]
            };

            vm = new MainViewModel(hw);
            window = new KeyboardWindow
            {
                DataContext = vm,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            window.Show();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            vm.IsKeyboardLightingEnabled = true;

            // LightBar synced: Static -> Static, Wave (HW:3) -> Animated (Wave exists), Neon (HW:8) -> Neon, Zone Heat -> Animated + SoftwareEffectId
            vm.SelectedLightingDevice = hw.Devices[3];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard);
            vm.SetLightingEffect("HW:0");
            Assert.AreEqual(SecondaryPreviewEffectKind.Static, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("HW:2"); // Per-key USB Breathing
            Assert.AreEqual(SecondaryPreviewEffectKind.Breathing, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("HW:3"); // Wave (LightBar supports Wave)
            Assert.AreEqual(SecondaryPreviewEffectKind.Animated, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("HW:8"); // Neon
            Assert.AreEqual(SecondaryPreviewEffectKind.Neon, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("RS:nitro-type-heat");
            Assert.AreEqual(SecondaryPreviewEffectKind.Animated, vm.SecondaryPreviewEffect);
            Assert.AreEqual("nitro-type-heat", vm.SecondaryPreviewSoftwareEffectId);

            // Cover Logo synced: Zone Heat -> Animated + SoftwareEffectId (never Neon), HW:3 Wave (not on logo) -> Neon fallback, HW:2 Breathing -> Breathing, RS:static -> Static
            vm.SelectedLightingDevice = hw.Devices[2];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard);
            Assert.AreEqual(SecondaryPreviewEffectKind.Animated, vm.SecondaryPreviewEffect);
            Assert.AreEqual("nitro-type-heat", vm.SecondaryPreviewSoftwareEffectId);
            vm.SetLightingEffect("HW:3");
            Assert.AreEqual(SecondaryPreviewEffectKind.Neon, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("HW:2");
            Assert.AreEqual(SecondaryPreviewEffectKind.Breathing, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("RS:static");
            Assert.AreEqual(SecondaryPreviewEffectKind.Static, vm.SecondaryPreviewEffect);

            // Turbo Key synced: RS:rainbow -> Animated + "rainbow", HW:3 Wave -> Neon fallback, RS:custom -> Static
            vm.SelectedLightingDevice = hw.Devices[1];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard);
            vm.SetLightingEffect("RS:rainbow");
            Assert.AreEqual(SecondaryPreviewEffectKind.Animated, vm.SecondaryPreviewEffect);
            Assert.AreEqual("rainbow", vm.SecondaryPreviewSoftwareEffectId);
            vm.SetLightingEffect("HW:3");
            Assert.AreEqual(SecondaryPreviewEffectKind.Neon, vm.SecondaryPreviewEffect);
            vm.SetLightingEffect("RS:custom");
            Assert.AreEqual(SecondaryPreviewEffectKind.Static, vm.SecondaryPreviewEffect);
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

        foreach (var kind in new[] { SecondaryDevicePreviewKind.TurboKey, SecondaryDevicePreviewKind.CoverLogo, SecondaryDevicePreviewKind.BaseLogo, SecondaryDevicePreviewKind.LightBar })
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

            if (kind is SecondaryDevicePreviewKind.CoverLogo or SecondaryDevicePreviewKind.LightBar)
            {
                preview.IsNeoLogo = true;
                preview.EffectMode = SecondaryPreviewEffectKind.Static;
                preview.Brightness = 80;
                preview.Arrange(new Rect(0, 0, 640, 168));
                preview.InvalidateVisual();
            }
        }

        // Cover Logo Breathing changes color on every breath cycle, while Turbo Key Breathing keeps its selected color
        var coverBreath = new SecondaryDevicePreview
        {
            DeviceKind = SecondaryDevicePreviewKind.CoverLogo,
            ColorHex = "#FF4400",
            Brightness = 100,
            Speed = 1.0,
            EffectMode = SecondaryPreviewEffectKind.Breathing
        };
        var c0 = coverBreath.ResolveDisplayColorAndLevelAt(1.5);
        var c1 = coverBreath.ResolveDisplayColorAndLevelAt(4.5);
        var cDark = coverBreath.ResolveDisplayColorAndLevelAt(3.0);
        Assert.AreNotEqual(c0.Color, c1.Color, "Cover Logo Breathing must change color on every breath.");
        Assert.AreEqual(0.0, cDark.Level, 0.001);

        var turboBreath = new SecondaryDevicePreview
        {
            DeviceKind = SecondaryDevicePreviewKind.TurboKey,
            ColorHex = "#FF4400",
            Brightness = 100,
            Speed = 1.0,
            EffectMode = SecondaryPreviewEffectKind.Breathing
        };
        var t0 = turboBreath.ResolveDisplayColorAndLevelAt(1.5);
        var t1 = turboBreath.ResolveDisplayColorAndLevelAt(4.5);
        Assert.AreEqual(Color.FromRgb(0xFF, 0x44, 0x00), t0.Color);
        Assert.AreEqual(t0.Color, t1.Color);

        // Cover Logo synced to Zone Heat or software animations renders the live/software effect instead of Neon rainbow
        var syncedCover = new SecondaryDevicePreview
        {
            DeviceKind = SecondaryDevicePreviewKind.CoverLogo,
            ColorHex = "#FF4400",
            Brightness = 100,
            Speed = 1.0,
            SoftwareEffectId = "nitro-type-heat",
            EffectMode = SecondaryPreviewEffectKind.Animated
        };
        // Cold Zone Heat offline frame has no active key heat -> stays unlit (Black), not Neon HSV rainbow
        var cold = syncedCover.ResolveDisplayColorAndLevelAt(1.0);
        Assert.AreEqual(Color.FromRgb(0, 0, 0), cold.Color);

        // Live synced frame drives Cover Logo & Turbo Key with the averaged active key color
        var liveCells = new LightingRgb[128];
        liveCells[5] = new LightingRgb(0xFF, 0x60, 0x10);
        syncedCover.UpdateLiveSyncedFrame(liveCells);
        var warm = syncedCover.ResolveDisplayColorAndLevelAt(1.0);
        Assert.AreEqual(Color.FromRgb(0xFF, 0x60, 0x10), warm.Color);
    });

    [TestMethod]
    public void ContinuousHeliosLightBarArtwork_ModelMappingAndStatesRenderAndPreserveHitTesting() => RunWithResources(() =>
    {
        Assert.IsTrue(AcerModel.IsContinuousHeliosLightBarModel("Predator PH16-72"));
        Assert.IsTrue(AcerModel.IsContinuousHeliosLightBarModel("PH18-72"));
        Assert.IsFalse(AcerModel.IsContinuousHeliosLightBarModel("Predator PH16-71"));
        Assert.IsFalse(AcerModel.IsContinuousHeliosLightBarModel("Predator PHN16S-71"));
        Assert.IsFalse(AcerModel.IsContinuousHeliosLightBarModel(null));

        var leds = new ObservableCollection<LightingLedEditor>
        {
            new(new(0, "LED 1"), "#FF0000"),
            new(new(1, "LED 2"), "#000000"),
            new(new(2, "LED 3"), "#00FF80"),
            new(new(3, "LED 4"), "#0066FF")
        };

        var preview = new SecondaryDevicePreview
        {
            DeviceKind = SecondaryDevicePreviewKind.LightBar,
            IsContinuousLightBar = true,
            IsNeoLogo = false,
            ColorHex = "#00AEC7",
            Brightness = 100,
            EffectMode = SecondaryPreviewEffectKind.Static,
            LedColors = leds,
            ShowInteractiveLeds = true,
            SyncAllLeds = false
        };

        var artwork = preview.ContinuousLightBarArtwork;
        preview.Measure(new Size(640, 200));
        preview.Arrange(new Rect(0, 0, 640, 168));

        static void RenderToVisual(SecondaryDevicePreview target)
        {
            var dv = new System.Windows.Media.DrawingVisual();
            using var dc = dv.RenderOpen();
            var onRender = typeof(SecondaryDevicePreview).GetMethod(
                "OnRender",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
            onRender.Invoke(target, [dc]);
        }

        // 1. Static individual LED gradient + black LED preserves neutral mirror (alpha == 0)
        RenderToVisual(preview);
        Assert.AreSame(artwork, preview.ContinuousLightBarArtwork, "Renderer must be instantiated once per SecondaryDevicePreview.");
        Assert.HasCount(4, artwork.CoreBrush.GradientStops);
        Assert.HasCount(4, artwork.MirrorTintBrush.GradientStops);
        Assert.AreEqual(Color.FromRgb(0xFF, 0x00, 0x00), artwork.CoreBrush.GradientStops[0].Color);
        Assert.AreEqual(Color.FromRgb(0x00, 0x66, 0xFF), artwork.CoreBrush.GradientStops[3].Color);
        Assert.IsGreaterThan((byte)0, artwork.MirrorTintBrush.GradientStops[0].Color.A);
        Assert.AreEqual((byte)0, artwork.MirrorTintBrush.GradientStops[1].Color.A,
            "Unlit black LEDs must not darken or tint the neutral silver mirror.");

        // 2. Hit testing and LED selection
        Assert.HasCount(4, preview.SegmentHitRects);
        var hitSegment = preview.SegmentHitRects[2];
        var clickPoint = new Point(hitSegment.Left + hitSegment.Width * 0.5, hitSegment.Top + hitSegment.Height * 0.5);
        var hitMethod = typeof(SecondaryDevicePreview).GetMethod(
            "HitSegment",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
        Assert.AreEqual(2, (int)hitMethod.Invoke(preview, [clickPoint])!);
        preview.SelectedLed = leds[2];
        RenderToVisual(preview);

        // 3. Brightness transition fades reflection alpha proportionally while preserving SyncAllLeds static color
        preview.SyncAllLeds = true;
        preview.ColorHex = "#00AEC7";
        preview.Brightness = 100;
        RenderToVisual(preview);
        byte fullAlpha = artwork.MirrorTintBrush.GradientStops[0].Color.A;
        preview.Brightness = 40;
        RenderToVisual(preview);
        byte dimmedAlpha = artwork.MirrorTintBrush.GradientStops[0].Color.A;
        Assert.IsLessThan(fullAlpha, dimmedAlpha, "Lower brightness must fade mirror RGB reflection.");

        // 4. Animated live synced frame drives continuous stops
        preview.EffectMode = SecondaryPreviewEffectKind.Animated;
        preview.Brightness = 100;
        var liveCells = new LightingRgb[128];
        for (int c = 0; c < liveCells.Length; c++)
            liveCells[c] = c < 64 ? new LightingRgb(0xFF, 0x20, 0x40) : new LightingRgb(0x20, 0x80, 0xFF);
        preview.UpdateLiveSyncedFrame(liveCells);
        RenderToVisual(preview);
        Assert.AreNotEqual(artwork.CoreBrush.GradientStops[0].Color, artwork.CoreBrush.GradientStops[3].Color);

        // 5. Off state renders neutral silver without running UpdateColors
        var lastLitColor = artwork.MirrorTintBrush.GradientStops[0].Color;
        preview.EffectMode = SecondaryPreviewEffectKind.Off;
        preview.Brightness = 0;
        RenderToVisual(preview);
        Assert.AreEqual(lastLitColor, artwork.MirrorTintBrush.GradientStops[0].Color,
            "Off state must skip emissive/mirror tint drawing and leave neutral silver mirror intact.");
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

            // Breathing (Hardware) changes color on every breath cycle and goes dark between breaths
            var breathingState = host.CreatePreviewState("kb-breathing");
            var breathCells = new LightingRgb[LightingCellGeometry.CellCount];
            var breathPeakColors = new HashSet<LightingRgb>();
            for (int cycle = 0; cycle < 4; cycle++)
            {
                host.RenderEffectPreview("kb-breathing", cycle * 3.0, 0.016, settings, false, Array.Empty<int>(), breathCells, breathingState);
                var darkZones = new LightingRgb[4];
                LightingCellGeometry.AverageIntoZones(breathCells, darkZones);
                Assert.AreEqual(LightingRgb.Black, darkZones[0], $"Breathing cycle {cycle} should be dark at t={cycle * 3.0}.");

                host.RenderEffectPreview("kb-breathing", cycle * 3.0 + 1.5, 0.016, settings, false, Array.Empty<int>(), breathCells, breathingState);
                var peakZonesBreath = new LightingRgb[4];
                LightingCellGeometry.AverageIntoZones(breathCells, peakZonesBreath);
                Assert.AreNotEqual(LightingRgb.Black, peakZonesBreath[0]);
                Assert.AreEqual(peakZonesBreath[0], peakZonesBreath[3], "Hardware breathing should breathe all zones uniformly in one color per cycle.");
                breathPeakColors.Add(peakZonesBreath[0]);
            }
            Assert.HasCount(4, breathPeakColors, "Hardware breathing must use a different color for each breath.");

            // Snake (Hardware) sweeps back and forth and changes color every other end (once per round-trip)
            var snakeState = host.CreatePreviewState("kb-snake");
            var snakeCells = new LightingRgb[LightingCellGeometry.CellCount];
            host.RenderEffectPreview("kb-snake", 0.35, 0.016, settings, false, Array.Empty<int>(), snakeCells, snakeState);
            var snakeLeg0 = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(snakeCells, snakeLeg0);
            host.RenderEffectPreview("kb-snake", 1.40, 0.016, settings, false, Array.Empty<int>(), snakeCells, snakeState);
            var snakeLeg1 = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(snakeCells, snakeLeg1);
            host.RenderEffectPreview("kb-snake", 2.45, 0.016, settings, false, Array.Empty<int>(), snakeCells, snakeState);
            var snakeLeg2 = new LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(snakeCells, snakeLeg2);
            var leg0Peak = snakeLeg0.OrderByDescending(c => c.R + c.G + c.B).First();
            var leg1Peak = snakeLeg1.OrderByDescending(c => c.R + c.G + c.B).First();
            var leg2Peak = snakeLeg2.OrderByDescending(c => c.R + c.G + c.B).First();
            Assert.AreNotEqual(LightingRgb.Black, leg0Peak);
            Assert.AreEqual(leg0Peak, leg1Peak, "Hardware snake should keep the same color on the return sweep.");
            Assert.AreNotEqual(leg0Peak, leg2Peak, "Hardware snake should change color after completing the round-trip.");

            // Ripple (Hardware) starts in a single random zone, spreads to all zones in a color wave, and restarts in another random zone
            var rippleState = host.CreatePreviewState("kb-ripple");
            var rippleCells = new LightingRgb[LightingCellGeometry.CellCount];
            var origins = new HashSet<int>();
            for (int cycle = 0; cycle < 4; cycle++)
            {
                double startT = cycle * 1.65 + 0.14;
                host.RenderEffectPreview("kb-ripple", startT, 0.016, settings, false, Array.Empty<int>(), rippleCells, rippleState);
                var startZones = new LightingRgb[4];
                LightingCellGeometry.AverageIntoZones(rippleCells, startZones);
                var initialLit = Enumerable.Range(0, 4).Where(z => startZones[z] != LightingRgb.Black).ToArray();
                Assert.HasCount(1, initialLit, $"Ripple cycle {cycle} should originate in one random zone.");
                origins.Add(initialLit[0]);

                double spreadT = cycle * 1.65 + 1.07;
                host.RenderEffectPreview("kb-ripple", spreadT, 0.016, settings, false, Array.Empty<int>(), rippleCells, rippleState);
                var spreadZones = new LightingRgb[4];
                LightingCellGeometry.AverageIntoZones(rippleCells, spreadZones);
                Assert.IsTrue(spreadZones.All(z => z != LightingRgb.Black), $"Ripple cycle {cycle} should spread to every other zone.");
                Assert.IsGreaterThan(1, spreadZones.Distinct().Count(), "Ripple spread should form a multi-color wave across zones.");
            }
            Assert.IsGreaterThan(1, origins.Count, "Hardware ripple must start in different random zones across cycles.");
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

            // Physical layout uses "Alt Gr" on Right Alt, "NumLk" on NumLock, and dual-row legends on numbers while preserving wireframe geometry
            var layout = KeyboardLayoutGeometry.BuildCellPreviewLayout();
            Assert.AreEqual("Alt Gr", layout.Single(k => k.Name == "RIGHT ALT").Label);
            Assert.AreEqual("NumLk", layout.Single(k => k.Name == "NUMLOCK").Label);
            Assert.AreEqual("!\n1", layout.Single(k => k.Name == "1").Label);
            Assert.AreEqual(")\n0", layout.Single(k => k.Name == "0").Label);
        }
        finally
        {
            vm?.Dispose();
            store.Save(original);
        }
    });

    [TestMethod]
    public async Task SelectingZoneDuringSoftwareAnimation_DoesNotTriggerExtendedDeviceApply()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        try
        {
            var hw = new MockLightingHardware
            {
                Devices =
                [
                    new("enek-4z", "Keyboard (4 zones)", "Keyboard",
                        [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3"), new(3, "Zone 4")],
                        [new(0, "Static")], "4-zone")
                ]
            };
            Task detect = Task.CompletedTask;
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hw);
                detect = vm.DetectLightingDevicesAsync();
            });
            await detect.WaitAsync(TimeSpan.FromSeconds(5));

            WpfTestApplication.Invoke(() =>
            {
                vm!.SetLightingEffect("RS:nitro-forest");
                int callsBefore = hw.ApplyLightingDeviceCalls;

                vm.SelectedLightingKey = vm.ZoneColorChoices[1];
                Assert.AreEqual(callsBefore, hw.ApplyLightingDeviceCalls, "Selecting a zone during a software animation must never invoke ApplyLightingDevice.");
                Assert.AreEqual("RS:nitro-forest", vm.LightingEffectTag);
            });
            await Task.Delay(120);
            WpfTestApplication.Invoke(() =>
            {
                Assert.AreEqual(0, hw.ApplyLightingDeviceCalls, "Debounced extended device apply must not fire after selecting a zone during software animation.");
            });
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    public async Task PerKeyKeyboard_ExposesTypingAutoColorHardwareSpeedDirectionBrightnessAndReapply()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            var perKeyLeds = Enumerable.Range('A', 26)
                .Select((ch, idx) => new LightingLedInfo(idx, ((char)ch).ToString()))
                .ToArray();
            var hw = new MockLightingHardware
            {
                Devices =
                [
                    new("usb:perkey-1", "Per-Key RGB Keyboard", "Keyboard",
                        perKeyLeds,
                        [
                            new(PreySense.Rgb.ModeKeyLighting.FollowOperatingMode, "Mode"),
                            new(-1, "Static / individual keys"),
                            new(2, "Breathing", SupportsSpeed: true, SupportsColor: true, SupportsRandomColors: true, SpeedMinimum: 1, SpeedMaximum: 9),
                            new(3, "Wave", SupportsSpeed: true, SupportsColor: false, SupportsRandomColors: false, SpeedMinimum: 1, SpeedMaximum: 9, DirectionFlags: 0x0e, DefaultDirection: 0),
                            new(8, "Neon", SupportsSpeed: true, SupportsColor: false, SupportsRandomColors: false, SpeedMinimum: 1, SpeedMaximum: 9),
                        ],
                        "Per-key USB keyboard")
                ]
            };

            Task detect = Task.CompletedTask;
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hw);
                detect = vm.DetectLightingDevicesAsync();
            });
            await detect.WaitAsync(TimeSpan.FromSeconds(5));

            WpfTestApplication.Invoke(() =>
            {
                RunWithResources(() =>
                {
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

                    Assert.AreEqual(LightingKeyboardTopology.PerKey, vm!.LightingStudio.Topology);
                    Assert.AreEqual(0, vm.LightingStudio.ZoneCountForPreview);
                    Assert.IsFalse(vm.LightingStudio.IsZoneKeyboard);

                    var sliderRgbBrightness = (SettingSliderRow)window.FindName("SliderRgbBrightness");
                    var sliderPerKeyBrightness = (SettingSliderRow)window.FindName("SliderPerKeyBrightness");
                    var sliderPerKeySpeed = (SettingSliderRow)window.FindName("SliderPerKeyAnimSpeed");
                    var sliderRgbSpeed = (SettingSliderRow)window.FindName("SliderRgbSpeed");
                    var comboPerKeyDirection = (ComboBox)window.FindName("ComboPerKeyDirection");

                    // 1. Per-Key typing effects (reactive / ripple) expose Colors + Auto Color and render rainbow with AutoColor=true
                    foreach (string typingId in new[] { "reactive", "ripple" })
                    {
                        vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == typingId);
                        window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                        Assert.IsTrue(vm.LightingStudio.ShowColorControls, $"'{typingId}' should expose Color controls.");
                        Assert.IsTrue(vm.LightingStudio.ShowAutoColor, $"'{typingId}' should expose Auto Color.");
                        Assert.IsFalse(vm.LightingStudio.ShowPerKeyHardwareBrightnessControl);
                        Assert.AreEqual(Visibility.Visible, sliderRgbBrightness.Visibility);
                        Assert.AreEqual(Visibility.Collapsed, sliderPerKeyBrightness.Visibility);
                    }

                    // Dissolve exposes the engine's actual two-color and rainbow inputs.
                    vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "pat-dissolve");
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor);
                    Assert.IsTrue(vm.LightingStudio.ShowSecondaryColor);
                    Assert.AreEqual(4, vm.LightingStudio.ColorSlotCount);
                    Assert.IsTrue(vm.LightingStudio.ShowEditEffectAsAnimation);
                    Assert.IsTrue(vm.LightingStudio.ShowAutoColor);
                    Assert.IsFalse(vm.LightingStudio.ShowPaintActions);
                    var colorEditor = (ColorEditorPanel)window.FindName("StudioColorEditor");
                    Assert.IsTrue(colorEditor.ShowPrimaryColor);
                    Assert.IsTrue(colorEditor.ShowSecondaryColor);
                    Assert.AreEqual(Visibility.Visible, ((FrameworkElement)colorEditor.FindName("ColorSlotSelector")).Visibility);
                    vm.LightingStudio.UpdateColors(new LightingRgb(0, 199, 100), new LightingRgb(255, 64, 32), false);
                    Assert.AreEqual("#00C764", vm.SelectedHexColor);
                    Assert.AreEqual("#FF4020", vm.SecondaryHexColor);
                    Assert.AreEqual(new LightingRgb(255, 64, 32), colorEditor.Color2);
                    Assert.AreEqual("RS:pat-dissolve", vm.LightingEffectTag);
                    vm.LightingStudio.UpdateExtendedColor(2, new LightingRgb(12, 34, 56));
                    vm.LightingStudio.UpdateExtendedColor(3, new LightingRgb(78, 90, 12));
                    Assert.AreEqual("#0C2238", vm.ThirdHexColor);
                    Assert.AreEqual("#4E5A0C", vm.FourthHexColor);
                    Assert.AreEqual(new LightingRgb(12, 34, 56), colorEditor.Color3);
                    Assert.AreEqual(new LightingRgb(78, 90, 12), colorEditor.Color4);

                    // 2. Per-Key hardware Breathing exposes Color, Auto Color (Random Colors), Per-Key Brightness, and Per-Key Speed
                    vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "kb-breathing");
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowColorControls);
                    Assert.IsTrue(vm.LightingStudio.ShowAutoColor);
                    Assert.IsTrue(vm.LightingStudio.ShowPerKeyHardwareBrightnessControl);
                    Assert.IsTrue(vm.LightingStudio.ShowPerKeyHardwareSpeedControl);
                    Assert.IsFalse(vm.LightingStudio.ShowPerKeyHardwareDirectionSelector);
                    Assert.AreEqual(Visibility.Collapsed, sliderRgbBrightness.Visibility);
                    Assert.AreEqual(Visibility.Visible, sliderPerKeyBrightness.Visibility);
                    Assert.AreEqual(Visibility.Visible, sliderPerKeySpeed.Visibility);
                    Assert.AreEqual(Visibility.Collapsed, sliderRgbSpeed.Visibility);

                    // Auto Color / Random Colors ON keeps Color wheel, swatches, and Auto Color switch visible for the main effect
                    var cardColorPerKey = (Border)window.FindName("CardColorEditor");
                    vm.DeviceLightingRandomColors = true;
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor, "Random Colors ON must not hide the Color wheel in Per-Key Breathing.");
                    Assert.IsTrue(vm.LightingStudio.ShowAutoColor);
                    Assert.AreEqual(Visibility.Visible, cardColorPerKey.Visibility);
                    vm.DeviceLightingRandomColors = false;
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor);
                    Assert.IsTrue(vm.LightingStudio.ShowColorControls);
                    Assert.AreEqual(Visibility.Visible, cardColorPerKey.Visibility);

                    vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "pat-dissolve");
                    vm.IsLightingAutoColor = true;
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor, "Auto Color ON must not hide the Color wheel for Dissolve.");
                    Assert.IsTrue(vm.LightingStudio.ShowAutoColor);
                    Assert.AreEqual(Visibility.Visible, cardColorPerKey.Visibility);
                    vm.IsLightingAutoColor = false;
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsTrue(vm.LightingStudio.ShowPrimaryColor);
                    Assert.AreEqual(Visibility.Visible, cardColorPerKey.Visibility);

                    // 3. Per-Key hardware Wave hides Color, exposes Per-Key Speed & Direction
                    vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "kb-wave");
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.IsFalse(vm.LightingStudio.ShowColorControls);
                    Assert.IsTrue(vm.LightingStudio.ShowPerKeyHardwareSpeedControl);
                    Assert.IsTrue(vm.LightingStudio.ShowPerKeyHardwareDirectionSelector);
                    Assert.AreEqual(Visibility.Visible, comboPerKeyDirection.Visibility);

                    // 4. Switching to software Rainbow and back to kb-wave still re-applies the Per-Key hardware mode
                    vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "rainbow");
                    window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    Assert.AreEqual(Visibility.Visible, sliderRgbSpeed.Visibility);
                    Assert.AreEqual(Visibility.Collapsed, sliderPerKeySpeed.Visibility);
                });
            });
            await Task.Delay(140);
            int callsBeforeReapply = hw.ApplyLightingDeviceCalls;
            WpfTestApplication.Invoke(() =>
            {
                vm!.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "kb-wave");
                window!.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            });
            await Task.Delay(140);
            WpfTestApplication.Invoke(() =>
            {
                Assert.IsGreaterThan(callsBeforeReapply, hw.ApplyLightingDeviceCalls, "Switching back to a Per-Key hardware effect from a software effect must re-apply the device lighting.");
            });

            // 5. ReactiveKeysEffect and RippleEffect produce distinct hues with AutoColor=true
            var reactive = new PreySense.Lighting.ReactiveKeysEffect();
            var ripple = new PreySense.Lighting.RippleEffect();
            var autoSettings = new PreySense.Lighting.EffectSettings { AutoColor = true, Color = new(255, 255, 255), Color2 = new(255, 255, 255), Speed = 1.0 };
            var fReactive = new PreySense.Lighting.Frame();
            var fRipple = new PreySense.Lighting.Frame();
            int keyCell = LightingCellGeometry.Keys[20].Cell;
            reactive.Render(fReactive, new PreySense.Lighting.EffectContext(0.0, 0.0, 0.016, autoSettings, null, [keyCell]));
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, fReactive[keyCell]);
            ripple.Render(fRipple, new PreySense.Lighting.EffectContext(0.05, 0.05, 0.05, autoSettings, null, [keyCell]));
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, fRipple[keyCell]);
        }
        finally
        {
            if (window != null) WpfTestApplication.Invoke(window.Close);
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    public void KeyboardOffToggle_PreservesSavedSettingsAndDimsPreview() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            vm = new MainViewModel(new MockHardwareService());
            vm.LightingStudio.SelectedEffect = vm.LightingStudio.AllKeyboardEffects.First(e => e.Id == "nitro-drift");
            vm.RgbBrightness = 75;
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

            var preview = (RgbKeyboardLayout)window.FindName("PreviewKeyboard");
            Assert.IsTrue(vm.IsKeyboardLightingEnabled);
            Assert.IsFalse(vm.IsKeyboardLightingOff);
            Assert.AreEqual(1.0, preview.Opacity, 0.01);

            vm.IsKeyboardLightingOff = true;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsFalse(vm.IsKeyboardLightingEnabled);
            Assert.AreEqual(75, vm.RgbBrightness, "Turning Keyboard Off must preserve saved brightness.");
            Assert.AreEqual("RS:nitro-drift", vm.LightingEffectTag, "Turning Keyboard Off must preserve saved effect.");
            Assert.AreEqual(0.35, preview.Opacity, 0.01, "Keyboard preview must dim when RGB is Off.");

            vm.IsKeyboardLightingOff = false;
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.IsTrue(vm.IsKeyboardLightingEnabled);
            Assert.AreEqual(75, vm.RgbBrightness);
            Assert.AreEqual(1.0, preview.Opacity, 0.01);
        }
        finally
        {
            window?.Close();
            vm?.Dispose();
            store.Save(original);
        }
    });

    [TestMethod]
    public void AnimationEditor_CopyCopiesOnlyAndPasteInsertsCopiedFrame() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "ps-anim-cp-" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(rootFolderOverride: tempRoot);
            host.SaveAnimation(new LightingAnimationData
            {
                Name = "TestAnim",
                Frames =
                [
                    new LightingAnimationFrameData { Hold = 0.2, Keys = new() { ["Esc"] = "FF0000" } },
                    new LightingAnimationFrameData { Hold = 0.6, Keys = new() { ["Esc"] = "0000FF" } },
                ]
            });

            var editor = new AnimationEditorPanel();
            editor.Initialize(host, LightingKeyboardTopology.PerKey);
            var btnCopy = (Button)editor.FindName("BtnDupFrame");
            var btnPaste = (Button)editor.FindName("BtnPasteFrame");
            var summary = (TextBlock)editor.FindName("TextSummary");

            Assert.IsTrue(btnCopy.IsEnabled);
            Assert.IsFalse(btnPaste.IsEnabled, "Paste must start disabled before any frame is copied.");

            btnCopy.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.StartsWith("2 ", summary.Text, $"Copy Frame must not insert a frame immediately (summary={summary.Text}).");
            Assert.IsTrue(btnPaste.IsEnabled, "Paste must enable after copying a frame.");

            btnPaste.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.StartsWith("3 ", summary.Text, $"Paste Frame must insert the copied frame (summary={summary.Text}).");
        }
        finally
        {
            if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public async Task DynamicBar_SupportsExtendedModes_Sync_SoftwareEffects_AndGradient()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        try
        {
            var barLeds = Enumerable.Range(0, 6).Select(i => new LightingLedInfo(i, $"LED {i + 1}")).ToArray();
            var hw = new MockLightingHardware
            {
                Devices =
                [
                    new("usb:kb", "Keyboard", "Keyboard",
                        [new(0, "Z1"), new(1, "Z2"), new(2, "Z3"), new(3, "Z4")],
                        [new(-1, "Static")], "Keyboard"),
                    new("ec:lightbar", "Rear lightbar", "LightBar", barLeds,
                        [
                            new(-1, "Custom colors", SupportsColor: true),
                            new(1, "Breathing", SupportsSpeed: true, SupportsColor: true, SpeedMinimum: 0, SpeedMaximum: 10),
                            new(3, "Rainbow", SupportsSpeed: true, SupportsColor: false, SpeedMinimum: 0, SpeedMaximum: 10),
                            new(4, "Wave", SupportsSpeed: true, SupportsColor: true, SpeedMinimum: 0, SpeedMaximum: 10),
                            new(5, "Ripple", SupportsSpeed: true, SupportsColor: true, SpeedMinimum: 0, SpeedMaximum: 10),
                            new(6, "Scanner", SupportsSpeed: true, SupportsColor: true, SpeedMinimum: 0, SpeedMaximum: 10),
                            new(7, "Strobe", SupportsSpeed: true, SupportsColor: true, SpeedMinimum: 0, SpeedMaximum: 10),
                        ],
                        "EC lightbar")
                ]
            };

            Task detect = Task.CompletedTask;
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hw);
                detect = vm.DetectLightingDevicesAsync();
            });
            await detect.WaitAsync(TimeSpan.FromSeconds(5));

            WpfTestApplication.Invoke(() =>
            {
                vm!.SelectedLightingDevice = hw.Devices[1];
                foreach (string colorMode in new[] { "Wave", "Ripple", "Scanner", "Strobe" })
                {
                    var mode = vm.SecondaryLightingModes.First(m => m.Name.Contains(colorMode, StringComparison.OrdinalIgnoreCase));
                    vm.SelectedSecondaryLightingMode = mode;
                    Assert.IsTrue(vm.ShowSecondaryColorEditor, $"Dynamic Bar '{colorMode}' must expose Color Editor.");
                }

                var rainbowMode = vm.SecondaryLightingModes.First(m => m.Name.Contains("Rainbow", StringComparison.OrdinalIgnoreCase));
                vm.SelectedSecondaryLightingMode = rainbowMode;
                Assert.IsFalse(vm.ShowSecondaryColorEditor, "Rainbow cycle has no user color input.");

                var softwareFx = vm.SecondaryLightingModes.First(m => m.Kind == SecondaryLightingModeKind.SoftwareEffect && m.ColorSlotCount >= 2);
                vm.SelectedSecondaryLightingMode = softwareFx;
                Assert.IsTrue(vm.ShowSecondaryColorEditor);
                Assert.IsTrue(vm.ShowSecondarySecondaryColor);
                Assert.IsGreaterThanOrEqualTo(2, vm.SecondaryColorSlotCount);

                vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == -1);
                vm.LightingLedEditors[0].ColorHex = "#FF0000";
                vm.LightingLedEditors[^1].ColorHex = "#0000FF";
                vm.ApplyLightBarGradient();
                Assert.AreNotEqual("#FF0000", vm.LightingLedEditors[2].ColorHex);
                Assert.AreNotEqual("#0000FF", vm.LightingLedEditors[2].ColorHex);
            });
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    public void ColorEditorPanel_CollapsesColorInputsRowWhenOnlyAutoColorIsVisible() => RunWithResources(() =>
    {
        var panel = new ColorEditorPanel
        {
            ShowPrimaryColor = false,
            ShowSecondaryColor = false,
            ColorSlotCount = 0,
            ShowAutoColor = true,
            ShowPaintActions = false
        };

        var gridColorInputs = (FrameworkElement)panel.FindName("GridColorInputs");
        var colorInputsRow = (RowDefinition)panel.FindName("ColorInputsRow");
        Assert.AreEqual(Visibility.Collapsed, gridColorInputs.Visibility);
        Assert.IsTrue(colorInputsRow.Height.IsAuto, "Collapsed color inputs row must not reserve star height above Auto Color.");

        panel.ShowPrimaryColor = true;
        Assert.AreEqual(Visibility.Visible, gridColorInputs.Visibility);
        Assert.IsTrue(colorInputsRow.Height.IsStar);
    });

    [TestMethod]
    public void LocalLightingHost_CreatePreviewStateAnimationDoesNotMutateLiveAnimation()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimPreviewIsoTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            var animData = new LightingAnimationData
            {
                Name = "LiveIso",
                Frames =
                [
                    new LightingAnimationFrameData { Hold = 0.5, Keys = new() { ["Esc"] = "FF0000" } },
                    new LightingAnimationFrameData { Hold = 0.5, Keys = new() { ["Esc"] = "0000FF" } },
                ]
            };
            host.ActivateAnimation(animData, pinnedFrame: -1, fromStart: true);

            var liveFrame = new PreySense.Lighting.Frame();
            var engineSettings = new PreySense.Lighting.EffectSettings();
            PreySense.Lighting.Effects.Animation.Render(
                liveFrame,
                new PreySense.Lighting.EffectContext(0.0, 0.0, 0.016, engineSettings, null, Array.Empty<int>()));
            Assert.AreEqual(0, PreySense.Lighting.Effects.Animation.ActiveFrameIndex);
            var liveCompiled = PreySense.Lighting.Effects.Animation.Animation;

            var previewState = host.CreatePreviewState("animation");
            var previewCells = new LightingRgb[LightingCellGeometry.CellCount];
            var studioSettings = new LightingStudioSettings();
            host.RenderEffectPreview("animation", 0.0, 0.016, studioSettings, false, Array.Empty<int>(), previewCells, previewState);
            host.RenderEffectPreview("animation", 0.6, 0.6, studioSettings, false, Array.Empty<int>(), previewCells, previewState);

            int escCell = PreySense.Lighting.Layout.KeyMap.Find("Esc")!.Cell;
            Assert.AreEqual(new LightingRgb(0, 0, 255), previewCells[escCell], "Preview instance should advance independently to frame 1.");
            Assert.AreEqual(0, PreySense.Lighting.Effects.Animation.ActiveFrameIndex, "Preview rendering must not mutate Effects.Animation.ActiveFrameIndex.");
            Assert.AreEqual(-1, PreySense.Lighting.Effects.Animation.PinnedFrame);
            Assert.AreSame(liveCompiled, PreySense.Lighting.Effects.Animation.Animation);

            // Live instance should still advance from t=0.0 to t=0.1 (frame 0), not from preview's t=0.6.
            liveFrame.Fill(PreySense.Lighting.Rgb.Black);
            PreySense.Lighting.Effects.Animation.Render(
                liveFrame,
                new PreySense.Lighting.EffectContext(0.1, 0.1, 0.1, engineSettings, null, Array.Empty<int>()));
            Assert.AreEqual(0, PreySense.Lighting.Effects.Animation.ActiveFrameIndex);
            Assert.AreEqual(new PreySense.Lighting.Rgb(255, 0, 0), liveFrame[escCell]);
        }
        finally
        {
            PreySense.Lighting.Effects.Animation.Show(null);
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void AnimationEditorPanel_CommitTimingsAndApplyTimesAllPreservePlaybackAndUntouchedPrecision() => RunWithResources(() =>
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "PreySenseAnimTimingTests_" + Guid.NewGuid().ToString("N"));
        try
        {
            var host = new LocalLightingEditorHost(tempRoot);
            host.SaveAnimation(new LightingAnimationData
            {
                Name = "TimingPrecision",
                Frames =
                [
                    new LightingAnimationFrameData { Hold = 0.125, Fade = 0.254, Keys = new() { ["Esc"] = "FF0000" } },
                    new LightingAnimationFrameData { Hold = 0.50, Fade = 0.00, Keys = new() { ["Esc"] = "00FF00" } },
                ]
            });

            var panel = new AnimationEditorPanel();
            panel.Initialize(host, LightingKeyboardTopology.PerKey);

            var btnPlay = (System.Windows.Controls.Primitives.ToggleButton)panel.FindName("BtnPlayAnim");
            var boxHold = (TextBox)panel.FindName("BoxHoldSeconds");
            var boxFade = (TextBox)panel.FindName("BoxFadeSeconds");
            var btnApplyAll = panel.FindName("BtnApplyTimesAll") as Button;
            var panelFrameControls = (FrameworkElement)panel.FindName("PanelFrameControls");
            Assert.IsNotNull(btnApplyAll, "BtnApplyTimesAll must be exposed in PanelFrameControls.");
            Assert.IsTrue(btnApplyAll.IsDescendantOf(panelFrameControls));
            Assert.IsTrue(btnApplyAll.IsEnabled);

            btnPlay.IsChecked = true;
            Assert.IsTrue(btnPlay.IsChecked);

            // Edit only Hold; leave Fade untouched so sub-centisecond precision (0.254) is preserved.
            boxHold.Text = "0.40";
            boxHold.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            Assert.IsTrue(btnPlay.IsChecked, "CommitTimings must preserve active playback.");

            btnApplyAll.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.IsTrue(btnPlay.IsChecked, "BtnApplyTimesAll_Click must preserve active playback.");

            panel.FlushAndPause();
            var saved = host.LoadAnimation("TimingPrecision")!;
            Assert.AreEqual(0.40, saved.Frames[0].Hold, 1e-6);
            Assert.AreEqual(0.254, saved.Frames[0].Fade, 1e-6, "Untouched Fade precision must be preserved.");
            Assert.AreEqual(0.40, saved.Frames[1].Hold, 1e-6);
            Assert.AreEqual(0.254, saved.Frames[1].Fade, 1e-6);

            // Verify OpenGeneratedAnimation preserves untouched Hold precision when Fade is edited and starts playback.
            var generated = new LightingAnimationData
            {
                Name = "GenTemp",
                Frames =
                [
                    new LightingAnimationFrameData { Hold = 0.333, Fade = 0.10, Keys = new() { ["W"] = "00AEC7" } },
                    new LightingAnimationFrameData { Hold = 0.500, Fade = 0.20, Keys = new() { ["W"] = "FF0080" } },
                ]
            };
            Assert.IsTrue(panel.OpenGeneratedAnimation(generated, "Generated"));
            Assert.IsTrue(btnPlay.IsChecked, "OpenGeneratedAnimation must start playback.");

            boxFade.Text = "0.60";
            boxFade.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            Assert.IsTrue(btnPlay.IsChecked);

            panel.FlushAndPause();
            string genName = host.ListAnimations().Single(n => n.StartsWith("Generated", StringComparison.Ordinal));
            var savedGen = host.LoadAnimation(genName)!;
            Assert.AreEqual(0.333, savedGen.Frames[0].Hold, 1e-6, "Untouched Hold precision must be preserved.");
            Assert.AreEqual(0.60, savedGen.Frames[0].Fade, 1e-6);
        }
        finally
        {
            PreySense.Lighting.Effects.Animation.Show(null);
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    });

    [TestMethod]
    public void BaseLogoBreathingAndCoverLogoModesExposeExpectedColorAndSyncControls() => RunWithResources(() =>
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        KeyboardWindow? window = null;
        try
        {
            var hw = new MockLightingHardware
            {
                FanReferenceIdentity = new("Predator PH16-72", "V1.11", "1.05"),
                Devices =
                [
                    new("usb:sunrex666a", "Sunrex USB keyboard (666A)", "Keyboard",
                        Enumerable.Range(0, 26).Select(i => new LightingLedInfo(i, ((char)('A' + i)).ToString())).ToArray(),
                        [new(-1, "Static / individual keys"), new(3, "WAVE", SupportsSpeed: true), new(8, "NEON", SupportsSpeed: true)],
                        "PerKey"),
                    new("usb:darfonba51", "Cover Logo", "Logo",
                        [new(0, "LED 1"), new(1, "LED 2"), new(2, "LED 3")],
                        OemLightingController.BuildDarfonCoverLogoModes(),
                        "Darfon Cover Logo"),
                    new("acer-ec-baselogo", "Base Logo", "Logo",
                        [new(0, "LED 1")],
                        OemLightingController.BuildEcLogoModes(),
                        "EC Base Logo"),
                ]
            };

            vm = new MainViewModel(hw);
            window = new KeyboardWindow
            {
                DataContext = vm,
                ShowActivated = false,
                ShowInTaskbar = false
            };
            window.Show();
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            var comboSoftware = (ComboBox)window.FindName("ComboSoftwareSelect")!;
            var comboOverlay = (ComboBox)window.FindName("ComboTypingOverlay")!;
            Assert.IsFalse(comboSoftware.IsTextSearchEnabled, "Effect dropdown must not hijack typing effect keystrokes.");
            Assert.IsFalse(comboOverlay.IsTextSearchEnabled, "Overlay dropdown must not hijack typing effect keystrokes.");

            // Darfon Cover Logo: Static shows color picker; Wave/Neon hide color picker; Sync with Keyboard works.
            vm.SelectedLightingDevice = hw.Devices[1];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(SecondaryDevicePreviewKind.CoverLogo, vm.SecondaryPreviewKind);
            Assert.AreEqual(LocalizationService.Get("Cover_Logo"), vm.SecondaryDeviceTitle);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == DarfonCoverLogoProtocol.ModeStatic);
            Assert.IsTrue(vm.ShowSecondaryColorEditor);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == DarfonCoverLogoProtocol.ModeWave);
            Assert.IsFalse(vm.ShowSecondaryColorEditor);

            // Base Logo: Predator key SVG preview with no background, Static/Breathing show primary color picker; Neon hides it.
            vm.SelectedLightingDevice = hw.Devices[2];
            window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            Assert.AreEqual(SecondaryDevicePreviewKind.BaseLogo, vm.SecondaryPreviewKind);
            Assert.AreEqual(LocalizationService.Get("Base_Logo"), vm.SecondaryDeviceTitle);
            var previewElement = (PreySense.Frontend.Controls.Lighting.SecondaryDevicePreview)window.FindName("SecondaryPreview")!;
            Assert.IsTrue(vm.IsContinuousHeliosLightBar);
            Assert.IsTrue(previewElement.IsContinuousLightBar);
            var previewHostBorder = (System.Windows.Controls.Border)previewElement.Parent;
            Assert.AreEqual(System.Windows.Media.Brushes.Transparent, previewHostBorder.Background);
            Assert.AreEqual(new Thickness(0), previewHostBorder.BorderThickness);
            Assert.IsTrue(vm.SecondaryLightingModes.Any(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard));
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 1);
            Assert.IsTrue(vm.ShowSecondaryPrimaryColor);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 3);
            Assert.AreEqual(SecondaryPreviewEffectKind.Breathing, vm.SecondaryPreviewEffect);
            Assert.IsTrue(vm.ShowSecondaryPrimaryColor);
            Assert.IsTrue(vm.ShowSecondarySpeed);
            vm.SelectedSecondaryLightingMode = vm.SecondaryLightingModes.Single(m => m.Value == 4);
            Assert.AreEqual(SecondaryPreviewEffectKind.Neon, vm.SecondaryPreviewEffect);
            Assert.IsFalse(vm.ShowSecondaryPrimaryColor);

            // Dynamic Bar hardware effect names from OEM pipe/DLLs normalize out of ALL_CAPS + underscores.
            Assert.AreEqual("Wave", MainViewModel.LocalizeSecondaryModeName("WAVE"));
            Assert.AreEqual("Snake", MainViewModel.LocalizeSecondaryModeName("SNAKE"));
            Assert.AreEqual("Snake Rainbow", MainViewModel.LocalizeSecondaryModeName("SNAKE_RAINROW"));
            Assert.AreEqual("Lightning", MainViewModel.LocalizeSecondaryModeName("LIGHTNING"));
            Assert.AreEqual("Stack", MainViewModel.LocalizeSecondaryModeName("STACK"));
            Assert.AreEqual("Motion Point", MainViewModel.LocalizeSecondaryModeName("MOTION_POINT"));
            Assert.AreEqual("Zoom In", MainViewModel.LocalizeSecondaryModeName("ZOOM_IN"));
            Assert.AreEqual("Custom Effect", MainViewModel.LocalizeSecondaryModeName("CUSTOM_EFFECT"));
        }
        finally
        {
            window?.Close();
            vm?.Dispose();
            store.Save(original);
        }
    });

    [TestMethod]
    public async Task DarfonGallery_RoundTripsLogicalModesAndDoesNotInterruptTypingWithPendingEdits()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        var keys = Enumerable.Range('A', 26).Select((n, i) => new LightingLedInfo(i, ((char)n).ToString())).ToArray();
        var hw = new MockLightingHardware
        {
            Devices = [new("usb:darfon-test", "Keyboard", "Keyboard", keys,
                [new(-1, "Static / individual keys"), new(3, "SNAKE"), new(4, "WAVE"), new(88, "RIPPLE")], "")]
        };
        MainViewModel? vm = null;
        Task pending = Task.CompletedTask;
        try
        {
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hw);
                pending = vm.DetectLightingDevicesAsync();
            });
            await pending.WaitAsync(TimeSpan.FromSeconds(5));
            WpfTestApplication.Invoke(() =>
            {
                var editor = vm!.LightingStudio;
                editor.SyncFromMainViewModel();
                foreach (var (id, mode) in new[] { ("kb-wave", 4), ("kb-snake", 3), ("kb-ripple", 88) })
                {
                    editor.SelectEffectFromStudio(editor.AllKeyboardEffects.Single(e => e.Id == id));
                    Assert.AreEqual(mode, vm.SelectedLightingDeviceMode?.Value);
                    Assert.AreEqual($"HW:{mode}", vm.LightingEffectTag);
                    editor.SyncFromMainViewModel();
                    Assert.AreEqual(id, editor.SelectedEffect?.Id);
                }
                editor.SelectEffectFromStudio(editor.AllKeyboardEffects.Single(e => e.Id == "typ-chain"));
                pending = vm.FlushExtendedLightingEditsAsync();
            });
            await pending.WaitAsync(TimeSpan.FromSeconds(5));
            Assert.AreEqual(0, hw.ApplyLightingDeviceCalls);
            Assert.AreEqual(88, store.GetCurrent().Lighting.Devices["usb:darfon-test"].Mode);
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    private sealed class MockLightingHardware : MockHardwareService, IHardwareService, IExtendedLightingHardware
    {
        public int ApplyLightingDeviceCalls { get; private set; }
        public IReadOnlyList<LightingDeviceInfo> Devices { get; init; } = [];
        public IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false) => Devices;
        public void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings) => ApplyLightingDeviceCalls++;
    }
}
