using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    [ObservableProperty]
    private int _selectedThemeIndex;

    partial void OnSelectedThemeIndexChanged(int value)
    {
        if ((uint)value >= (uint)Controls.ThemeChoices.ApplicationThemeOrder.Length) return;
        var theme = Controls.ThemeChoices.ApplicationThemeAt(value);
        ThemeManager.Apply(theme);
        DiagnosticMessage = LocalizationService.Format("Theme_Format", LocalizationService.Get(theme.ToString()));
    }
}
