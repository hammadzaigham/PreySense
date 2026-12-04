using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Gpu;

namespace PreySense.Frontend.ViewModels;

public enum GpuPowerLimitAvailability
{
    Unsupported = 0,
    Pending = 1,
    Unavailable = 2,
    Supported = 3
}

public partial class MainViewModel
{
    public GpuPowerCapState? GpuPowerCapState { get; private set; }
    public bool IsModeGpuPowerTuningAvailable => GpuPowerCapState is not null || IsGpuProfileTuningAvailable;
    public bool IsGpuPowerLimitDetecting => _gpuPowerCapRefreshTask is { IsCompleted: false } && GpuPowerCapState is null;
    public GpuPowerLimitAvailability ActiveGpuPowerLimitAvailability => GetGpuPowerLimitAvailability(ActivePowerMode);
    public bool IsGpuPowerLimitSupported => ActiveGpuPowerLimitAvailability != GpuPowerLimitAvailability.Unsupported;
    public bool IsGpuPowerLimitAvailable => ActiveGpuPowerLimitAvailability == GpuPowerLimitAvailability.Supported;
    public string? GpuPowerLimitUnavailableTooltip => GetGpuPowerLimitUnavailableTooltip(ActivePowerMode);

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
                "Another_power_limit_0_W_is_currently_overriding_PreySense_s_GPU_power_limit",
                watts);
        }
    }
    private GpuPowerCapState? _ownedGpuPowerCap;
    private Task? _gpuPowerCapRefreshTask;
    private bool _hasKnownGpuPowerCapSupport;

    public GpuPowerLimitAvailability GetGpuPowerLimitAvailability(byte mode, bool hasSavedOverride = false)
    {
        if (IsGpuIgpuOnlyActive)
            return GpuPowerLimitAvailability.Unavailable;
        if (IsGpuPowerLimitDetecting)
            return GpuPowerLimitAvailability.Pending;

        bool batteryRestricted = _currentPowerSource == PowerSourceKind.Battery || mode == 0x06;
        if (GpuPowerCapState is not null)
            return batteryRestricted ? GpuPowerLimitAvailability.Unavailable : GpuPowerLimitAvailability.Supported;

        bool knownSupported = _hasKnownGpuPowerCapSupport
            || IsGpuProfileTuningAvailable
            || hasSavedOverride
            || _isDdsAvailable == true
            || IsBiosDiscreteGpuActive;

        return knownSupported ? GpuPowerLimitAvailability.Unavailable : GpuPowerLimitAvailability.Unsupported;
    }

    public string? GetGpuPowerLimitUnavailableTooltip(byte mode, bool hasSavedOverride = false) =>
        GetGpuPowerLimitAvailability(mode, hasSavedOverride) switch
        {
            GpuPowerLimitAvailability.Pending or GpuPowerLimitAvailability.Unavailable =>
                LocalizationService.Get("GPU_power_limit_control_is_unavailable"),
            _ => null
        };

    internal bool CanApplyGpuPowerLimitForPowerSource(PowerSourceKind source, byte mode) =>
        source != PowerSourceKind.Battery && mode != 0x06;

    internal Task RefreshGpuPowerCapAsync()
    {
        if (_disposed) return Task.CompletedTask;
        if (_gpuPowerCapRefreshTask is { IsCompleted: false } inFlight)
            return inFlight;

        var task = RefreshGpuPowerCapCoreAsync();
        _gpuPowerCapRefreshTask = task;
        NotifyGpuPowerCapAvailabilityChanged();
        return task;
    }

    private async Task RefreshGpuPowerCapCoreAsync()
    {
        try
        {
            int revision = Volatile.Read(ref _gpuDisplayRevision);
            bool nvidiaWasDisabled = IsGpuIgpuOnlyActive;
            var state = await Task.Run(async () =>
            {
                using var lease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
                if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision))
                    return null;
                try
                {
                    if (_hw.ReadNvidiaDisplayDisabled() ?? nvidiaWasDisabled)
                        return null;
                    return GpuPowerCap.Find().Read(allowWake: true);
                }
                catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); return null; }
            });
            if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision)) return;
            UpdateGpuPowerCapState(state);
        }
        finally
        {
            _gpuPowerCapRefreshTask = null;
            if (!_disposed)
                NotifyGpuPowerCapAvailabilityChanged();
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
        if (state is not null)
            _hasKnownGpuPowerCapSupport = true;
        GpuPowerCapState = state;
        OnPropertyChanged(nameof(GpuPowerCapState));
        OnPropertyChanged(nameof(IsModeGpuPowerTuningAvailable));
        OnPropertyChanged(nameof(GpuPolicyBaselineWatts));
        OnPropertyChanged(nameof(HasHigherPriorityGpuOverride));
        OnPropertyChanged(nameof(GpuOverrideWarningText));
        NotifyGpuPowerCapAvailabilityChanged();
    }

    internal void NotifyGpuPowerCapAvailabilityChanged()
    {
        if (_disposed) return;
        void Notify()
        {
            OnPropertyChanged(nameof(IsGpuPowerLimitDetecting));
            OnPropertyChanged(nameof(ActiveGpuPowerLimitAvailability));
            OnPropertyChanged(nameof(IsGpuPowerLimitSupported));
            OnPropertyChanged(nameof(IsGpuPowerLimitAvailable));
            OnPropertyChanged(nameof(GpuPowerLimitUnavailableTooltip));
        }
        if (_dispatcher == null || _dispatcher.CheckAccess())
            Notify();
        else
            _ = _dispatcher.BeginInvoke(Notify);
    }

    internal bool HasActiveGpuPowerCap => _ownedGpuPowerCap is not null;

    private void ApplyModeGpuPowerCap(int? watts, bool allowWake) => ApplyModeGpuPowerCap(watts, ActivePowerMode, allowWake);

    private void ApplyModeGpuPowerCap(int? watts, byte mode, bool allowWake)
    {
        if (IsGpuIgpuOnlyActive || (watts is null && !HasActiveGpuPowerCap)) return;
        if (!CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, mode))
        {
            if (watts is int)
            {
                AppLogger.Log($"[GPU Power Cap] Skipping GPU power limit write on {_currentPowerSource} (mode 0x{mode:X2}); saved override preserved.");
                return;
            }

            // Releasing an AC-acquired cap on battery: only attempt if dGPU is already awake, never wake dGPU.
            if (GpuPowerCapState is null)
            {
                _ownedGpuPowerCap = null;
                return;
            }

            try
            {
                GpuPowerCap.Find().Release(_ownedGpuPowerCap);
            }
            catch (Exception ex)
            {
                AppLogger.Log($"[GPU Power Cap] Release on battery skipped: {ex.Message}");
            }
            _ownedGpuPowerCap = null;
            return;
        }

        var controller = GpuPowerCap.Find();
        if (watts is int target)
        {
            _ownedGpuPowerCap = controller.Apply(target, PublishGpuPowerCapRange, _ownedGpuPowerCap, allowWake);
            PublishGpuPowerCapRange(_ownedGpuPowerCap);
        }
        else
        {
            controller.Release(_ownedGpuPowerCap, allowWake);
            _ownedGpuPowerCap = null;
            try { PublishGpuPowerCapRange(controller.Read(allowWake)); }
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
