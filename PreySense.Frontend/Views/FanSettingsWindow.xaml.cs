using System.Windows;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class FanSettingsWindow : Window
{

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
    }

}
