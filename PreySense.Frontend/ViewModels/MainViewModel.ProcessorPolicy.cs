using System;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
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

    private readonly object _processorPolicySync = new();
    private ProcessorPolicySnapshot? _processorPolicySnapshot;
    private CpuTopologyInfo? _detectedCpuTopology;

    [ObservableProperty] private bool _isIntelEpoConflictDetected;

    internal IPowerSchemeStore? ProcessorSchemeStore { get; set; }
    internal CpuTopologyInfo? CpuTopologyOverride { get; set; }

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

        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        var profile = ProfileForMode(tuning, mode);
        return await ApplyProcessorPolicyRequestAsync(BuildProcessorPolicyRequest(profile));
    }

    internal Task<bool> ApplyProcessorPolicyDraftAsync(ModeTuningConfig draft)
    {
        if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
            return Task.FromResult(true);

        return ApplyProcessorPolicyRequestAsync(BuildProcessorPolicyRequest(draft));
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
                lock (_processorPolicySync)
                {
                    return store is null
                        ? WindowsProcessorPolicy.Apply(request, topology, ref _processorPolicySnapshot)
                        : WindowsProcessorPolicy.Apply(request, topology, store, ref _processorPolicySnapshot);
                }
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Windows processor policy apply failed: {ex.Message}");
            DiagnosticMessage = $"Could not apply CPU processor policy: {ex.Message}";
            return false;
        }

        UpdateIntelEpoConflictState(result.IntelEpoConflictDetected);
        if (result.Warnings.Count > 0)
            AppLogger.Log($"[ProcessorPolicy] {string.Join(" ", result.Warnings)}");
        if (!result.Success)
            DiagnosticMessage = result.Warnings.Count > 0
                ? string.Join(" ", result.Warnings)
                : result.Summary;

        return result.Success;
    }

    private void UpdateIntelEpoConflictState(bool detected)
    {
        if (_disposed) return;
        if (_dispatcher == null || _dispatcher.CheckAccess())
            IsIntelEpoConflictDetected = detected;
        else
            _ = _dispatcher.BeginInvoke(() =>
            {
                if (!_disposed)
                    IsIntelEpoConflictDetected = detected;
            });
    }
}
