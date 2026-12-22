using System.Windows;
using PreySense.Battery;
using PreySense.Core.Configuration;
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
    private BatteryHealthControlState? _lastHealthControlState;
    private BatteryPowerReading? _lastPowerReading;
    private BatteryHealthControlReading? _lastHealthReading;
    private BatteryCalibrationCapability? _lastCalibrationCapability;
    public sealed record Row(string Label, string Value);

    public BatteryWindow()
    {
        InitializeComponent();
        IsVisibleChanged += (_, _) => UpdateSampling();
        StateChanged += (_, _) => UpdateSampling();
        DataContextChanged += OnDataContextChanged;
        Closed += (_, _) =>
        {
            if (DataContext is MainViewModel vm)
                vm.BatteryCalibrationChanged -= OnBatteryCalibrationChanged;
            StopSampling();
        };
    }

    private void OnDataContextChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.OldValue is MainViewModel oldVm)
            oldVm.BatteryCalibrationChanged -= OnBatteryCalibrationChanged;
        if (e.NewValue is MainViewModel newVm)
            newVm.BatteryCalibrationChanged += OnBatteryCalibrationChanged;
    }

    private async void OnBatteryCalibrationChanged(object? sender, BatteryCalibrationEventOutcome outcome)
    {
        if (!IsVisible || !IsLoaded)
            return;
        try
        {
            var hardwareService = (DataContext as MainViewModel)?.HardwareService;
            var (healthReading, calibrationCap) = await Task.Run(() => ReadFirmwareCalibrationState(hardwareService));
            if (!IsLoaded)
                return;
            var prevHealthState = _lastHealthControlState;
            _lastHealthControlState = healthReading.State;
            _lastHealthReading = healthReading;
            _lastCalibrationCapability = calibrationCap;
            RenderMaintenance(_lastPowerReading, healthReading, calibrationCap, prevHealthState);
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Battery calibration state refresh failed: {ex.Message}");
        }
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
            var hardwareService = (DataContext as MainViewModel)?.HardwareService;
            _details ??= await Task.Run(BatteryDetails.Read, token);
            var ec = await Task.Run(() => EcDiagnosticsReader.ReadBatteryDetails(
                CpuDriverRuntime.Backend, AcerModel.ProductName), token);
            var (healthReading, calibrationCap) = await Task.Run(
                () => ReadFirmwareCalibrationState(hardwareService), token);
            if (token.IsCancellationRequested)
                return;
            Render(TelemetryCoordinator.CurrentSnapshot.BatteryPower, ec, healthReading, calibrationCap);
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
                var hardwareService = (DataContext as MainViewModel)?.HardwareService;
                var ec = await Task.Run(() => EcDiagnosticsReader.ReadBatteryDetails(
                    CpuDriverRuntime.Backend, AcerModel.ProductName), token);
                var (healthReading, calibrationCap) = await Task.Run(
                    () => ReadFirmwareCalibrationState(hardwareService), token);
                if (token.IsCancellationRequested)
                    return;
                if (_lastHealthControlState is { } prev &&
                    BatteryCalibrationService.HasExitedCalibration(prev, healthReading.State) && hardwareService is not null)
                {
                    var latest = await Task.Run(() => BatteryCalibrationService.ReconcileLiveFirmwareState(
                        hardwareService.ReadBatteryHealthControlStatus), token);
                    healthReading = latest.Reading;
                    calibrationCap = BatteryCalibrationService.EvaluateCapability(healthReading, healthReading.IsCalibrationSupported);
                    _details = await Task.Run(BatteryDetails.Read, token);
                }
                if (token.IsCancellationRequested)
                    return;
                Render(TelemetryCoordinator.CurrentSnapshot.BatteryPower, ec, healthReading, calibrationCap);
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

    internal static (BatteryHealthControlReading Reading, BatteryCalibrationCapability Capability) ReadFirmwareCalibrationState(
        IHardwareService? hardwareService)
    {
        if (hardwareService is not null)
        {
            var reading = hardwareService.ReadBatteryHealthControlStatus();
            var cap = hardwareService.GetBatteryCalibrationCapability();
            return (reading, cap);
        }
        var fallback = new BatteryHealthControlReading(
            BatteryHealthControlState.Unsupported, null, null, false, "Hardware service unavailable.");
        return (fallback, BatteryCalibrationService.EvaluateCapability(fallback, isCalibrationWriteQualified: false));
    }

    internal void Render(BatteryPowerReading? battery,
        (double? TemperatureC, int? VoltageMv, int? CurrentMa, IReadOnlyList<int> CellsMv) ec) =>
        Render(battery, ec, healthReading: null, calibrationCapability: null);

    internal void Render(BatteryPowerReading? battery,
        (double? TemperatureC, int? VoltageMv, int? CurrentMa, IReadOnlyList<int> CellsMv) ec,
        BatteryHealthControlReading? healthReading,
        BatteryCalibrationCapability? calibrationCapability)
    {
        _lastPowerReading = battery;
        var prevHealthState = _lastHealthControlState;
        if (healthReading is not null)
            _lastHealthControlState = healthReading.State;
        _lastHealthReading = healthReading;
        _lastCalibrationCapability = calibrationCapability;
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
        if (ec.TemperatureC is double temp) Add(live, "Diag_Label_BatteryTemp", TemperatureDisplay.Current.Format(temp, 1));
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
        RenderMaintenance(battery, healthReading, calibrationCapability, prevHealthState);
        Unavailable.Visibility = health.Count + live.Count + electrical.Count + info.Count == 0 &&
            MaintenanceSection.Visibility != Visibility.Visible
            ? Visibility.Visible : Visibility.Collapsed;
        _hasInitialRender = true;
    }

    private void RenderMaintenance(
        BatteryPowerReading? battery,
        BatteryHealthControlReading? healthReading,
        BatteryCalibrationCapability? capability,
        BatteryHealthControlState? previousState) =>
        RenderMaintenance(battery, healthReading, capability, previousState, GetPersistedLastCalibratedUtc());

    internal void RenderMaintenance(
        BatteryPowerReading? battery,
        BatteryHealthControlReading? healthReading,
        BatteryCalibrationCapability? capability,
        BatteryHealthControlState? previousState,
        DateTimeOffset? lastCalibratedUtc)
    {
        if (healthReading is null || capability is null)
        {
            MaintenanceSection.Visibility = Visibility.Collapsed;
            NormalizeVisibleSectionBottomMargins();
            return;
        }

        var preflight = BatteryCalibrationService.EvaluatePreflight(battery, healthReading, capability);
        bool isCalibrating = healthReading.State == BatteryHealthControlState.Calibration;

        if (isCalibrating)
        {
            LastCalibratedValueText.Text = LocalizationService.Get("Battery_Calibration_Badge_InProgress");
            LastCalibratedValueText.SetResourceReference(
                System.Windows.Controls.TextBlock.ForegroundProperty,
                "WarningTextBrush");
        }
        else
        {
            LastCalibratedValueText.Text = BatteryCalibrationService.FormatLastCalibrated(
                lastCalibratedUtc,
                LocalizationService.Get("Battery_Calibration_Never"));
            LastCalibratedValueText.SetResourceReference(
                System.Windows.Controls.TextBlock.ForegroundProperty,
                lastCalibratedUtc.HasValue ? "TextPrimaryBrush" : "TextSecondaryBrush");
        }

        StartCalibrationButton.Visibility = isCalibrating ? Visibility.Collapsed : Visibility.Visible;
        StartCalibrationButton.IsEnabled = !isCalibrating && preflight.CanStart;
        StopCalibrationButton.Visibility = isCalibrating ? Visibility.Visible : Visibility.Collapsed;
        StopCalibrationButton.IsEnabled = isCalibrating && DataContext is MainViewModel;
        StartCalibrationButton.ToolTip = !isCalibrating && !preflight.CanStart ? preflight.Reason : null;
        MaintenanceSection.Visibility = Visibility.Visible;
        NormalizeVisibleSectionBottomMargins();
    }

    private void NormalizeVisibleSectionBottomMargins()
    {
        var sectionMargin = TryFindResource("StandardSectionMargin") is Thickness t
            ? t
            : new Thickness(0, 0, 0, 10);
        System.Windows.Controls.Border[] sections =
        [
            HealthSection,
            LiveSection,
            InfoSection,
            MaintenanceSection
        ];
        System.Windows.Controls.Border? lastVisible = null;
        foreach (var section in sections)
        {
            if (section.Visibility == Visibility.Visible)
                lastVisible = section;
        }
        foreach (var section in sections)
        {
            if (section.Visibility == Visibility.Visible)
                section.Margin = ReferenceEquals(section, lastVisible) ? new Thickness(0) : sectionMargin;
        }
    }

    private static DateTimeOffset? GetPersistedLastCalibratedUtc()
    {
        try
        {
            return ConfigurationService.Instance.GetCurrent().Battery.LastCalibratedUtc;
        }
        catch
        {
            return null;
        }
    }

    internal static CustomModalDialog CreateStartCalibrationDialog(Window? owner) => new()
    {
        Owner = owner,
        Title = LocalizationService.Get("Battery_Calibration"),
        Message = LocalizationService.Get("Battery_Calibration_Confirm"),
        ConfirmText = LocalizationService.Get("Battery_Calibration_Start"),
        CancelText = LocalizationService.Get("Cancel"),
        ShowCancelButton = true
    };

    internal static CustomModalDialog CreateStopCalibrationDialog(Window? owner) => new()
    {
        Owner = owner,
        Title = LocalizationService.Get("Battery_Calibration_Stop"),
        Message = LocalizationService.Get("Battery_Calibration_ConfirmStop"),
        ConfirmText = LocalizationService.Get("Battery_Calibration_Stop"),
        CancelText = LocalizationService.Get("Cancel"),
        ShowCancelButton = true,
        IsDestructiveConfirm = true
    };

    private async void StartCalibration_Click(object sender, RoutedEventArgs e)
    {
        if (_lastCalibrationCapability is null || !_lastCalibrationCapability.IsCalibrationWriteQualified)
            return;

        var preflight = BatteryCalibrationService.EvaluatePreflight(_lastPowerReading, _lastHealthReading, _lastCalibrationCapability);
        if (!preflight.CanStart)
        {
            StartCalibrationButton.ToolTip = preflight.Reason;
            return;
        }

        if (CreateStartCalibrationDialog(this).ShowDialog() != true)
            return;

        StartCalibrationButton.IsEnabled = false;
        try
        {
            var vm = DataContext as MainViewModel;
            var hardwareService = vm?.HardwareService;
            var result = hardwareService is not null
                ? await Task.Run(() => hardwareService.StartBatteryCalibration(_lastPowerReading))
                : new BatteryCalibrationStartResult(
                    false, _lastCalibrationCapability, _lastHealthReading, "Hardware service unavailable.");
            var (healthReading, calibrationCap) = await Task.Run(() => ReadFirmwareCalibrationState(hardwareService));
            if (!IsLoaded)
                return;
            var prevHealthState = _lastHealthControlState;
            _lastHealthControlState = healthReading.State;
            _lastHealthReading = healthReading;
            _lastCalibrationCapability = calibrationCap;
            RenderMaintenance(_lastPowerReading, healthReading, calibrationCap, prevHealthState);
            if (!result.Started)
                StartCalibrationButton.ToolTip = result.Message;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Battery calibration start failed: {ex.Message}");
            if (IsLoaded)
                StartCalibrationButton.IsEnabled = true;
        }
    }

    private async void StopCalibration_Click(object sender, RoutedEventArgs e)
    {
        if (DataContext is not MainViewModel vm)
            return;

        if (CreateStopCalibrationDialog(this).ShowDialog() != true)
            return;

        StopCalibrationButton.IsEnabled = false;
        try
        {
            var hardwareService = vm.HardwareService;
            var result = await Task.Run(() => hardwareService.StopBatteryCalibration());
            var (healthReading, calibrationCap) = await Task.Run(() => ReadFirmwareCalibrationState(hardwareService));
            if (!IsLoaded)
                return;
            var prevHealthState = _lastHealthControlState;
            _lastHealthControlState = healthReading.State;
            _lastHealthReading = healthReading;
            _lastCalibrationCapability = calibrationCap;
            RenderMaintenance(_lastPowerReading, healthReading, calibrationCap, prevHealthState);
            if (!result.Started)
                StopCalibrationButton.ToolTip = result.Message;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Battery calibration stop failed: {ex.Message}");
            if (IsLoaded)
                StopCalibrationButton.IsEnabled = true;
        }
    }
}
