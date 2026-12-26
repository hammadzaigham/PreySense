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
    internal string? GpuPowerCapUnavailableReason { get; private set; }
    public bool IsModeGpuPowerTuningAvailable => GpuPowerCapState is not null || IsGpuProfileTuningAvailable;
    public bool IsGpuPowerLimitDetecting => _gpuPowerCapRefreshTask is { IsCompleted: false } && GpuPowerCapState is null;
    public RuntimeCapabilityDescriptor ActiveGpuPowerLimitCapability => GetGpuPowerLimitCapability(ActivePowerMode);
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
    internal sealed record PendingSleepSafeVerification(
        int? ExpectedCapMilliwatts,
        bool IsClear,
        string AdapterId,
        byte Mode,
        PowerSourceKind PowerSource,
        int DisplayRevision,
        GpuPowerCapState? PreviousOwner = null);

    private GpuPowerCapState? _ownedGpuPowerCap;
    private Task? _gpuPowerCapRefreshTask;
    private bool _hasKnownGpuPowerCapSupport;
    private int _qualifiedGpuDisplayRevision;
    private PendingSleepSafeVerification? _pendingD0Verification;
    private CancellationTokenSource? _pendingD0VerificationCts;
    private readonly object _deferredGpuPowerCapGate = new();
    private CancellationTokenSource? _deferredGpuPowerCap;
    private (int? Watts, byte Mode, bool VerifyOwnership)? _deferredGpuPowerCapTarget;

    internal Func<GpuPowerCap>? GpuPowerCapProvider { get; set; }
    internal PendingSleepSafeVerification? PendingD0Verification => _pendingD0Verification;
    private GpuPowerCap GetGpuPowerCapController() => (GpuPowerCapProvider ?? GpuPowerCap.Find)();

    public RuntimeCapabilityDescriptor GetGpuPowerLimitCapability(byte mode, bool hasSavedOverride = false)
    {
        bool knownSupported = _hasKnownGpuPowerCapSupport
            || GpuPowerCapState is not null
            || IsGpuProfileTuningAvailable
            || hasSavedOverride
            || _isDdsAvailable == true
            || IsBiosDiscreteGpuActive;

        if (IsGpuIgpuOnlyActive)
            return RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                isSupportedHardware: knownSupported,
                isWriteQualified: knownSupported,
                reason: "NVIDIA display adapter is disabled (iGPU Only).");

        if (IsGpuPowerLimitDetecting)
            return RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                isSupportedHardware: knownSupported,
                isWriteQualified: false,
                reason: "Detecting GPU power limit capabilities...",
                isDetecting: true);

        if (GpuPowerCapUnavailableReason is { } reason)
            return RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                isSupportedHardware: knownSupported, isWriteQualified: false, reason: reason);

        bool batteryRestricted = _currentPowerSource == PowerSourceKind.Battery || mode == 0x06;
        if (GpuPowerCapState is not null)
        {
            return batteryRestricted
                ? RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                    isSupportedHardware: true,
                    isWriteQualified: true,
                    reason: "GPU power limit control is restricted on battery or Eco mode.")
                : RuntimeCapabilityDescriptor.Available(isWriteQualified: true);
        }

        return knownSupported
            ? RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                isSupportedHardware: true,
                isWriteQualified: true,
                reason: "GPU power limit baseline is temporarily unavailable.")
            : RuntimeCapabilityDescriptor.Unavailable(
                isSupportedHardware: false,
                isWriteQualified: false,
                reason: "GPU power limit control is not supported on this hardware.");
    }

    public GpuPowerLimitAvailability GetGpuPowerLimitAvailability(byte mode, bool hasSavedOverride = false)
    {
        var cap = GetGpuPowerLimitCapability(mode, hasSavedOverride);
        if (cap.IsDetecting)
            return GpuPowerLimitAvailability.Pending;
        return cap.State switch
        {
            RuntimeCapabilityState.Available => GpuPowerLimitAvailability.Supported,
            RuntimeCapabilityState.TemporarilyInaccessible => GpuPowerLimitAvailability.Unavailable,
            _ => GpuPowerLimitAvailability.Unsupported
        };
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
            bool deferred = false;
            string? unavailableReason = null;
            var state = await Task.Run(async () =>
            {
                using var lease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
                if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision))
                    return null;
                try
                {
                    if (ShouldDeferBackgroundNvidiaAccessDuringGameExit())
                    {
                        deferred = true;
                        return null;
                    }
                    if (_hw.ReadNvidiaDisplayDisabled() ?? nvidiaWasDisabled)
                        return null;
                    return GetGpuPowerCapController().ReadForDiscovery(allowWake, out unavailableReason);
                }
                catch (Exception ex) { AppLogger.Log($"[GPU Power Cap] {ex.Message}"); return null; }
            });
            if (deferred || _disposed || revision != Volatile.Read(ref _gpuDisplayRevision)) return;
            if (unavailableReason is not null || state is not null || allowWake || IsGpuIgpuOnlyActive)
            {
                if (unavailableReason is not null && GpuPowerCapUnavailableReason != unavailableReason)
                    AppLogger.Info($"[GPU Power Cap] {unavailableReason}");
                GpuPowerCapUnavailableReason = unavailableReason;
                UpdateGpuPowerCapState(state);
            }
            if (state is not null && _pendingD0Verification is { } pending && pending.DisplayRevision == revision)
            {
                bool matches = pending.IsClear
                    ? state.CapMilliwatts is null or 0
                    : state.CapMilliwatts == pending.ExpectedCapMilliwatts;
                if (matches)
                {
                    _ownedGpuPowerCap = pending.IsClear ? null : state with { ManagedCap = true };
                    CancelPendingD0Verification();
                }
            }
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
        {
            GpuPowerCapUnavailableReason = null;
            _hasKnownGpuPowerCapSupport = true;
            if (GetGpuPowerCapController().QualifiedContext is not null)
                Volatile.Write(ref _qualifiedGpuDisplayRevision, Volatile.Read(ref _gpuDisplayRevision));
        }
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
            OnPropertyChanged(nameof(ActiveGpuPowerLimitCapability));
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
                    ? ProfileForMode(ReadTuningSettings(), mode).GpuPowerCapWatts
                    : null;
                ApplyModeGpuPowerCap(watts, mode, allowWake: false);
            });
        }
        catch (Exception ex) { AppLogger.Error($"[GPU Power Cap] Source transition failed: {ex.Message}"); }
        finally { ExitModeSwitchGate(); }
    }

    private void ApplyModeGpuPowerCap(int? watts, byte mode, bool allowWake)
    {
        // A staged target does not supersede the last D0-verified owner.
        var previousOwner = _pendingD0Verification is { } verification
            ? verification.PreviousOwner
            : _ownedGpuPowerCap;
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

        if (ShouldDeferBackgroundNvidiaAccessDuringGameExit())
        {
            QueueDeferredGpuPowerCap(watts, mode, verifyOwnership: true);
            return;
        }

        int? powerState = _hw.GetNvidiaDisplayPowerState();
        if (!allowWake && powerState != 1)
        {
            if (TryApplyOrReleaseSleepSafe(watts, mode, powerState, previousOwner, out bool adapterAwake))
                return;
            if (!adapterAwake)
            {
                QueueDeferredGpuPowerCap(watts, mode);
                return;
            }
        }

        try { ApplyOrReleaseGpuPowerCap(watts, allowWake); }
        catch (Exception) when (!allowWake && _hw.GetNvidiaDisplayPowerState() != 1)
        {
            QueueDeferredGpuPowerCap(watts, mode);
        }
    }

    private bool TryApplyOrReleaseSleepSafe(int? watts, byte mode, int? powerState,
        GpuPowerCapState? previousOwner, out bool adapterAwake)
    {
        adapterAwake = false;
        if (powerState is not (>= 2 and <= 4) || IsGpuIgpuOnlyActive)
            return false;

        int revision = Volatile.Read(ref _gpuDisplayRevision);
        if (revision != Volatile.Read(ref _qualifiedGpuDisplayRevision))
            return false;

        var controller = GetGpuPowerCapController();
        if (controller.QualifiedContext is null)
            return false;

        try
        {
            if (watts is int target)
            {
                var applied = controller.TryApplySleepSafe(target, out adapterAwake, out bool contextStale);
                if (applied is null)
                    return false;

                _ownedGpuPowerCap = applied;
                PublishGpuPowerCapRange(applied);
                AppLogger.Log($"[GPU Power Cap] Applied {target} W in D3 (Bank 5 sleep-safe; D0 verification pending).");
                StartPendingD0Verification(new PendingSleepSafeVerification(
                    target * 1000, IsClear: false, applied.AdapterId, mode, _currentPowerSource, revision, previousOwner));
                return true;
            }

            if (_ownedGpuPowerCap is { } owned)
            {
                if (!controller.TryReleaseSleepSafe(owned, out adapterAwake, out bool contextStale))
                    return false;

                _ownedGpuPowerCap = null;
                if (GpuPowerCapState is { } current)
                    PublishGpuPowerCapRange(current with { CapMilliwatts = null, ManagedCap = false });
                AppLogger.Log("[GPU Power Cap] Cleared Bank 5 override in D3 (D0 verification pending).");
                StartPendingD0Verification(new PendingSleepSafeVerification(
                    null, IsClear: true, owned.AdapterId, mode, _currentPowerSource, revision, owned));
                return true;
            }
        }
        catch (Exception ex)
        {
            AppLogger.Log($"[GPU Power Cap] Sleep-safe D3 write fell back to D0 deferral: {ex.Message}");
        }

        return false;
    }

    private void ApplyOrReleaseGpuPowerCap(int? watts, bool allowWake, bool verifyOwnership = false,
        CancellationToken cancellationToken = default, GpuPowerCapState? previousOwner = null)
    {
        var controller = GetGpuPowerCapController();
        if (watts is int target)
        {
            var applied = controller.Apply(target, PublishGpuPowerCapRange, previousOwner ?? _ownedGpuPowerCap, allowWake,
                preserveExternalCap: verifyOwnership, cancellationToken: cancellationToken);
            _ownedGpuPowerCap = applied.ManagedCap ? applied : null;
            PublishGpuPowerCapRange(applied);
            AppLogger.Debug(() => applied.ManagedCap
                ? $"[GPU Power Cap] Verified {target} W driver cap."
                : "[GPU Power Cap] Kept the external driver cap during restoration.");
        }
        else if (_ownedGpuPowerCap is { } owned)
        {
            var released = controller.Release(owned, allowWake, cancellationToken: cancellationToken);
            _ownedGpuPowerCap = null;
            if (released is not null)
            {
                PublishGpuPowerCapRange(released);
                AppLogger.Debug(() => released.CapMilliwatts is > 0
                    ? "[GPU Power Cap] Kept the external driver cap during restoration."
                    : "[GPU Power Cap] Verified clear of the owned driver cap.");
            }
        }
    }

    private void QueueDeferredGpuPowerCap(int? watts, byte mode, bool verifyOwnership = false)
    {
        if (_deferredGpuPowerCapGate is null || _disposed || _modeSwitchStopping) return;
        var pending = _hw is ProductionHardwareService ? new CancellationTokenSource() : null;
        lock (_deferredGpuPowerCapGate)
        {
            _deferredGpuPowerCap?.Cancel();
            _deferredGpuPowerCap = pending;
            _deferredGpuPowerCapTarget = (watts, mode, verifyOwnership);
        }
        if (pending is not null)
        {
            AppLogger.Debug("[GPU Power Cap] Deferred request until the adapter can be accessed.");
            _ = Task.Run(() => RetryDeferredGpuPowerCapAsync(watts, mode, verifyOwnership, pending));
        }
    }

    private bool TryGetDeferredGpuPowerCapTarget(byte mode, out int? watts)
    {
        watts = null;
        if (_deferredGpuPowerCapGate is null) return false;
        lock (_deferredGpuPowerCapGate)
        {
            if (_deferredGpuPowerCapTarget is not { } target || target.Mode != mode)
                return false;
            watts = target.Watts;
            return true;
        }
    }

    private void CancelDeferredGpuPowerCap()
    {
        CancelPendingD0Verification();
        // Uninitialized view models in focused tests cannot own deferred work.
        if (_deferredGpuPowerCapGate is null) return;
        lock (_deferredGpuPowerCapGate)
        {
            _deferredGpuPowerCap?.Cancel();
            _deferredGpuPowerCap = null;
            _deferredGpuPowerCapTarget = null;
        }
    }

    private void CancelPendingD0Verification()
    {
        _pendingD0Verification = null;
        if (_pendingD0VerificationCts is null || _deferredGpuPowerCapGate is null) return;
        lock (_deferredGpuPowerCapGate)
        {
            _pendingD0VerificationCts?.Cancel();
            _pendingD0VerificationCts = null;
        }
    }

    private void StartPendingD0Verification(PendingSleepSafeVerification pending)
    {
        _pendingD0Verification = pending;
        if (_hw is not ProductionHardwareService || _disposed || _modeSwitchStopping || _deferredGpuPowerCapGate is null)
            return;

        var cts = new CancellationTokenSource();
        lock (_deferredGpuPowerCapGate)
        {
            _pendingD0VerificationCts?.Cancel();
            _pendingD0VerificationCts = cts;
        }
        _ = Task.Run(() => WaitAndVerifyPendingD0Async(cts));
    }

    private async Task WaitAndVerifyPendingD0Async(CancellationTokenSource cts)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(3));
        try
        {
            while (await timer.WaitForNextTickAsync(cts.Token))
            {
                if (_disposed || _modeSwitchStopping || IsGpuIgpuOnlyActive || _pendingD0Verification is null)
                    return;
                if (_hw.GetNvidiaDisplayPowerState() != 1)
                    continue;
                if (!await TryEnterModeSwitchGateAsync())
                    return;
                try
                {
                    using var hardwareLease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
                    cts.Token.ThrowIfCancellationRequested();
                    if (await Task.Run(VerifyPendingD0Once))
                        return;
                }
                finally { ExitModeSwitchGate(); }
            }
        }
        catch (OperationCanceledException) when (cts.IsCancellationRequested) { }
        catch (Exception ex) { AppLogger.Error($"[GPU Power Cap] Pending D0 verification failed: {ex.Message}"); }
        finally
        {
            lock (_deferredGpuPowerCapGate)
            {
                if (ReferenceEquals(_pendingD0VerificationCts, cts))
                    _pendingD0VerificationCts = null;
                cts.Dispose();
            }
        }
    }

    internal bool VerifyPendingD0Once()
    {
        var pending = _pendingD0Verification;
        if (pending is null || _disposed || _modeSwitchStopping || IsGpuIgpuOnlyActive)
            return true;

        if (Volatile.Read(ref _gpuDisplayRevision) != pending.DisplayRevision ||
            _currentPowerSource != pending.PowerSource)
        {
            if (Volatile.Read(ref _gpuDisplayRevision) != pending.DisplayRevision)
                GetGpuPowerCapController().InvalidateQualification();
            _pendingD0Verification = null;
            return true;
        }

        if (ShouldDeferBackgroundNvidiaAccessDuringGameExit() || _hw.GetNvidiaDisplayPowerState() != 1)
            return false;

        var controller = GetGpuPowerCapController();
        GpuPowerCapState observed;
        try
        {
            observed = controller.Read(allowWake: false);
        }
        catch (Exception) when (_hw.GetNvidiaDisplayPowerState() != 1)
        {
            return false;
        }

        if (observed.AdapterId != pending.AdapterId)
        {
            controller.InvalidateQualification();
            _pendingD0Verification = null;
            return true;
        }

        if (pending.IsClear)
        {
            if (observed.CapMilliwatts is null or 0)
            {
                _ownedGpuPowerCap = null;
                _pendingD0Verification = null;
                PublishGpuPowerCapRange(observed);
                AppLogger.Log("[GPU Power Cap] Verified sleep-safe Bank 5 CLEAR on natural D0.");
                return true;
            }

            var released = pending.PreviousOwner is { } owner && observed.CapMilliwatts == owner.CapMilliwatts
                ? controller.Release(owner, allowWake: false)
                : observed;
            _ownedGpuPowerCap = null;
            _pendingD0Verification = null;
            if (released is not null)
                PublishGpuPowerCapRange(released);
            return true;
        }

        int expectedMw = pending.ExpectedCapMilliwatts!.Value;
        if (observed.CapMilliwatts == expectedMw)
        {
            _ownedGpuPowerCap = observed with { ManagedCap = true };
            _pendingD0Verification = null;
            PublishGpuPowerCapRange(_ownedGpuPowerCap);
            bool enforcedMatch = !observed.EnforcedMilliwatts.HasValue ||
                observed.HigherPriorityOverrideMilliwatts is > 0 ||
                Math.Abs(observed.EnforcedMilliwatts.Value - expectedMw) <= 750;
            AppLogger.Log($"[GPU Power Cap] Verified sleep-safe Bank 5 SET ({expectedMw / 1000} W) on natural D0 (enforcedMatch={enforcedMatch}).");
            return true;
        }

        AppLogger.Log($"[GPU Power Cap] Natural D0 readback after D3 SET expected {expectedMw} mW but read {observed.CapMilliwatts?.ToString() ?? "null"} mW; checking ownership before reconciliation.");
        if (CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, pending.Mode) &&
            _hw.TryGetPowerMode(out byte confirmed) && confirmed == pending.Mode)
        {
            ApplyOrReleaseGpuPowerCap(expectedMw / 1000, allowWake: false, verifyOwnership: true,
                previousOwner: pending.PreviousOwner);
        }
        _pendingD0Verification = null;
        return true;
    }

    private async Task RetryDeferredGpuPowerCapAsync(int? watts, byte mode, bool verifyOwnership,
        CancellationTokenSource pending)
    {
        bool resolved = false;
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(3));
        try
        {
            while (await timer.WaitForNextTickAsync(pending.Token))
            {
                if (_disposed || _modeSwitchStopping || IsGpuIgpuOnlyActive ||
                    (watts.HasValue && !CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, mode)))
                    return;
                if (ShouldDeferBackgroundNvidiaAccessDuringGameExit()) continue;
                int? powerState = _hw.GetNvidiaDisplayPowerState();
                if (powerState != 1 && (verifyOwnership || powerState is not (>= 2 and <= 4))) continue;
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
                    else if (!HasActiveGpuPowerCap) { resolved = true; return; }

                    if (ShouldDeferBackgroundNvidiaAccessDuringGameExit()) continue;
                    powerState = _hw.GetNvidiaDisplayPowerState();
                    if (powerState != 1)
                    {
                        if (verifyOwnership)
                            continue;
                        if (TryApplyOrReleaseSleepSafe(watts, mode, powerState, _ownedGpuPowerCap, out bool adapterAwake))
                        {
                            resolved = true;
                            return;
                        }
                        if (!adapterAwake) continue;
                    }
                    try { ApplyOrReleaseGpuPowerCap(watts, allowWake: false, verifyOwnership, pending.Token); }
                    catch (Exception) when (_hw.GetNvidiaDisplayPowerState() != 1) { continue; }
                    resolved = true;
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
                {
                    _deferredGpuPowerCap = null;
                    if (resolved)
                        _deferredGpuPowerCapTarget = null;
                }
                pending.Dispose();
            }
        }
    }

    internal async Task<bool> RestoreDeferredGpuPowerCapOnShutdownAsync(CancellationToken cancellationToken)
    {
        if (_deferredGpuPowerCapGate is null)
            return true;
        if (!await TryEnterModeSwitchGateAsync(cancellationToken))
            return false;
        try
        {
            (int? Watts, byte Mode, bool VerifyOwnership)? target;
            lock (_deferredGpuPowerCapGate)
            {
                target = _deferredGpuPowerCapTarget;
                if (target is null)
                    return true;
                _deferredGpuPowerCap?.Cancel();
            }

            using var lease = await HardwareOperationGate.EnterDisplaySwitchAsync();
            return await Task.Run(() =>
            {
                if (IsGpuIgpuOnlyActive || _hw.GetNvidiaDisplayPowerState() != 1)
                    return false;
                var (watts, mode, _) = target.Value;
                if (!CanApplyGpuPowerLimitForPowerSource(_hw.GetPowerSource(), mode))
                    watts = null;
                if (watts.HasValue && (!_hw.TryGetPowerMode(out byte actual) || actual != mode))
                    return false;
                ApplyOrReleaseGpuPowerCap(watts, allowWake: false, verifyOwnership: true, cancellationToken);
                CancelDeferredGpuPowerCap();
                return true;
            }, cancellationToken);
        }
        finally { ExitModeSwitchGate(); }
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
