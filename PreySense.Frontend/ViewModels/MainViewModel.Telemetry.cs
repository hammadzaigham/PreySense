using System;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Battery;
using PreySense.Core.Services;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    [ObservableProperty] private string _cpuTemperatureText = "—";
    [ObservableProperty] private string _gpuTemperatureText = "—";
    [ObservableProperty] private string _cpuFanText = "—";
    [ObservableProperty] private string _gpuFanText = "—";
    [ObservableProperty] private string _activeGpuDisplayMode = "—";
    [ObservableProperty] private string _batteryPowerText = "—";
    [ObservableProperty] private string _batteryStateText = "—";
    [ObservableProperty] private string _batteryStatusSummaryText = "—";
    [ObservableProperty] private BatteryPowerState _batteryPowerState = BatteryPowerState.Unavailable;
    private volatile bool _mainWindowTelemetryVisible;
    private int _mainWindowTelemetryRevision;
    private int _latestUiSnapshotRevision;

    internal void SetMainWindowTelemetryVisible(bool visible)
    {
        if (_disposed) visible = false;
        if (_mainWindowTelemetryVisible == visible) return;
        _mainWindowTelemetryVisible = visible;
        _mainWindowTelemetryRevision++;
        if (visible) TelemetryCoordinator.SnapshotAvailable += OnMainWindowTelemetrySnapshot;
        else TelemetryCoordinator.SnapshotAvailable -= OnMainWindowTelemetrySnapshot;
        TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, visible);
        // Reopening waits for a new shared sample rather than displaying stale readings.
        CpuTemperatureText = GpuTemperatureText = CpuFanText = GpuFanText = ActiveGpuDisplayMode =
            BatteryPowerText = BatteryStateText = BatteryStatusSummaryText = "—";
        BatteryPowerState = BatteryPowerState.Unavailable;
    }

    private void OnMainWindowTelemetrySnapshot(TelemetrySnapshot snapshot)
    {
        if (!_mainWindowTelemetryVisible || _disposed || _dispatcher.HasShutdownStarted) return;
        _latestUiSnapshot = snapshot;
        int revision = System.Threading.Volatile.Read(ref _mainWindowTelemetryRevision);
        System.Threading.Volatile.Write(ref _latestUiSnapshotRevision, revision);
        if (System.Threading.Interlocked.Exchange(ref _telemetryUiUpdateQueued, 1) != 0) return;
        _dispatcher.BeginInvoke(() =>
        {
            System.Threading.Interlocked.Exchange(ref _telemetryUiUpdateQueued, 0);
            if (System.Threading.Volatile.Read(ref _latestUiSnapshotRevision) == _mainWindowTelemetryRevision)
                ApplyMainWindowTelemetry(_latestUiSnapshot);
        });
    }

    internal void ApplyMainWindowTelemetry(TelemetrySnapshot snapshot)
    {
        if (!_mainWindowTelemetryVisible || _disposed) return;
        static string Format(int? value, string unit) => value is >= 0 ? $"{value}{unit}" : "—";
        CpuTemperatureText = Format(snapshot.IsValid ? snapshot.CpuTemp : null, "°C");
        GpuTemperatureText = Format(snapshot.IsValid ? snapshot.GpuTemp : null, "°C");
        CpuFanText = Format(snapshot.IsValid ? snapshot.CpuRpm : null, " RPM");
        GpuFanText = Format(snapshot.IsValid ? snapshot.GpuRpm : null, " RPM");
        ActiveGpuDisplayMode = snapshot.IsValid && !string.IsNullOrWhiteSpace(snapshot.DisplayGpuName)
            ? snapshot.DisplayGpuName : "—";

        var battery = FormatBatteryTelemetry(snapshot.IsValid ? snapshot.BatteryPower : null);
        BatteryPowerText = battery.PowerText;
        BatteryStateText = battery.StateText;
        BatteryStatusSummaryText = battery.SummaryText;
        BatteryPowerState = battery.State;
    }

    internal static (string PowerText, string StateText, string SummaryText, BatteryPowerState State) FormatBatteryTelemetry(BatteryPowerReading? reading)
    {
        if (reading is not { } bp)
            return ("—", LocalizationService.Get("Battery_Unavailable"), "—", BatteryPowerState.Unavailable);

        string powerText = bp.FormattedWatts;
        string stateText = bp.State switch
        {
            BatteryPowerState.Charging => LocalizationService.Get("Battery_Charging"),
            BatteryPowerState.Discharging => LocalizationService.Get("Battery_Discharging"),
            BatteryPowerState.DischargingOnAc => LocalizationService.Get("Battery_Discharging_On_AC"),
            BatteryPowerState.Idle => LocalizationService.Get("Battery_Idle"),
            _ => LocalizationService.Get("Battery_Unavailable")
        };

        string summaryText;
        if (bp.BatteryPercent is float pct && !float.IsNaN(pct))
        {
            string pctText = $"{Math.Clamp((int)Math.Round(pct), 0, 100)}%";
            summaryText = bp.IsAcConnected ? $"{pctText}  •  {LocalizationService.Get("Battery_AC")}" : pctText;
        }
        else if (bp.IsAcConnected)
        {
            summaryText = LocalizationService.Get("Battery_AC");
        }
        else
        {
            summaryText = "—";
        }

        return (powerText, stateText, summaryText, bp.State);
    }
}
