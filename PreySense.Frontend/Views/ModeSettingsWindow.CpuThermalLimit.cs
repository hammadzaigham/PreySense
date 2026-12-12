using System;
using System.Threading;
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
    private readonly CancellationTokenSource _thermalLimitLifetime = new();
    private bool _thermalLimitDiscovered;
    private bool _thermalLimitDiscoveryPending;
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

    private async void CpuThermalLimitSettings_Expanded(object sender, RoutedEventArgs e)
    {
        if (ReferenceEquals(e.OriginalSource, sender) && IsLoaded)
            await DiscoverCpuThermalLimitAsync();
    }

    private async Task DiscoverCpuThermalLimitAsync()
    {
        if (_thermalLimitDiscovered || _thermalLimitDiscoveryPending || DataContext is not MainViewModel vm) return;
        var cancellationToken = _thermalLimitLifetime.Token;
        _thermalLimitDiscoveryPending = true;
        try
        {
            var status = await vm.ReadCpuThermalLimitAsync(cancellationToken);
            if (cancellationToken.IsCancellationRequested || !ReferenceEquals(DataContext, vm)) return;
            _thermalLimitDiscovered = status.TjMaxCelsius.HasValue || status.EffectiveCelsius.HasValue;
            SetCpuThermalLimitStatus(status);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Log($"CPU thermal limit discovery failed: {ex.Message}");
        }
        finally
        {
            _thermalLimitDiscoveryPending = false;
        }
    }

    private void SetCpuThermalLimitStatus(CpuThermalLimitStatus status)
    {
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
            CpuThermalLimitToggle.IsChecked = status.Enabled;
            _thermalLimitDraftTarget = Math.Clamp(
                status.TargetCelsius ?? status.FactoryCelsius ?? CpuThermalLimitController.MinimumTargetCelsius,
                (int)CpuThermalLimitTarget.Minimum, (int)CpuThermalLimitTarget.Maximum);
            CpuThermalLimitTarget.Value = _thermalLimitDraftTarget;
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
        string effectiveText = LocalizationService.Format("CPU_Thermal_Limit_Prochot_0",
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

    private async void CpuThermalLimitToggleChanged(object sender, RoutedEventArgs e)
    {
        if (_thermalLimitLoading || _thermalLimitBusy || !IsLoaded) return;
        UpdateThermalLimitControls();
        // Turning off a saved override restores the factory setting through the header toggle.
        if (CpuThermalLimitToggle.IsChecked != true && _thermalLimitStatus.Enabled && CanSetThermalLimit)
            await CommitCpuThermalLimitAsync(reset: false);
    }

    private void UpdateThermalLimitControls()
    {
        CpuThermalLimitToggle.IsEnabled = CanSetThermalLimit && !_thermalLimitBusy;
        CpuThermalLimitTarget.IsEnabled = CpuThermalLimitToggle.IsEnabled;
        CpuThermalLimitSelectedValue.Text = $"{_thermalLimitDraftTarget} °C";
        SaveCpuThermalLimit.IsEnabled = CpuThermalLimitToggle.IsEnabled && CpuThermalLimitToggle.IsChecked == true && HasThermalLimitDraft;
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
        var cancellationToken = _thermalLimitLifetime.Token;
        bool enabled = !reset && CpuThermalLimitToggle.IsChecked == true;
        int? target = reset ? null : enabled ? _thermalLimitDraftTarget : _thermalLimitStatus.TargetCelsius;
        _thermalLimitBusy = true;
        bool verified = false;
        UpdateThermalLimitControls();
        try
        {
            var result = await vm.ApplyCpuThermalLimitAsync(enabled, target, persist: true, cancellationToken);
            if (!result.Succeeded) AppLogger.Log($"CPU thermal limit: {result.Detail}");
            if (cancellationToken.IsCancellationRequested || !ReferenceEquals(DataContext, vm)) return;
            verified = result.Succeeded;
            if (result.Status is { } status)
                SetCpuThermalLimitStatus(status);
            SetVerificationText(LocalizationService.Get(verified
                    ? "Applied_and_read_back_successfully" : "CPU_Thermal_Limit_Apply_Failed"),
                TryFindResource(verified ? "SuccessTextBrush" : "WarningTextBrush") as Brush);
            _verificationTimer.Stop();
            _verificationTimer.Start();
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Log($"CPU thermal limit apply failed: {ex.Message}");
            if (!cancellationToken.IsCancellationRequested && ReferenceEquals(DataContext, vm))
                SetVerificationText(LocalizationService.Get("CPU_Thermal_Limit_Apply_Failed"),
                    TryFindResource("WarningTextBrush") as Brush);
        }
        finally
        {
            bool updateControls = !cancellationToken.IsCancellationRequested && ReferenceEquals(DataContext, vm);
            // Reveal the staged edit again if the attempt to turn off the override failed.
            if (updateControls && !verified && !enabled && _thermalLimitStatus.Enabled)
                CpuThermalLimitToggle.IsChecked = true;
            _thermalLimitBusy = false;
            if (updateControls)
                UpdateThermalLimitControls();
        }
    }
}
