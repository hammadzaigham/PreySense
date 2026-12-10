using System.Runtime.ExceptionServices;
using System.Diagnostics;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Automation.Provider;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
[TestCategory("UI")]
public class SettingsWindowInitializationTests
{
    [TestMethod]
    public void SettingsWindow_LoadsCompiledXamlAndUsbSliderEventHandlers()
    {
        // WPF Application is a process singleton that survives Shutdown. Isolate this
        // real-resource test so its dispatcher cannot leak into unrelated unit tests.
        if (Environment.GetEnvironmentVariable("PREYSENSE_SETTINGS_SMOKE_CHILD") != "1")
        {
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true,
                CreateNoWindow = true
            };
            start.ArgumentList.Add("vstest");
            start.ArgumentList.Add(typeof(SettingsWindowInitializationTests).Assembly.Location);
            start.ArgumentList.Add("/TestCaseFilter:FullyQualifiedName=" +
                typeof(SettingsWindowInitializationTests).FullName + "." + nameof(SettingsWindow_LoadsCompiledXamlAndUsbSliderEventHandlers));
            start.Environment["PREYSENSE_SETTINGS_SMOKE_CHILD"] = "1";
            using var process = Process.Start(start)!;
            var output = process.StandardOutput.ReadToEndAsync();
            var error = process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(30000))
            {
                process.Kill(entireProcessTree: true);
                Assert.Fail("Isolated Settings window test timed out.");
            }
            Assert.AreEqual(0, process.ExitCode, output.GetAwaiter().GetResult() + error.GetAwaiter().GetResult());
            return;
        }
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            var app = new PreySense.Frontend.App { SuppressStartupForTests = true };
            try
            {
                // Load the real resource dictionaries without running application startup/hardware.
                app.InitializeComponent();
                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                // Production App only skips Shutdown(1) on dispatcher failures after StartApplication
                // sets _startupCompleted. This smoke path skips full startup, so mark it complete
                // or any later DispatcherUnhandledException would tear down the Application.
                typeof(PreySense.Frontend.App)
                    .GetField("_startupCompleted", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
                    .SetValue(app, true);
                PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
                var window = new SettingsWindow();
                try
                {
                    _ = new System.Windows.Interop.WindowInteropHelper(window).EnsureHandle();
                    Assert.IsTrue(PreySense.Frontend.Services.UpdateCheckService.ShowUpdateWindow(window));
                    var updateWindow = app.Windows.OfType<UpdateWindow>().Single();
                    try
                    {
                        Assert.AreEqual("Settings.Window", System.Windows.Automation.AutomationProperties.GetAutomationId(window));
                        Assert.IsNull(window.FindName("PowerModeEco"));
                        var battery = new BatteryWindow();
                        try
                        {
                            Assert.AreEqual("Battery.Window", AutomationProperties.GetAutomationId(battery));
                            Assert.AreEqual(Visibility.Collapsed,
                                ((FrameworkElement)battery.FindName("LiveSection")).Visibility);
                        }
                        finally { battery.Close(); }
                        Assert.AreEqual("Update.Window", System.Windows.Automation.AutomationProperties.GetAutomationId(updateWindow));
                        Assert.IsNull(window.FindName("AutoCheckUpdatesSwitch"));
                        var updateButton = (System.Windows.Controls.Button)window.FindName("BtnCheckUpdates");
                        Assert.AreEqual("BtnCheckUpdates", System.Windows.Automation.AutomationProperties.GetAutomationId(updateButton));
                        var peer = System.Windows.Automation.Peers.UIElementAutomationPeer.CreatePeerForElement(updateButton);
                        Assert.IsNotNull(peer?.GetPattern(System.Windows.Automation.Peers.PatternInterface.Invoke));
                        updateWindow.Hide();
                        updateWindow.WindowState = WindowState.Minimized;
                        Assert.IsFalse(PreySense.Frontend.Services.UpdateCheckService.ShowUpdateWindow(window));
                        Assert.AreSame(updateWindow, app.Windows.OfType<UpdateWindow>().Single());
                        Assert.IsTrue(updateWindow.IsVisible);
                        Assert.AreEqual(WindowState.Normal, updateWindow.WindowState);
                    }
                    finally { updateWindow.Close(); }
                    Assert.IsTrue(PreySense.Frontend.Services.UpdateCheckService.ShowUpdateWindow(window));
                    var reopened = app.Windows.OfType<UpdateWindow>().Single();
                    Assert.AreNotSame(updateWindow, reopened);
                    reopened.Close();

                    var slider = (SettingSliderRow)window.FindName("UsbChargingSlider");
                    Assert.AreEqual(0d, slider.Minimum);
                    Assert.AreEqual(30d, slider.Maximum);
                    Assert.AreEqual(10d, slider.TickFrequency);
                    Assert.IsTrue(slider.IsSnapToTickEnabled);
                    Assert.AreEqual("Disabled", slider.ValueText);
                    slider.Value = 20;
                    Assert.AreEqual("20%", slider.ValueText);
                    slider.Value = 0;
                    Assert.AreEqual("Disabled", slider.ValueText);
                    Assert.IsNull(window.FindName("ThemeSelector"));
                    Assert.IsNull(window.FindName("LanguageSelector"));
                    var personalization = new PersonalizationWindow();
                    try
                    {
                        Assert.AreEqual(150d, ((SettingDropdownRow)personalization.FindName("LanguageSelector")).DropdownWidth);
                        var themes = (SettingDropdownRow)personalization.FindName("ThemeSelector");
                        Assert.AreEqual(145d, themes.DropdownMinWidth);
                        Assert.AreEqual(string.Empty, AutomationProperties.GetAutomationId(themes));
                        var themePeer = (ComboBoxAutomationPeer)UIElementAutomationPeer.CreatePeerForElement(themes.ComboBox);
                        Assert.AreEqual("Settings.Theme", themePeer.GetAutomationId());
                        Assert.IsInstanceOfType<IExpandCollapseProvider>(themePeer.GetPattern(PatternInterface.ExpandCollapse));
                        Assert.IsInstanceOfType<ISelectionProvider>(themePeer.GetPattern(PatternInterface.Selection));
                        Assert.AreEqual(ThemeChoices.ApplicationThemeOrder.Length, themes.Items.Count);
                        Assert.AreEqual("Graphite", ((ThemeChoice)themes.Items[0]).Name);
                        Assert.AreEqual("Custom", ((ThemeChoice)themes.Items[themes.Items.Count - 1]).Name);
                    }
                    finally { personalization.Close(); }
                    var hotkeys = new HotkeysWindow();
                    try
                    {
                        var shortcutRows = (System.Windows.Controls.ItemsControl)hotkeys.FindName("ShortcutRows");
                        Assert.AreEqual(9, shortcutRows.Items.Count);
                        Assert.IsNotNull(hotkeys.FindName("ModeKeySelector"));
                        Assert.AreEqual(Visibility.Collapsed, ((FrameworkElement)hotkeys.FindName("StatusText")).Visibility);
                    }
                    finally { hotkeys.Close(); }
                    var customTheme = new CustomThemeWindow();
                    try { Assert.IsNotNull(customTheme.FindName("BackgroundHex")); }
                    finally { customTheme.Close(); }
                    VerifyCenteredCompactSelection(app);
                    VerifySliderGeometry(app);
                    VerifyGameConfigurationNavigation(app);
                    VerifyGameArtworkFrames();
                    VerifyQuickLauncher();
                    VerifyQuickTuning();
                    var metrics = new MetricsWindow();
                    try
                    {
                        Assert.IsNotNull(metrics.FindName("OverlayTabs"));
                        Assert.IsNotNull(metrics.FindName("PanelAppearanceLayout"));
                        var cpuMeter = (System.Windows.Controls.ProgressBar)metrics.FindName("LiveCpuBar");
                        Assert.AreSame(app.FindResource("ReadOnlySliderMeterStyle"), cpuMeter.Style);
                        Assert.IsFalse(cpuMeter.Focusable);
                        Assert.IsFalse(cpuMeter.IsHitTestVisible);
                        var scale = (SettingSliderRow)metrics.FindName("SliderHudScale");
                        Assert.AreEqual(5d, scale.SliderSnapStep);
                        var thumb = (System.Windows.Controls.Slider)scale.FindName("InnerSlider");
                        double savedScale = scale.Value;
                        foreach (double draft in new[] { 127d, 132d, 137d })
                            thumb.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(savedScale, draft,
                                PreySense.Frontend.Services.SliderDebounce.DraftValueChangedEvent));
                        Assert.AreEqual("135%", scale.ValueText);
                        Assert.AreEqual("Overlay.SliderHudScale", AutomationProperties.GetAutomationId(thumb));
                        try
                        {
                            var footer = new System.Windows.Controls.Button
                            {
                                Style = (Style)app.FindResource("WindowFooterButtonStyle")
                            };
                            var pill = new System.Windows.Controls.Border
                            {
                                Style = (Style)app.FindResource("DashboardTelemetryPillStyle")
                            };
                            var panel = new System.Windows.Controls.StackPanel();
                            panel.Children.Add(footer);
                            panel.Children.Add(pill);
                            var dashboardControls = new Window { Content = panel };
                            _ = new System.Windows.Interop.WindowInteropHelper(dashboardControls).EnsureHandle();
                            try
                            {
                                foreach (var theme in Enum.GetValues<PreySense.Core.Configuration.ApplicationTheme>())
                                {
                                    PreySense.Frontend.Services.ThemeManager.Apply(theme, persist: false);
                                    var current = (System.Windows.Media.SolidColorBrush)app.FindResource("TextPrimaryBrush");
                                    Assert.AreEqual(current.Color, ((System.Windows.Media.SolidColorBrush)window.Foreground).Color, theme.ToString());
                                    Assert.AreEqual(current.Color, ((System.Windows.Media.SolidColorBrush)metrics.Foreground).Color, theme.ToString());
                                    footer.ApplyTemplate();
                                    var footerSurface = (System.Windows.Controls.Border)footer.Template.FindName("border", footer);
                                    var footerBrush = (System.Windows.Media.SolidColorBrush)app.FindResource("ButtonRaisedBgBrush");
                                    var pillBrush = (System.Windows.Media.SolidColorBrush)app.FindResource("ElevatedCardBgBrush");
                                    Assert.AreEqual(footerBrush.Color, ((System.Windows.Media.SolidColorBrush)footerSurface.Background).Color, theme.ToString());
                                    Assert.AreEqual(pillBrush.Color, ((System.Windows.Media.SolidColorBrush)pill.Background).Color, theme.ToString());
                                    if (theme is PreySense.Core.Configuration.ApplicationTheme.Light
                                        or PreySense.Core.Configuration.ApplicationTheme.Graphite)
                                    {
                                        var card = (System.Windows.Media.SolidColorBrush)app.FindResource("CardBgBrush");
                                        var shell = (System.Windows.Media.SolidColorBrush)app.FindResource("WindowShellBgBrush");
                                        Assert.AreNotEqual(card.Color, pillBrush.Color, theme.ToString());
                                        if (theme == PreySense.Core.Configuration.ApplicationTheme.Light)
                                            Assert.AreNotEqual(shell.Color, footerBrush.Color);
                                    }
                                    if (theme == PreySense.Core.Configuration.ApplicationTheme.Graphite)
                                    {
                                        // Control face (#2E2E2E), not the near-card Mix(surface, control, 0.45).
                                        Assert.AreEqual(
                                            ((System.Windows.Media.SolidColorBrush)app.FindResource("ButtonMainBrush")).Color,
                                            pillBrush.Color);
                                    }
                                }
                            }
                            finally { dashboardControls.Close(); }
                        }
                        finally
                        {
                            PreySense.Frontend.Services.ThemeManager.Apply(PreySense.Core.Configuration.ApplicationTheme.Dark, persist: false);
                        }
                    }
                    finally { metrics.Close(); }
                    var overlaySettings = new OverlaySettingsWindow();
                    try
                    {
                        var overlayThemes = (SettingDropdownRow)overlaySettings.FindName("DropdownOverlayTheme");
                        Assert.AreEqual(Enum.GetValues<PreySense.Core.Configuration.OverlayTheme>().Length, overlayThemes.Items.Count);
                        CollectionAssert.AreEqual(new[] { "Match Application", "Dark", "Light", "Grey" }, overlayThemes.Items
                            .Cast<ThemeChoice>().Take(4).Select(item => item.Name).ToArray());
                    }
                    finally { overlaySettings.Close(); }
                    var original = PreySense.Frontend.Services.ThemeManager.CurrentTheme;
                    try
                    {
                        PreySense.Frontend.Services.ThemeManager.Apply(PreySense.Core.Configuration.ApplicationTheme.Glass, persist: false);
                        var surface = (System.Windows.Media.SolidColorBrush)app.FindResource("WindowBgBrush");
                        if (PreySense.Frontend.Services.ThemeManager.IsGlassSupported)
                        {
                            Assert.IsLessThan((byte)255, surface.Color.A);
                            Assert.AreEqual(((System.Windows.Media.SolidColorBrush)app.FindResource("WindowBgBrush")).Color, surface.Color);
                            Assert.IsInstanceOfType<System.Windows.Media.SolidColorBrush>(app.FindResource("ButtonMainBrush"));
                            foreach (string key in new[] { "WindowShellBgBrush", "ButtonRaisedBgBrush", "SelectedTileGradientBrush", "ButtonHoverBrush", "CardBgBrush" })
                                Assert.IsInstanceOfType<System.Windows.Media.SolidColorBrush>(app.FindResource(key));
                            Assert.IsLessThan((byte)255, ((System.Windows.Media.SolidColorBrush)app.FindResource("SeparatorBrush")).Color.A);
                            Assert.IsLessThan((byte)255, ((System.Windows.Media.SolidColorBrush)app.FindResource("PopupBgBrush")).Color.A);
                            Assert.IsInstanceOfType<System.Windows.Media.SolidColorBrush>(app.FindResource("PerformanceModeActiveBrush"));
                        }
                        var toast = new ModeToastWindow();
                        try
                        {
                            var toastSurface = (System.Windows.Controls.Border)toast.Content;
                            Assert.AreEqual(new Thickness(0), toastSurface.BorderThickness);
                            Assert.IsNull(toastSurface.Effect, "A shadow applied to the translucent capsule produces a second silhouette.");
                        }
                        finally { toast.Close(); }
                        var tuning = new ModeSettingsWindow();
                        try
                        {
                            Assert.AreEqual(new CornerRadius(0), ((System.Windows.Controls.Border)tuning.Content).CornerRadius,
                                "Only DWM should round the outer window; a second shell radius creates a visible rim.");
                            Assert.IsNull(tuning.FindName("RowGpuCoreClock"));
                            Assert.IsNull(tuning.FindName("RowGpuMemoryClock"));
                            var cap = (SettingSliderRow)tuning.FindName("RowGpuPowerCap");
                            Assert.AreEqual(5d, cap.Minimum);
                            Assert.AreEqual(5d, cap.TickFrequency);
                            Assert.AreEqual(5d, cap.StepIncrement);
                            Assert.IsTrue(cap.ShowStepper);
                            Assert.IsTrue(cap.IsSnapToTickEnabled);
                            tuning.ShowActivated = false;
                            tuning.Show();
                            PreySense.Frontend.Services.ThemeManager.Apply(PreySense.Core.Configuration.ApplicationTheme.Dark, persist: false);
                            Assert.AreEqual(new Thickness(0, 0, 0, 1), System.Windows.Shell.WindowChrome.GetWindowChrome(tuning).GlassFrameThickness);
                            Assert.AreEqual((byte)255, ((System.Windows.Media.SolidColorBrush)app.FindResource("WindowBgBrush")).Color.A);
                            Assert.AreEqual((byte)255, ((System.Windows.Media.SolidColorBrush)app.FindResource("WindowShellBgBrush")).Color.A);
                            Assert.IsInstanceOfType<System.Windows.Media.SolidColorBrush>(app.FindResource("ButtonRaisedBgBrush"));
                        }
                        finally { tuning.Close(); }
                    }
                    finally { PreySense.Frontend.Services.ThemeManager.Apply(original, persist: false); }
                }
                finally { window.Close(); }
            }
            catch (Exception ex) { failure = ex; }
            finally { app.Shutdown(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(20)), "Settings window initialization timed out.");
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }

    private static void VerifySliderGeometry(PreySense.Frontend.App app)
    {
        foreach (double scale in new[] { 1.0, 1.25, 1.5 })
        foreach (bool reversed in new[] { false, true })
        {
            var slider = new System.Windows.Controls.Slider
            {
                Width = 230, Minimum = 10, Maximum = 110, IsDirectionReversed = reversed,
                Style = (Style)app.FindResource("ReferenceBatterySliderStyle"),
                UseLayoutRounding = true
            };
            System.Windows.Media.VisualTreeHelper.SetRootDpi(slider, new DpiScale(scale, scale));
            var size = new Size(230, 30);
            foreach (double value in new[] { 10d, 75d, 110d })
            {
                slider.Value = value;
                slider.Measure(size);
                slider.Arrange(new Rect(size));
                slider.UpdateLayout();

                var rail = (System.Windows.Controls.Border)slider.Template.FindName("TrackRail", slider);
                var track = (System.Windows.Controls.Primitives.Track)slider.Template.FindName("PART_Track", slider);
                var fill = (System.Windows.Controls.Border)track.DecreaseRepeatButton.Template.FindName("DecreaseTrack", track.DecreaseRepeatButton);
                var thumb = track.Thumb;
                var body = (System.Windows.Shapes.Ellipse)thumb.Template.FindName("ThumbBody", thumb);
                var center = body.TranslatePoint(new Point(body.ActualWidth / 2, body.ActualHeight / 2), slider);
                double railLeft = rail.TranslatePoint(new Point(), slider).X;
                double railRight = railLeft + rail.ActualWidth;
                double fillLeft = fill.TranslatePoint(new Point(), slider).X;
                double fillRight = fillLeft + fill.ActualWidth;
                double tolerance = 1.0 / scale;
                Assert.AreEqual(5d, rail.Height);
                Assert.AreEqual(18d, body.Width);
                Assert.AreEqual(15d, center.Y, tolerance);
                Assert.AreEqual(reversed ? railRight : railLeft, reversed ? fillRight : fillLeft, tolerance);
                Assert.AreEqual(center.X, reversed ? fillLeft : fillRight, tolerance);
                if (value == slider.Minimum) Assert.AreEqual(0d, fill.ActualWidth, tolerance);
                if (value == slider.Maximum) Assert.AreEqual(rail.ActualWidth, fill.ActualWidth, tolerance);
            }
        }
    }

    private static void VerifyCenteredCompactSelection(PreySense.Frontend.App app)
    {
        var label = new System.Windows.Controls.TextBlock { Text = "Auto" };
        var button = new System.Windows.Controls.Button
        {
            Content = label,
            Style = (Style)app.FindResource("DashboardCompactSelectionButtonStyle"),
            Margin = new Thickness(0)
        };
        var size = new Size(120, 38);
        foreach (bool selected in new[] { false, true })
        {
            PreySense.Frontend.Services.Motion.SetSelectionVisible(button, selected);
            button.Measure(size);
            button.Arrange(new Rect(size));
            button.UpdateLayout();

            var underline = (System.Windows.Controls.Border)button.Template.FindName("SelectionUnderline", button);
            double labelTop = label.TranslatePoint(new Point(), button).Y;
            Assert.AreEqual(19d, labelTop + label.ActualHeight / 2, 0.5);
            Assert.AreEqual(22d, underline.ActualWidth);
            Assert.AreEqual(3d, underline.ActualHeight);
            Assert.AreEqual(selected ? 1d : 0d, underline.Opacity);
            Assert.IsGreaterThanOrEqualTo(labelTop + label.ActualHeight, underline.TranslatePoint(new Point(), button).Y);
        }
    }

    private static void VerifyGameArtworkFrames()
    {
        var slot = new Size(460, 215);
        foreach (var (width, height) in new[] { (460, 215), (920, 430), (616, 353), (300, 600), (900, 120), (64, 32) })
        {
            var pixels = Enumerable.Repeat(uint.MaxValue, width * height).ToArray();
            var frame = new GameArtworkFrame
            {
                // Transparent letterbox so Uniform image pixels alone define the painted region.
                Background = System.Windows.Media.Brushes.Transparent,
                Child = new System.Windows.Controls.Image
                {
                    Stretch = System.Windows.Media.Stretch.Uniform,
                    StretchDirection = System.Windows.Controls.StretchDirection.Both,
                    Source = System.Windows.Media.Imaging.BitmapSource.Create(width, height, 96, 96,
                        System.Windows.Media.PixelFormats.Bgra32, null, pixels, width * 4)
                }
            };
            frame.Measure(new Size(slot.Width, double.PositiveInfinity));
            frame.Arrange(new Rect(slot));
            Assert.AreEqual(slot.Width, frame.DesiredSize.Width, 0.01);
            Assert.AreEqual(slot.Height, frame.DesiredSize.Height, 0.01);

            var rendered = new System.Windows.Media.Imaging.RenderTargetBitmap(460, 215, 96, 96,
                System.Windows.Media.PixelFormats.Pbgra32);
            rendered.Render(frame);
            var actual = new uint[460 * 215];
            rendered.CopyPixels(actual, 460 * 4, 0);
            static bool IsArtworkPixel(uint pixel) => (pixel & 0xFF000000u) > 0x7F000000u;
            int paintedWidth = Enumerable.Range(0, 460).Count(x => IsArtworkPixel(actual[107 * 460 + x]));
            int paintedHeight = Enumerable.Range(0, 215).Count(y => IsArtworkPixel(actual[y * 460 + 230]));
            double scale = Math.Min(460d / width, 215d / height);
            Assert.AreEqual(width * scale, paintedWidth, 2);
            Assert.AreEqual(height * scale, paintedHeight, 2);
        }
    }

    private static void VerifyGameConfigurationNavigation(PreySense.Frontend.App app)
    {
        using var vm = new PreySense.Frontend.ViewModels.MainViewModel(new PreySense.Core.Services.MockHardwareService());
        vm.GameProfiles.Clear();
        var profile = new PreySense.Mode.GameProfile { DisplayName = "Development Game with a deliberately long localized window caption for the layout check", ExecutablePath = @"C:\Fixtures\game.exe" };
        profile.CachedArtworkPath = Environment.GetEnvironmentVariable("PREYSENSE_GAMES_FIXTURE_ARTWORK");
        var games = new GamesWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false };
        try
        {
            games.Show();
            games.UpdateLayout();
            static IEnumerable<System.Windows.Controls.Button> FindButtons(DependencyObject root)
            {
                for (int i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(root); i++)
                {
                    var child = System.Windows.Media.VisualTreeHelper.GetChild(root, i);
                    if (child is System.Windows.Controls.Button button)
                        yield return button;
                    foreach (var descendant in FindButtons(child))
                        yield return descendant;
                }
            }

            var menu = (System.Windows.Controls.ContextMenu)games.Resources["LibraryImportMenu"];
            CollectionAssert.AreEqual(
                new[] { "Games.ImportStoresMenu", "Games.ImportSteamMenu", "Games.ImportEpicMenu",
                    "Games.ImportGogMenu", "Games.ImportXboxMenu", "Games.ScanFolderMenu" },
                menu.Items.OfType<System.Windows.Controls.MenuItem>().Select(AutomationProperties.GetAutomationId).ToArray());
            foreach (string id in new[] { "Games.ImportEmpty", "Games.ImportToolbar" })
            {
                var import = FindButtons(games).Single(button => AutomationProperties.GetAutomationId(button) == id);
                Assert.AreEqual("Import", import.Content);
                import.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, import));
                Assert.IsTrue(menu.IsOpen);
                Assert.AreSame(import, menu.PlacementTarget);
                menu.IsOpen = false;
            }

            vm.GameProfiles.Add(profile);
            games.UpdateLayout();
            VerifyFixtureArtwork(games, profile.CachedArtworkPath);
            CaptureGamesLocales(games, "GamesLibrary");

            var discovery = new GameDiscoveryDialog(GameDiscoveryMode.StoreImport, vm, null,
                new PreySense.Core.Games.GameStoreDiscovery(new Dictionary<PreySense.Core.Games.GameStorePlatform,
                    Func<CancellationToken, Task<IReadOnlyList<PreySense.Mode.GameProfile>>>>()))
            {
                Owner = games, ShowActivated = false
            };
            discovery.Show();
            try
            {
                discovery.UpdateLayout();
                Assert.IsTrue(((FrameworkElement)discovery.FindName("EmptyPanel")).IsVisible);
                Assert.IsFalse(((FrameworkElement)discovery.FindName("CandidatesListBox")).IsVisible);
                Assert.IsFalse(((FrameworkElement)discovery.FindName("SelectionPanel")).IsVisible);
                Assert.IsFalse(((FrameworkElement)discovery.FindName("ConfirmButton")).IsVisible);
                Assert.AreEqual(1, ((System.Windows.Controls.Primitives.UniformGrid)discovery.FindName("DiscoveryFooter")).Columns);
                CaptureGamesLocales(discovery, "EmptyImport");
            }
            finally { discovery.Close(); }
            GameConfigWindow? previous = null;
            for (int attempt = 0; attempt < 2; attempt++)
            {
                games.UpdateLayout();
                var configure = FindButtons(games).Single(button =>
                    AutomationProperties.GetAutomationId(button) == $"Games.Configure.{profile.Id}");
                configure.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, configure));
                var opened = app.Windows.OfType<GameConfigWindow>().Single(window => window.IsVisible);
                Assert.AreSame(games, opened.Owner);
                Assert.AreSame(profile, opened.CurrentProfile);
                Assert.AreNotSame(previous, opened);
                Assert.IsTrue(games.IsVisible);
                PreySense.Frontend.Services.LocalizationService.SetLanguage(attempt == 0 ? "en-US" : "fr-FR", persist: false);
                PreySense.Frontend.Services.ThemeManager.Apply(attempt == 0
                    ? PreySense.Core.Configuration.ApplicationTheme.Dark
                    : PreySense.Core.Configuration.ApplicationTheme.Light, persist: false);
                VerifyGameConfigurationTabs(opened);
                if (attempt == 0)
                    CaptureGamesLocales(opened, "GameConfiguration");

                configure.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, configure));
                Assert.AreSame(opened, app.Windows.OfType<GameConfigWindow>().Single(window => window.IsVisible));
                opened.Close();
                Assert.IsFalse(app.Windows.OfType<GameConfigWindow>().Any(window => window.IsVisible));
                previous = opened;
            }

            var configuration = PreySense.Core.Configuration.ConfigurationService.Instance;
            var originalGames = configuration.GetCurrent().Games;
            var additional = new PreySense.Mode.GameProfile
            {
                DisplayName = "Zulu Simulator",
                ExecutablePath = @"C:\Fixtures\zulu.exe"
            };
            vm.GameProfiles.Add(additional);
            var staleDraft = additional.Copy();
            var launcher = new QuickGamingWindow(vm, () => Assert.Fail()) { ShowActivated = false };
            try
            {
                launcher.Show();
                launcher.UpdateLayout();
                games.UpdateLayout();
                var libraryStar = FindButtons(games).Single(button =>
                    AutomationProperties.GetAutomationId(button) == $"Games.Favorite.{additional.Id}");
                var launcherRows = (System.Windows.Controls.ListBox)launcher.FindName("GameRows");
                Assert.AreSame(profile, ((PreySense.Frontend.ViewModels.GameCardItem[])launcherRows.Items[0])[0].Profile);

                libraryStar.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, libraryStar));
                Assert.IsTrue(additional.IsFavorite);
                Assert.IsTrue(configuration.GetCurrent().Games.Profiles.Single(game => game.Id == additional.Id).IsFavorite);
                Assert.IsTrue(new PreySense.Core.Configuration.ConfigurationService(configuration.ConfigPath)
                    .GetCurrent().Games.Profiles.Single(game => game.Id == additional.Id).IsFavorite);
                Assert.AreSame(profile, ((PreySense.Frontend.ViewModels.GameCardItem[])launcherRows.Items[0])[0].Profile);
                var libraryRows = (System.Windows.Controls.ItemsControl)games.FindName("GameRowsControl");
                Assert.AreSame(profile, ((PreySense.Frontend.ViewModels.GameCardRow)libraryRows.Items[0]).Items[0].Profile);
                var sort = (System.Windows.Controls.ComboBox)games.FindName("SortDropdown");
                sort.SelectedIndex = (int)PreySense.Frontend.ViewModels.GameLibrarySort.Favorites;
                Assert.AreSame(additional, ((PreySense.Frontend.ViewModels.GameCardRow)libraryRows.Items[0]).Items[0].Profile);
                launcher.UpdateLayout();
                var launcherStar = FindButtons(launcher).Single(button =>
                    AutomationProperties.GetAutomationId(button) == $"QuickGaming.Favorite.{additional.Id}");
                Assert.AreEqual(1d, launcherStar.Opacity);
                launcherStar.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, launcherStar));
                Assert.IsTrue(launcher.IsVisible);
                Assert.IsFalse(additional.IsFavorite);
                Assert.IsFalse(configuration.GetCurrent().Games.Profiles.Single(game => game.Id == additional.Id).IsFavorite);
                Assert.AreSame(profile, ((PreySense.Frontend.ViewModels.GameCardItem[])launcherRows.Items[0])[0].Profile);
                Assert.AreSame(profile, ((PreySense.Frontend.ViewModels.GameCardRow)libraryRows.Items[0]).Items[0].Profile);

                Assert.IsTrue(vm.TryToggleGameFavorite(additional));
                staleDraft.CachedArtworkPath = profile.CachedArtworkPath;
                Assert.IsTrue(vm.SaveEditedGameProfile(additional, staleDraft, out string saveError), saveError);
                Assert.AreEqual(0, vm.AddDiscoveredGameProfiles([staleDraft]));
                Assert.IsTrue(vm.GameProfiles.Single(game => game.Id == additional.Id).IsFavorite);
            }
            finally
            {
                launcher.Close();
                configuration.Update(config => config.Games = originalGames);
            }
        }
        finally
        {
            games.Close();
            PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
            PreySense.Core.Configuration.ConfigurationService.Instance.Flush();
        }
    }

    private static void VerifyQuickLauncher()
    {
        using var vm = new PreySense.Frontend.ViewModels.MainViewModel(new PreySense.Core.Services.MockHardwareService());
        vm.GameProfiles.Clear();
        var empty = new QuickGamingWindow(vm, () => { }) { ShowActivated = false };
        empty.Show();
        var emptyPanel = (FrameworkElement)empty.FindName("EmptyLibraryPanel");
        var addGame = (System.Windows.Controls.Button)empty.FindName("AddGameButton");
        var importBtn = (System.Windows.Controls.Button)empty.FindName("ImportButton");
        var emptySearch = (System.Windows.Controls.TextBox)empty.FindName("SearchBox");
        Assert.IsTrue(emptyPanel.IsVisible);
        Assert.IsTrue(addGame.IsVisible);
        Assert.IsTrue(importBtn.IsVisible);
        Assert.IsFalse(emptySearch.IsEnabled);
        Assert.IsNull(empty.FindName("OpenGamesButton"));
        empty.Close();

        foreach (string title in new[] { "Cascade Rally", "Night Drive", "Orbit Station", "Valley Racer" })
            vm.GameProfiles.Add(new PreySense.Mode.GameProfile
            {
                DisplayName = title,
                ExecutablePath = @"C:\Fixtures\missing.exe",
                CachedArtworkPath = Environment.GetEnvironmentVariable("PREYSENSE_GAMES_FIXTURE_ARTWORK"),
                Enabled = title != "Orbit Station"
            });

        var window = new QuickGamingWindow(vm, () => Assert.Fail()) { ShowActivated = false };
        var originalTheme = PreySense.Frontend.Services.ThemeManager.CurrentTheme;
        try
        {
            window.Show();
            window.UpdateLayout();
            var rows = (System.Windows.Controls.ListBox)window.FindName("GameRows");
            Assert.HasCount(2, rows.Items);
            Assert.HasCount(3, (Array)rows.Items[0]);
            var search = (System.Windows.Controls.TextBox)window.FindName("SearchBox");
            Assert.IsFalse(search.IsKeyboardFocused);
            var searchBorder = (System.Windows.Controls.Border)search.Template.FindName("border", search);
            Assert.AreEqual(new Thickness(1), searchBorder.BorderThickness);
            Assert.AreEqual(System.Windows.Application.Current.FindResource("BorderSubtleBrush"), searchBorder.BorderBrush);
            search.Text = "ORBIT";
            var result = ((PreySense.Frontend.ViewModels.GameCardItem[])rows.Items[0]).Single();
            Assert.AreEqual("Orbit Station", result.DisplayName);
            Assert.IsFalse(result.Profile.Enabled);
            Assert.AreEqual(result.Profile.ExecutablePath, PreySense.Core.Games.GameLauncher.BuildLaunchRequest(result.Profile).Target);
            search.Text = "no match";
            Assert.IsEmpty(rows.Items);
            Assert.IsFalse(((FrameworkElement)window.FindName("EmptyLibraryPanel")).IsVisible);
            search.Clear();
            PreySense.Frontend.Services.LocalizationService.SetLanguage("fr-FR", persist: false);
            StringAssert.Contains(window.Title, "Lanceur de jeux");

            VerifyFixtureArtwork(window, result.Profile.CachedArtworkPath);
            CaptureGamesLocales(window, "GameLauncher");
        }
        finally
        {
            window.Close();
            PreySense.Frontend.Services.ThemeManager.Apply(originalTheme, persist: false);
            PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
        }
    }

    private static void VerifyQuickTuning()
    {
        var hardware = new PreySense.Core.Services.MockHardwareService
        {
            NativeFanTableSupported = true,
            DirectEcFanTableVariant = 0
        };
        using var vm = new PreySense.Frontend.ViewModels.MainViewModel(hardware);
        var config = new PreySense.Core.Configuration.PreySenseConfig();
        var configuration = PreySense.Core.Configuration.ConfigurationService.Instance;
        var originalGames = configuration.GetCurrent().Games;
        var game = new PreySense.Mode.GameProfile
        {
            DisplayName = "Cascade Rally",
            ExecutablePath = @"C:\Fixtures\cascade.exe",
            CachedArtworkPath = Environment.GetEnvironmentVariable("PREYSENSE_GAMES_FIXTURE_ARTWORK"),
            PowerMode = 1
        };
        vm.GameProfiles.Clear();
        vm.GameProfiles.Add(game);
        configuration.Update(current =>
        {
            current.Games = originalGames.Clone();
            current.Games.Profiles = [game.Copy()];
        });
        Assert.IsFalse(vm.TryGetQuickTuningSession(out _, out _));
        config.Tuning.FactoryDefaults["Balanced"] = new() { CpuPl1Watts = 65, CpuPl2Watts = 95, TauSeconds = 28 };
        vm.TuningConfigurationReader = () => config;
        const System.Reflection.BindingFlags fields = System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic;
        var modelType = vm.GetType();
        modelType.GetField("_activePowerMode", fields)!.SetValue(vm, (byte)1);
        modelType.GetField("_isHardwareTuningEnabled", fields)!.SetValue(vm, true);
        modelType.GetField("_showGameCpuPowerLimitControl", fields)!.SetValue(vm, true);
        modelType.GetField("_showGameGpuPowerLimitControl", fields)!.SetValue(vm, true);
        modelType.GetProperty("GpuPowerCapState")!.SetValue(vm,
            new PreySense.Gpu.GpuPowerCapState("fixture", 140, 115000, 115000, true, 40));
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out var plan, out _));
        modelType.GetField("_activeGameTuning", fields)!.SetValue(vm, plan);
        var session = (PreySense.Core.Games.GameSessionCoordinator)
            modelType.GetField("_exclusiveGameSession", fields)!.GetValue(vm)!;
        var snapshot = new PreySense.Core.Games.GlobalTuningSnapshot
        {
            CpuBoostPolicy = new PreySense.Mode.CpuBoostPolicySnapshot(Guid.NewGuid(), 1, 1)
        };
        Assert.IsTrue(session.TryBegin(game, (uint)Environment.ProcessId, null, null, snapshot));
        session.CompleteActivation();
        var window = new QuickGamingWindow(vm, () => Assert.Fail()) { ShowActivated = false };
        var originalTheme = PreySense.Frontend.Services.ThemeManager.CurrentTheme;
        try
        {
            window.Show();
            if (System.IO.File.Exists(game.CachedArtworkPath))
            {
                var artworkCard = (PortraitGameCard)window.FindName("ActiveArtworkCard");
                WaitForTuningFixture(() => artworkCard.DataContext is PreySense.Frontend.ViewModels.GameCardItem { HasArtwork: true });
            }
            Assert.IsTrue(((FrameworkElement)window.FindName("Tuning")).IsVisible);
            Assert.AreEqual(SizeToContent.Height, window.SizeToContent);
            Assert.AreEqual(440d, window.ActualWidth, 1);
            Assert.IsLessThan(548d, window.ActualHeight);
            Assert.IsNull(window.FindName("TelemetryStrip"));
            Assert.IsNull(window.FindName("OverlayRow"));
            var save = (System.Windows.Controls.Button)window.FindName("Save");
            Assert.IsFalse(save.IsEnabled);
            AssertFanModeOptions(window, expectedEnabled: false);
            Assert.IsNotNull(window.FindName("CpuBoostSwitch"));
            Assert.IsNotNull(window.FindName("DropdownCpuBoost"));
            Assert.IsNull(window.FindName("RowPCoreEpp"));
            Assert.IsNull(window.FindName("RowECoreEpp"));
            Assert.IsNull(window.FindName("DropdownShortSchedulingPolicy"));
            var cpuLimitsSwitch = (SettingSwitchRow)window.FindName("CpuLimitsSwitch");
            var cpuPolicySwitch = (SettingSwitchRow)window.FindName("CpuProcessorPolicySwitch");
            var pCoreMaxFreqRow = (SettingSliderRow)window.FindName("RowPCoreMaxFrequency");
            var gpuLimitsSwitch = (SettingSwitchRow)window.FindName("GpuLimitsSwitch");
            var gpuRow = (SettingSliderRow)window.FindName("GpuRow");
            var fanOverride = (SettingSwitchRow)window.FindName("FanOverrideSwitch");
            var fanOption = (System.Windows.Controls.RadioButton)window.FindName("FanAutoOption");
            Assert.IsFalse(cpuLimitsSwitch.IsChecked);
            Assert.IsFalse(cpuPolicySwitch.IsChecked);
            Assert.IsFalse(gpuLimitsSwitch.IsChecked);
            Assert.IsFalse(gpuRow.IsVisible);
            Assert.IsFalse(pCoreMaxFreqRow.IsVisible);
            var pl1 = (CpuPowerLimitSliderRow)window.FindName("Pl1Row");
            Assert.IsFalse(gpuRow.IsEnabled);
            Assert.IsFalse(pCoreMaxFreqRow.IsEnabled);
            Assert.IsFalse(pl1.IsVisible);
            Assert.IsFalse(pl1.IsEnabled);
            Assert.IsFalse(fanOption.IsVisible);
            Assert.IsFalse(fanOption.IsEnabled);
            Assert.AreEqual(65, pl1.Watts);
            Assert.AreEqual(250d, pl1.Maximum);
            var refreshing = typeof(QuickGamingWindow).GetField("_refreshing", fields)!;
            refreshing.SetValue(window, true);
            try
            {
                cpuLimitsSwitch.IsChecked = true;
                cpuPolicySwitch.IsChecked = true;
                gpuLimitsSwitch.IsChecked = true;
                fanOverride.IsChecked = true;
                window.UpdateLayout();
                Assert.IsTrue(gpuRow.IsVisible && gpuRow.IsEnabled);
                Assert.IsTrue(pCoreMaxFreqRow.IsVisible && pCoreMaxFreqRow.IsEnabled);
                Assert.IsTrue(pl1.IsVisible && pl1.IsEnabled);
                Assert.IsTrue(fanOption.IsVisible);
                AssertFanModeOptions(window);
                Assert.IsTrue(((FrameworkElement)window.FindName("CpuProcessorPolicySeparator")).IsVisible);
                Assert.AreEqual(440d, window.ActualWidth, 1);
                if (!string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("PREYSENSE_QUICK_GAMING_CAPTURES")))
                {
                    var transition = Task.Delay(200);
                    WaitForTuningFixture(() => transition.IsCompleted);
                    CaptureQuickGaming(window, "QuickTuning-expanded");
                }
            }
            finally
            {
                cpuLimitsSwitch.IsChecked = false;
                cpuPolicySwitch.IsChecked = false;
                gpuLimitsSwitch.IsChecked = false;
                fanOverride.IsChecked = false;
                refreshing.SetValue(window, false);
            }
            window.UpdateLayout();
            var card = (System.Windows.Controls.StackPanel)window.FindName("TuningControls");
            var fanCard = (System.Windows.Controls.Border)window.FindName("FanControlCard");
            var fan = (System.Windows.Controls.RadioButton)window.FindName("FanAutoOption");
            var custom = (System.Windows.Controls.RadioButton)window.FindName("FanCustomOption");
            Assert.IsNotNull(fan);
            Assert.AreEqual(Visibility.Visible, custom.Visibility);
            foreach (byte mode in PreySense.Mode.ProfileManager.AllModes)
                Assert.IsTrue(vm.SupportsCustomFanModeFor(mode, vm.LoadFanProfile(mode)), $"Mode {mode}");
            hardware.NativeFanTableSupported = false;
            typeof(QuickGamingWindow).GetMethod("RefreshTuning", fields)!.Invoke(window, null);
            Assert.AreEqual(Visibility.Collapsed, custom.Visibility);
            hardware.NativeFanTableSupported = true;
            typeof(QuickGamingWindow).GetMethod("RefreshTuning", fields)!.Invoke(window, null);
            Assert.AreEqual(Visibility.Visible, custom.Visibility);
            Assert.AreEqual(card.ActualWidth, save.ActualWidth, 1);
            Assert.AreEqual(fanCard.ActualWidth, save.ActualWidth, 1);
            CaptureQuickGaming(window, "QuickTuning");

            try
            {
                WaitForTuningFixture(() => card.IsEnabled);
                PreySense.Frontend.Services.LocalizationService.SetLanguage("fr-FR", persist: false);
                window.UpdateLayout();
                Assert.AreEqual(440d, window.ActualWidth, 1);
                AssertFanModeOptions(window, expectedEnabled: false);
                Assert.AreEqual("Enregistrer dans le profil du jeu", AutomationProperties.GetName(save));
                CaptureQuickGaming(window, "QuickTuning-fr-FR");
            }
            finally
            {
                PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
            }

            Assert.IsTrue(vm.TryGetQuickTuningSession(out long generation, out _));
            var change = vm.ApplyQuickTuningAsync(generation, new(FanMode: PreySense.Mode.FanControlMode.Max));
            WaitForTuningFixture(() => change.IsCompleted);
            Assert.IsNull(change.GetAwaiter().GetResult());
            Assert.AreEqual(PreySense.Mode.FanControlMode.Auto, game.FanMode);
            Assert.IsTrue(vm.IsQuickTuningSessionCurrent(generation));
            string? saveError = vm.SaveQuickTuningAsync(generation).GetAwaiter().GetResult();
            Assert.IsNull(saveError, saveError);
            Assert.AreEqual(PreySense.Mode.FanControlMode.Max,
                configuration.GetCurrent().Games.Profiles.Single(profile => profile.Id == game.Id).FanMode);
            Assert.AreEqual(PreySense.Mode.FanControlMode.Max,
                configuration.Reload().Games.Profiles.Single(profile => profile.Id == game.Id).FanMode);
            Assert.AreEqual(snapshot, session.CapturedGlobalConfig);

            var profileSwitch = (RectangularSwitch)window.FindName("ProfileEnabledSwitch");
            var profileStatus = (System.Windows.Controls.TextBlock)window.FindName("ProfileEnabledStatus");
            var switchThumb = (FrameworkElement)profileSwitch.Template.FindName("ThumbPosition", profileSwitch);
            var expectedDisabled = configuration.GetCurrent().Games.Profiles.Single(profile => profile.Id == game.Id).Copy();
            expectedDisabled.Enabled = false;
            Assert.IsTrue(profileSwitch.IsChecked);
            Assert.AreEqual("Enabled", profileStatus.Text);
            Assert.AreEqual(1, PreySense.Frontend.Services.Motion.GetSegmentIndex(switchThumb));
            profileSwitch.IsChecked = false;
            WaitForTuningFixture(() => profileStatus.Text == "Disabled" &&
                switchThumb.RenderTransform is System.Windows.Media.TranslateTransform { X: 0 });
            Assert.AreEqual(0, PreySense.Frontend.Services.Motion.GetSegmentIndex(switchThumb));
            Assert.IsFalse(card.IsEnabled);
            Assert.IsTrue(save.IsEnabled);
            Assert.IsTrue(configuration.GetCurrent().Games.Profiles.Single(profile => profile.Id == game.Id).Enabled);
            save.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            WaitForTuningFixture(() => !configuration.GetCurrent().Games.Profiles.Single(profile => profile.Id == game.Id).Enabled);
            var disabledProfile = configuration.Reload().Games.Profiles.Single(profile => profile.Id == game.Id);
            Assert.IsFalse(disabledProfile.Enabled);
            Assert.AreEqual(System.Text.Json.JsonSerializer.Serialize(expectedDisabled),
                System.Text.Json.JsonSerializer.Serialize(disabledProfile));
            Assert.AreEqual(snapshot, session.CapturedGlobalConfig);
            WaitForTuningFixture(() => !save.IsEnabled);
            var status = (System.Windows.Controls.TextBlock)window.FindName("Status");
            Assert.AreEqual(window.FindResource("SuccessTextBrush"), status.Foreground);
            if (!string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("PREYSENSE_QUICK_GAMING_CAPTURES")))
            {
                var transition = Task.Delay(200);
                WaitForTuningFixture(() => transition.IsCompleted);
                CaptureQuickGaming(window, "QuickTuning-disabled");
            }

            session.RequestEnd();
            typeof(QuickGamingWindow).GetMethod("SessionChanged", fields)!.Invoke(window, null);
            WaitForTuningFixture(() => !window.IsVisible);
            Assert.IsFalse(window.IsVisible);
            Assert.IsFalse(vm.TryGetQuickTuningSession(out _, out _));
        }
        finally
        {
            if (window.IsVisible) window.CloseImmediately();
            session.RestoreAsync(() => Task.FromResult(true), endSession: true).GetAwaiter().GetResult();
            modelType.GetField("_activeGameTuning", fields)!.SetValue(vm, null);
            try { configuration.Update(current => current.Games = originalGames); }
            catch (ObjectDisposedException) { }
            PreySense.Frontend.Services.ThemeManager.Apply(originalTheme, persist: false);
        }

        static void WaitForTuningFixture(Func<bool> condition)
        {
            if (condition())
                return;
            var frame = new System.Windows.Threading.DispatcherFrame();
            var deadline = Stopwatch.StartNew();
            var timer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(10) };
            timer.Tick += (_, _) => frame.Continue = !condition() && deadline.Elapsed < TimeSpan.FromSeconds(8);
            timer.Start();
            try { System.Windows.Threading.Dispatcher.PushFrame(frame); }
            finally { timer.Stop(); }
            Assert.IsTrue(condition(), "The Game Tuning fixture did not reach the expected state.");
        }
    }

    private static void AssertFanModeOptions(Window window, bool expectedEnabled = true)
    {
        var options = new[]
        {
            (System.Windows.Controls.RadioButton)window.FindName("FanAutoOption"),
            (System.Windows.Controls.RadioButton)window.FindName("FanMaxOption"),
            (System.Windows.Controls.RadioButton)window.FindName("FanCustomOption")
        };
        CollectionAssert.AreEqual(new[] { "Auto", "Max", "Custom" }
            .Select(PreySense.Frontend.Services.LocalizationService.Get).ToArray(),
            options.Select(option => option.Content?.ToString()).ToArray());
        Assert.IsTrue(options.All(option => option.IsEnabled == expectedEnabled));
    }

    private static void VerifyFixtureArtwork(Window window, string? path)
    {
        if (!System.IO.File.Exists(path))
            return;

        static bool ContainsArtwork(DependencyObject element)
        {
            if (element is System.Windows.Controls.Image { Source: System.Windows.Media.Imaging.BitmapSource } image &&
                image.DataContext is PreySense.Frontend.ViewModels.GameCardItem)
                return true;
            var tree = System.Windows.Media.VisualTreeHelper.GetChildrenCount(element);
            return Enumerable.Range(0, tree).Any(index =>
                ContainsArtwork(System.Windows.Media.VisualTreeHelper.GetChild(element, index)));
        }

        var frame = new System.Windows.Threading.DispatcherFrame();
        var deadline = Stopwatch.StartNew();
        var timer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(16) };
        timer.Tick += (_, _) => frame.Continue = !ContainsArtwork(window) && deadline.Elapsed < TimeSpan.FromSeconds(3);
        timer.Start();
        try { System.Windows.Threading.Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        Assert.IsTrue(ContainsArtwork(window), "The fixture artwork did not render.");
    }

    private static void CaptureGamesLocales(Window window, string view)
    {
        const string captureVariable = "PREYSENSE_QUICK_GAMING_CAPTURES";
        if (string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable(captureVariable)))
            return;

        var originalLanguage = PreySense.Frontend.Services.LocalizationService.CurrentLanguage;
        var originalTheme = PreySense.Frontend.Services.ThemeManager.CurrentTheme;
        try
        {
            foreach (string language in PreySense.Frontend.Services.LocalizationService.Languages)
            {
                PreySense.Frontend.Services.LocalizationService.SetLanguage(language, persist: false);
                CaptureQuickGaming(window, $"{view}-{language}");
            }
        }
        finally
        {
            PreySense.Frontend.Services.ThemeManager.Apply(originalTheme, persist: false);
            PreySense.Frontend.Services.LocalizationService.SetLanguage(originalLanguage, persist: false);
        }
    }

    private static void CaptureQuickGaming(Window window, string view)
    {
        var output = Environment.GetEnvironmentVariable("PREYSENSE_QUICK_GAMING_CAPTURES");
        if (string.IsNullOrWhiteSpace(output))
            return;
        System.IO.Directory.CreateDirectory(output);
        foreach (var theme in new[] { PreySense.Core.Configuration.ApplicationTheme.Dark, PreySense.Core.Configuration.ApplicationTheme.Light })
        {
            PreySense.Frontend.Services.ThemeManager.Apply(theme, persist: false);
            window.UpdateLayout();
            var visual = (FrameworkElement)window.Content;
            var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
                (int)visual.ActualWidth, (int)visual.ActualHeight, 96, 96, System.Windows.Media.PixelFormats.Pbgra32);
            bitmap.Render(visual);
            var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
            encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
            using var file = System.IO.File.Create(System.IO.Path.Combine(output, $"{view}-{theme}.png"));
            encoder.Save(file);
        }
    }

    private static void VerifyGameConfigurationTabs(GameConfigWindow window)
    {
        AssertFanModeOptions(window);
        Assert.IsTrue(((System.Windows.Controls.RadioButton)window.FindName("FanAutoOption")).IsChecked);
        Assert.IsNull(window.FindName("FanSection"));
        Assert.IsNull(window.FindName("FanSettingsSwitch"));
        Assert.IsNull(window.FindName("ManualFanSlidersPanel"));
        Assert.IsNotNull(window.FindName("OpenGameFolderButton"));

        var enabled = (SettingSwitchRow)window.FindName("EnabledSwitch");
        var profileControls = (FrameworkElement)window.FindName("GameProfileControls");
        var fanCustom = (System.Windows.Controls.RadioButton)window.FindName("FanCustomOption");
        ((System.Windows.Controls.RadioButton)window.FindName("TabPerformanceRadio")).IsChecked = true;
        window.UpdateLayout();
        if (!string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("PREYSENSE_QUICK_GAMING_CAPTURES")))
        {
            var cpuLimits = (SettingSwitchRow)window.FindName("CpuLimitsSwitch");
            var pl1 = (CpuPowerLimitSliderRow)window.FindName("Pl1Row");
            var pl2 = (CpuPowerLimitSliderRow)window.FindName("Pl2Row");
            var original = (cpuLimits.IsChecked, pl1.Watts, pl2.Watts);
            try
            {
                cpuLimits.IsChecked = true;
                pl1.Watts = 100;
                pl2.Watts = 240;
                CaptureQuickGaming(window, "GameConfiguration-CpuLimits");
            }
            finally
            {
                (cpuLimits.IsChecked, pl1.Watts, pl2.Watts) = original;
            }
        }
        Assert.IsTrue(enabled.IsVisible);
        fanCustom.IsChecked = true;
        enabled.IsChecked = false;
        window.UpdateLayout();
        Assert.AreEqual(Visibility.Collapsed, profileControls.Visibility);
        Assert.IsTrue(fanCustom.IsChecked);
        enabled.IsChecked = true;
        window.UpdateLayout();
        Assert.IsTrue(profileControls.IsVisible);
        Assert.IsTrue(fanCustom.IsChecked);
        var scroll = (System.Windows.Controls.ScrollViewer)window.FindName("ConfigScroll");
        var footer = (System.Windows.Controls.Primitives.UniformGrid)window.FindName("ConfigFooter");
        Assert.IsNull(window.FindName("TabLaunchingRadio"));
        var expander = (System.Windows.Controls.Expander)window.FindName("ExpanderLaunchDetection");
        Assert.IsNotNull(expander);
        Assert.IsFalse(expander.IsExpanded);
        foreach (string name in new[] { "TabGeneralRadio", "TabPerformanceRadio", "TabGeneralRadio" })
        {
            var tab = (System.Windows.Controls.RadioButton)window.FindName(name);
            tab.IsChecked = true;
            window.UpdateLayout();
            Assert.AreEqual(600d, window.Width);
            Assert.AreEqual(Math.Min(window.Width, window.MaxWidth), window.ActualWidth, 1);
            Assert.AreEqual(SizeToContent.Height, window.SizeToContent);
            Assert.AreEqual(0d, scroll.ScrollableWidth, 1);
            Assert.IsLessThanOrEqualTo(window.ActualHeight, footer.TranslatePoint(new Point(0, footer.ActualHeight), window).Y);
        }
    }

}
