using System.Threading;
using System.Windows;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class FanSettingsWindow : Window
{
    private CancellationTokenSource? _calibrationCts;

    public FanSettingsWindow()
    {
        InitializeComponent();
        WindowTransition.PrepareModal(this);
        Loaded += async (_, _) =>
        {
            if (DataContext is MainViewModel vm)
            {
                await vm.EnsureFanCapabilitiesProbedAsync();
                CoolBoostSwitch.Visibility = vm.IsCoolBoostSupported ? Visibility.Visible : Visibility.Collapsed;
            }
        };
        Closing += (_, _) => _calibrationCts?.Cancel();
    }

    private async void MeasureFanRpm_Click(object sender, RoutedEventArgs e)
    {
        if (DataContext is not MainViewModel vm)
            return;

        if (_calibrationCts is not null)
        {
            _calibrationCts.Cancel();
            return;
        }

        _calibrationCts = new CancellationTokenSource();
        MeasureFanRpmButton.Content = LocalizationService.Get("Cancel");
        try
        {
            await vm.MeasureFanMaxRpmAsync(_calibrationCts.Token);
        }
        finally
        {
            _calibrationCts.Dispose();
            _calibrationCts = null;
            MeasureFanRpmButton.Content = LocalizationService.Get("Measure_Fan_RPM");
        }
    }
}
