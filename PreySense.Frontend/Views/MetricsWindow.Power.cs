using System.Threading;
using System.Windows;
using System.Windows.Threading;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Gpu;

namespace PreySense.Frontend.Views;

public partial class MetricsWindow
{
    private volatile bool _livePowerListening;
    private int _livePowerUpdatePending;
    private double? _pl1MarkerFraction;

    internal readonly record struct LivePowerValues(
        string CpuPower, string CpuLimits, string CpuReason, double CpuFraction, double? Pl1Fraction,
        string GpuPower, string GpuLimit, string GpuReason, double GpuFraction);

    private void UpdateLivePowerDemand() => SetLivePowerDemand(IsVisible && WindowState != WindowState.Minimized);

    private void SetLivePowerDemand(bool listening)
    {
        if (listening == _livePowerListening)
            return;

        _livePowerListening = listening;
        if (listening)
        {
            RenderLivePower(FormatLivePower(TelemetryCoordinator.CurrentSnapshot));
            TelemetryCoordinator.SnapshotAvailable += OnLivePowerSnapshot;
        }
        else
            TelemetryCoordinator.SnapshotAvailable -= OnLivePowerSnapshot;
        TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, listening);
    }

    private void OnLivePowerSnapshot(TelemetrySnapshot snapshot)
    {
        if (!_livePowerListening || snapshot.IsFanOnly || Dispatcher.HasShutdownStarted ||
            Interlocked.Exchange(ref _livePowerUpdatePending, 1) != 0)
            return;

        Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
        {
            Interlocked.Exchange(ref _livePowerUpdatePending, 0);
            if (_livePowerListening)
                RenderLivePower(FormatLivePower(TelemetryCoordinator.CurrentSnapshot));
        }));
    }

    internal void RenderLivePower(LivePowerValues values)
    {
        LiveCpuWatts.Text = values.CpuPower;
        LiveCpuLimits.Text = values.CpuLimits;
        LiveCpuReason.Text = values.CpuReason;
        LiveCpuReason.Visibility = values.CpuReason.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        LiveCpuBar.Value = values.CpuFraction;
        _pl1MarkerFraction = values.Pl1Fraction;
        PositionPl1Marker();

        LiveGpuWatts.Text = values.GpuPower;
        LiveGpuLimit.Text = values.GpuLimit;
        LiveGpuReason.Text = values.GpuReason;
        LiveGpuReason.Visibility = values.GpuReason.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        LiveGpuBar.Value = values.GpuFraction;
    }

    private void LiveCpuTrack_SizeChanged(object sender, SizeChangedEventArgs e) => PositionPl1Marker();

    private void PositionPl1Marker()
    {
        if (LiveCpuPl1Marker is null) return;
        LiveCpuPl1Marker.Visibility = _pl1MarkerFraction.HasValue ? Visibility.Visible : Visibility.Collapsed;
        if (_pl1MarkerFraction is double fraction)
        {
            double width = LiveCpuTrack.ActualWidth;
            double markerWidth = LiveCpuPl1Marker.Width;
            LiveCpuPl1Marker.Margin = new Thickness(Math.Clamp(width * fraction - markerWidth / 2, 0, Math.Max(0, width - markerWidth)), 0, 0, 0);
        }
    }

    internal static LivePowerValues FormatLivePower(TelemetrySnapshot snapshot)
    {
        static string Watts(double value) => $"{value:0.0} W";
        static string LimitWatts(double value) => $"{value:0.#} W";
        static float? ValidWatts(float? value) => value is float watts && float.IsFinite(watts) && watts >= 0 ? watts : null;
        static double Fraction(float? watts, double? limit) =>
            watts is float value && limit is > 0 ? Math.Clamp(value / limit.Value, 0, 1) : 0;

        float? cpu = ValidWatts(snapshot.CpuPkgPowerWatts);
        int? pl1 = snapshot.CpuPl1Watts > 0 ? snapshot.CpuPl1Watts : null;
        int? pl2 = snapshot.CpuPl2Watts > 0 ? snapshot.CpuPl2Watts : null;
        string cpuLimits = (pl1, pl2) switch
        {
            (int a, int b) => $"PL1 {LimitWatts(a)} · PL2 {LimitWatts(b)}",
            (int a, null) => $"PL1 {LimitWatts(a)}",
            (null, int b) => $"PL2 {LimitWatts(b)}",
            _ => "—"
        };

        bool asleep = snapshot.GpuSensorSupply == GpuSensorSupply.ConfirmedAsleep;
        bool idle = snapshot.GpuSensorSupply == GpuSensorSupply.IdleSuppressed;
        float? gpu = asleep || idle ? null : ValidWatts(snapshot.GpuPowerWatts);
        float? gpuLimit = !asleep && !idle && snapshot.GpuPowerLimitWatts is > 0 ? ValidWatts(snapshot.GpuPowerLimitWatts) : null;
        string gpuLimitText = asleep ? LocalizationService.Get("Diag_GpuAsleep")
            : idle ? LocalizationService.Get("Metrics_Gpu_Idle")
            : gpuLimit is float limit ? $"{LocalizationService.Get("Power_Limit")} {LimitWatts(limit)}" : "—";
        string gpuReason = asleep || idle ? string.Empty : FormatLiveLimitReason(snapshot.GpuThrottleReasons, gpu: true);
        return new(
            cpu is float c ? Watts(c) : "—", cpuLimits, FormatLiveLimitReason(snapshot.CpuThrottleReasons, gpu: false),
            Fraction(cpu, pl2 ?? pl1), pl1 is int p1 && pl2 is int p2 ? Math.Clamp(p1 / (double)p2, 0, 1) : null,
            gpu is float g ? Watts(g) : "—", gpuLimitText,
            gpuReason, Fraction(gpu, gpuLimit));
    }

    private static readonly (ulong Flags, string Key)[] CpuLimitReasons =
    [
        (0x400, "Power_Limit"), (0x141, "Temperature"), (0x004, "PROCHOT"),
        (0x010, "Metrics_Critical_Temperature")
    ];

    private static readonly (ulong Flags, string Key)[] GpuLimitReasons =
    [
        (0x004, "Power_Limit"), (0x060, "Temperature"), (0x080, "Metrics_Power_Brake"),
        (0x008, "Metrics_Hardware_Slowdown"), (0x112, "Metrics_Clock_Limit")
    ];

    private static string FormatLiveLimitReason(ulong? raw, bool gpu)
    {
        if (raw is not ulong reasons) return "—";
        if (gpu && reasons == 1) return LocalizationService.Get("Metrics_Gpu_Idle");
        if (gpu) reasons &= ~1UL;
        if (reasons == 0) return LocalizationService.Get("Metrics_No_Active_Limit");

        var labels = new List<string>();
        foreach (var (flags, key) in gpu ? GpuLimitReasons : CpuLimitReasons)
        {
            if ((reasons & flags) == 0) continue;
            labels.Add(key == "PROCHOT" ? key : LocalizationService.Get(key));
            reasons &= ~flags;
        }
        return labels.Count > 0 ? string.Join(" · ", labels) : string.Empty;
    }
}
