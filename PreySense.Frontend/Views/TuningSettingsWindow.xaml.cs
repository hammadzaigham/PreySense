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

    private void AdapterPowerLimit_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (DataContext is ViewModels.MainViewModel vm)
            vm.PreviewAdapterPowerLimitPresetIndex((int)Math.Round(e.NewValue));
    }

    private async void AdapterPowerLimit_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!IsLoaded || DataContext is not ViewModels.MainViewModel vm) return;
        await vm.SetAdapterPowerLimitPresetIndexAsync((int)Math.Round(e.NewValue), this);
    }
}
