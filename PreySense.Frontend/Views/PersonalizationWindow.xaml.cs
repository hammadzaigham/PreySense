using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views
{
    public partial class PersonalizationWindow : Window
    {
        private bool _syncingPreferences = true;

        public PersonalizationWindow()
        {
            InitializeComponent();
            SyncPreferences();
        }

        private void SyncPreferences()
        {
            _syncingPreferences = true;
            try
            {
                var general = ConfigurationService.Instance.GetCurrent().General;
                ThemeChoices.ConfigureApplication(ThemeSelector);
                ThemeSelector.SelectedIndex = ThemeChoices.IndexOfApplicationTheme(ThemeManager.CurrentTheme);
                LanguageSelector.SelectedIndex = LocalizationService.LanguageIndex;
                TemperatureUnitToggle.IsChecked = general.TemperatureUnit == TemperatureUnitPreference.Fahrenheit;
                SyncPaletteVisibility(ThemeManager.CurrentTheme);
            }
            finally { _syncingPreferences = false; }
        }

        private void SyncPaletteVisibility(ApplicationTheme theme)
        {
            bool custom = theme == ApplicationTheme.Custom;
            CustomThemePanel.Visibility = custom || theme == ApplicationTheme.Glass ? Visibility.Visible : Visibility.Collapsed;
            CustomSurfaceRows.Visibility = custom ? Visibility.Visible : Visibility.Collapsed;
            var general = ConfigurationService.Instance.GetCurrent().General;
            if (custom)
                LoadCustomTheme(general.CustomTheme ?? ThemePalettes.Application(GeneralConfig.DefaultTheme, general));
            else if (theme == ApplicationTheme.Glass)
            {
                AccentHex.Text = general.CustomAccentColor;
                ErrorText.Visibility = Visibility.Collapsed;
            }
        }

        private void LoadCustomTheme(ApplicationPalette palette)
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

        private void ThemeSelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences || ThemeSelector.SelectedIndex < 0) return;
            var theme = ThemeChoices.ApplicationThemeAt(ThemeSelector.SelectedIndex);
            SyncPaletteVisibility(theme);
            if (theme == ApplicationTheme.Custom && ConfigurationService.Instance.GetCurrent().General.CustomTheme is null)
                return;
            ThemeManager.Apply(theme);
        }

        private void LanguageSelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences) return;
            if (LanguageSelector.SelectedItem is ComboBoxItem { Tag: string language })
            {
                LocalizationService.SetLanguage(language);
                SyncPreferences();
            }
        }

        private void TemperatureUnitToggle_Changed(object sender, RoutedEventArgs e)
        {
            if (_syncingPreferences) return;
            var pref = TemperatureUnitToggle.IsChecked == true
                ? TemperatureUnitPreference.Fahrenheit
                : TemperatureUnitPreference.Celsius;
            TemperatureDisplay.SetPreference(pref);
            ConfigurationService.Instance.Update(cfg => cfg.General.TemperatureUnit = pref);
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

        private void Reset_Click(object sender, RoutedEventArgs e)
        {
            if (ThemeChoices.ApplicationThemeAt(ThemeSelector.SelectedIndex) == ApplicationTheme.Glass)
                AccentHex.Text = "#00AEC7";
            else
                LoadCustomTheme(ThemePalettes.Application(GeneralConfig.DefaultTheme));
        }

        private void Apply_Click(object sender, RoutedEventArgs e)
        {
            if (ThemeChoices.ApplicationThemeAt(ThemeSelector.SelectedIndex) == ApplicationTheme.Glass)
            {
                string accent = AccentHex.Text.Trim().ToUpperInvariant();
                if (!ThemePalettes.IsRgb(accent))
                {
                    ErrorText.Text = LocalizationService.Get("Custom_Theme_Invalid");
                    ErrorText.Visibility = Visibility.Visible;
                    return;
                }
                try
                {
                    ConfigurationService.Instance.Update(cfg =>
                    {
                        cfg.General.CustomAccentColor = accent;
                        cfg.General.Theme = ApplicationTheme.Glass;
                    });
                    ThemeManager.Apply(ApplicationTheme.Glass, persist: false);
                    ErrorText.Visibility = Visibility.Collapsed;
                }
                catch (Exception ex)
                {
                    AppLogger.Error($"Could not save Glass accent: {ex.Message}");
                    ErrorText.Text = LocalizationService.Get("Settings_Save_Failed");
                    ErrorText.Visibility = Visibility.Visible;
                }
                return;
            }

            var palette = new ApplicationPalette(
                BackgroundHex.Text.Trim().ToUpperInvariant(),
                SurfaceHex.Text.Trim().ToUpperInvariant(),
                ControlHex.Text.Trim().ToUpperInvariant(),
                TextHex.Text.Trim().ToUpperInvariant(),
                SecondaryHex.Text.Trim().ToUpperInvariant(),
                BorderHex.Text.Trim().ToUpperInvariant(),
                AccentHex.Text.Trim().ToUpperInvariant());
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
                ErrorText.Text = string.Empty;
                ErrorText.Visibility = Visibility.Collapsed;
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Could not save custom theme: {ex.Message}");
                ErrorText.Text = LocalizationService.Get("Settings_Save_Failed");
                ErrorText.Visibility = Visibility.Visible;
            }
        }
    }
}
