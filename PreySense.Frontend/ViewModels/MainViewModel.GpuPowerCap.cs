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
    private readonly object _deferredGpuPowerCapGate = new();
    private CancellationTokenSource? _deferredGpuPowerCap;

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

    internal Task RefreshGpuPowerCapAsync(bool allowWake = false)
    {
        if (_disposed) return Task.CompletedTask;
        if (_gpuPowerCapRefreshTask is { IsCompleted: false } inFlight)
            return inFlight;

        var task = RefreshGpuPowerCapCoreAsync(allowWake);
        _gpuPowerCapRefreshTask = task;
        NotifyGpuPowerCapAvailabilityChanged();
        return task;
    }

    private async Task RefreshGpuPowerCapCoreAsync(bool allowWake)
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
                    return GpuPowerCap.Find().Read(allowWake);
                }
                catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); return null; }
            });
            if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision)) return;
            if (state is not null || allowWake || IsGpuIgpuOnlyActive)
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

    private async Task ReconcileGpuPowerCapForSourceAsync(PowerSourceKind source, byte mode)
    {
        if (!await TryEnterModeSwitchGateAsync()) return;
        try
        {
            await Task.Run(() =>
            {
                if (_disposed || source != _currentPowerSource ||
                    !_hw.TryGetPowerMode(out byte confirmed) || confirmed != mode)
                    return;

                int? watts = IsHardwareTuningEnabled && CanApplyGpuPowerLimitForPowerSource(source, mode)
                    ? ProfileForMode((TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning, mode).GpuPowerCapWatts
                    : null;
                ApplyModeGpuPowerCap(watts, mode, allowWake: false);
            });
        }
        catch (Exception ex) { AppLogger.Error($"[GPU Power Cap] Source transition failed: {ex.Message}"); }
        finally { ExitModeSwitchGate(); }
    }

    private void ApplyModeGpuPowerCap(int? watts, byte mode, bool allowWake)
    {
        CancelDeferredGpuPowerCap();
        if (IsGpuIgpuOnlyActive || (watts is null && !HasActiveGpuPowerCap)) return;
        if (!CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, mode) ||
            (_hw is ProductionHardwareService && !CanApplyGpuPowerLimitForPowerSource(_hw.GetPowerSource(), mode)))
        {
            if (watts.HasValue)
            {
                if (!HasActiveGpuPowerCap) return;
                watts = null;
            }
            allowWake = false;
        }

        if (!allowWake && _hw.GetNvidiaDisplayPowerState() != 1)
        {
            QueueDeferredGpuPowerCap(watts, mode);
            return;
        }

        try { ApplyOrReleaseGpuPowerCap(watts, allowWake); }
        catch (Exception) when (!allowWake && _hw.GetNvidiaDisplayPowerState() != 1)
        {
            QueueDeferredGpuPowerCap(watts, mode);
        }
    }

    private void ApplyOrReleaseGpuPowerCap(int? watts, bool allowWake)
    {
        var controller = GpuPowerCap.Find();
        if (watts is int target)
        {
            _ownedGpuPowerCap = controller.Apply(target, PublishGpuPowerCapRange, _ownedGpuPowerCap, allowWake);
            PublishGpuPowerCapRange(_ownedGpuPowerCap);
        }
        else if (_ownedGpuPowerCap is { } owned)
        {
            controller.Release(owned, allowWake);
            _ownedGpuPowerCap = null;
            try { PublishGpuPowerCapRange(controller.Read(allowWake)); }
            catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); }
        }
    }

    private void QueueDeferredGpuPowerCap(int? watts, byte mode)
    {
        if (_hw is not ProductionHardwareService || _disposed || _modeSwitchStopping) return;
        var pending = new CancellationTokenSource();
        lock (_deferredGpuPowerCapGate)
        {
            _deferredGpuPowerCap?.Cancel();
            _deferredGpuPowerCap = pending;
        }
        _ = Task.Run(() => RetryDeferredGpuPowerCapAsync(watts, mode, pending));
    }

    private void CancelDeferredGpuPowerCap()
    {
        // Uninitialized view models in focused tests cannot own deferred work.
        if (_deferredGpuPowerCap is null) return;
        lock (_deferredGpuPowerCapGate)
        {
            _deferredGpuPowerCap?.Cancel();
            _deferredGpuPowerCap = null;
        }
    }

    private async Task RetryDeferredGpuPowerCapAsync(int? watts, byte mode, CancellationTokenSource pending)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(3));
        try
        {
            while (await timer.WaitForNextTickAsync(pending.Token))
            {
                if (_disposed || _modeSwitchStopping || IsGpuIgpuOnlyActive ||
                    (watts.HasValue && !CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, mode)))
                    return;
                if (_hw.GetNvidiaDisplayPowerState() != 1) continue;
                if (!await TryEnterModeSwitchGateAsync()) return;
                try
                {
                    using var hardwareLease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
                    pending.Token.ThrowIfCancellationRequested();
                    if (_disposed || _modeSwitchStopping || IsGpuIgpuOnlyActive) return;
                    if (watts.HasValue)
                    {
                        if (!CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, mode) ||
                            !CanApplyGpuPowerLimitForPowerSource(_hw.GetPowerSource(), mode) ||
                            !_hw.TryGetPowerMode(out byte confirmed) || confirmed != mode)
                            return;
                    }
                    else if (!HasActiveGpuPowerCap) return;

                    if (_hw.GetNvidiaDisplayPowerState() != 1) continue;
                    try { ApplyOrReleaseGpuPowerCap(watts, allowWake: false); }
                    catch (Exception) when (_hw.GetNvidiaDisplayPowerState() != 1) { continue; }
                    return;
                }
                finally { ExitModeSwitchGate(); }
            }
        }
        catch (OperationCanceledException) when (pending.IsCancellationRequested) { }
        catch (Exception ex) { AppLogger.Error($"[GPU Power Cap] Deferred request failed: {ex.Message}"); }
        finally
        {
            lock (_deferredGpuPowerCapGate)
            {
                if (ReferenceEquals(_deferredGpuPowerCap, pending))
                    _deferredGpuPowerCap = null;
                pending.Dispose();
            }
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
