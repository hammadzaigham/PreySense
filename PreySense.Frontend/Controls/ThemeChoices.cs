using System.Windows;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls;

internal sealed record ThemeChoice(string Name, Brush Background, Brush Surface, Brush Text, Brush Accent);

internal static class ThemeChoices
{
    internal static readonly ApplicationTheme[] ApplicationThemeOrder =
    [
        ApplicationTheme.Graphite,
        ApplicationTheme.Dark,
        ApplicationTheme.Charcoal,
        ApplicationTheme.Obsidian,
        ApplicationTheme.Light,
        ApplicationTheme.Paper,
        ApplicationTheme.Glass,
        ApplicationTheme.Ember,
        ApplicationTheme.Forest,
        ApplicationTheme.Midnight,
        ApplicationTheme.Mocha,
        ApplicationTheme.Nord,
        ApplicationTheme.Predator,
        ApplicationTheme.Custom
    ];

    private static ThemeChoice[]? _applicationChoices;
    private static string? _applicationLanguage;
    private static ApplicationPalette? _applicationCustomPalette;
    private static ThemeChoice[]? _overlayChoices;
    private static string? _overlayLanguage;
    private static string? _overlayGeneralThemeKey;

    public static int IndexOfApplicationTheme(ApplicationTheme theme)
    {
        int index = Array.IndexOf(ApplicationThemeOrder, theme);
        return index >= 0 ? index : 0;
    }

    public static ApplicationTheme ApplicationThemeAt(int index) =>
        (uint)index < (uint)ApplicationThemeOrder.Length
            ? ApplicationThemeOrder[index]
            : GeneralConfig.DefaultTheme;

    public static void ConfigureApplication(SettingDropdownRow row)
    {
        string language = LocalizationService.CurrentLanguage;
        var general = ConfigurationService.Instance.GetCurrent().General;
        if (_applicationChoices is null || _applicationCustomPalette != general.CustomTheme ||
            !string.Equals(_applicationLanguage, language, StringComparison.Ordinal))
        {
            _applicationChoices = ApplicationThemeOrder.Select(theme =>
            {
                var palette = ThemePalettes.Application(theme, general);
                return Create(theme.ToString(), palette.Background, palette.Surface, palette.Text, palette.Accent);
            }).ToArray();
            _applicationLanguage = language;
            _applicationCustomPalette = general.CustomTheme;
        }

        Configure(row, _applicationChoices);
    }

    public static void ConfigureOverlay(SettingDropdownRow row)
    {
        var config = ConfigurationService.Instance.GetCurrent();
        string language = LocalizationService.CurrentLanguage;
        string generalThemeKey = (config.General.Theme ?? GeneralConfig.DefaultTheme).ToString() + config.General.CustomTheme;
        if (_overlayChoices is null ||
            !string.Equals(_overlayLanguage, language, StringComparison.Ordinal) ||
            !string.Equals(_overlayGeneralThemeKey, generalThemeKey, StringComparison.Ordinal))
        {
            _overlayChoices = Enum.GetValues<OverlayTheme>().Select(theme =>
            {
                var palette = ThemePalettes.Overlay(theme, config.General);
                if (palette is not null)
                    return Create(theme.ToString(), palette.Background, palette.Label, palette.Text, palette.Accent);

                var sample = new OverlayConfig();
                sample.ApplyTheme(theme);
                return Create(theme.ToString(), sample.BackgroundColorHex, sample.CpuTextColorHex, sample.CpuTextColorHex, sample.CpuTextColorHex);
            }).ToArray();
            _overlayLanguage = language;
            _overlayGeneralThemeKey = generalThemeKey;
        }

        Configure(row, _overlayChoices);
    }

    private static void Configure(SettingDropdownRow row, ThemeChoice[] choices)
    {
        int selected = row.SelectedIndex;
        row.ComboBox.ItemTemplate = (DataTemplate)row.FindResource("ThemeChoiceTemplate");
        System.Windows.Controls.TextSearch.SetTextPath(row.ComboBox, nameof(ThemeChoice.Name));
        row.ItemsSource = choices;
        row.SetCurrentValue(SettingDropdownRow.SelectedIndexProperty, selected);
        System.Windows.Automation.AutomationProperties.SetName(row.ComboBox, row.Title);
    }

    private static ThemeChoice Create(string key, string background, string surface, string text, string accent)
    {
        string name = key == nameof(OverlayTheme.MatchApplication)
            ? LocalizationService.Get("Match_Application").Replace('_', ' ')
            : LocalizationService.Get(key);
        return new(name, MakeBrush(background), MakeBrush(surface), MakeBrush(text), MakeBrush(accent));
    }

    private static Brush MakeBrush(string hex)
    {
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
        brush.Freeze();
        return brush;
    }

}
