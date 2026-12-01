using System.Windows;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls;

internal sealed record ThemeChoice(string Name, Brush Background, Brush Surface, Brush Text, Brush Accent);

internal static class ThemeChoices
{
    public static void ConfigureApplication(SettingDropdownRow row)
    {
        Configure(row, Enum.GetValues<ApplicationTheme>().Select(theme =>
        {
            var palette = ThemePalettes.Application(theme);
            return Create(theme.ToString(), palette.Background, palette.Surface, palette.Text, palette.Accent);
        }));
    }

    public static void ConfigureOverlay(SettingDropdownRow row)
    {
        var config = ConfigurationService.Instance.GetCurrent();
        Configure(row, Enum.GetValues<OverlayTheme>().Select(theme =>
        {
            var palette = ThemePalettes.Overlay(theme, config.General);
            if (palette is not null)
                return Create(theme.ToString(), palette.Background, palette.Label, palette.Text, palette.Accent);

            var sample = new OverlayConfig();
            sample.ApplyTheme(theme);
            return Create(theme.ToString(), sample.BackgroundColorHex, sample.CpuTextColorHex, sample.CpuTextColorHex, sample.CpuTextColorHex);
        }));
    }

    private static void Configure(SettingDropdownRow row, IEnumerable<ThemeChoice> choices)
    {
        int selected = row.SelectedIndex;
        row.ComboBox.ItemTemplate = (DataTemplate)row.FindResource("ThemeChoiceTemplate");
        System.Windows.Controls.TextSearch.SetTextPath(row.ComboBox, nameof(ThemeChoice.Name));
        row.ItemsSource = choices.ToArray();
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
