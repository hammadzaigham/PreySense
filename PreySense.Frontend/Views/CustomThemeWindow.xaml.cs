using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views;

public partial class CustomThemeWindow : Window
{
    public CustomThemeWindow()
    {
        InitializeComponent();
        var general = ConfigurationService.Instance.GetCurrent().General;
        Load(general.CustomTheme ?? ThemePalettes.Application(ThemeManager.CurrentTheme, general));
    }

    private void Load(ApplicationPalette palette)
    {
        BackgroundHex.Text = palette.Background;
        SurfaceHex.Text = palette.Surface;
        ControlHex.Text = palette.Control;
        TextHex.Text = palette.Text;
        SecondaryHex.Text = palette.Secondary;
        BorderHex.Text = palette.Border;
        AccentHex.Text = palette.Accent;
        ErrorText.Text = string.Empty;
        ErrorText.Visibility = Visibility.Collapsed;
    }

    private void Color_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (sender is not TextBox box || !ThemePalettes.IsRgb(box.Text.Trim())) return;
        if (FindName(box.Name.Replace("Hex", "Swatch", StringComparison.Ordinal)) is Border swatch)
        {
            var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(box.Text.Trim()));
            brush.Freeze();
            swatch.Background = brush;
        }
    }

    private void Reset_Click(object sender, RoutedEventArgs e) =>
        Load(ThemePalettes.Application(GeneralConfig.DefaultTheme));

    private void Apply_Click(object sender, RoutedEventArgs e)
    {
        var palette = new ApplicationPalette(BackgroundHex.Text.Trim().ToUpperInvariant(), SurfaceHex.Text.Trim().ToUpperInvariant(), ControlHex.Text.Trim().ToUpperInvariant(), TextHex.Text.Trim().ToUpperInvariant(), SecondaryHex.Text.Trim().ToUpperInvariant(), BorderHex.Text.Trim().ToUpperInvariant(), AccentHex.Text.Trim().ToUpperInvariant());
        if (!ThemePalettes.IsReadable(palette))
        {
            ErrorText.Text = LocalizationService.Get("Custom_Theme_Invalid");
            ErrorText.Visibility = Visibility.Visible;
            return;
        }
        try
        {
            ConfigurationService.Instance.Update(cfg =>
            {
                cfg.General.CustomTheme = palette;
                cfg.General.Theme = ApplicationTheme.Custom;
                cfg.General.AccentMode = AccentColorMode.ThemeDefault;
            });
            ThemeManager.Apply(ApplicationTheme.Custom, persist: false);
            Close();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save custom theme: {ex.Message}");
            ErrorText.Text = LocalizationService.Get("Settings_Save_Failed");
            ErrorText.Visibility = Visibility.Visible;
        }
    }
}
