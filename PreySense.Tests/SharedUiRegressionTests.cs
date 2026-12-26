using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
// These tests pump nested dispatcher frames and temporarily change application resources.
[DoNotParallelize]
public class SharedUiRegressionTests
{
    [TestMethod]
    public void SharedIconPathsFitTheThemedIconViewBox() => WpfTestApplication.Invoke(() =>
    {
        var icons = new ResourceDictionary
        {
            Source = new Uri("/PreySense;component/Styles/LucideIcons.xaml", UriKind.Relative)
        };
        var pen = new Pen(Brushes.Black, new PreySense.Frontend.Controls.ThemedIcon().StrokeThickness)
        {
            LineJoin = PenLineJoin.Round,
            StartLineCap = PenLineCap.Round,
            EndLineCap = PenLineCap.Round
        };
        var viewBox = new Rect(0, 0, 24, 24);
        Assert.IsGreaterThan(0, icons.Count);
        foreach (var key in icons.Keys)
        {
            var bounds = ((Geometry)icons[key]).GetRenderBounds(pen);
            Assert.IsTrue(viewBox.Contains(bounds), $"{key} has bounds {bounds}");
        }
    });

    [TestMethod]
    public void DashboardBatteryGeometryFollowsAcWhileStatusStillControlsThemeBrushes()
    {
        var root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var dashboard = System.Xml.Linq.XDocument.Load(Path.Combine(root, "PreySense.Frontend", "MainWindow.xaml"));
        var defaultGeometry = dashboard.Descendants().Single(element =>
            (string?)element.Attribute("Property") == "Data" &&
            (string?)element.Attribute("Value") == "{StaticResource Lucide.Battery}");
        var style = defaultGeometry.Parent!;
        var triggers = style.Descendants().Where(element => element.Name.LocalName == "DataTrigger").ToArray();

        var geometryTrigger = triggers.Single(trigger => trigger.Elements()
            .Any(setter => (string?)setter.Attribute("Property") == "Data"));
        Assert.AreEqual("{Binding IsAcConnected}", (string?)geometryTrigger.Attribute("Binding"));
        Assert.AreEqual("True", (string?)geometryTrigger.Attribute("Value"));
        Assert.AreEqual("{StaticResource Lucide.BatteryCharging}", (string?)geometryTrigger.Elements().Single().Attribute("Value"));

        foreach (var status in new[] { "Charging", "DischargingOnAc", "Unavailable" })
        {
            var trigger = triggers.Single(element => (string?)element.Attribute("Value") == status);
            Assert.AreEqual("{Binding BatteryPowerState}", (string?)trigger.Attribute("Binding"));
            Assert.AreEqual("Foreground", (string?)trigger.Elements().Single().Attribute("Property"));
            StringAssert.StartsWith((string?)trigger.Elements().Single().Attribute("Value") ?? "", "{DynamicResource ");
        }
    }

    [TestMethod]
    public void HoverBrushPreservesHueAndSettlesOnAuthoritativeBrush() => WithWindow(window =>
    {
        var border = new Border();
        var normal = Brushes.Transparent;
        var hover = new SolidColorBrush(Color.FromRgb(232, 17, 35)) { Opacity = 0.65 };
        var pressed = new SolidColorBrush(Color.FromRgb(168, 12, 24));
        window.Content = border;
        Motion.SetBackground(border, normal);
        window.Show();
        window.UpdateLayout();
        Assert.AreSame(normal, border.Background);

        Color expectedHover = Color.FromArgb((byte)Math.Round(255 * 0.65), 232, 17, 35);
        bool animated = Motion.IsAllowed(border);
        Motion.SetBackground(border, hover);
        if (animated)
        {
            var active = Assert.IsInstanceOfType<SolidColorBrush>(border.Background);
            // Clock may already have completed on a busy runner; require either a live
            // animation or the authoritative destination brush after settle.
            if (active.HasAnimatedProperties)
            {
                Assert.AreEqual(expectedHover, active.GetAnimationBaseValue(SolidColorBrush.ColorProperty));
                Assert.AreEqual(expectedHover.R, active.Color.R);
                Assert.AreEqual(expectedHover.G, active.Color.G);
                Assert.AreEqual(expectedHover.B, active.Color.B);
                Assert.AreEqual(1.0, active.Opacity, 0.001);
            }
            PumpUntil(() => ReferenceEquals(hover, border.Background), TimeSpan.FromSeconds(2));
            Assert.AreSame(hover, border.Background);
        }
        else
        {
            Assert.AreSame(hover, border.Background);
        }

        Assert.AreEqual(0.65, border.Background.Opacity);
        Assert.IsFalse(((SolidColorBrush)border.Background).HasAnimatedProperties);

        Motion.SetBackground(border, pressed);
        // A border's outline and fill can change in the same input event.
        Motion.SetOutline(border, normal);
        Motion.SetOutline(border, hover);
        PumpUntil(() => ReferenceEquals(pressed, border.Background));
        PumpUntil(() => ReferenceEquals(hover, border.BorderBrush));
        // Rapid reverse: last write wins.
        Motion.SetBackground(border, hover);
        Motion.SetBackground(border, normal);
        Motion.SetBackground(border, hover);
        PumpUntil(() => ReferenceEquals(hover, border.Background));
        Assert.AreEqual(hover.Color, ((SolidColorBrush)border.Background).Color);

        Motion.SetBackground(border, normal);
        PumpUntil(() => ReferenceEquals(normal, border.Background));
        border.IsEnabled = false;
        Motion.SetBackground(border, hover);
        Assert.AreSame(hover, border.Background);
    });

    [TestMethod]
    public void HoverBrushImmediateWhenReducedMotionOrUnloaded() => WithWindow(window =>
    {
        var border = new Border { Width = 40, Height = 24 };
        var normal = new SolidColorBrush(Color.FromRgb(0x18, 0x18, 0x18));
        var hover = new SolidColorBrush(Color.FromRgb(0x22, 0x22, 0x22));
        window.Content = border;
        Motion.SetBackground(border, normal);
        // Not shown / not loaded → immediate apply (reduced-path).
        Motion.SetBackground(border, hover);
        Assert.AreSame(hover, border.Background);
        Assert.IsFalse(((SolidColorBrush)border.Background).HasAnimatedProperties);
    });

    [TestMethod]
    public void SubtleDangerButtonStyle_MatchesTitleBarDestructiveHoverContract()
    {
        var root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var controls = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Styles", "Controls.xaml"));
        int start = controls.IndexOf("x:Key=\"SubtleDangerButtonStyle\"", StringComparison.Ordinal);
        Assert.IsGreaterThanOrEqualTo(0, start);
        int end = controls.IndexOf("x:Key=\"", start + 1, StringComparison.Ordinal);
        string style = controls[start..end];
        StringAssert.Contains(style, "services:Motion.Background=\"{Binding Background, RelativeSource={RelativeSource TemplatedParent}}\"");
        StringAssert.Contains(style, "TextElement.Foreground=\"{TemplateBinding Foreground}\"");
        StringAssert.Contains(style, "Value=\"{DynamicResource DangerBrush}\"");
        StringAssert.Contains(style, "Value=\"{DynamicResource DangerPressedBrush}\"");
        StringAssert.Contains(style, "Value=\"#FFFFFF\"");
        StringAssert.Contains(style, "Duration=\"{x:Static services:Motion.Press}\"");
        StringAssert.Contains(style, "Duration=\"{x:Static services:Motion.Hover}\"");
        Assert.IsFalse(style.Contains("#38E81123", StringComparison.Ordinal));
        Assert.IsFalse(style.Contains("#55E81123", StringComparison.Ordinal));
    }

    [TestMethod]
    public void SubtleDangerButton_HoverFillAndForegroundResetAcrossThemes() => WithWindow(window =>
    {
        var resources = new ResourceDictionary();
        var frontend = typeof(PreySense.Frontend.App).Assembly;
        foreach (string path in new[] { "Styles/Colors.xaml", "Styles/Typography.xaml", "Styles/Spacing.xaml", "Styles/Controls.xaml" })
            resources.MergedDictionaries.Add((ResourceDictionary)Application.LoadComponent(
                new Uri($"/{frontend.GetName().Name};component/{path}", UriKind.Relative)));

        window.Resources = resources;
        var icon = new PreySense.Frontend.Controls.ThemedIcon
        {
            Width = 14, Height = 14, Data = Geometry.Parse("M12,2 L12,22")
        };
        var label = new TextBlock { Text = "Quit PreySense", VerticalAlignment = VerticalAlignment.Center };
        var button = new Button
        {
            Style = (Style)resources["SubtleDangerButtonStyle"],
            Content = new StackPanel { Orientation = Orientation.Horizontal, Children = { icon, label } }
        };
        window.Content = button;
        window.Show();
        window.UpdateLayout();

        var border = Assert.IsInstanceOfType<Border>(button.Template.FindName("border", button));

        foreach (var theme in new[]
                 {
                     PreySense.Core.Configuration.ApplicationTheme.Dark,
                     PreySense.Core.Configuration.ApplicationTheme.Light
                 })
        {
            var app = Application.Current!;
            ThemeManager.Apply(theme, persist: false);
            foreach (string key in new[] { "ButtonRaisedBgBrush", "DangerBrush", "DangerPressedBrush", "TextPrimaryBrush" })
                resources[key] = app.Resources[key];

            var raised = (SolidColorBrush)resources["ButtonRaisedBgBrush"];
            var danger = (SolidColorBrush)resources["DangerBrush"];
            var pressed = (SolidColorBrush)resources["DangerPressedBrush"];
            var primary = (SolidColorBrush)resources["TextPrimaryBrush"];

            Motion.SetBackground(border, raised);
            button.ClearValue(Control.ForegroundProperty);
            PumpUntil(() => ReferenceEquals(raised, border.Background));
            Assert.AreEqual(primary.Color, ((SolidColorBrush)button.Foreground).Color);
            Assert.AreEqual(primary.Color, ((SolidColorBrush)label.Foreground).Color);
            Assert.AreEqual(primary.Color, ((SolidColorBrush)icon.Foreground).Color);

            Motion.SetBackground(border, danger);
            Motion.SetBackground(border, raised);
            Motion.SetBackground(border, danger);
            button.Foreground = Brushes.White;
            PumpUntil(() => ReferenceEquals(danger, border.Background));
            Assert.AreEqual(Colors.White, ((SolidColorBrush)label.Foreground).Color);
            Assert.AreEqual(Colors.White, ((SolidColorBrush)icon.Foreground).Color);

            Motion.SetBackground(border, pressed);
            PumpUntil(() => ReferenceEquals(pressed, border.Background));

            Motion.SetBackground(border, raised);
            button.ClearValue(Control.ForegroundProperty);
            PumpUntil(() => ReferenceEquals(raised, border.Background));
            Assert.AreEqual(primary.Color, ((SolidColorBrush)label.Foreground).Color);
            Assert.AreEqual(primary.Color, ((SolidColorBrush)icon.Foreground).Color);
        }
    });

    [TestMethod]
    public void ContentSizedWindowGrowsScrollsAndShrinksWithinMonitorLimit() => WithWindow(window =>
    {
        var stack = new StackPanel();
        var section = new Border { Height = 10000, Visibility = Visibility.Collapsed };
        stack.Children.Add(new Border { Height = 60 });
        stack.Children.Add(section);
        var viewport = new ScrollViewer { Content = stack, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        var layout = new Grid();
        // Star scroll host + Auto footer: MaxHeight must engage only when content overflows.
        layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.Children.Add(viewport);
        var footer = new Border { Height = 30 };
        Grid.SetRow(footer, 1);
        layout.Children.Add(footer);
        window.Content = layout;
        window.SizeToContent = SizeToContent.Height;
        window.WindowStartupLocation = WindowStartupLocation.CenterScreen;
        WindowSystemShadow.SetEnable(window, true);
        window.Show();
        window.UpdateLayout();
        double initial = window.ActualHeight;
        Assert.IsTrue(initial >= 90 && initial < 130, $"initial height {initial}");
        Assert.IsLessThanOrEqualTo(SystemParameters.WorkArea.Height, window.MaxHeight,
            "MaxHeight should cap content-sized windows to the monitor work area.");
        Assert.IsGreaterThanOrEqualTo(200, window.ActualWidth, "Work-area cap must not collapse width.");

        section.Visibility = Visibility.Visible;
        window.UpdateLayout();
        PumpUntil(() => viewport.ScrollableHeight > 0 && window.ActualHeight > initial);
        Assert.IsLessThanOrEqualTo(window.MaxHeight + 1, window.ActualHeight);
        Assert.AreEqual(SizeToContent.Height, window.SizeToContent);
        Assert.AreEqual(30, footer.ActualHeight, 0.1);

        section.Visibility = Visibility.Collapsed;
        window.UpdateLayout();
        PumpUntil(() => Math.Abs(window.ActualHeight - initial) < 1);
        Assert.AreEqual(SizeToContent.Height, window.SizeToContent);
        Assert.AreEqual(0d, viewport.ScrollableHeight);

        window.Hide();
        window.Show();
        window.UpdateLayout();
        PumpUntil(() => Math.Abs(window.ActualHeight - initial) < 1);
    });

    [TestMethod]
    public void WindowPlacement_ClampsOffscreenPositionAtShowAndPreservesValidPositionOnReopen() => WithWindow(window =>
    {
        Assert.AreSame(WpfTestApplication.Ensure().Dispatcher, window.Dispatcher,
            "Windows using WindowChrome must share the application dispatcher.");
        double desktopRight = SystemParameters.VirtualScreenLeft + SystemParameters.VirtualScreenWidth;
        var work = SystemParameters.WorkArea;
        window.WindowStartupLocation = WindowStartupLocation.Manual;
        window.Left = desktopRight + 2000;
        window.Top = work.Top + 30;
        WindowSystemShadow.SetEnable(window, true);

        window.Show();
        Assert.IsLessThanOrEqualTo(desktopRight + 1, window.Left + window.ActualWidth);

        window.Left = work.Left + 32;
        window.Top = work.Top + 40;
        window.Hide();
        window.Show();
        Assert.AreEqual(work.Left + 32, window.Left, 1);
        Assert.AreEqual(work.Top + 40, window.Top, 1);
    });

    [TestMethod]
    public void WindowPlacement_FirstShowCentersContentSizedWindowWithExistingHandle() => WithWindow(window =>
    {
        window.Height = double.NaN;
        window.SizeToContent = SizeToContent.Height;
        window.WindowStartupLocation = WindowStartupLocation.CenterScreen;
        WindowSystemShadow.SetEnable(window, true);
        _ = new System.Windows.Interop.WindowInteropHelper(window).EnsureHandle();

        // Dashboard creates the tray HWND before assigning its content's data.
        window.Content = new Border { Height = 275 };
        window.Show();

        var monitor = System.Windows.Forms.Screen.FromHandle(new System.Windows.Interop.WindowInteropHelper(window).Handle);
        var work = monitor.WorkingArea;
        double dpi = VisualTreeHelper.GetDpi(window).DpiScaleY;
        Assert.AreEqual(work.Top + work.Height / 2.0, (window.Top + window.ActualHeight / 2) * dpi, 2);
    });

    [TestMethod]
    public void WindowPlacement_OwnedWindowUsesOwnerCenter() => WithWindow(owner =>
    {
        var work = SystemParameters.WorkArea;
        owner.WindowStartupLocation = WindowStartupLocation.Manual;
        owner.Left = work.Left + 32;
        owner.Top = work.Top + 40;
        owner.Show();

        var child = new Window
        {
            Owner = owner, WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Width = 160, Height = 100, ShowActivated = false, ShowInTaskbar = false,
            WindowStyle = WindowStyle.None, ResizeMode = ResizeMode.NoResize
        };
        WindowSystemShadow.SetEnable(child, true);
        try
        {
            child.Show();
            Assert.AreEqual(owner.Left + (owner.ActualWidth - child.ActualWidth) / 2, child.Left, 1);
            Assert.AreEqual(owner.Top + (owner.ActualHeight - child.ActualHeight) / 2, child.Top, 1);
        }
        finally { child.Close(); }
    });

    [TestMethod]
    public void CustomModalDialog_SizesToContentAndScrollsLargeMessages() => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        var frontend = typeof(PreySense.Frontend.App).Assembly;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[] { "Styles/Colors.xaml", "Styles/Typography.xaml", "Styles/Spacing.xaml", "Styles/LucideIcons.xaml", "Styles/Controls.xaml" })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{frontend.GetName().Name};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }
        try
        {
            var shortDialog = new PreySense.Frontend.Views.CustomModalDialog
            {
                Message = "Proceed?",
                ConfirmText = "OK",
                ShowCancelButton = false,
                ShowActivated = false
            };
            double shortHeight;
            try
            {
                shortDialog.Show();
                shortDialog.UpdateLayout();
                Assert.AreEqual(SizeToContent.WidthAndHeight, shortDialog.SizeToContent);
                Assert.IsGreaterThanOrEqualTo(380, shortDialog.ActualWidth);
                Assert.IsLessThanOrEqualTo(560, shortDialog.ActualWidth);
                shortHeight = shortDialog.ActualHeight;
            }
            finally { shortDialog.Close(); }

            var longDialog = new PreySense.Frontend.Views.CustomModalDialog
            {
                Message = string.Join("\n", Enumerable.Repeat("Detailed diagnostic line that wraps cleanly within the modal width.", 60)),
                ConfirmText = "Apply & Restart Now",
                CancelText = "Cancel",
                ShowCancelButton = true,
                ShowActivated = false
            };
            try
            {
                longDialog.Show();
                longDialog.UpdateLayout();
                Assert.IsGreaterThanOrEqualTo(380, longDialog.ActualWidth);
                Assert.IsLessThanOrEqualTo(560, longDialog.ActualWidth);
                Assert.IsGreaterThan(shortHeight, longDialog.ActualHeight);
                Assert.IsLessThanOrEqualTo(longDialog.MaxHeight + 1, longDialog.ActualHeight);
            }
            finally { longDialog.Close(); }
        }
        finally
        {
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    [TestMethod]
    public void GamesWindow_UsesSharedPortraitCardWithoutVisualBrush()
    {
        var root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var view = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Views", "GamesWindow.xaml"));
        StringAssert.Contains(view, "<controls:PortraitGameCard");
        StringAssert.Contains(view, "GamesLibraryViewport");
        var xaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Controls", "PortraitGameCard.xaml"));
        StringAssert.Contains(xaml, "<controls:GameArtworkFrame IsPortrait=\"True\"");
        StringAssert.Contains(xaml, "Stretch=\"UniformToFill\"");
        Assert.IsFalse(xaml.Contains("OpacityMask", StringComparison.Ordinal));
        Assert.IsFalse(xaml.Contains("VisualBrush", StringComparison.Ordinal));
        var card = System.Xml.Linq.XElement.Parse(xaml);
        var launchButton = card.Descendants().Single(element => (string?)element.Attribute("Click") == "LaunchClicked");
        Assert.IsNull(card.Attribute("ToolTip"));
        Assert.AreEqual("{Binding DisplayName}", (string?)launchButton.Attribute("ToolTip"));
    }

    [TestMethod]
    public void CachedControls_InvalidateAndRenderOnBrushAndDimensionChanges()
    {
        WithWindow(window =>
        {
            var icon = new PreySense.Frontend.Controls.ThemedIcon
            {
                Width = 18,
                Height = 18,
                Data = Geometry.Parse("M2,2 L22,22"),
                Foreground = Brushes.White
            };
            var fanCurve = new PreySense.Frontend.Controls.WpfFanCurveControl
            {
                Width = 320,
                Height = 180,
                Values = [30, 50, 75, 100],
                Temperatures = [45, 60, 75, 90],
                TextBrush = Brushes.Gray,
                GridBrush = Brushes.DarkGray,
                Accent = Brushes.Cyan
            };
            var colorWheel = new PreySense.Frontend.Controls.ColorWheelControl
            {
                Width = 140,
                Height = 140
            };
            var keyboard = new PreySense.Frontend.Controls.RgbKeyboardLayout
            {
                KeysSource =
                [
                    new PreySense.Frontend.ViewModels.LightingLedEditor(new PreySense.Rgb.LightingLedInfo(0, "ESCAPE"), "#FF0000"),
                    new PreySense.Frontend.ViewModels.LightingLedEditor(new PreySense.Rgb.LightingLedInfo(1, "SPACE"), "#00FF00")
                ]
            };
            keyboard.SetValue(PreySense.Frontend.Controls.RgbKeyboardLayout.KeyForegroundProperty, Brushes.White);
            keyboard.SetValue(PreySense.Frontend.Controls.RgbKeyboardLayout.KeyAccentProperty, Brushes.Cyan);

            window.Content = new StackPanel
            {
                Children = { icon, fanCurve, colorWheel, keyboard }
            };
            window.Show();
            PumpUntil(() => colorWheel.ActualWidth > 0 && keyboard.ActualWidth > 0);

            var unfrozenBrush = new SolidColorBrush(Colors.LightBlue);
            icon.Foreground = unfrozenBrush;
            icon.StrokeThickness = 2.5;
            icon.Width = 24;
            icon.Height = 24;
            fanCurve.TextBrush = unfrozenBrush;
            fanCurve.Accent = unfrozenBrush;
            keyboard.SetValue(PreySense.Frontend.Controls.RgbKeyboardLayout.KeyForegroundProperty, unfrozenBrush);
            keyboard.SetValue(PreySense.Frontend.Controls.RgbKeyboardLayout.KeyAccentProperty, unfrozenBrush);
            unfrozenBrush.Color = Colors.Orange;
            colorWheel.Width = 180;
            colorWheel.Height = 180;
            window.UpdateLayout();

            Assert.AreEqual(180, colorWheel.ActualWidth, 0.5);
            Assert.AreEqual(24, icon.ActualWidth, 0.5);
        });
    }

    private static void PumpUntil(Func<bool> condition) => PumpUntil(condition, TimeSpan.FromSeconds(3));

    private static void PumpUntil(Func<bool> condition, TimeSpan timeout)
    {
        if (condition())
            return;

        var frame = new DispatcherFrame();
        var clock = System.Diagnostics.Stopwatch.StartNew();
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(8) };
        timer.Tick += (_, _) => frame.Continue = !condition() && clock.Elapsed < timeout;
        timer.Start();
        try { Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        Assert.IsTrue(condition(), "The expected WPF state was not reached.");
    }

    private static DispatcherFrame CreateDelayFrame(TimeSpan delay)
    {
        var frame = new DispatcherFrame();
        var timer = new DispatcherTimer { Interval = delay };
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            frame.Continue = false;
        };
        timer.Start();
        return frame;
    }

    // WindowChrome shares property descriptors across windows. Create and close
    // every test window on the same dispatcher as the dialogs it runs alongside.
    private static void WithWindow(Action<Window> test) => WpfTestApplication.Invoke(() =>
    {
        var window = new Window
        {
            Width = 280, Height = 180, ShowActivated = false, ShowInTaskbar = false,
            WindowStyle = WindowStyle.None, ResizeMode = ResizeMode.NoResize
        };
        try { test(window); }
        finally { window.Close(); }
    });

    [TestMethod]
    public void GamesWindow_SteamGridDbRow_UsesRoundedPasswordBoxWithoutSaveOrClearButtons()
    {
        var root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var controlsXaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Styles", "Controls.xaml"));
        var gamesXaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Views", "GamesWindow.xaml"));

        StringAssert.Contains(controlsXaml, "x:Key=\"RoundedPasswordBoxStyle\" TargetType=\"{x:Type PasswordBox}\"");
        StringAssert.Contains(controlsXaml, "<Style TargetType=\"{x:Type PasswordBox}\" BasedOn=\"{StaticResource RoundedPasswordBoxStyle}\" />");
        StringAssert.Contains(controlsXaml, "CornerRadius=\"6\"");

        StringAssert.Contains(gamesXaml, "x:Name=\"SteamGridDbApiKeyBox\"");
        StringAssert.Contains(gamesXaml, "Style=\"{StaticResource RoundedPasswordBoxStyle}\"");
        StringAssert.Contains(gamesXaml, "Clear_Cache");
        Assert.IsFalse(gamesXaml.Contains("FontSize=\"{DynamicResource FontSizeSection}\"", StringComparison.Ordinal));
        Assert.IsFalse(gamesXaml.Contains("SaveSteamGridDbKey_Click", StringComparison.Ordinal));
        Assert.IsFalse(gamesXaml.Contains("ClearSteamGridDbKey_Click", StringComparison.Ordinal));
        Assert.IsFalse(gamesXaml.Contains("{loc:Translate Clear}", StringComparison.Ordinal));
    }

    [TestMethod]
    public void Motion_IsExpanded_RapidTogglingCompletesWithoutStuckState() => WithWindow(window =>
    {
        var panel = new StackPanel
        {
            Visibility = Visibility.Collapsed,
            ClipToBounds = true
        };
        panel.Children.Add(new Border { Height = 32 });
        Motion.SetReveal(panel, true);
        Motion.SetIsExpanded(panel, false);

        window.Content = new StackPanel { Children = { panel } };
        window.Show();
        window.UpdateLayout();

        // Rapidly toggle expand -> collapse -> expand -> collapse -> expand
        Motion.SetIsExpanded(panel, true);
        Motion.SetIsExpanded(panel, false);
        Motion.SetIsExpanded(panel, true);
        Motion.SetIsExpanded(panel, false);
        Motion.SetIsExpanded(panel, true);

        PumpUntil(() => panel.Visibility == Visibility.Visible && double.IsNaN(panel.Height) && panel.Opacity >= 0.99,
            TimeSpan.FromSeconds(2));
        Assert.AreEqual(Visibility.Visible, panel.Visibility);
        Assert.IsTrue(double.IsNaN(panel.Height));
        Assert.AreEqual(1.0, panel.Opacity, 0.001);

        // Collapse and verify clean reset
        Motion.SetIsExpanded(panel, false);
        PumpUntil(() => panel.Visibility == Visibility.Collapsed && double.IsNaN(panel.Height) && panel.Opacity >= 0.99,
            TimeSpan.FromSeconds(2));
        Assert.AreEqual(Visibility.Collapsed, panel.Visibility);
        Assert.IsTrue(double.IsNaN(panel.Height));
        Assert.AreEqual(1.0, panel.Opacity, 0.001);
    });

    [TestMethod]
    public void SettingProgressIndicator_UsesDefinedControlTrackBrush()
    {
        var root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        string indicatorXaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Controls", "SettingProgressIndicator.xaml"));
        string colorsXaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Styles", "Colors.xaml"));
        Assert.IsFalse(indicatorXaml.Contains("ControlBackgroundBrush", StringComparison.Ordinal));
        StringAssert.Contains(indicatorXaml, "{DynamicResource ControlTrackBrush}");
        StringAssert.Contains(colorsXaml, "x:Key=\"ControlTrackBrush\"");
    }
}
