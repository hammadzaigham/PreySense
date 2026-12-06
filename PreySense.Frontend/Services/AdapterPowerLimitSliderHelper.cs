using System;
using System.Threading.Tasks;
using System.Windows;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Services;

/// <summary>
/// Shared ACTP slider draft-preview and commit handlers used by TuningSettingsWindow and ModeSettingsWindow.
/// </summary>
internal static class AdapterPowerLimitSliderHelper
{
    public static void OnDraftValueChanged(Window owner, RoutedPropertyChangedEventArgs<double> e)
    {
        if (owner.DataContext is MainViewModel vm)
            vm.PreviewAdapterPowerLimitPresetIndex((int)Math.Round(e.NewValue));
    }

    public static Task OnValueChangedAsync(Window owner, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!owner.IsLoaded || owner.DataContext is not MainViewModel vm)
            return Task.CompletedTask;

        return vm.SetAdapterPowerLimitPresetIndexAsync((int)Math.Round(e.NewValue), owner);
    }
}
