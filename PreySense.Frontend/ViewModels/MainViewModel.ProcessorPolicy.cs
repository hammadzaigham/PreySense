using System;
using System.Threading;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private object? _processorPolicySync;
    private ProcessorPolicySnapshot? _processorPolicySnapshot;
    private CpuTopologyInfo? _detectedCpuTopology;
    private CpuTurboFrequencyLimits? _detectedCpuTurboLimits;
    private IntelEpoOverrideService? _intelEpoOverrideService;

    [ObservableProperty] private bool _isIntelEpoConflictDetected;
    [ObservableProperty] private bool _isIntelEpoOverrideObserved;
    [ObservableProperty] private bool _isIntelEpoActive;
    [ObservableProperty] private IntelEpoOverrideStatus _intelEpoOverrideStatus;
    [ObservableProperty] private bool _isIntelEpoOverrideBusy;
    [ObservableProperty] private string? _intelEpoOperationError;

    public bool IsIntelEpoOverrideActive => IntelEpoOverrideStatus == IntelEpoOverrideStatus.ActiveUpToDate;
    public bool IsIntelEpoOverrideStale => IntelEpoOverrideStatus is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
    public bool HasIntelEpoSupport => IntelEpoOverrideStatus != IntelEpoOverrideStatus.NotAvailable;
    public bool IsIntelEpoOwnershipEnabled => IsIntelEpoOverrideActive || IntelEpoOverrideStatus == IntelEpoOverrideStatus.StaleDriverUpdated;
    public bool IsIntelEpoBlockingFrequencyControls => HasIntelEpoSupport && IsIntelEpoActive && !IsIntelEpoOverrideActive;
    public bool CanModifyCpuFrequency => !IsIntelEpoBlockingFrequencyControls;
    public bool ShowIntelEpoConflictWarning =>
        HasIntelEpoSupport &&
        (IsIntelEpoBlockingFrequencyControls || IsIntelEpoOverrideObserved || (!IsIntelEpoOverrideActive && HasExplicitFrequencyOverride()));

    internal void NotifyIntelEpoConflictWarningChanged() =>
        OnPropertyChanged(nameof(ShowIntelEpoConflictWarning));

    private bool HasExplicitFrequencyOverride()
    {
        var config = ResolveProcessorPolicyConfigStore()?.GetCurrent() ?? TuningConfigurationReader?.Invoke();
        if (config?.Tuning is { } tuning)
        {
            ModeTuningConfig?[] modes = [tuning.Eco, tuning.Quiet, tuning.Balanced, tuning.Performance, tuning.Turbo];
            foreach (var m in modes)
            {
                if (m is { ApplyCpuProcessorPolicy: true } &&
                    (m.CpuPCoreMaxFrequencyMhz.HasValue ||
                     m.CpuECoreMaxFrequencyMhz.HasValue))
                {
                    return true;
                }
            }
        }

        if (config?.Games.Profiles is { } games)
        {
            foreach (var g in games)
            {
                if (g.ApplyCpuProcessorPolicy &&
                    (g.CpuPCoreMaxFrequencyMhz.HasValue ||
                     g.CpuECoreMaxFrequencyMhz.HasValue))
                {
                    return true;
                }
            }
        }

        return false;
    }
    public bool CanToggleIntelEpoOwnership => HasIntelEpoSupport && !IsIntelEpoOverrideBusy;
    public bool CanApplyIntelEpoOverride => !IsIntelEpoOverrideBusy && IntelEpoOverrideStatus is IntelEpoOverrideStatus.Inactive or IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
    public bool CanRestoreIntelEpoOverride => !IsIntelEpoOverrideBusy && IntelEpoOverrideStatus is IntelEpoOverrideStatus.ActiveUpToDate or IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;

    public string IntelEpoOwnershipStatusText => IsIntelEpoOverrideBusy
        ? string.Empty
        : IntelEpoOperationError ?? (IsIntelEpoOverrideStale
            ? LocalizationService.Get("Intel_EPO_Override_Stale_Warning")
            : string.Empty);

    partial void OnIntelEpoOperationErrorChanged(string? value) =>
        OnPropertyChanged(nameof(IntelEpoOwnershipStatusText));

    public string IntelEpoConflictBannerText => LocalizationService.Get(
        IsIntelEpoOverrideStale
            ? "Intel_EPO_Override_Stale_Warning"
            : IsIntelEpoOverrideObserved
                ? "Intel_EPO_Observed_Override_Warning"
                : IsIntelEpoOverrideActive
                    ? "Intel_EPO_Override_Active"
                    : "Intel_EPO_Conflict_Warning");

    partial void OnIsIntelEpoOverrideObservedChanged(bool value)
    {
        OnPropertyChanged(nameof(IntelEpoConflictBannerText));
        OnPropertyChanged(nameof(ShowIntelEpoConflictWarning));
    }

    partial void OnIsIntelEpoActiveChanged(bool value)
    {
        OnPropertyChanged(nameof(IsIntelEpoBlockingFrequencyControls));
        OnPropertyChanged(nameof(CanModifyCpuFrequency));
        OnPropertyChanged(nameof(ShowIntelEpoConflictWarning));
    }

    partial void OnIntelEpoOverrideStatusChanged(IntelEpoOverrideStatus value)
    {
        OnPropertyChanged(nameof(IsIntelEpoOverrideActive));
        OnPropertyChanged(nameof(IsIntelEpoOverrideStale));
        OnPropertyChanged(nameof(HasIntelEpoSupport));
        OnPropertyChanged(nameof(IsIntelEpoOwnershipEnabled));
        OnPropertyChanged(nameof(IsIntelEpoBlockingFrequencyControls));
        OnPropertyChanged(nameof(CanModifyCpuFrequency));
        OnPropertyChanged(nameof(ShowIntelEpoConflictWarning));
        OnPropertyChanged(nameof(CanToggleIntelEpoOwnership));
        OnPropertyChanged(nameof(IntelEpoOwnershipStatusText));
        OnPropertyChanged(nameof(CanApplyIntelEpoOverride));
        OnPropertyChanged(nameof(CanRestoreIntelEpoOverride));
        OnPropertyChanged(nameof(IntelEpoConflictBannerText));
    }

    partial void OnIsIntelEpoOverrideBusyChanged(bool value)
    {
        OnPropertyChanged(nameof(CanApplyIntelEpoOverride));
        OnPropertyChanged(nameof(CanRestoreIntelEpoOverride));
        OnPropertyChanged(nameof(CanToggleIntelEpoOwnership));
        OnPropertyChanged(nameof(IntelEpoOwnershipStatusText));
    }

    [RelayCommand]
    private async Task ToggleIntelEpoOwnershipAsync()
    {
        if (!CanToggleIntelEpoOwnership) return;
        if (IsIntelEpoOwnershipEnabled)
            await RestoreIntelEpoOverrideAsync();
        else
            await ApplyIntelEpoOverrideAsync();
        OnPropertyChanged(nameof(IsIntelEpoOwnershipEnabled));
    }

    internal IPowerSchemeStore? ProcessorSchemeStore { get; set; }
    internal CpuTopologyInfo? CpuTopologyOverride { get; set; }
    internal IntelEpoOverrideService? IntelEpoOverrideServiceOverride { get; set; }

    private IntelEpoOverrideService GetIntelEpoOverrideService() =>
        IntelEpoOverrideServiceOverride ?? (_intelEpoOverrideService ??= new IntelEpoOverrideService());

    public CpuTopologyInfo CpuTopology =>
        CpuTopologyOverride ?? LazyInitializer.EnsureInitialized(ref _detectedCpuTopology, CpuEfficiencyTopology.Detect);

    public bool IsHybridCpuTopology => CpuTopology.IsHybrid;

    internal void PopulateProcessorPolicyDraft(int modeIndex, ModeTuningConfig draft)
    {
        var saved = SavedTuningMode(modeIndex);
        draft.CpuBoost = saved.CpuBoost;
        draft.CpuBoostMode = saved.EffectiveCpuBoostMode;
        draft.ApplyCpuProcessorPolicy = saved.ApplyCpuProcessorPolicy;
        draft.CpuPCoreMaxFrequencyMhz = saved.CpuPCoreMaxFrequencyMhz;
        draft.CpuECoreMaxFrequencyMhz = saved.CpuECoreMaxFrequencyMhz;
    }

    internal static ProcessorPolicyRequest BuildProcessorPolicyRequest(ModeTuningConfig profile, bool includeBoost = true)
    {
        int? boost = includeBoost && profile.ApplyCpuBoost ? profile.EffectiveCpuBoostMode : null;
        bool applyEnabled = profile.ApplyCpuProcessorPolicy || boost.HasValue;
        return new(
            ApplyEnabled: applyEnabled,
            PCoreMaxFrequencyMhz: profile.ApplyCpuProcessorPolicy ? profile.CpuPCoreMaxFrequencyMhz : null,
            ECoreMaxFrequencyMhz: profile.ApplyCpuProcessorPolicy ? profile.CpuECoreMaxFrequencyMhz : null,
            BoostMode: boost);
    }

    internal ProcessorPolicyBaselineInfo ReadProcessorPolicyBaseline()
    {
        var topology = CpuTopology;
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
        {
            return CreateFallbackProcessorPolicyBaseline(topology, GetIntelEpoOverrideService().GetStatus());
        }

        var configStore = ResolveProcessorPolicyConfigStore();
        var persistedState = ReadProcessorPolicySnapshotState(configStore);
        var snapshot = _processorPolicySnapshot ?? ProcessorPolicySnapshot.FromState(persistedState);
        var store = ProcessorSchemeStore ?? new PowrProfSchemeStore();
        var baseline = WindowsProcessorPolicy.ReadBaseline(topology, store, snapshot, GetIntelEpoOverrideService());
        if (_hw is not ProductionHardwareService || ProcessorSchemeStore is not null)
            return baseline;

        var resolvedEpoService = GetIntelEpoOverrideService();
        bool epoActive = baseline.IsIntelEpoActive || resolvedEpoService.IsEpoStackRunning();
        if (_dispatcher is null || _dispatcher.CheckAccess())
            UpdateIntelEpoConflictState(IsIntelEpoConflictDetected, IsIntelEpoOverrideObserved, baseline.IntelEpoOverrideStatus, epoActive);
        else
            _ = _dispatcher.BeginInvoke(() =>
            {
                if (!_disposed)
                    UpdateIntelEpoConflictState(IsIntelEpoConflictDetected, IsIntelEpoOverrideObserved, baseline.IntelEpoOverrideStatus, epoActive);
            });
        if (_detectedCpuTurboLimits is null && CpuDriverRuntime.InitializedBackend is { } backend)
            _detectedCpuTurboLimits = CpuTurboFrequencyLimits.Read(backend, topology.IsHybrid);

        return baseline with
        {
            PCoreMaxFrequencyMhz = baseline.PCoreMaxFrequencyMhz with
            {
                HardwareMaximumMhz = _detectedCpuTurboLimits?.PerformanceMhz,
                HardwareMinimumMhz = _detectedCpuTurboLimits?.PerformanceBaseMhz
            },
            ECoreMaxFrequencyMhz = baseline.ECoreMaxFrequencyMhz with
            {
                HardwareMaximumMhz = _detectedCpuTurboLimits?.EfficiencyMhz,
                HardwareMinimumMhz = _detectedCpuTurboLimits?.EfficiencyBaseMhz
            }
        };
    }

    private static ProcessorPolicyBaselineInfo CreateFallbackProcessorPolicyBaseline(
        CpuTopologyInfo topology, IntelEpoOverrideStatus epoStatus)
    {
        ProcessorPolicyControlBaseline Make(Guid setting, bool supported, bool zeroUnlimited) =>
            new(
                SettingGuid: setting,
                IsSupportedOnTopology: supported,
                IsZeroUnlimited: zeroUnlimited,
                IsOwnedByPreySense: false,
                EffectiveAc: null,
                EffectiveDc: null,
                WindowsBaselineAc: null,
                WindowsBaselineDc: null,
                BaselineSource: ProcessorPolicyBaselineSource.Unknown);

        return new(
            ActiveScheme: Guid.Empty,
            EffectiveOverlay: null,
            IsIntelEpoActive: false,
            IntelEpoOverrideStatus: epoStatus,
            DetectedCpuId: null,
            MatchedEpoCpuIdSegment: null,
            PCoreMaxFrequencyMhz: Make(new("75b0ae3f-bce0-45a7-8c89-c9611c25e101"), true, true),
            ECoreMaxFrequencyMhz: Make(new("75b0ae3f-bce0-45a7-8c89-c9611c25e100"), topology.IsHybrid, true),
            BoostMode: Make(new("be337238-0d82-4146-a960-4f3749d470c7"), true, false));
    }

    internal async Task<bool> ResetCpuProcessorPolicyToUnlimitedAsync()
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return true;

        var store = ProcessorSchemeStore;
        var (result, epoStatus) = await Task.Run(() =>
        {
            var topology = CpuTopology;
            lock (LazyInitializer.EnsureInitialized(ref _processorPolicySync))
            {
                var configStore = ResolveProcessorPolicyConfigStore();
                var persistedState = ReadProcessorPolicySnapshotState(configStore);
                _processorPolicySnapshot ??= ProcessorPolicySnapshot.FromState(persistedState);

                var resetResult = WindowsProcessorPolicy.ResetFrequencyToUnlimited(topology, store, ref _processorPolicySnapshot);
                var nextState = ProcessorPolicySnapshot.ToState(_processorPolicySnapshot);
                if (!ProcessorPolicySnapshotState.AreEqual(persistedState, nextState))
                    PersistProcessorPolicySnapshotState(configStore, nextState);

                var status = GetIntelEpoOverrideService().GetStatus();
                return (resetResult, status);
            }
        });

        bool staleOverride = epoStatus is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
        UpdateIntelEpoConflictState(
            result.IntelEpoConflictDetected || result.ObservedPolicyOverride || staleOverride,
            result.ObservedPolicyOverride,
            epoStatus);
        return result.Success;
    }

    internal Task<bool> ApplyCpuProcessorPolicyForModeAsync(byte mode) =>
        ApplyCpuProcessorPolicyForModeAsync(mode, shouldApply: null);

    private async Task<bool> ApplyCpuProcessorPolicyForModeAsync(byte mode, Func<bool>? shouldApply)
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return true;

        var configStore = ResolveProcessorPolicyConfigStore();
        var tuning = (TuningConfigurationReader?.Invoke() ?? configStore?.GetCurrent() ?? TuningStore.GetCurrent()).Tuning;
        var profile = ProfileForMode(tuning, mode);
        return await ApplyProcessorPolicyRequestAsync(
            BuildProcessorPolicyRequest(profile, includeBoost: CpuBoostWriter is null),
            shouldApply);
    }

    internal async Task ApplyStartupCpuProcessorPolicyIfCurrentAsync(byte mode)
    {
        if (_disposed || _exclusiveGameSession?.IsActive == true || ActivePowerMode != mode)
            return;
        await ApplyCpuProcessorPolicyForModeAsync(
            mode,
            () => !_disposed && _exclusiveGameSession?.IsActive != true && ActivePowerMode == mode);
    }

    internal Task<bool> ApplyProcessorPolicyDraftAsync(ModeTuningConfig draft)
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return Task.FromResult(true);

        return ApplyProcessorPolicyRequestAsync(BuildProcessorPolicyRequest(draft, includeBoost: CpuBoostWriter is null));
    }

    private ConfigurationService? ResolveProcessorPolicyConfigStore()
    {
        if (TuningConfigurationStore is not null)
            return TuningConfigurationStore;
        if (ProfileManager.ConfigurationStore is not null)
            return ProfileManager.ConfigurationStore;
        return TuningConfigurationReader is null ? ConfigurationService.Instance : null;
    }

    private ProcessorPolicySnapshotState? ReadProcessorPolicySnapshotState(ConfigurationService? configStore) =>
        (configStore is not null
            ? configStore.GetCurrent()
            : TuningConfigurationReader?.Invoke())?.Tuning.ProcessorPolicySnapshot;

    private void PersistProcessorPolicySnapshotState(ConfigurationService? configStore, ProcessorPolicySnapshotState? nextState)
    {
        if (configStore is not null)
        {
            configStore.Update(cfg => cfg.Tuning.ProcessorPolicySnapshot = nextState?.Clone());
            return;
        }

        if (TuningConfigurationReader?.Invoke() is { } config)
            config.Tuning.ProcessorPolicySnapshot = nextState?.Clone();
    }

    private async Task<bool> ApplyProcessorPolicyRequestAsync(ProcessorPolicyRequest request, Func<bool>? shouldApply = null)
    {
        var store = ProcessorSchemeStore;
        ProcessorPolicyApplyResult? result;
        IntelEpoOverrideStatus epoStatus;
        bool epoActive = false;
        try
        {
            (result, epoStatus, epoActive) = await Task.Run(() =>
            {
                var topology = CpuTopology;
                lock (LazyInitializer.EnsureInitialized(ref _processorPolicySync))
                {
                    if (shouldApply is not null && !shouldApply())
                        return ((ProcessorPolicyApplyResult?)null, default(IntelEpoOverrideStatus), false);

                    var configStore = ResolveProcessorPolicyConfigStore();
                    var persistedState = ReadProcessorPolicySnapshotState(configStore);
                    _processorPolicySnapshot ??= ProcessorPolicySnapshot.FromState(persistedState);

                    var applyResult = store is null
                        ? WindowsProcessorPolicy.Apply(request, topology, ref _processorPolicySnapshot)
                        : WindowsProcessorPolicy.Apply(request, topology, store, ref _processorPolicySnapshot);

                    var nextState = ProcessorPolicySnapshot.ToState(_processorPolicySnapshot);
                    if (!ProcessorPolicySnapshotState.AreEqual(persistedState, nextState))
                        PersistProcessorPolicySnapshotState(configStore, nextState);

                    var epoService = GetIntelEpoOverrideService();
                    var status = epoService.GetStatus();
                    bool active = (store ?? new PowrProfSchemeStore()).IsIntelEpoActive() || epoService.IsEpoStackRunning();
                    return (applyResult, status, active);
                }
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Windows processor policy apply failed: {ex.Message}");
            DiagnosticMessage = $"Could not apply CPU processor policy: {ex.Message}";
            return false;
        }

        if (result is null)
            return true;

        bool staleOverride = epoStatus is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
        UpdateIntelEpoConflictState(
            result.IntelEpoConflictDetected || result.ObservedPolicyOverride || staleOverride,
            result.ObservedPolicyOverride,
            epoStatus,
            epoActive);
        if (result.Warnings.Count > 0)
            AppLogger.Log($"[ProcessorPolicy] {string.Join(" ", result.Warnings)}");
        if (!result.Success)
            DiagnosticMessage = result.Warnings.Count > 0
                ? string.Join(" ", result.Warnings)
                : result.Summary;

        return result.Success;
    }

    [RelayCommand]
    internal async Task ApplyIntelEpoOverrideAsync()
    {
        if (IsIntelEpoOverrideBusy) return;
        IsIntelEpoOverrideBusy = true;
        IntelEpoOperationError = null;
        try
        {
            var result = await Task.Run(() =>
            {
                lock (LazyInitializer.EnsureInitialized(ref _processorPolicySync))
                    return GetIntelEpoOverrideService().Apply();
            });
            IntelEpoOperationError = result.Success ? null : result.Message;
            UpdateIntelEpoConflictState(
                !result.Success || result.Status is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally,
                IsIntelEpoOverrideObserved && !result.Success,
                result.Status);
            AppLogger.Log($"[IntelEpoOverride] {result.Message}");
            DiagnosticMessage = result.Message;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Intel EPO override apply failed: {ex.Message}");
            IntelEpoOperationError = ex.Message;
            DiagnosticMessage = ex.Message;
        }
        finally
        {
            if (_dispatcher == null || _dispatcher.CheckAccess())
                IsIntelEpoOverrideBusy = false;
            else
                _ = _dispatcher.BeginInvoke(() => IsIntelEpoOverrideBusy = false);
        }
    }

    [RelayCommand]
    internal async Task RestoreIntelEpoOverrideAsync()
    {
        if (IsIntelEpoOverrideBusy) return;
        IsIntelEpoOverrideBusy = true;
        IntelEpoOperationError = null;
        try
        {
            var (result, epoActive) = await Task.Run(() =>
            {
                lock (LazyInitializer.EnsureInitialized(ref _processorPolicySync))
                {
                    var epoService = GetIntelEpoOverrideService();
                    var restored = epoService.Restore();
                    bool active = ((ProcessorSchemeStore ?? (_hw is ProductionHardwareService ? new PowrProfSchemeStore() : null))?.IsIntelEpoActive() ?? IsIntelEpoActive)
                        || epoService.IsEpoStackRunning();
                    if (!restored.Success)
                        return (restored, active);

                    var configStore = ResolveProcessorPolicyConfigStore();
                    var previous = ReadProcessorPolicySnapshotState(configStore);
                    _processorPolicySnapshot ??= ProcessorPolicySnapshot.FromState(previous);
                    if (_processorPolicySnapshot is null)
                        return (restored, active);

                    var policy = WindowsProcessorPolicy.RestoreFrequency(ProcessorSchemeStore, ref _processorPolicySnapshot);
                    var next = ProcessorPolicySnapshot.ToState(_processorPolicySnapshot);
                    if (!ProcessorPolicySnapshotState.AreEqual(previous, next))
                        PersistProcessorPolicySnapshotState(configStore, next);
                    return (policy.Success ? restored : restored with { Success = false, Message = restored.Message + " " + policy.Summary }, active);
                }
            });
            IntelEpoOperationError = result.Success ? null : result.Message;
            if (result.Success)
            {
                UpdateIntelEpoConflictState(false, false, result.Status, epoActive);
            }
            else
            {
                UpdateIntelEpoConflictState(
                    IsIntelEpoConflictDetected || result.Status is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally,
                    IsIntelEpoOverrideObserved,
                    result.Status,
                    epoActive);
            }
            AppLogger.Log($"[IntelEpoOverride] {result.Message}");
            DiagnosticMessage = result.Message;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Intel EPO override restore failed: {ex.Message}");
            IntelEpoOperationError = ex.Message;
            DiagnosticMessage = ex.Message;
        }
        finally
        {
            if (_dispatcher == null || _dispatcher.CheckAccess())
                IsIntelEpoOverrideBusy = false;
            else
                _ = _dispatcher.BeginInvoke(() => IsIntelEpoOverrideBusy = false);
        }
    }

    private void UpdateIntelEpoConflictState(bool detected, bool observedOverride, IntelEpoOverrideStatus epoStatus, bool? epoActive = null)
    {
        if (_disposed) return;
        void Apply()
        {
            if (_disposed) return;
            IntelEpoOverrideStatus = epoStatus;
            IsIntelEpoOverrideObserved = observedOverride;
            IsIntelEpoConflictDetected = detected;
            if (epoActive.HasValue)
                IsIntelEpoActive = epoActive.Value;
        }
        if (_dispatcher == null || _dispatcher.CheckAccess())
            Apply();
        else
            _ = _dispatcher.BeginInvoke(Apply);
    }
}
