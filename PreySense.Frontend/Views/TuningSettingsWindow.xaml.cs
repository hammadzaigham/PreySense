using System;
using System.Windows;

namespace PreySense.Frontend.Views;

public partial class TuningSettingsWindow : Window
{
    public TuningSettingsWindow()
    {
        InitializeComponent();
        PreySense.Frontend.Services.WindowTransition.PrepareModal(this);
        Loaded += async (_, _) =>
        {
            if (DataContext is ViewModels.MainViewModel vm)
                await vm.RefreshAdapterPowerLimitAsync();
        };
    }

    private void AdapterPowerLimit_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        PreySense.Frontend.Services.AdapterPowerLimitSliderHelper.OnDraftValueChanged(this, e);

    private async void AdapterPowerLimit_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        await PreySense.Frontend.Services.AdapterPowerLimitSliderHelper.OnValueChangedAsync(this, e);
}
