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
    private int _thermalLimitDraftTarget;
    private int? _thermalLimitEffective;

    private bool HasThermalLimitDraft =>
        (CpuThermalLimitToggle.IsChecked == true) != _thermalLimitStatus.Enabled ||
        (CpuThermalLimitToggle.IsChecked == true &&
            _thermalLimitDraftTarget != (_thermalLimitStatus.TargetCelsius ?? _thermalLimitStatus.FactoryCelsius));

    private bool CanSetThermalLimit => _thermalLimitStatus.CanWrite &&
        _thermalLimitStatus.TjMaxCelsius >= _thermalLimitStatus.MinimumCelsius;

    private async Task RefreshCpuThermalLimitAsync(MainViewModel vm, bool syncDraft)
    {
        var status = await vm.ReadCpuThermalLimitAsync();
        if (!IsLoaded || !ReferenceEquals(DataContext, vm)) return;

        _thermalLimitLoading = true;
        try
        {
            _thermalLimitStatus = status;
            _thermalLimitEffective = status.EffectiveCelsius;
            CpuThermalLimitCard.Visibility = status.TjMaxCelsius.HasValue || status.EffectiveCelsius.HasValue
                ? Visibility.Visible : Visibility.Collapsed;
            if (status.TjMaxCelsius is int tjMax && tjMax >= status.MinimumCelsius)
            {
                CpuThermalLimitTarget.Minimum = status.MinimumCelsius;
                CpuThermalLimitTarget.Maximum = tjMax;
            }
            if (syncDraft)
            {
                CpuThermalLimitToggle.IsChecked = status.Enabled;
                _thermalLimitDraftTarget = Math.Clamp(
                    status.TargetCelsius ?? status.FactoryCelsius ?? CpuThermalLimitController.MinimumTargetCelsius,
                    (int)CpuThermalLimitTarget.Minimum, (int)CpuThermalLimitTarget.Maximum);
                CpuThermalLimitTarget.Value = _thermalLimitDraftTarget;
            }
        }
        finally
        {
            _thermalLimitLoading = false;
        }
        RefreshCpuThermalLimitText();
        UpdateThermalLimitControls();
    }

    private void RefreshCpuThermalLimitText()
    {
        CpuThermalLimitToggle.ToolTip = CanSetThermalLimit
            ? null : LocalizationService.Get("CPU_Thermal_Limit_Read_Only");
        string effectiveText = LocalizationService.Format("CPU_Thermal_Limit_Effective_0",
            _thermalLimitEffective is int effective ? $"{effective} °C" : "—");
        string tjMaxText = LocalizationService.Format("CPU_Thermal_Limit_Tj_Max_0",
            _thermalLimitStatus.TjMaxCelsius is int tjMax ? $"{tjMax} °C" : "—");
        CpuThermalLimitReadback.Text = $"{effectiveText} · {tjMaxText}";
    }

    private void CpuThermalLimitTargetChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_thermalLimitLoading || !IsLoaded) return;
        _thermalLimitDraftTarget = (int)e.NewValue;
        UpdateThermalLimitControls();
    }

    private void CpuThermalLimitToggleChanged(object sender, RoutedEventArgs e)
    {
        if (_thermalLimitLoading || !IsLoaded) return;
        UpdateThermalLimitControls();
    }

    private void UpdateThermalLimitControls()
    {
        CpuThermalLimitToggle.IsEnabled = CanSetThermalLimit && !_thermalLimitBusy;
        CpuThermalLimitTarget.IsEnabled = CpuThermalLimitToggle.IsEnabled;
        CpuThermalLimitSelectedValue.Text = $"{_thermalLimitDraftTarget} °C";
        SaveCpuThermalLimit.IsEnabled = CpuThermalLimitToggle.IsEnabled && HasThermalLimitDraft;
        ResetCpuThermalLimit.IsEnabled = _thermalLimitStatus.CanWrite && !_thermalLimitBusy &&
            (HasThermalLimitDraft || _thermalLimitStatus.RequiresReset);
    }

    private async void SaveCpuThermalLimit_Click(object sender, RoutedEventArgs e)
    {
        if (SaveCpuThermalLimit.IsEnabled)
            await CommitCpuThermalLimitAsync(reset: false);
    }

    private async void ResetCpuThermalLimit_Click(object sender, RoutedEventArgs e)
    {
        if (ResetCpuThermalLimit.IsEnabled)
            await CommitCpuThermalLimitAsync(reset: true);
    }

    private async Task CommitCpuThermalLimitAsync(bool reset)
    {
        if (DataContext is not MainViewModel vm || _thermalLimitBusy) return;
        _thermalLimitBusy = true;
        UpdateThermalLimitControls();
        try
        {
            var result = await vm.ApplyCpuThermalLimitAsync(!reset && CpuThermalLimitToggle.IsChecked == true,
                reset ? null : _thermalLimitDraftTarget, persist: true);
            if (!result.Succeeded) AppLogger.Log($"CPU thermal limit: {result.Detail}");
            await RefreshCpuThermalLimitAsync(vm, syncDraft: result.Succeeded);
            if (!IsLoaded) return;
            bool verified = result.Succeeded;
            SetVerificationText(LocalizationService.Get(verified
                    ? "Applied_and_read_back_successfully" : "CPU_Thermal_Limit_Apply_Failed"),
                TryFindResource(verified ? "SuccessTextBrush" : "WarningTextBrush") as Brush);
            _verificationTimer.Stop();
            if (IsLoaded) _verificationTimer.Start();
        }
        catch (Exception ex)
        {
            AppLogger.Log($"CPU thermal limit apply failed: {ex.Message}");
            SetVerificationText(LocalizationService.Get("CPU_Thermal_Limit_Apply_Failed"),
                TryFindResource("WarningTextBrush") as Brush);
        }
        finally
        {
            _thermalLimitBusy = false;
            UpdateThermalLimitControls();
        }
    }
}
