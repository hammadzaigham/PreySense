using System.Windows;
using PreySense.Battery;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class BatteryWindow : Window
{
    private CancellationTokenSource? _sampling;
    private BatteryDetails? _details;
    private bool _hasInitialRender;
    public sealed record Row(string Label, string Value);

    public BatteryWindow()
    {
        InitializeComponent();
        IsVisibleChanged += (_, _) => UpdateSampling();
        StateChanged += (_, _) => UpdateSampling();
        Closed += (_, _) => StopSampling();
    }

    private void UpdateSampling()
    {
        if (!IsVisible || WindowState == WindowState.Minimized)
        {
            StopSampling();
            return;
        }
        if (_sampling is not null)
            return;

        _sampling = new CancellationTokenSource();
        TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, true);
        _ = SampleAsync(_sampling.Token);
    }

    private void StopSampling()
    {
        if (_sampling is not { } sampling)
            return;
        _sampling = null;
        sampling.Cancel();
        sampling.Dispose();
        TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, false);
    }

    internal async Task PreloadAsync(CancellationToken token = default)
    {
        if (_hasInitialRender)
            return;

        try
        {
            _details ??= await Task.Run(BatteryDetails.Read, token);
            var ec = await Task.Run(() => EcDiagnosticsReader.ReadBatteryDetails(
                CpuDriverRuntime.Backend, AcerModel.ProductName), token);
            if (token.IsCancellationRequested)
                return;
            Render(TelemetryCoordinator.CurrentSnapshot.BatteryPower, ec);
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Error($"Battery details preload failed: {ex.Message}");
            if (!token.IsCancellationRequested)
                Unavailable.Visibility = Visibility.Visible;
        }
    }

    private async Task SampleAsync(CancellationToken token)
    {
        try
        {
            _details ??= await Task.Run(BatteryDetails.Read, token);
            using var timer = new PeriodicTimer(TimeSpan.FromSeconds(2));
            if (_hasInitialRender && !await timer.WaitForNextTickAsync(token))
                return;
            do
            {
                var ec = await Task.Run(() => EcDiagnosticsReader.ReadBatteryDetails(
                    CpuDriverRuntime.Backend, AcerModel.ProductName), token);
                if (token.IsCancellationRequested)
                    return;
                Render(TelemetryCoordinator.CurrentSnapshot.BatteryPower, ec);
            } while (await timer.WaitForNextTickAsync(token));
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Error($"Battery details refresh failed: {ex.Message}");
            if (!token.IsCancellationRequested)
            {
                StopSampling();
                Unavailable.Visibility = Visibility.Visible;
            }
        }
    }

    internal void Render(BatteryPowerReading? battery,
        (double? TemperatureC, int? VoltageMv, int? CurrentMa, IReadOnlyList<int> CellsMv) ec)
    {
        var health = new List<Row>();
        var live = new List<Row>();
        var electrical = new List<Row>();
        var info = new List<Row>();
        static void Add(List<Row> list, string key, string? value)
        {
            if (!string.IsNullOrWhiteSpace(value)) list.Add(new(LocalizationService.Get(key), value));
        }
        double? healthPercent = battery?.IsRelativeUnits == true ? null : _details?.HealthPercent;
        if (healthPercent is double percentage)
        {
            HealthBar.Value = Math.Clamp(percentage, 0, 100);
            Add(health, "Battery_Wear", $"{Math.Max(0, 100 - percentage):F1}%");
        }
        HealthValue.Text = healthPercent is double value ? $"{value:F1}%" : "";
        HealthBar.Visibility = healthPercent.HasValue ? Visibility.Visible : Visibility.Collapsed;
        if (battery?.IsRelativeUnits != true && _details?.DesignMwh is int design)
            Add(health, "Battery_Design_Capacity", $"{design / 1000.0:F2} Wh");
        if (battery?.IsRelativeUnits != true && _details?.FullChargeMwh is int full)
            Add(health, "Battery_Full_Charge_Capacity", $"{full / 1000.0:F2} Wh");
        if (_details?.Cycles is int cycles) Add(health, "Diag_Label_CycleCount", $"{cycles}");
        if (battery?.BatteryPercent is float level) Add(live, "Battery_Charge", $"{level:F0}%");
        if (battery?.RemainingMwh is uint remaining) Add(live, "Battery_Remaining_Energy", $"{remaining / 1000.0:F2} Wh");
        string? state = battery?.State switch
        {
            BatteryPowerState.Charging => "Battery_Charging",
            BatteryPowerState.Discharging => "Battery_Discharging",
            BatteryPowerState.DischargingOnAc => "Battery_Discharging_On_AC",
            BatteryPowerState.Idle => "Battery_Idle",
            _ => null
        };
        if (state is not null) Add(live, "Battery_State", LocalizationService.Get(state));
        if (battery?.PowerWatts is double watts) Add(live, "Battery_Power", BatteryPowerInterpreter.FormatSignedWatts(watts));
        double? voltage = battery?.VoltageMv is uint mv ? mv / 1000.0 : ec.VoltageMv / 1000.0;
        if (voltage is double v) Add(electrical, "Battery_Voltage", $"{v:F3} V");
        double? current = ec.CurrentMa / 1000.0 ??
            (voltage is > 0 && battery?.PowerWatts is double power ? power / voltage : null);
        if (current is double a) Add(electrical, "Battery_Current", $"{a:F2} A");
        if (battery is { RuntimeSeconds: int runtime } timed &&
            (!timed.IsAcConnected || timed.State == BatteryPowerState.DischargingOnAc))
            Add(live, "Battery_Runtime", $"{runtime / 3600}:{runtime / 60 % 60:00}");
        if (DataContext is MainViewModel vm && battery?.HasBattery == true)
            Add(electrical, "Battery_Charge_Limit", $"{vm.BatteryLimitPercent}%");
        if (ec.TemperatureC is double temp) Add(live, "Diag_Label_BatteryTemp", $"{temp:F1} °C");
        Add(info, "Battery_Manufacturer", _details?.Manufacturer);
        Add(info, "Battery_Model", _details?.Model);
        Add(info, "Battery_Chemistry", _details?.Chemistry);
        if (ec.CellsMv.Count > 0)
            Add(info, "Diag_Label_CellVoltages", string.Join(" · ", ec.CellsMv.Select(cell => $"{cell / 1000.0:F3}\u00a0V")));
        if (ec.CellsMv.Count > 1)
            Add(info, "Diag_CellVoltageDelta", $"{ec.CellsMv.Max() - ec.CellsMv.Min()} mV");

        HealthRows.ItemsSource = health;
        LiveRows.ItemsSource = live;
        ElectricalRows.ItemsSource = electrical;
        ElectricalRows.Visibility = electrical.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        InfoRows.ItemsSource = info;
        HealthSection.Visibility = health.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        LiveSection.Visibility = live.Count + electrical.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        InfoSection.Visibility = info.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        Unavailable.Visibility = health.Count + live.Count + electrical.Count + info.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        _hasInitialRender = true;
    }
}
