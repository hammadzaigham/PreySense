using PreySense.Frontend.Services;
using PreySense.Gpu;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public GpuPowerCapState? GpuPowerCapState { get; private set; }
    public bool IsModeGpuPowerTuningAvailable => GpuPowerCapState is not null || IsGpuProfileTuningAvailable;
    public int? GpuPolicyBaselineWatts => GpuPowerCapState?.UnoverriddenBaselineMilliwatts is int mw
        ? (int)Math.Round(mw / 1000.0)
        : null;
    public bool HasHigherPriorityGpuOverride => GpuPowerCapState?.HigherPriorityOverrideMilliwatts is > 0;
    public string GpuOverrideWarningText
    {
        get
        {
            if (GpuPowerCapState?.HigherPriorityOverrideMilliwatts is not > 0)
                return string.Empty;
            int watts = (int)Math.Round(GpuPowerCapState.HigherPriorityOverrideMilliwatts.Value / 1000.0);
            return LocalizationService.Format(
                "Another power limit ({0} W) is currently overriding PreySense's GPU power limit.",
                watts);
        }
    }
    private GpuPowerCapState? _ownedGpuPowerCap;
    private Task? _gpuPowerCapRefreshTask;

    internal Task RefreshGpuPowerCapAsync()
    {
        if (_disposed) return Task.CompletedTask;
        if (_gpuPowerCapRefreshTask is { IsCompleted: false } inFlight)
            return inFlight;

        var task = RefreshGpuPowerCapCoreAsync();
        _gpuPowerCapRefreshTask = task;
        return task;
    }

    private async Task RefreshGpuPowerCapCoreAsync()
    {
        try
        {
            var state = await Task.Run(() =>
            {
                try { return GpuPowerCap.Find().Read(); }
                catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); return null; }
            });
            if (_disposed) return;
            UpdateGpuPowerCapState(state);
        }
        finally
        {
            _gpuPowerCapRefreshTask = null;
        }
    }

    internal static int SnapToFiveWatts(double watts, int min, int max)
    {
        int snapped = (int)(Math.Round(watts / 5.0, MidpointRounding.AwayFromZero) * 5);
        return Math.Clamp(snapped, min, Math.Max(min, max));
    }

    internal int? ResolveDefaultGpuPowerCapTarget(int modeIndex, int? customWatts)
    {
        if (customWatts.HasValue)
            return customWatts.Value;
        if (!IsGpuProfileTuningAvailable)
            return GpuPowerCapState?.MaximumWatts;

        var factory = FactoryTuningMode(modeIndex);
        return factory?.GpuWatts;
    }

    private void UpdateGpuPowerCapState(GpuPowerCapState? state)
    {
        GpuPowerCapState = state;
        OnPropertyChanged(nameof(GpuPowerCapState));
        OnPropertyChanged(nameof(IsModeGpuPowerTuningAvailable));
        OnPropertyChanged(nameof(GpuPolicyBaselineWatts));
        OnPropertyChanged(nameof(HasHigherPriorityGpuOverride));
        OnPropertyChanged(nameof(GpuOverrideWarningText));
        NotifyGameBarStateChanged("GpuPowerLimitChanged");
    }

    internal bool HasActiveGpuPowerCap => _ownedGpuPowerCap is not null || GpuPowerCapState?.CapMilliwatts is > 0;

    private void ApplyModeGpuPowerCap(int? watts)
    {
        if (watts is null && !HasActiveGpuPowerCap) return;
        var controller = GpuPowerCap.Find();
        if (watts is int target)
        {
            _ownedGpuPowerCap = controller.Apply(target, PublishGpuPowerCapRange, _ownedGpuPowerCap);
            PublishGpuPowerCapRange(_ownedGpuPowerCap);
        }
        else
        {
            controller.Release(_ownedGpuPowerCap);
            _ownedGpuPowerCap = null;
            try { PublishGpuPowerCapRange(controller.Read()); }
            catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); }
        }
    }

    private void PublishGpuPowerCapRange(GpuPowerCapState state)
    {
        if (_disposed || _dispatcher == null || _dispatcher.HasShutdownStarted)
            return;

        if (_dispatcher.CheckAccess())
        {
            if (!Equals(GpuPowerCapState, state))
                UpdateGpuPowerCapState(state);
            return;
        }

        _ = _dispatcher.BeginInvoke(() =>
        {
            if (!_disposed && !Equals(GpuPowerCapState, state))
                UpdateGpuPowerCapState(state);
        });
    }
}
