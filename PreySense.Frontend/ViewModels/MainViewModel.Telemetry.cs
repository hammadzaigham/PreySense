using System;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Battery;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    [ObservableProperty] private string _cpuTemperatureText = "—";
    [ObservableProperty] private int? _cpuEffectiveThermalLimitCelsius;
    [ObservableProperty] private string _gpuTemperatureText = "—";
    [ObservableProperty] private string _cpuFanText = "—";
    [ObservableProperty] private string _gpuFanText = "—";
    [ObservableProperty] private string _batteryPowerText = "—";
    [ObservableProperty] private string _batteryInletText = "—";
    [ObservableProperty] private string _batteryStatusSummaryText = "—";
    [ObservableProperty] private string _batteryPercentText = "—";
    [ObservableProperty] private double _batteryPercentValue;
    [ObservableProperty] private BatteryPowerState _batteryPowerState = BatteryPowerState.Unavailable;
    private readonly object _telemetryUiLock = new();
    private volatile bool _mainWindowTelemetryVisible;
    private int _mainWindowTelemetryRevision;
    private int _latestUiSnapshotRevision;

    // Diagnostics consume the same accepted raw sample, never formatted UI text.
    internal int? CpuTemperatureC { get; private set; }
    internal int? GpuTemperatureC { get; private set; }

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
        CpuTemperatureC = GpuTemperatureC = null;
        CpuTemperatureText = GpuTemperatureText = CpuFanText = GpuFanText =
            BatteryPowerText = BatteryInletText = BatteryStatusSummaryText = BatteryPercentText = "—";
        BatteryPercentValue = 0;
        BatteryPowerState = BatteryPowerState.Unavailable;
    }

    private void OnTemperaturePreferenceChanged(object? sender, EventArgs e)
    {
        if (!_mainWindowTelemetryVisible || _disposed || _dispatcher.HasShutdownStarted) return;
        if (_dispatcher.CheckAccess())
            RefreshTemperatureTexts();
        else
            _ = _dispatcher.BeginInvoke(RefreshTemperatureTexts);
    }

    private void RefreshTemperatureTexts()
    {
        if (!_mainWindowTelemetryVisible || _disposed) return;
        CpuTemperatureText = TemperatureDisplay.Current.FormatReading(CpuTemperatureC);
        GpuTemperatureText = TemperatureDisplay.Current.FormatReading(GpuTemperatureC);
    }

    private void OnMainWindowTelemetrySnapshot(TelemetrySnapshot snapshot)
    {
        if (!_mainWindowTelemetryVisible || _disposed || _dispatcher.HasShutdownStarted) return;
        lock (_telemetryUiLock)
        {
            _latestUiSnapshot = snapshot;
            int revision = System.Threading.Volatile.Read(ref _mainWindowTelemetryRevision);
            System.Threading.Volatile.Write(ref _latestUiSnapshotRevision, revision);
        }
        if (System.Threading.Interlocked.Exchange(ref _telemetryUiUpdateQueued, 1) != 0) return;
        _dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Background, () =>
        {
            System.Threading.Interlocked.Exchange(ref _telemetryUiUpdateQueued, 0);
            TelemetrySnapshot latest;
            int latestRev;
            lock (_telemetryUiLock)
            {
                latest = _latestUiSnapshot;
                latestRev = _latestUiSnapshotRevision;
            }
            if (latestRev == _mainWindowTelemetryRevision)
                ApplyMainWindowTelemetry(latest);
        });
    }

    internal void ApplyMainWindowTelemetry(TelemetrySnapshot snapshot)
    {
        if (!_mainWindowTelemetryVisible || _disposed) return;
        static string Format(int? value, string unit) => value is >= 0 ? $"{value}{unit}" : "—";
        CpuTemperatureC = snapshot.IsValid && snapshot.CpuTemp is >= 0 ? snapshot.CpuTemp : null;
        CpuEffectiveThermalLimitCelsius = _hw.GetEffectiveCpuThermalLimitCelsius(
            snapshot.IsValid ? snapshot.CpuEffectiveThermalLimitC : null);
        GpuTemperatureC = snapshot.IsValid && snapshot.GpuTemp is >= 0 ? snapshot.GpuTemp : null;
        CpuTemperatureText = TemperatureDisplay.Current.FormatReading(CpuTemperatureC);
        GpuTemperatureText = TemperatureDisplay.Current.FormatReading(GpuTemperatureC);
        CpuFanText = Format(snapshot.IsValid ? snapshot.CpuRpm : null, " RPM");
        GpuFanText = Format(snapshot.IsValid ? snapshot.GpuRpm : null, " RPM");

        var inlet = PowerInletReader is not null
            ? PowerInletReader()
            : (_hw as ProductionHardwareService)?.LatestPowerInlet;
        UpdatePowerInletState(inlet);
        var battery = FormatBatteryTelemetry(snapshot.IsValid ? snapshot.BatteryPower : null, inlet);
        BatteryPowerText = battery.PowerText;
        BatteryInletText = battery.InletText;
        BatteryStatusSummaryText = battery.SummaryText;
        BatteryPercentText = battery.PercentText;
        BatteryPercentValue = battery.PercentValue;
        BatteryPowerState = battery.State;
    }

    internal Func<EcPowerInletTelemetry?>? PowerInletReader { get; set; }

    internal static (string PowerText, string SummaryText, string PercentText, double PercentValue, BatteryPowerState State, string InletText) FormatBatteryTelemetry(
        BatteryPowerReading? reading,
        EcPowerInletTelemetry? inlet = null)
    {
        if (reading is not { } bp)
            return ("—", "—", "—", 0, BatteryPowerState.Unavailable, "—");

        string inletLabel = !bp.IsAcConnected ? LocalizationService.Get("Battery") :
            inlet is { Supported: true, Inlet: PowerInletKind.UsbCPd } usb
                ? usb.Contract is { IsValid: true, NegotiatedWatts: int watts and > 0 }
                    ? LocalizationService.Format("Power_Source_UsbC_Watts", watts)
                    : LocalizationService.Get("Power_Source_UsbC")
                : LocalizationService.Get("Power_Source_AcAdapter");
        string powerText = bp.FormattedWatts;

        string summaryText;
        string percentText;
        double percentValue;
        if (bp.BatteryPercent is float pct && !float.IsNaN(pct))
        {
            int clampedPct = Math.Clamp((int)Math.Round(pct), 0, 100);
            percentText = $"{clampedPct}%";
            percentValue = clampedPct;
            summaryText = bp.IsAcConnected ? $"{percentText}  •  {LocalizationService.Get("Battery_AC")}" : percentText;
        }
        else if (bp.IsAcConnected)
        {
            percentText = "—";
            percentValue = 0;
            summaryText = LocalizationService.Get("Battery_AC");
        }
        else
        {
            percentText = "—";
            percentValue = 0;
            summaryText = "—";
        }

        return (powerText, summaryText, percentText, percentValue, bp.State, inletLabel);
    }
}
