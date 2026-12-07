using PreySense.Core.Driver;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal sealed record QuickTuningState(
        byte PowerMode,
        bool ApplyCpuBoost,
        int CpuBoostMode,
        bool ApplyCpuLimits,
        int CpuPl1Watts,
        int CpuPl2Watts,
        int CpuTauSeconds,
        bool ApplyGpuLimits,
        int? GpuPowerLimitWatts,
        bool ApplyFanOverride,
        FanControlMode FanMode,
        bool ApplyCpuProcessorPolicy = false,
        int? CpuPCoreEpp = null,
        int? CpuECoreEpp = null,
        int? CpuSchedulingPolicy = null,
        int? CpuShortSchedulingPolicy = null);

    internal sealed record QuickTuningChange(
        byte? PowerMode = null,
        bool? ApplyCpuBoost = null,
        int? CpuBoostMode = null,
        bool? ApplyCpuLimits = null,
        int? CpuPl1Watts = null,
        int? CpuPl2Watts = null,
        bool? ApplyGpuLimits = null,
        int? GpuPowerLimitWatts = null,
        bool? ApplyFanOverride = null,
        FanControlMode? FanMode = null,
        bool? ApplyCpuProcessorPolicy = null,
        int? CpuPCoreEpp = null,
        int? CpuECoreEpp = null,
        int? CpuSchedulingPolicy = null,
        int? CpuShortSchedulingPolicy = null,
        bool ClearCpuPCoreEpp = false,
        bool ClearCpuECoreEpp = false,
        bool ClearCpuSchedulingPolicy = false,
        bool ClearCpuShortSchedulingPolicy = false);

    private QuickTuningChange _quickTuningEdits = new();
    private readonly Dictionary<Guid, (CpuBoostPolicySnapshot Before, CpuBoostPolicySnapshot Applied)> _quickBoostWrites = [];

    private void RecordQuickBoostWrite(CpuBoostPolicySnapshot? before, CpuBoostPolicySnapshot? applied)
    {
        if (before is not { } prior || applied is not { } written || prior.Scheme != written.Scheme || prior == written)
            return;
        if (_quickBoostWrites.TryGetValue(prior.Scheme, out var owned))
        {
            prior = prior with
            {
                AcMode = prior.AcMode == owned.Applied.AcMode ? owned.Before.AcMode : prior.AcMode,
                DcMode = prior.DcMode == owned.Applied.DcMode ? owned.Before.DcMode : prior.DcMode
            };
        }
        _quickBoostWrites[prior.Scheme] = (prior, written);
    }

    internal event Action? QuickTuningSessionChanged;

    internal (bool Active, bool ApplyOverride, FanControlMode FanMode) GetActiveGameFanOverride()
    {
        if (_exclusiveGameSession is null || !_exclusiveGameSession.IsActive || _gameModeStopping)
            return (false, false, FanControlMode.Auto);

        var activeProfile = _exclusiveGameSession.ActiveProfile;
        bool applyOverride = _quickTuningEdits.ApplyFanOverride ?? activeProfile?.ApplyFanOverride ?? false;
        FanControlMode fanMode = _quickTuningEdits.FanMode ?? activeProfile?.FanMode ?? FanControlMode.Auto;
        return (true, applyOverride, fanMode);
    }

    internal bool TryGetQuickTuningSession(out long generation, out GameProfile? profile)
    {
        generation = _exclusiveGameSession.Generation;
        profile = IsQuickTuningSessionCurrent(generation) ? _exclusiveGameSession.ActiveProfile : null;
        return profile is not null;
    }

    internal bool IsQuickTuningSessionCurrent(long generation) =>
        !_disposed && !_gameModeStopping && _exclusiveGameSession.AcceptsCommands(generation);

    internal bool IsQuickTuningSessionProcess(long generation, int pid) =>
        pid > 0 && IsQuickTuningSessionCurrent(generation) && _exclusiveGameSession.ProcessId == (uint)pid;

    internal bool CanQuickTuneCpuLimits => IsHardwareTuningEnabled;
    internal bool CanQuickTuneCpuBoost =>
        _exclusiveGameSession.CapturedGlobalConfig?.CpuBoostPolicy is not null;
    internal bool CanQuickTuneGpuPower(long generation) =>
        IsQuickTuningSessionCurrent(generation) && IsHardwareTuningEnabled &&
        GetGpuPowerLimitAvailability(ActivePowerMode) == GpuPowerLimitAvailability.Supported &&
        GetQuickTuningGpuRange() is not null;

    internal (int Minimum, int Maximum)? GetQuickTuningGpuRange() =>
        GpuPowerCapState is { } state && state.MinimumWatts <= state.MaximumWatts
            ? (state.MinimumWatts, state.MaximumWatts)
            : null;

    private int? ResolveQuickTuningInheritedGpuWatts(byte mode, Core.Configuration.ModeTuningConfig saved)
    {
        int? target = ResolveDefaultGpuPowerCapTarget(GpuModeIndex(mode), saved.GpuPowerCapWatts);
        if (GetQuickTuningGpuRange() is { } range)
        {
            int fallback = target is > 0 ? target.Value : range.Maximum;
            return PreySense.Gpu.GpuPowerCap.ClampRequestedWatts(fallback, range.Minimum, range.Maximum);
        }

        return target is > 0 ? target : null;
    }

    internal QuickTuningState? GetQuickTuningState(long generation)
    {
        if (!IsQuickTuningSessionCurrent(generation) || _activeGameTuning is not { } plan)
            return null;

        byte mode = ActivePowerMode;
        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        var saved = ProfileForMode(tuning, mode);
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(mode), out var factory);

        bool originalMode = !_quickTuningEdits.PowerMode.HasValue && mode == plan.Apply.Mode;
        var activeProfile = _exclusiveGameSession.ActiveProfile;

        bool profileCpuBoost = activeProfile?.ApplyCpuBoost ?? plan.CpuBoost.HasValue;
        bool profileCpuLimits = activeProfile?.ApplyCpuLimits ?? plan.Apply.ApplyCpuLimits;
        bool profileGpuLimits = activeProfile?.ApplyGpuLimits ?? plan.Apply.GpuPowerCapWatts.HasValue;
        bool profileProcessorPolicy = activeProfile?.ApplyCpuProcessorPolicy ?? (plan.ProcessorPolicy?.ApplyEnabled == true);

        bool applyCpuBoost = _quickTuningEdits.ApplyCpuBoost ?? profileCpuBoost;
        bool applyCpuLimits = _quickTuningEdits.ApplyCpuLimits ?? profileCpuLimits;
        bool applyGpuLimits = _quickTuningEdits.ApplyGpuLimits ?? profileGpuLimits;
        bool applyCpuProcessorPolicy = _quickTuningEdits.ApplyCpuProcessorPolicy ?? profileProcessorPolicy;

        int inheritedBoost = saved.EffectiveCpuBoostMode ?? CpuBoostModeForMode(mode);
        int inheritedPl1 = (saved.ApplyCpuLimits ? saved.CpuPl1Watts : null) ?? factory?.CpuPl1Watts ?? Pl1Watts;
        int inheritedPl2 = (saved.ApplyCpuLimits ? saved.CpuPl2Watts : null) ?? factory?.CpuPl2Watts ?? Pl2Watts;
        int inheritedTau = (saved.ApplyCpuLimits ? saved.TauSeconds : null) ?? factory?.TauSeconds ?? TauSeconds;
        int? inheritedGpu = ResolveQuickTuningInheritedGpuWatts(mode, saved);
        int? inheritedPCoreEpp = saved.ApplyCpuProcessorPolicy ? saved.CpuPCoreEpp : null;
        int? inheritedECoreEpp = saved.ApplyCpuProcessorPolicy ? saved.CpuECoreEpp : null;
        int? inheritedScheduling = saved.ApplyCpuProcessorPolicy ? saved.CpuSchedulingPolicy : null;
        int? inheritedShortScheduling = saved.ApplyCpuProcessorPolicy ? saved.CpuShortSchedulingPolicy : null;

        int cpuBoost = applyCpuBoost
            ? (_quickTuningEdits.CpuBoostMode
                ?? (originalMode ? plan.CpuBoost : null)
                ?? activeProfile?.CpuBoostMode
                ?? inheritedBoost)
            : inheritedBoost;

        int cpuPl1 = applyCpuLimits
            ? (_quickTuningEdits.CpuPl1Watts
                ?? (originalMode && plan.Apply.ApplyCpuLimits ? (int?)plan.Apply.Pl1 : null)
                ?? activeProfile?.CpuPl1Watts
                ?? inheritedPl1)
            : inheritedPl1;

        int cpuPl2 = applyCpuLimits
            ? (_quickTuningEdits.CpuPl2Watts
                ?? (originalMode && plan.Apply.ApplyCpuLimits ? (int?)plan.Apply.Pl2 : null)
                ?? activeProfile?.CpuPl2Watts
                ?? inheritedPl2)
            : inheritedPl2;

        int cpuTau = applyCpuLimits
            ? ((originalMode && plan.Apply.ApplyCpuLimits ? (int?)plan.Apply.Tau : null)
                ?? activeProfile?.TauSeconds
                ?? inheritedTau)
            : inheritedTau;

        int? gpuWatts = applyGpuLimits
            ? (_quickTuningEdits.GpuPowerLimitWatts
                ?? (originalMode && profileGpuLimits ? plan.Apply.GpuPowerCapWatts : null)
                ?? activeProfile?.GpuPowerCapWatts
                ?? inheritedGpu)
            : inheritedGpu;

        if (gpuWatts is int rawGpu && GetQuickTuningGpuRange() is { } gpuRange)
            gpuWatts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts(rawGpu, gpuRange.Minimum, gpuRange.Maximum);

        int? ResolveProcessorPolicyField(bool clearEdit, int? editValue, int? planValue, int? profileValue, int? inheritedValue)
        {
            if (!applyCpuProcessorPolicy)
                return inheritedValue;
            if (clearEdit)
                return null;
            if (editValue.HasValue)
                return editValue;
            if (originalMode && plan.ProcessorPolicy is { ApplyEnabled: true })
                return planValue;
            if (profileProcessorPolicy)
                return profileValue;
            return profileValue ?? inheritedValue;
        }

        int? cpuPCoreEpp = ResolveProcessorPolicyField(
            _quickTuningEdits.ClearCpuPCoreEpp,
            _quickTuningEdits.CpuPCoreEpp,
            plan.ProcessorPolicy?.PCoreEpp,
            activeProfile?.CpuPCoreEpp,
            inheritedPCoreEpp);
        int? cpuECoreEpp = ResolveProcessorPolicyField(
            _quickTuningEdits.ClearCpuECoreEpp,
            _quickTuningEdits.CpuECoreEpp,
            plan.ProcessorPolicy?.ECoreEpp,
            activeProfile?.CpuECoreEpp,
            inheritedECoreEpp);
        int? cpuSchedulingPolicy = ResolveProcessorPolicyField(
            _quickTuningEdits.ClearCpuSchedulingPolicy,
            _quickTuningEdits.CpuSchedulingPolicy,
            plan.ProcessorPolicy?.SchedulingPolicy,
            activeProfile?.CpuSchedulingPolicy,
            inheritedScheduling);
        int? cpuShortSchedulingPolicy = ResolveProcessorPolicyField(
            _quickTuningEdits.ClearCpuShortSchedulingPolicy,
            _quickTuningEdits.CpuShortSchedulingPolicy,
            plan.ProcessorPolicy?.ShortSchedulingPolicy,
            activeProfile?.CpuShortSchedulingPolicy,
            inheritedShortScheduling);

        bool applyFanOverride = _quickTuningEdits.ApplyFanOverride ?? activeProfile?.ApplyFanOverride ?? false;
        FanControlMode fanMode;
        if (applyFanOverride)
        {
            fanMode = _quickTuningEdits.FanMode ?? activeProfile?.FanMode ?? FanControlMode.Auto;
        }
        else
        {
            lock (_fanControlGate)
                fanMode = _runningFanProfile?.ControlMode ?? FanCurveStorage.Load(mode).ControlMode;
        }

        return new QuickTuningState(
            PowerMode: mode,
            ApplyCpuBoost: applyCpuBoost,
            CpuBoostMode: cpuBoost,
            ApplyCpuLimits: applyCpuLimits,
            CpuPl1Watts: cpuPl1,
            CpuPl2Watts: cpuPl2,
            CpuTauSeconds: cpuTau,
            ApplyGpuLimits: applyGpuLimits,
            GpuPowerLimitWatts: gpuWatts,
            ApplyFanOverride: applyFanOverride,
            FanMode: fanMode,
            ApplyCpuProcessorPolicy: applyCpuProcessorPolicy,
            CpuPCoreEpp: cpuPCoreEpp,
            CpuECoreEpp: cpuECoreEpp,
            CpuSchedulingPolicy: cpuSchedulingPolicy,
            CpuShortSchedulingPolicy: cpuShortSchedulingPolicy);
    }

    internal Task<string?> ApplyQuickTuningAsync(long generation, QuickTuningChange change) =>
        _exclusiveGameSession.ExecuteAsync<string?>(async () =>
        {
            if (!IsQuickTuningSessionCurrent(generation) || !await TryEnterModeSwitchGateAsync())
                return LocalizationService.Get("Could_not_apply");

            try
            {
                if (GetQuickTuningState(generation) is not { } current)
                    return LocalizationService.Get("Could_not_apply");

                var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;

                if (change.PowerMode is byte mode && mode != current.PowerMode)
                {
                    if (!ProfileManager.IsSupportedMode(mode))
                        return LocalizationService.Get("Invalid_power_mode");

                    bool hadApplyCpuBoost = current.ApplyCpuBoost;
                    int? overrideBoost = hadApplyCpuBoost ? current.CpuBoostMode : null;
                    bool hadApplyCpuLimits = current.ApplyCpuLimits;
                    int? overridePl1 = hadApplyCpuLimits ? current.CpuPl1Watts : null;
                    int? overridePl2 = hadApplyCpuLimits ? current.CpuPl2Watts : null;
                    bool hadApplyGpuLimits = current.ApplyGpuLimits;
                    int? overrideGpu = hadApplyGpuLimits ? current.GpuPowerLimitWatts : null;
                    bool hadApplyFanOverride = current.ApplyFanOverride;
                    FanControlMode? selectedFanMode = hadApplyFanOverride ? current.FanMode : null;
                    bool hadApplyCpuProcessorPolicy = current.ApplyCpuProcessorPolicy;
                    int? overridePCoreEpp = hadApplyCpuProcessorPolicy ? current.CpuPCoreEpp : null;
                    int? overrideECoreEpp = hadApplyCpuProcessorPolicy ? current.CpuECoreEpp : null;
                    int? overrideSchedulingPolicy = hadApplyCpuProcessorPolicy ? current.CpuSchedulingPolicy : null;
                    int? overrideShortSchedulingPolicy = hadApplyCpuProcessorPolicy ? current.CpuShortSchedulingPolicy : null;

                    var readBoost = GameBoostPolicyReader ?? WindowsCpuBoostPolicy.Read;
                    var before = IsModeCpuBoostTuningEnabled(mode) ? await Task.Run(readBoost) : null;
                    bool switched = await SwitchGameModeAsync(mode);
                    if (before is not null)
                        RecordQuickBoostWrite(before, await Task.Run(readBoost));
                    if (!switched)
                        return LocalizationService.Get("Could_not_switch_Acer_mode");

                    if (GameModeSwitcher is not null && !hadApplyCpuProcessorPolicy)
                        await ApplyCpuProcessorPolicyForModeAsync(mode);

                    // An EC mode switch reloads the mode's saved limits, boost, and fans.
                    // Non-overridden settings inherit the new mode's saved profile; active overrides stay active.
                    _quickTuningEdits = new(
                        PowerMode: mode,
                        ApplyCpuBoost: hadApplyCpuBoost,
                        CpuBoostMode: overrideBoost,
                        ApplyCpuLimits: hadApplyCpuLimits,
                        CpuPl1Watts: overridePl1,
                        CpuPl2Watts: overridePl2,
                        ApplyGpuLimits: hadApplyGpuLimits,
                        GpuPowerLimitWatts: overrideGpu,
                        ApplyFanOverride: hadApplyFanOverride,
                        FanMode: selectedFanMode,
                        ApplyCpuProcessorPolicy: hadApplyCpuProcessorPolicy,
                        CpuPCoreEpp: overridePCoreEpp,
                        ClearCpuPCoreEpp: hadApplyCpuProcessorPolicy && overridePCoreEpp is null,
                        CpuECoreEpp: overrideECoreEpp,
                        ClearCpuECoreEpp: hadApplyCpuProcessorPolicy && overrideECoreEpp is null,
                        CpuSchedulingPolicy: overrideSchedulingPolicy,
                        ClearCpuSchedulingPolicy: hadApplyCpuProcessorPolicy && overrideSchedulingPolicy is null,
                        CpuShortSchedulingPolicy: overrideShortSchedulingPolicy,
                        ClearCpuShortSchedulingPolicy: hadApplyCpuProcessorPolicy && overrideShortSchedulingPolicy is null);

                    if (!IsQuickTuningSessionCurrent(generation))
                        return LocalizationService.Get("Could_not_apply");

                    if (hadApplyFanOverride && selectedFanMode is { } overrideFan)
                        await ApplyTemporaryFanModeAsync(mode, overrideFan, CancellationToken.None);
                    else
                        await Task.Run(RestoreFanMode);

                    current = GetQuickTuningState(generation) ?? current;

                    if (hadApplyCpuLimits || hadApplyGpuLimits)
                    {
                        change = change with
                        {
                            ApplyCpuLimits = change.ApplyCpuLimits ?? (hadApplyCpuLimits ? true : null),
                            CpuPl1Watts = change.CpuPl1Watts ?? overridePl1,
                            CpuPl2Watts = change.CpuPl2Watts ?? overridePl2,
                            ApplyGpuLimits = change.ApplyGpuLimits ?? (hadApplyGpuLimits ? true : null),
                            GpuPowerLimitWatts = change.GpuPowerLimitWatts ?? overrideGpu
                        };
                    }
                    if (hadApplyCpuBoost && !change.CpuBoostMode.HasValue && change.ApplyCpuBoost != false)
                    {
                        change = change with
                        {
                            ApplyCpuBoost = true,
                            CpuBoostMode = overrideBoost
                        };
                    }
                    if (hadApplyCpuProcessorPolicy && change.ApplyCpuProcessorPolicy != false)
                    {
                        bool keepPCoreEpp = !change.ClearCpuPCoreEpp && !change.CpuPCoreEpp.HasValue;
                        bool keepECoreEpp = !change.ClearCpuECoreEpp && !change.CpuECoreEpp.HasValue;
                        bool keepScheduling = !change.ClearCpuSchedulingPolicy && !change.CpuSchedulingPolicy.HasValue;
                        bool keepShortScheduling = !change.ClearCpuShortSchedulingPolicy && !change.CpuShortSchedulingPolicy.HasValue;
                        change = change with
                        {
                            ApplyCpuProcessorPolicy = true,
                            CpuPCoreEpp = keepPCoreEpp ? overridePCoreEpp : change.CpuPCoreEpp,
                            ClearCpuPCoreEpp = keepPCoreEpp ? overridePCoreEpp is null : change.ClearCpuPCoreEpp,
                            CpuECoreEpp = keepECoreEpp ? overrideECoreEpp : change.CpuECoreEpp,
                            ClearCpuECoreEpp = keepECoreEpp ? overrideECoreEpp is null : change.ClearCpuECoreEpp,
                            CpuSchedulingPolicy = keepScheduling ? overrideSchedulingPolicy : change.CpuSchedulingPolicy,
                            ClearCpuSchedulingPolicy = keepScheduling ? overrideSchedulingPolicy is null : change.ClearCpuSchedulingPolicy,
                            CpuShortSchedulingPolicy = keepShortScheduling ? overrideShortSchedulingPolicy : change.CpuShortSchedulingPolicy,
                            ClearCpuShortSchedulingPolicy = keepShortScheduling ? overrideShortSchedulingPolicy is null : change.ClearCpuShortSchedulingPolicy
                        };
                    }
                }

                var saved = ProfileForMode(tuning, current.PowerMode);
                tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(current.PowerMode), out var factory);

                bool disablingCpu = change.ApplyCpuLimits == false;
                bool applyingCpu = !disablingCpu && (change.ApplyCpuLimits == true || change.CpuPl1Watts.HasValue || change.CpuPl2Watts.HasValue);
                int pl1 = disablingCpu
                    ? ((saved.ApplyCpuLimits ? saved.CpuPl1Watts : null) ?? factory?.CpuPl1Watts ?? current.CpuPl1Watts)
                    : (change.CpuPl1Watts ?? current.CpuPl1Watts);
                int pl2 = disablingCpu
                    ? ((saved.ApplyCpuLimits ? saved.CpuPl2Watts : null) ?? factory?.CpuPl2Watts ?? current.CpuPl2Watts)
                    : (change.CpuPl2Watts ?? current.CpuPl2Watts);
                int tau = disablingCpu
                    ? ((saved.ApplyCpuLimits ? saved.TauSeconds : null) ?? factory?.TauSeconds ?? current.CpuTauSeconds)
                    : current.CpuTauSeconds;

                int maxCpuWatts = disablingCpu ? 1000 : CpuPowerLimitConfiguration.MaxPowerLimitWatts;
                if ((disablingCpu || applyingCpu) &&
                    (!CanQuickTuneCpuLimits
                        || pl1 < CpuPowerLimitConfiguration.MinPowerLimitWatts || pl1 > maxCpuWatts
                        || pl2 < CpuPowerLimitConfiguration.MinPowerLimitWatts || pl2 > maxCpuWatts))
                    return LocalizationService.Get("CPU_limits_are_out_of_range");

                bool disablingGpu = change.ApplyGpuLimits == false;
                bool applyingGpu = !disablingGpu && (change.ApplyGpuLimits == true || change.GpuPowerLimitWatts.HasValue);
                int? targetGpu = disablingGpu
                    ? saved.GpuPowerCapWatts
                    : (change.GpuPowerLimitWatts ?? current.GpuPowerLimitWatts);

                if (applyingGpu)
                {
                    if (targetGpu is not int gpu || !CanQuickTuneGpuPower(generation) ||
                        GetQuickTuningGpuRange() is not { } range ||
                        gpu < range.Minimum || gpu > range.Maximum)
                        return LocalizationService.Get("GPU_power_limit_is_out_of_range");
                }
                else if (disablingGpu)
                {
                    if (!CanQuickTuneGpuPower(generation))
                        return LocalizationService.Get("Could_not_apply");
                    if (targetGpu is int restoredGpu &&
                        (GetQuickTuningGpuRange() is not { } range || restoredGpu < range.Minimum || restoredGpu > range.Maximum))
                        return LocalizationService.Get("GPU_power_limit_is_out_of_range");
                }

                bool disablingBoost = change.ApplyCpuBoost == false;
                bool applyingBoost = !disablingBoost && (change.ApplyCpuBoost == true || change.CpuBoostMode.HasValue);
                int? targetBoost = null;
                if (applyingBoost)
                {
                    int boost = change.CpuBoostMode ?? current.CpuBoostMode;
                    if (!CanQuickTuneCpuBoost || boost is < 0 or > 6)
                        return LocalizationService.Get("Choose_a_CPU_boost_option");
                    targetBoost = boost;
                }
                else if (disablingBoost && CanQuickTuneCpuBoost)
                {
                    int boost = saved.EffectiveCpuBoostMode ?? CpuBoostModeForMode(current.PowerMode);
                    if (boost is < 0 or > 6)
                        return LocalizationService.Get("Choose_a_CPU_boost_option");
                    targetBoost = boost;
                }

                if (change.FanMode is { } fan && !Enum.IsDefined(fan))
                    return LocalizationService.Get("Could_not_apply");

                bool disablingProcessorPolicy = change.ApplyCpuProcessorPolicy == false;
                bool hasProcessorPolicyFieldChange =
                    change.CpuPCoreEpp.HasValue || change.ClearCpuPCoreEpp ||
                    change.CpuECoreEpp.HasValue || change.ClearCpuECoreEpp ||
                    change.CpuSchedulingPolicy.HasValue || change.ClearCpuSchedulingPolicy ||
                    change.CpuShortSchedulingPolicy.HasValue || change.ClearCpuShortSchedulingPolicy;
                bool applyingProcessorPolicy = !disablingProcessorPolicy &&
                    (change.ApplyCpuProcessorPolicy == true || hasProcessorPolicyFieldChange);

                int? targetPCoreEpp = change.ClearCpuPCoreEpp ? null : (change.CpuPCoreEpp ?? current.CpuPCoreEpp);
                int? targetECoreEpp = change.ClearCpuECoreEpp ? null : (change.CpuECoreEpp ?? current.CpuECoreEpp);
                int? targetSchedulingPolicy = change.ClearCpuSchedulingPolicy ? null : (change.CpuSchedulingPolicy ?? current.CpuSchedulingPolicy);
                int? targetShortSchedulingPolicy = change.ClearCpuShortSchedulingPolicy ? null : (change.CpuShortSchedulingPolicy ?? current.CpuShortSchedulingPolicy);

                if (applyingProcessorPolicy && (
                    targetPCoreEpp is < 0 or > 100 ||
                    targetECoreEpp is < 0 or > 100 ||
                    targetSchedulingPolicy is < 0 or > 5 ||
                    targetShortSchedulingPolicy is < 0 or > 5))
                    return LocalizationService.Get("Could_not_apply");

                bool writeCpu = disablingCpu || applyingCpu;
                bool writeGpu = disablingGpu || applyingGpu;
                if (writeCpu || writeGpu)
                {
                    if (!IsQuickTuningSessionCurrent(generation))
                        return LocalizationService.Get("Could_not_apply");
                    var request = new DriverTuningRequest(
                        current.PowerMode,
                        pl1,
                        pl2,
                        tau,
                        ApplyCpuLimits: writeCpu,
                        GpuPowerCapWatts: targetGpu,
                        ManageGpuPowerCap: writeGpu,
                        AllowGpuWake: writeGpu && !IsGpuIgpuOnlyActive);
                    var result = await Task.Run(() => (DriverTuningExecutor ?? ExecuteRequestedTuning)(request));
                    if (!result.Success)
                    {
                        AppLogger.Error($"Could not apply Quick Tuning power limits: {result.Status}");
                        return LocalizationService.Get("Could_not_apply");
                    }

                    if (disablingCpu)
                        _quickTuningEdits = _quickTuningEdits with { ApplyCpuLimits = false, CpuPl1Watts = null, CpuPl2Watts = null };
                    else if (applyingCpu)
                        _quickTuningEdits = _quickTuningEdits with { ApplyCpuLimits = true, CpuPl1Watts = pl1, CpuPl2Watts = pl2 };

                    if (disablingGpu)
                        _quickTuningEdits = _quickTuningEdits with { ApplyGpuLimits = false, GpuPowerLimitWatts = null };
                    else if (applyingGpu)
                        _quickTuningEdits = _quickTuningEdits with { ApplyGpuLimits = true, GpuPowerLimitWatts = targetGpu };
                }

                if (!IsQuickTuningSessionCurrent(generation))
                    return LocalizationService.Get("Could_not_apply");

                if (targetBoost is int boostValue)
                {
                    var readBoost = GameBoostPolicyReader ?? WindowsCpuBoostPolicy.Read;
                    var before = await Task.Run(readBoost);
                    if (before is null)
                        return LocalizationService.Get("Could_not_read_the_current_CPU_boost_policy");
                    bool applied = await Task.Run(() => (CpuBoostWriter ?? PowerLimitController.SetCpuBoost)(boostValue));
                    var after = CpuBoostWriter is not null && applied
                        ? before.Value with { AcMode = (uint)boostValue, DcMode = (uint)boostValue }
                        : await Task.Run(readBoost);
                    RecordQuickBoostWrite(before, after);
                    if (!applied)
                        return LocalizationService.Get("Could_not_apply_CPU_boost");
                    CpuBoostMode = boostValue;
                    _quickTuningEdits = disablingBoost
                        ? _quickTuningEdits with { ApplyCpuBoost = false, CpuBoostMode = null }
                        : _quickTuningEdits with { ApplyCpuBoost = true, CpuBoostMode = boostValue };
                }
                else if (disablingBoost)
                {
                    _quickTuningEdits = _quickTuningEdits with { ApplyCpuBoost = false, CpuBoostMode = null };
                }

                if (applyingProcessorPolicy)
                {
                    if (!IsQuickTuningSessionCurrent(generation))
                        return LocalizationService.Get("Could_not_apply");

                    var policyRequest = new ProcessorPolicyRequest(
                        ApplyEnabled: true,
                        PCoreEpp: targetPCoreEpp,
                        ECoreEpp: targetECoreEpp,
                        SchedulingPolicy: targetSchedulingPolicy,
                        ShortSchedulingPolicy: targetShortSchedulingPolicy);
                    if ((ProcessorSchemeStore is not null || _hw is ProductionHardwareService) &&
                        !await ApplyProcessorPolicyRequestAsync(policyRequest))
                    {
                        return string.IsNullOrEmpty(DiagnosticMessage)
                            ? LocalizationService.Get("Could_not_apply")
                            : DiagnosticMessage;
                    }

                    _quickTuningEdits = _quickTuningEdits with
                    {
                        ApplyCpuProcessorPolicy = true,
                        CpuPCoreEpp = targetPCoreEpp,
                        ClearCpuPCoreEpp = targetPCoreEpp is null,
                        CpuECoreEpp = targetECoreEpp,
                        ClearCpuECoreEpp = targetECoreEpp is null,
                        CpuSchedulingPolicy = targetSchedulingPolicy,
                        ClearCpuSchedulingPolicy = targetSchedulingPolicy is null,
                        CpuShortSchedulingPolicy = targetShortSchedulingPolicy,
                        ClearCpuShortSchedulingPolicy = targetShortSchedulingPolicy is null
                    };
                }
                else if (disablingProcessorPolicy)
                {
                    if (!IsQuickTuningSessionCurrent(generation))
                        return LocalizationService.Get("Could_not_apply");

                    if (!await ApplyCpuProcessorPolicyForModeAsync(current.PowerMode))
                    {
                        return string.IsNullOrEmpty(DiagnosticMessage)
                            ? LocalizationService.Get("Could_not_apply")
                            : DiagnosticMessage;
                    }

                    _quickTuningEdits = _quickTuningEdits with
                    {
                        ApplyCpuProcessorPolicy = false,
                        CpuPCoreEpp = null,
                        ClearCpuPCoreEpp = false,
                        CpuECoreEpp = null,
                        ClearCpuECoreEpp = false,
                        CpuSchedulingPolicy = null,
                        ClearCpuSchedulingPolicy = false,
                        CpuShortSchedulingPolicy = null,
                        ClearCpuShortSchedulingPolicy = false
                    };
                }

                if (change.ApplyFanOverride == false)
                {
                    var prevEdits = _quickTuningEdits;
                    _quickTuningEdits = _quickTuningEdits with { ApplyFanOverride = false, FanMode = null };
                    await Task.Run(RestoreFanMode);
                    lock (_fanControlGate)
                    {
                        if (_fanWriteFailed)
                        {
                            _quickTuningEdits = prevEdits;
                            return LocalizationService.Get("Could_not_apply");
                        }
                    }
                }
                else if (change.ApplyFanOverride == true || change.FanMode.HasValue)
                {
                    FanControlMode targetFan = change.FanMode
                        ?? _quickTuningEdits.FanMode
                        ?? _exclusiveGameSession.ActiveProfile?.FanMode
                        ?? FanControlMode.Auto;
                    await ApplyTemporaryFanModeAsync(current.PowerMode, targetFan, CancellationToken.None);
                    _quickTuningEdits = _quickTuningEdits with { ApplyFanOverride = true, FanMode = targetFan };
                }

                _exclusiveGameSession.MarkTemporaryOverride();
                return null;
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Could not apply Quick Tuning change: {ex}");
                return LocalizationService.Get("Could_not_apply");
            }
            finally { ExitModeSwitchGate(); }
        });

    internal bool HasQuickTuningChanges(long generation, int? pendingGpuWatts)
    {
        if ((_quickTuningEdits == new QuickTuningChange() && pendingGpuWatts is null) ||
            _exclusiveGameSession.ActiveProfile is not { } active ||
            GameProfiles.FirstOrDefault(profile => profile.Id == active.Id) is not { } saved ||
            GetQuickTuningState(generation) is not { } state)
            return false;

        if (pendingGpuWatts is int watts && state.ApplyGpuLimits)
            state = state with { GpuPowerLimitWatts = watts };
        var edited = saved.Copy();
        ApplyQuickTuningState(edited, state);
        return GetSavedTuning(edited) != GetSavedTuning(saved) || edited.TauSeconds != saved.TauSeconds;

        static QuickTuningChange GetSavedTuning(GameProfile profile) => new(
            profile.PowerMode, profile.ApplyCpuBoost, profile.CpuBoostMode,
            profile.ApplyCpuLimits, profile.CpuPl1Watts, profile.CpuPl2Watts,
            profile.ApplyGpuLimits, profile.GpuPowerCapWatts,
            profile.ApplyFanOverride, profile.FanMode,
            profile.ApplyCpuProcessorPolicy, profile.CpuPCoreEpp, profile.CpuECoreEpp,
            profile.CpuSchedulingPolicy, profile.CpuShortSchedulingPolicy);
    }

    internal Task<string?> SaveQuickTuningAsync(long generation, bool? profileEnabled = null) =>
        _exclusiveGameSession.ExecuteAsync<string?>(() =>
        {
            if (!IsQuickTuningSessionCurrent(generation) || _exclusiveGameSession.ActiveProfile is not { } active ||
                GameProfiles.FirstOrDefault(profile => profile.Id == active.Id) is not { } original)
                return Task.FromResult<string?>(LocalizationService.Get("Could_not_apply"));

            var edited = original.Copy();
            edited.Enabled = profileEnabled ?? original.Enabled;
            if (edited.Enabled)
            {
                if (GetQuickTuningState(generation) is not { } current)
                    return Task.FromResult<string?>(LocalizationService.Get("Could_not_apply"));
                ApplyQuickTuningState(edited, current);
            }

            try
            {
                return Task.FromResult<string?>(SaveEditedGameProfile(original, edited, out string status) ? null : status);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Could not save Quick Tuning changes: {ex}");
                return Task.FromResult<string?>(LocalizationService.Get("Could_not_apply"));
            }
        });

    private static void ApplyQuickTuningState(GameProfile edited, QuickTuningState current)
    {
        edited.PowerMode = current.PowerMode;

        edited.ApplyCpuLimits = current.ApplyCpuLimits;
        if (current.ApplyCpuLimits)
        {
            edited.CpuPl1Watts = current.CpuPl1Watts;
            edited.CpuPl2Watts = current.CpuPl2Watts;
            edited.TauSeconds = current.CpuTauSeconds;
        }

        edited.ApplyCpuBoost = current.ApplyCpuBoost;
        if (current.ApplyCpuBoost)
            edited.CpuBoostMode = current.CpuBoostMode;

        edited.ApplyCpuProcessorPolicy = current.ApplyCpuProcessorPolicy;
        if (current.ApplyCpuProcessorPolicy)
        {
            edited.CpuPCoreEpp = current.CpuPCoreEpp;
            edited.CpuECoreEpp = current.CpuECoreEpp;
            edited.CpuSchedulingPolicy = current.CpuSchedulingPolicy;
            edited.CpuShortSchedulingPolicy = current.CpuShortSchedulingPolicy;
        }

        edited.ApplyGpuLimits = current.ApplyGpuLimits;
        if (current.ApplyGpuLimits)
            edited.GpuPowerCapWatts = current.GpuPowerLimitWatts;

        edited.ApplyFanOverride = current.ApplyFanOverride;
        if (current.ApplyFanOverride)
            edited.FanMode = current.FanMode;
    }
}
