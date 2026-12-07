using System;
using System.Threading;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public static readonly string[] SchedulingPolicyOptionKeys =
    [
        "Policy_Unmodified",
        "Sched_Automatic",
        "Sched_All_Processors",
        "Sched_Prefer_PCores",
        "Sched_PCores_Only",
        "Sched_Prefer_ECores",
        "Sched_ECores_Only"
    ];

    private static readonly int?[] SchedulingPolicyValuesByIndex =
    [
        null, 5, 0, 2, 1, 4, 3
    ];

    private object? _processorPolicySync;
    private ProcessorPolicySnapshot? _processorPolicySnapshot;
    private CpuTopologyInfo? _detectedCpuTopology;
    private IntelEpoOverrideService? _intelEpoOverrideService;

    [ObservableProperty] private bool _isIntelEpoConflictDetected;
    [ObservableProperty] private bool _isIntelEpoOverrideObserved;
    [ObservableProperty] private IntelEpoOverrideStatus _intelEpoOverrideStatus;
    [ObservableProperty] private bool _isIntelEpoOverrideBusy;

    public bool IsIntelEpoOverrideActive => IntelEpoOverrideStatus == IntelEpoOverrideStatus.ActiveUpToDate;
    public bool IsIntelEpoOverrideStale => IntelEpoOverrideStatus is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
    public bool CanApplyIntelEpoOverride => !IsIntelEpoOverrideBusy && IntelEpoOverrideStatus is IntelEpoOverrideStatus.Inactive or IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
    public bool CanRestoreIntelEpoOverride => !IsIntelEpoOverrideBusy && IntelEpoOverrideStatus is IntelEpoOverrideStatus.ActiveUpToDate or IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;

    public string IntelEpoConflictBannerText => LocalizationService.Get(
        IsIntelEpoOverrideStale
            ? "Intel_EPO_Override_Stale_Warning"
            : IsIntelEpoOverrideObserved
                ? "Intel_EPO_Observed_Override_Warning"
                : "Intel_EPO_Conflict_Warning");

    partial void OnIsIntelEpoOverrideObservedChanged(bool value) =>
        OnPropertyChanged(nameof(IntelEpoConflictBannerText));

    partial void OnIntelEpoOverrideStatusChanged(IntelEpoOverrideStatus value)
    {
        OnPropertyChanged(nameof(IsIntelEpoOverrideActive));
        OnPropertyChanged(nameof(IsIntelEpoOverrideStale));
        OnPropertyChanged(nameof(CanApplyIntelEpoOverride));
        OnPropertyChanged(nameof(CanRestoreIntelEpoOverride));
        OnPropertyChanged(nameof(IntelEpoConflictBannerText));
    }

    partial void OnIsIntelEpoOverrideBusyChanged(bool value)
    {
        OnPropertyChanged(nameof(CanApplyIntelEpoOverride));
        OnPropertyChanged(nameof(CanRestoreIntelEpoOverride));
    }

    internal IPowerSchemeStore? ProcessorSchemeStore { get; set; }
    internal CpuTopologyInfo? CpuTopologyOverride { get; set; }
    internal IntelEpoOverrideService? IntelEpoOverrideServiceOverride { get; set; }

    private IntelEpoOverrideService GetIntelEpoOverrideService() =>
        IntelEpoOverrideServiceOverride ?? (_intelEpoOverrideService ??= new IntelEpoOverrideService());

    public CpuTopologyInfo CpuTopology =>
        CpuTopologyOverride ?? (_detectedCpuTopology ??= CpuEfficiencyTopology.Detect());

    public bool IsHybridCpuTopology => CpuTopology.IsHybrid;

    internal static int SchedulingPolicyToDropdownIndex(int? policy) => policy switch
    {
        5 => 1,
        0 => 2,
        2 => 3,
        1 => 4,
        4 => 5,
        3 => 6,
        _ => 0
    };

    internal static int? DropdownIndexToSchedulingPolicy(int index) =>
        index >= 0 && index < SchedulingPolicyValuesByIndex.Length
            ? SchedulingPolicyValuesByIndex[index]
            : null;

    internal void PopulateProcessorPolicyDraft(int modeIndex, ModeTuningConfig draft)
    {
        var saved = SavedTuningMode(modeIndex);
        draft.ApplyCpuProcessorPolicy = saved.ApplyCpuProcessorPolicy;
        draft.CpuPCoreMaxFrequencyMhz = saved.CpuPCoreMaxFrequencyMhz;
        draft.CpuECoreMaxFrequencyMhz = saved.CpuECoreMaxFrequencyMhz;
        draft.CpuPCoreEpp = saved.CpuPCoreEpp;
        draft.CpuECoreEpp = saved.CpuECoreEpp;
        draft.CpuSchedulingPolicy = saved.CpuSchedulingPolicy;
        draft.CpuShortSchedulingPolicy = saved.CpuShortSchedulingPolicy;
    }

    internal static ProcessorPolicyRequest BuildProcessorPolicyRequest(ModeTuningConfig profile) =>
        new(
            ApplyEnabled: profile.ApplyCpuProcessorPolicy,
            PCoreMaxFrequencyMhz: profile.CpuPCoreMaxFrequencyMhz,
            ECoreMaxFrequencyMhz: profile.CpuECoreMaxFrequencyMhz,
            PCoreEpp: profile.CpuPCoreEpp,
            ECoreEpp: profile.CpuECoreEpp,
            SchedulingPolicy: profile.CpuSchedulingPolicy,
            ShortSchedulingPolicy: profile.CpuShortSchedulingPolicy);

    internal async Task<bool> ApplyCpuProcessorPolicyForModeAsync(byte mode)
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return true;

        var configStore = ResolveProcessorPolicyConfigStore();
        var tuning = (TuningConfigurationReader?.Invoke() ?? configStore?.GetCurrent() ?? TuningStore.GetCurrent()).Tuning;
        var profile = ProfileForMode(tuning, mode);
        return await ApplyProcessorPolicyRequestAsync(BuildProcessorPolicyRequest(profile));
    }

    internal Task<bool> ApplyProcessorPolicyDraftAsync(ModeTuningConfig draft)
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return Task.FromResult(true);

        return ApplyProcessorPolicyRequestAsync(BuildProcessorPolicyRequest(draft));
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

    private async Task<bool> ApplyProcessorPolicyRequestAsync(ProcessorPolicyRequest request)
    {
        var topology = CpuTopology;
        var store = ProcessorSchemeStore;
        ProcessorPolicyApplyResult result;
        try
        {
            result = await Task.Run(() =>
            {
                lock (LazyInitializer.EnsureInitialized(ref _processorPolicySync))
                {
                    var configStore = ResolveProcessorPolicyConfigStore();
                    var persistedState = ReadProcessorPolicySnapshotState(configStore);
                    _processorPolicySnapshot ??= ProcessorPolicySnapshot.FromState(persistedState);

                    var applyResult = store is null
                        ? WindowsProcessorPolicy.Apply(request, topology, ref _processorPolicySnapshot)
                        : WindowsProcessorPolicy.Apply(request, topology, store, ref _processorPolicySnapshot);

                    var nextState = ProcessorPolicySnapshot.ToState(_processorPolicySnapshot);
                    if (!ProcessorPolicySnapshotState.AreEqual(persistedState, nextState))
                        PersistProcessorPolicySnapshotState(configStore, nextState);

                    return applyResult;
                }
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Windows processor policy apply failed: {ex.Message}");
            DiagnosticMessage = $"Could not apply CPU processor policy: {ex.Message}";
            return false;
        }

        var epoStatus = GetIntelEpoOverrideService().GetStatus();
        bool staleOverride = epoStatus is IntelEpoOverrideStatus.StaleDriverUpdated or IntelEpoOverrideStatus.ModifiedExternally;
        UpdateIntelEpoConflictState(
            result.IntelEpoConflictDetected || result.ObservedPolicyOverride || staleOverride,
            result.ObservedPolicyOverride,
            epoStatus);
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
        try
        {
            var result = await Task.Run(() => GetIntelEpoOverrideService().Apply()).ConfigureAwait(false);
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
        try
        {
            var result = await Task.Run(() => GetIntelEpoOverrideService().Restore()).ConfigureAwait(false);
            UpdateIntelEpoConflictState(
                IsIntelEpoConflictDetected,
                IsIntelEpoOverrideObserved,
                result.Status);
            AppLogger.Log($"[IntelEpoOverride] {result.Message}");
            DiagnosticMessage = result.Message;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Intel EPO override restore failed: {ex.Message}");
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

    private void UpdateIntelEpoConflictState(bool detected, bool observedOverride, IntelEpoOverrideStatus epoStatus)
    {
        if (_disposed) return;
        void Apply()
        {
            if (_disposed) return;
            IntelEpoOverrideStatus = epoStatus;
            IsIntelEpoOverrideObserved = observedOverride;
            IsIntelEpoConflictDetected = detected;
        }
        if (_dispatcher == null || _dispatcher.CheckAccess())
            Apply();
        else
            _ = _dispatcher.BeginInvoke(Apply);
    }
}
