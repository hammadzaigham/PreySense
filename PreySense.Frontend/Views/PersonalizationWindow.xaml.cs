using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using PreySense.Core.Configuration;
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
            Closing += (_, _) => CommitAccentHex();
        }

        private void SyncPreferences()
        {
            _syncingPreferences = true;
            try
            {
                ThemeChoices.ConfigureApplication(ThemeSelector);
                ThemeSelector.SelectedIndex = ThemeChoices.IndexOfApplicationTheme(ThemeManager.CurrentTheme);
                LanguageSelector.SelectedIndex = LocalizationService.LanguageIndex;
                SyncAccentPreferences();
            }
            finally { _syncingPreferences = false; }
        }

        private void ThemeSelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences || ThemeSelector.SelectedIndex < 0) return;
            var theme = ThemeChoices.ApplicationThemeAt(ThemeSelector.SelectedIndex);
            if (theme == ApplicationTheme.Custom && ConfigurationService.Instance.GetCurrent().General.CustomTheme is null)
            {
                CustomTheme_Click(sender, e);
                return;
            }
            ThemeManager.Apply(theme);
        }

        private void CustomTheme_Click(object sender, RoutedEventArgs e)
        {
            CommitAccentHex();
            new CustomThemeWindow { Owner = this }.ShowDialog();
            SyncPreferences();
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

        private static string Loc(string key, string fallback)
        {
            string value = LocalizationService.Get(key);
            return value == key ? fallback : value;
        }

        private void SyncAccentPreferences()
        {
            var general = Core.Configuration.ConfigurationService.Instance.GetCurrent().General;
            AccentModeSelector.SelectedIndex = (int)general.AccentMode;
            AccentHexInput.Text = general.CustomAccentColor;
            AccentCustomPanel.Visibility = general.AccentMode == Core.Configuration.AccentColorMode.Custom
                ? Visibility.Visible : Visibility.Collapsed;
            AccentHexInput.ClearValue(ToolTipProperty);
            AccentHexInput.ClearValue(BorderBrushProperty);
        }

        private void AccentModeSelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences || AccentCustomPanel is null || AccentModeSelector is null) return;
            var mode = (Core.Configuration.AccentColorMode)AccentModeSelector.SelectedIndex;
            if (!Enum.IsDefined(mode)) return;
            Core.Configuration.ConfigurationService.Instance.Update(cfg => cfg.General.AccentMode = mode);
            Services.ThemeManager.Apply(Services.ThemeManager.CurrentTheme, persist: false);
            AccentCustomPanel.Visibility = mode == Core.Configuration.AccentColorMode.Custom
                ? Visibility.Visible : Visibility.Collapsed;
            AccentHexInput.ClearValue(ToolTipProperty);
            AccentHexInput.ClearValue(BorderBrushProperty);
        }

        private void AccentHex_LostKeyboardFocus(object sender, KeyboardFocusChangedEventArgs e) => CommitAccentHex();

        private void CommitAccentHex()
        {
            if (_syncingPreferences || AccentHexInput is null ||
                AccentModeSelector.SelectedIndex != (int)Core.Configuration.AccentColorMode.Custom)
                return;

            string color = AccentHexInput.Text.Trim().ToUpperInvariant();
            if (!Core.Configuration.ThemePalettes.IsRgb(color))
            {
                AccentHexInput.SetResourceReference(BorderBrushProperty, "DangerBrush");
                AccentHexInput.ToolTip = Loc("Accent_Invalid_Hex", "Enter a color in #RRGGBB format.");
                return;
            }

            AccentHexInput.Text = color;
            AccentHexInput.ClearValue(ToolTipProperty);
            AccentHexInput.ClearValue(BorderBrushProperty);
            var service = Core.Configuration.ConfigurationService.Instance;
            if (service.GetCurrent().General.CustomAccentColor == color) return;
            service.Update(cfg => cfg.General.CustomAccentColor = color);
            Services.ThemeManager.Apply(Services.ThemeManager.CurrentTheme, persist: false);
        }


    }
}
