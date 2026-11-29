using PreySense.Frontend.Services;
using PreySense.Gpu;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public GpuPowerCapState? GpuPowerCapState { get; private set; }
    public int? GpuMaxVbiosWatts { get; private set; }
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
            var (state, maxVbiosWatts) = await Task.Run(() =>
            {
                GpuPowerCapState? readState = null;
                int? maxWatts = null;
                try { readState = GpuPowerCap.Find().Read(); }
                catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); }
                maxWatts = readState?.MaximumWatts;
                if (maxWatts is null)
                {
                    try { maxWatts = GpuPowerCap.Find().ReadMaxPowerWatts(); }
                    catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); }
                }
                return (readState, maxWatts);
            });
            if (_disposed) return;
            GpuMaxVbiosWatts = maxVbiosWatts ?? GpuMaxVbiosWatts;
            UpdateGpuPowerCapState(state);
        }
        finally
        {
            _gpuPowerCapRefreshTask = null;
        }
    }

    internal int? ResolveDefaultGpuPowerCapTarget(int modeIndex, int? customWatts, int? legacyWatts = null)
    {
        if (customWatts.HasValue)
            return customWatts.Value;
        if (!IsGpuProfileTuningAvailable)
            return GpuPowerCapState?.MaximumWatts ?? GpuMaxVbiosWatts;

        var factory = FactoryTuningMode(modeIndex);
        int? factoryWatts = factory?.GpuWatts;
        if (factoryWatts is null && factory?.HasGpuLimitValues == true && GpuBasePowerWatts is int baseline)
            factoryWatts = baseline + factory.GpuDeltaWatts!.Value + factory.GpuDynamicBoostWatts!.Value;
        return legacyWatts ?? factoryWatts ?? GpuPolicyBaselineWatts
            ?? GpuPowerCapState?.EnforcedMilliwatts / 1000 ?? GpuPowerCapState?.MaximumWatts;
    }

    private void UpdateGpuPowerCapState(GpuPowerCapState? state)
    {
        GpuPowerCapState = state;
        if (state is not null)
            GpuMaxVbiosWatts = state.MaximumWatts;
        OnPropertyChanged(nameof(GpuPowerCapState));
        OnPropertyChanged(nameof(GpuMaxVbiosWatts));
        OnPropertyChanged(nameof(IsModeGpuPowerTuningAvailable));
        OnPropertyChanged(nameof(GpuPolicyBaselineWatts));
        OnPropertyChanged(nameof(HasHigherPriorityGpuOverride));
        OnPropertyChanged(nameof(GpuOverrideWarningText));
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
        _dispatcher.Invoke(() =>
        {
            if (!Equals(GpuPowerCapState, state))
                UpdateGpuPowerCapState(state);
        });
    }
}
