using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal readonly record struct GameTuningPlan(
        DriverTuningRequest Apply,
        DriverTuningRequest Restore,
        int? CpuBoost,
        ProcessorPolicyRequest? ProcessorPolicy = null);
    private GameTuningPlan? _activeGameTuning;
    private CpuBoostPolicySnapshot? _gameBoostBefore;
    private byte? _gameRollbackMode;
    internal Func<CpuBoostPolicySnapshot?>? GameBoostPolicyReader { get; set; }
    internal Func<CpuBoostPolicySnapshot, bool>? GameBoostPolicyRestorer { get; set; }
    internal Func<byte, Task<bool>>? GameModeSwitcher { get; set; }

    internal int? GetGameGpuCapTarget(GameProfile game) =>
        ResolveDefaultGpuPowerCapTarget(GpuModeIndex(game.PowerMode), game.GpuPowerCapWatts);

    internal bool TryCreateGameTuningPlan(GameProfile game, out GameTuningPlan plan, out string status)
    {
        plan = default;
        status = "";
        if (!IsModeAvailable(game.PowerMode)) { status = LocalizationService.Get("Invalid_power_mode"); return false; }
        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        bool applyCpu = game.ApplyCpuLimits;
        bool applyGpu = game.ApplyGpuLimits;
        int? gpuCap = applyGpu ? game.GpuPowerCapWatts : null;
        bool applyBoost = game.ApplyCpuBoost;
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(game.PowerMode), out var factory);
        if ((applyCpu || applyGpu) && (!IsHardwareTuningEnabled || !tuning.HasFactoryDefaults || factory is null))
        { status = LocalizationService.Get("Tuning_is_unavailable_until_factory_defaults_are_ready"); return false; }
        factory ??= new();
        var saved = ProfileForMode(tuning, game.PowerMode);
        if (applyCpu && (
            game.CpuPl1Watts is not (>= CpuPowerLimitConfiguration.MinPowerLimitWatts and <= CpuPowerLimitConfiguration.MaxPowerLimitWatts) ||
            game.CpuPl2Watts is not (>= CpuPowerLimitConfiguration.MinPowerLimitWatts and <= CpuPowerLimitConfiguration.MaxPowerLimitWatts) ||
            game.TauSeconds is not (>= 0 and <= 449)))
        { status = LocalizationService.Get("CPU_limits_are_out_of_range"); return false; }
        if (applyBoost && game.CpuBoostMode is < 0 or > 6)
        { status = LocalizationService.Get("Choose_a_CPU_boost_option"); return false; }
        if (game.ApplyCpuProcessorPolicy && (
            game.CpuPCoreEpp is < 0 or > 100 ||
            game.CpuECoreEpp is < 0 or > 100 ||
            game.CpuSchedulingPolicy is < 0 or > 5 ||
            game.CpuShortSchedulingPolicy is < 0 or > 5))
        { status = LocalizationService.Get("Could_not_apply"); return false; }
        if (gpuCap is < 5 or > 999)
        { status = LocalizationService.Get("GPU_power_limit_is_out_of_range"); return false; }
        bool restoreCpu = applyCpu || saved.ApplyCpuLimits;
        int pl1 = (saved.ApplyCpuLimits ? saved.CpuPl1Watts ?? factory.CpuPl1Watts : factory.CpuPl1Watts) ?? 0;
        int pl2 = (saved.ApplyCpuLimits ? saved.CpuPl2Watts ?? factory.CpuPl2Watts : factory.CpuPl2Watts) ?? 0;
        int tau = (saved.ApplyCpuLimits ? saved.TauSeconds ?? factory.TauSeconds : factory.TauSeconds) ?? 0;
        if (restoreCpu && (pl1 is < 5 or > 1000 || pl2 is < 5 or > 1000 || tau is < 0 or > 449))
        { status = LocalizationService.Get("The_saved_CPU_profile_cannot_be_restored"); return false; }
        ProcessorPolicyRequest? processorPolicy = game.ApplyCpuProcessorPolicy
            ? BuildProcessorPolicyRequest(game, saved)
            : null;
        if (processorPolicy is
            {
                PCoreMaxFrequencyMhz: < 0 or > 10000
            } || processorPolicy is
            {
                ECoreMaxFrequencyMhz: < 0 or > 10000
            } || processorPolicy is
            {
                PCoreEpp: < 0 or > 100
            } || processorPolicy is
            {
                ECoreEpp: < 0 or > 100
            } || processorPolicy is
            {
                SchedulingPolicy: < 0 or > 5
            } || processorPolicy is
            {
                ShortSchedulingPolicy: < 0 or > 5
            })
        { status = LocalizationService.Get("Could_not_apply"); return false; }
        plan = new(new(game.PowerMode, game.CpuPl1Watts ?? 0, game.CpuPl2Watts ?? 0, game.TauSeconds ?? 0,
                ApplyCpuLimits: applyCpu,
                GpuPowerCapWatts: gpuCap, ManageGpuPowerCap: true, AllowGpuWake: gpuCap.HasValue),
            new(game.PowerMode, pl1, pl2, tau, ApplyCpuLimits: restoreCpu,
                GpuPowerCapWatts: saved.GpuPowerCapWatts,
                ManageGpuPowerCap: true),
            applyBoost ? game.CpuBoostMode ?? CpuBoostModeForMode(game.PowerMode) : null,
            processorPolicy);
        return true;
    }

    internal static ProcessorPolicyRequest BuildProcessorPolicyRequest(GameProfile game, ModeTuningConfig? modeProfile = null)
    {
        bool inheritMode = modeProfile is { ApplyCpuProcessorPolicy: true };
        return new(
            ApplyEnabled: game.ApplyCpuProcessorPolicy,
            PCoreMaxFrequencyMhz: inheritMode ? modeProfile!.CpuPCoreMaxFrequencyMhz : null,
            ECoreMaxFrequencyMhz: inheritMode ? modeProfile!.CpuECoreMaxFrequencyMhz : null,
            PCoreEpp: game.CpuPCoreEpp ?? (inheritMode ? modeProfile!.CpuPCoreEpp : null),
            ECoreEpp: game.CpuECoreEpp ?? (inheritMode ? modeProfile!.CpuECoreEpp : null),
            SchedulingPolicy: game.CpuSchedulingPolicy ?? (inheritMode ? modeProfile!.CpuSchedulingPolicy : null),
            ShortSchedulingPolicy: game.CpuShortSchedulingPolicy ?? (inheritMode ? modeProfile!.CpuShortSchedulingPolicy : null));
    }

    private async Task<bool> ApplyGameProcessorPolicyAsync(GameTuningPlan plan, byte mode)
    {
        if (plan.ProcessorPolicy is { ApplyEnabled: true } gamePolicy)
        {
            if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
                return true;

            return await ApplyProcessorPolicyRequestAsync(gamePolicy);
        }

        if (GameModeSwitcher is not null)
            return await ApplyCpuProcessorPolicyForModeAsync(mode);
        return true;
    }

    private Task<bool> SwitchGameModeAsync(byte mode, bool restoring = false, bool explicitBoost = false) =>
        GameModeSwitcher?.Invoke(mode) ?? ApplyModeSwitchCoreAsync(mode, applyCpuBoost: !restoring && !explicitBoost);

    internal DriverTuningResult ExecuteGameTuningPlan(GameTuningPlan plan)
    {
        var applied = ExecuteRequestedTuning(plan.Apply);
        if (!applied.Success) return applied;
        if (plan.CpuBoost is int boost && !(CpuBoostWriter ?? PowerLimitController.SetCpuBoost)(boost))
            return new(false, LocalizationService.Get("Could_not_apply_CPU_boost"));
        return new(true, LocalizationService.Get("Applied_and_read_back_successfully"));
    }

    internal async Task<bool> ApplyGameProfileWithOverridesAsync(GameProfile game)
    {
        game = game.Copy(); // Do not let an open editor change an in-flight request.
        if (!TryCreateGameTuningPlan(game, out var plan, out string status))
        { GameModeStatus = status; return false; }
        if (!await TryEnterModeSwitchGateAsync()) return false;
        byte originalMode = PeekPendingOrActiveMode();
        bool changedMode = false;
        try
        {
            if (_disposed || _gameModeStopping) return false;
            if (_activeGameTuning.HasValue)
            {
                // Retry a pending cleanup, including same-game resume callbacks, before
                // taking another snapshot. Never replace the only pre-game state.
                byte restore = GameRestoreMode(originalMode);
                if (!await RestoreActiveGameTuningAsync(restore)) return false;
                GameModeSession.End(originalMode);
                originalMode = restore;
            }
            var boostBefore = plan.CpuBoost.HasValue ? await Task.Run(GameBoostPolicyReader ?? WindowsCpuBoostPolicy.Read) : null;
            if (plan.CpuBoost.HasValue && boostBefore == null)
            { GameModeStatus = LocalizationService.Get("Could_not_read_the_current_CPU_boost_policy"); return false; }
            _activeGameTuning = plan;
            _gameBoostBefore = boostBefore;
            _gameRollbackMode = originalMode;
            changedMode = true;
            var readBoost = GameBoostPolicyReader ?? WindowsCpuBoostPolicy.Read;
            var modeBoostBefore = !plan.CpuBoost.HasValue && IsModeCpuBoostTuningEnabled(game.PowerMode)
                ? await Task.Run(readBoost) : null;
            if (!await SwitchGameModeAsync(game.PowerMode, explicitBoost: plan.CpuBoost.HasValue))
                throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage) ? LocalizationService.Get("Could_not_switch_Acer_mode") : DiagnosticMessage);
            if (modeBoostBefore is not null)
            {
                var appliedModeBoost = await Task.Run(readBoost);
                if (appliedModeBoost is { } written && written.Scheme == modeBoostBefore.Value.Scheme && written != modeBoostBefore.Value)
                    _gameModeBoostWrite = (modeBoostBefore.Value, written);
            }
            var result = await Task.Run(() => ExecuteGameTuningPlan(plan));
            if (!result.Success) throw new InvalidOperationException(result.Status);
            if (!await ApplyGameProcessorPolicyAsync(plan, game.PowerMode))
                throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage)
                    ? LocalizationService.Get("Could_not_apply")
                    : DiagnosticMessage);
            GameModeSession.Begin(originalMode, game.PowerMode);
            return true;
        }
        catch (Exception ex)
        {
            string failure = ex.Message;
            bool hadTuning = _activeGameTuning.HasValue;
            bool cleaned = await RestoreActiveGameTuningAsync(originalMode);
            if (changedMode && !hadTuning)
            {
                cleaned &= await SwitchGameModeAsync(originalMode, restoring: true);
                if (cleaned)
                    cleaned &= await ApplyCpuProcessorPolicyForModeAsync(originalMode);
            }
            GameModeStatus = cleaned
                ? failure
                : failure + " " + LocalizationService.Get("Previous_game_settings_could_not_be_fully_restored");
            return false;
        }
        finally { ExitModeSwitchGate(); }
    }

    internal DriverTuningResult RestoreGameTuningPlan(GameTuningPlan plan, CpuBoostPolicySnapshot? boost)
    {
        var errors = new List<string>();
        try
        {
            var cpu = ExecuteRequestedTuning(plan.Restore);
            if (!cpu.Success) errors.Add(cpu.Status);
        }
        catch (Exception ex) { errors.Add(ex.Message); }
        try
        {
            if (plan.CpuBoost is int appliedBoost && boost is { } previous && !(GameBoostPolicyRestorer ?? (snapshot => WindowsCpuBoostPolicy.RestoreTemporary(snapshot, appliedBoost)))(previous))
                errors.Add(LocalizationService.Get("Could_not_restore_the_previous_CPU_boost_policy"));
        }
        catch (Exception ex) { errors.Add(ex.Message); }
        return new(errors.Count == 0, string.Join(" ", errors));
    }

    private (CpuBoostPolicySnapshot Before, CpuBoostPolicySnapshot Applied)? _gameModeBoostWrite;

    private async Task<bool> RestoreActiveGameTuningAsync(byte finalMode)
    {
        if (_activeGameTuning is not { } plan) return true;
        if (!IsModeAvailable(plan.Restore.Mode))
            plan = plan with { Restore = plan.Restore with { ApplyCpuLimits = false, GpuPowerCapWatts = null } };
        var cleanup = await Task.Run(() => RestoreGameTuningPlan(plan, _gameBoostBefore));
        if (_gameModeBoostWrite is { } modeBoost)
        {
            if (!await Task.Run(() => GameBoostPolicyRestorer?.Invoke(modeBoost.Before) ??
                WindowsCpuBoostPolicy.RestoreTemporary(modeBoost.Before, modeBoost.Applied)))
            {
                GameModeStatus = LocalizationService.Get("Could_not_restore_the_previous_CPU_boost_policy");
                return false;
            }
            _gameModeBoostWrite = null;
        }
        bool modeRestored;
        try { modeRestored = await SwitchGameModeAsync(finalMode, restoring: true); }
        catch (Exception ex) { GameModeStatus = ex.Message; return false; }
        bool processorPolicyRestored = modeRestored && await ApplyCpuProcessorPolicyForModeAsync(finalMode);
        if (cleanup.Success && modeRestored && processorPolicyRestored)
        {
            _activeGameTuning = null; _gameBoostBefore = null;
            _gameRollbackMode = null;
            return true;
        }
        GameModeStatus = !cleanup.Success
            ? cleanup.Status
            : !modeRestored
                ? LocalizationService.Get("Could_not_restore_the_previous_power_mode")
                : (string.IsNullOrEmpty(DiagnosticMessage) ? LocalizationService.Get("Could_not_apply") : DiagnosticMessage);
        return false;
    }

    private byte GameRestoreMode(byte current) => GameModeSession.RestoreMode(current)
        ?? (_activeGameTuning is { } active && current == active.Apply.Mode ? _gameRollbackMode ?? current : current);
}
