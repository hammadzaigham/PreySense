using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views;

public partial class LightingSettingsWindow : Window
{
    public LightingSettingsWindow()
    {
        InitializeComponent();
        WindowTransition.PrepareModal(this);
        Closing += (_, _) => TextModeHexColor.GetBindingExpression(TextBox.TextProperty)?.UpdateSource();
    }

    public new bool? ShowDialog()
    {
        using var _ = AutoHideScope.Enter();
        if (Owner is null)
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
        return base.ShowDialog();
    }

    private void ModeColorWheel_DraftColorChanged(object? sender, Color c)
    {
        TextModeHexColor.Text = $"#{c.R:X2}{c.G:X2}{c.B:X2}";
    }

    private void BrightnessSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.ValueText = $"{Math.Round(e.NewValue):0}%";
    }

    private void TimeoutSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
        {
            int val = (int)Math.Round(e.NewValue);
            row.ValueText = val == 0 ? LocalizationService.Get("Off") : $"{val}s";
        }
    }
}
