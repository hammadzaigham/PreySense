using System;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class ModeSettingsWindow
{
    private CpuThermalLimitStatus _thermalLimitStatus;
    private bool _thermalLimitLoading;
    private bool _thermalLimitBusy;
    private bool _thermalLimitDirty;

    private async Task RefreshCpuThermalLimitAsync(MainViewModel vm, bool syncDraft)
    {
        var status = await vm.ReadCpuThermalLimitAsync();
        if (!IsLoaded || !ReferenceEquals(DataContext, vm)) return;

        _thermalLimitLoading = true;
        try
        {
            _thermalLimitStatus = status;
            CpuThermalLimitCard.Visibility = status.EffectiveCelsius.HasValue ? Visibility.Visible : Visibility.Collapsed;
            CpuThermalLimitEffective.Text = status.EffectiveCelsius is int effective
                ? LocalizationService.Format("CPU_Thermal_Limit_Effective_0", effective) : string.Empty;
            CpuThermalLimitToggle.IsEnabled = status.CanWrite;
            CpuThermalLimitToggle.ToolTip = status.CanWrite ? null : LocalizationService.Get("CPU_Thermal_Limit_Read_Only");
            ResetCpuThermalLimit.Visibility = status.RequiresReset ? Visibility.Visible : Visibility.Collapsed;
            ResetCpuThermalLimit.IsEnabled = status.CanWrite;
            CpuThermalLimitTarget.Minimum = status.EffectiveCelsius.HasValue
                ? status.MinimumCelsius : CpuProchotReadback.MinThermalCelsius;
            CpuThermalLimitTarget.Maximum = status.FactoryCelsius ?? CpuProchotReadback.MaxThermalCelsius;
            CpuThermalLimitTarget.IsEnabled = status.CanWrite;
            if (syncDraft)
            {
                CpuThermalLimitToggle.IsChecked = status.Enabled;
                CpuThermalLimitTarget.Value = Math.Clamp(status.TargetCelsius ?? status.FactoryCelsius ?? CpuProchotReadback.MinThermalCelsius,
                    CpuThermalLimitTarget.Minimum, CpuThermalLimitTarget.Maximum);
            }
        }
        finally
        {
            _thermalLimitLoading = false;
        }
        UpdateCpuThermalLimitButtons();
    }

    private void CpuThermalLimitTargetChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        CpuThermalLimitDraftChanged(sender, e);

    private void CpuThermalLimitDraftChanged(object sender, RoutedEventArgs e)
    {
        if (_thermalLimitLoading || !IsLoaded) return;
        _thermalLimitDirty = true;
        UpdateCpuThermalLimitButtons();
    }

    private void UpdateCpuThermalLimitButtons()
    {
        ApplyCpuThermalLimit.IsEnabled = SaveCpuThermalLimit.IsEnabled =
            _thermalLimitStatus.CanWrite && !_thermalLimitBusy && _thermalLimitDirty;
    }

    private async void ApplyCpuThermalLimit_Click(object sender, RoutedEventArgs e) =>
        await CommitCpuThermalLimitAsync(persist: false);

    private async void SaveCpuThermalLimit_Click(object sender, RoutedEventArgs e) =>
        await CommitCpuThermalLimitAsync(persist: true);

    private async void ResetCpuThermalLimit_Click(object sender, RoutedEventArgs e) =>
        await CommitCpuThermalLimitAsync(persist: true, reset: true);

    private async Task CommitCpuThermalLimitAsync(bool persist, bool reset = false)
    {
        if (DataContext is not MainViewModel vm || !_thermalLimitStatus.CanWrite || _thermalLimitBusy) return;
        _thermalLimitBusy = true;
        CpuThermalLimitCard.IsEnabled = false;
        UpdateCpuThermalLimitButtons();
        try
        {
            var result = await vm.ApplyCpuThermalLimitAsync(!reset && CpuThermalLimitToggle.IsChecked == true,
                reset ? null : (int)CpuThermalLimitTarget.Value, persist);
            if (!IsLoaded) return;
            if (result.Succeeded && persist) _thermalLimitDirty = false;
            if (!result.Succeeded) AppLogger.Log($"CPU thermal limit: {result.Detail}");
            SetVerificationText(LocalizationService.Get(result.Succeeded ? "Applied_and_read_back_successfully" : "Could_not_apply"),
                TryFindResource(result.Succeeded ? "SuccessTextBrush" : "WarningTextBrush") as Brush);
            await RefreshCpuThermalLimitAsync(vm, syncDraft: result.Succeeded);
        }
        catch (Exception ex)
        {
            AppLogger.Log($"CPU thermal limit apply failed: {ex.Message}");
            if (IsLoaded) SetVerificationText(LocalizationService.Get("Could_not_apply"), TryFindResource("WarningTextBrush") as Brush);
        }
        finally
        {
            _thermalLimitBusy = false;
            CpuThermalLimitCard.IsEnabled = true;
            UpdateCpuThermalLimitButtons();
        }
    }
}
