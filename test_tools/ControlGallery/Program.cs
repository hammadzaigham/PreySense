using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;
using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        var app = new Application();
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml")
            });

        var panel = new StackPanel { Margin = new Thickness(20) };
        var themes = new ComboBox { ItemsSource = Enum.GetValues<ApplicationTheme>(), Width = 180 };
        themes.SelectionChanged += (_, _) =>
        {
            if (themes.SelectedItem is ApplicationTheme theme)
                ThemeManager.Apply(theme, persist: false);
        };
        AutomationProperties.SetAutomationId(themes, "Gallery.Theme");
        panel.Children.Add(themes);
        panel.Children.Add(new SettingSwitchRow { Title = "Limiter la charge de la batterie" });
        panel.Children.Add(new SettingSwitchRow { Title = "Enabled switch on", IsChecked = true });
        panel.Children.Add(new SettingSwitchRow { Title = "Disabled switch off", IsEnabled = false });
        panel.Children.Add(new SettingSwitchRow { Title = "Disabled switch on", IsChecked = true, IsEnabled = false });
        panel.Children.Add(new SettingSwitchRow
        {
            Title = "Disabled labeled switch", OnText = "On", OffText = "Off", IsChecked = true, IsEnabled = false
        });
        panel.Children.Add(new SettingSwitchRow { Title = "Battery Charge Limit", OnText = "80%", OffText = "100%", IsChecked = true });
        panel.Children.Add(new SettingSwitchRow { Title = "Fan control", OnText = "Ventilation personnalisée", OffText = "Réglage automatique" });
        panel.Children.Add(new LabeledTabSwitcher { LeftText = "Performances", RightText = "Configuration avancée" });
        var actionRow = new System.Windows.Controls.Primitives.UniformGrid { Columns = 3 };
        foreach (var (label, style) in new[]
        {
            ("Action", "OriginalRButtonActionStyle"),
            ("Navigation", "DashboardNavigationButtonStyle"),
            ("Auto", "DashboardCompactSelectionButtonStyle")
        })
        {
            var action = new Button { Content = label };
            action.SetResourceReference(FrameworkElement.StyleProperty, style);
            Motion.SetSelectionVisible(action, label == "Auto");
            actionRow.Children.Add(action);
        }
        panel.Children.Add(actionRow);
        var modes = new System.Windows.Controls.Primitives.UniformGrid { Columns = 3 };
        foreach (var (name, iconKey) in new[] { ("Eco", "Lucide.Leaf"), ("Balanced", "Lucide.Scale"), ("Turbo", "Lucide.Zap") })
        {
            var icon = new ThemedIcon { Width = 18, Height = 18, Margin = new Thickness(0, 0, 0, 4) };
            icon.SetResourceReference(ThemedIcon.DataProperty, iconKey);
            var content = new StackPanel { HorizontalAlignment = HorizontalAlignment.Center };
            content.Children.Add(icon);
            content.Children.Add(new TextBlock { Text = name, TextAlignment = TextAlignment.Center });
            var tile = new Button { Content = content };
            tile.SetResourceReference(FrameworkElement.StyleProperty, "OriginalRButtonTileStyle");
            Motion.SetSelectionVisible(tile, name == "Balanced");
            modes.Children.Add(tile);
        }
        panel.Children.Add(modes);
        panel.Children.Add(new ColorSwatchPicker
        {
            ItemsSource = new[]
            {
                new { Name = "Eco", ColorHex = "#38BDF8" },
                new { Name = "Balanced", ColorHex = "#34D399" },
                new { Name = "Turbo", ColorHex = "#FB7185" }
            },
            SelectedIndex = 1
        });
        panel.Children.Add(new SettingSliderRow { Title = "Minimum", Minimum = 0, Maximum = 100, Value = 0 });
        panel.Children.Add(new SettingSliderRow { Title = "Maximum", Minimum = 0, Maximum = 100, Value = 100 });
        panel.Children.Add(new SettingSliderRow { Title = "Limite de puissance", Minimum = 5, Maximum = 150, Value = 65 });
        panel.Children.Add(new SettingValueRow { Title = "Numeric entry", Minimum = 5, Maximum = 150, Value = 65 });
        panel.Children.Add(new Expander { Header = "Advanced settings", Content = new TextBlock { Text = "Expandable content" } });
        var checkboxRow = new System.Windows.Controls.Primitives.UniformGrid { Columns = 4 };
        checkboxRow.Children.Add(new CheckBox { Content = "Unchecked" });
        checkboxRow.Children.Add(new CheckBox { Content = "Checked", IsChecked = true });
        checkboxRow.Children.Add(new CheckBox { Content = "Mixed", IsChecked = null, IsThreeState = true });
        checkboxRow.Children.Add(new CheckBox { Content = "Disabled", IsChecked = true, IsEnabled = false });
        panel.Children.Add(checkboxRow);
        var button = new Button { Content = "Primary action" };
        button.SetResourceReference(FrameworkElement.StyleProperty, "PrimaryButtonStyle");
        panel.Children.Add(button);

        var root = new Border { Child = panel };
        root.SetResourceReference(Border.BackgroundProperty, "WindowBgBrush");
        var window = new Window
        {
            Title = "PreySense control gallery",
            Width = 480,
            SizeToContent = SizeToContent.Height,
            WindowStartupLocation = WindowStartupLocation.CenterScreen,
            Content = root
        };
        window.SetResourceReference(Control.BackgroundProperty, "WindowBgBrush");
        window.SetResourceReference(Control.ForegroundProperty, "TextPrimaryBrush");
        themes.SelectedItem = ApplicationTheme.Dark;
        if (args is ["--capture", var directory])
        {
            window.ContentRendered += (_, _) =>
            {
                Directory.CreateDirectory(directory);
                foreach (var theme in Enum.GetValues<ApplicationTheme>())
                {
                    themes.SelectedItem = theme;
                    root.UpdateLayout();
                    foreach (double scale in new[] { 1, 1.25, 1.5 })
                    {
                        var bitmap = new RenderTargetBitmap((int)Math.Ceiling(root.ActualWidth * scale),
                            (int)Math.Ceiling(root.ActualHeight * scale), 96 * scale, 96 * scale, PixelFormats.Pbgra32);
                        bitmap.Render(root);
                        var png = new PngBitmapEncoder();
                        png.Frames.Add(BitmapFrame.Create(bitmap));
                        using var file = File.Create(Path.Combine(directory, $"{theme}-{scale * 100:0}.png"));
                        png.Save(file);
                    }
                }
                window.Close();
            };
        }
        app.Run(window);
    }
}
