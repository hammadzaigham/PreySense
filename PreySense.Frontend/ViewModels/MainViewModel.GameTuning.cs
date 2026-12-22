using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Games;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal readonly record struct GameTuningPlan(
        DriverTuningRequest Apply,
        DriverTuningRequest Restore,
        ProcessorPolicyRequest? ProcessorPolicy = null);
    private GameTuningPlan? _activeGameTuning;
    private byte? _gameRollbackMode;
    internal Func<byte, Task<bool>>? GameModeSwitcher { get; set; }

    // A null mode cap releases our override. Factory and vBIOS values are slider
    // defaults only and must never turn into an implicit driver write.
    private int? GameGpuCap(ModeTuningConfig saved, bool applyOverride, int? gameWatts) =>
        applyOverride && gameWatts.HasValue ? gameWatts :
        IsHardwareTuningEnabled ? saved.GpuPowerCapWatts : null;

    internal DriverTuningRequest GameResumePowerLimits(QuickTuningState current, ModeTuningConfig saved) =>
        new(current.PowerMode, current.CpuPl1Watts, current.CpuPl2Watts, current.CpuTauSeconds,
            ApplyCpuLimits: current.ApplyCpuLimits || (IsHardwareTuningEnabled && saved.ApplyCpuLimits),
            GpuPowerCapWatts: GameGpuCap(saved, current.ApplyGpuLimits, current.GpuPowerLimitWatts),
            ManageGpuPowerCap: true);

    internal int? GetGameGpuCapTarget(GameProfile game)
    {
        int index = GpuModeIndex(game.PowerMode);
        var saved = SavedTuningMode(index);
        return ResolveDefaultGpuPowerCapTarget(index, GameGpuCap(saved, game.ApplyGpuLimits, game.GpuPowerCapWatts));
    }

    internal static (int? Pl1, int? Pl2, int? Tau) InheritedCpuLimits(ModeTuningConfig saved, ModeTuningConfig? factory) =>
        ((saved.ApplyCpuLimits ? saved.CpuPl1Watts : null) ?? factory?.CpuPl1Watts,
         (saved.ApplyCpuLimits ? saved.CpuPl2Watts : null) ?? factory?.CpuPl2Watts,
         (saved.ApplyCpuLimits ? saved.TauSeconds : null) ?? factory?.TauSeconds);

    internal bool TryCreateGameTuningPlan(GameProfile game, out GameTuningPlan plan, out string status)
    {
        plan = default;
        status = "";
        if (!IsModeAvailable(game.PowerMode)) { status = LocalizationService.Get("Invalid_power_mode"); return false; }
        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        bool applyCpu = game.ApplyCpuLimits;
        bool applyGpu = game.ApplyGpuLimits;
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(game.PowerMode), out var factory);
        if ((applyCpu || applyGpu) && (!IsHardwareTuningEnabled || !tuning.HasFactoryDefaults || factory is null))
        { status = LocalizationService.Get("Tuning_is_unavailable_until_factory_defaults_are_ready"); return false; }
        factory ??= new();
        var saved = ProfileForMode(tuning, game.PowerMode);
        int? gpuCap = GameGpuCap(saved, applyGpu, game.GpuPowerCapWatts);
        if (applyCpu && (
            game.CpuPl1Watts is not (>= CpuPowerLimitConfiguration.MinPowerLimitWatts and <= CpuPowerLimitConfiguration.MaxPowerLimitWatts) ||
            game.CpuPl2Watts is not (>= CpuPowerLimitConfiguration.MinPowerLimitWatts and <= CpuPowerLimitConfiguration.MaxPowerLimitWatts) ||
            game.TauSeconds is not (>= 0 and <= 449)))
        { status = LocalizationService.Get("CPU_limits_are_out_of_range"); return false; }
        if (game.ApplyCpuBoost && game.CpuBoostMode is < 0 or > 6)
        { status = LocalizationService.Get("Could_not_apply"); return false; }
        if (game.ApplyCpuProcessorPolicy && (
            game.CpuPCoreMaxFrequencyMhz is < 0 or > 10000 ||
            game.CpuECoreMaxFrequencyMhz is < 0 or > 10000))
        { status = LocalizationService.Get("Could_not_apply"); return false; }
        if (gpuCap is < 5 or > 999)
        { status = LocalizationService.Get("GPU_power_limit_is_out_of_range"); return false; }
        bool restoreCpu = applyCpu || saved.ApplyCpuLimits;
        var inherited = InheritedCpuLimits(saved, factory);
        int pl1 = inherited.Pl1 ?? 0, pl2 = inherited.Pl2 ?? 0, tau = inherited.Tau ?? 0;
        if (restoreCpu && (pl1 is < 5 or > 1000 || pl2 is < 5 or > 1000 || tau is < 0 or > 449))
        { status = LocalizationService.Get("The_saved_CPU_profile_cannot_be_restored"); return false; }
        ProcessorPolicyRequest? processorPolicy = game.ApplyCpuProcessorPolicy || game.ApplyCpuBoost
            ? BuildProcessorPolicyRequest(game, saved, includeBoost: CpuBoostWriter is null)
            : null;
        if (processorPolicy is
            {
                PCoreMaxFrequencyMhz: < 0 or > 10000
            } || processorPolicy is
            {
                ECoreMaxFrequencyMhz: < 0 or > 10000
            } || processorPolicy is
            {
                BoostMode: < 0 or > 6
            })
        { status = LocalizationService.Get("Could_not_apply"); return false; }
        plan = new(new(game.PowerMode, game.CpuPl1Watts ?? 0, game.CpuPl2Watts ?? 0, game.TauSeconds ?? 0,
                ApplyCpuLimits: applyCpu,
                GpuPowerCapWatts: gpuCap, ManageGpuPowerCap: true, AllowGpuWake: applyGpu && game.GpuPowerCapWatts.HasValue),
            new(game.PowerMode, pl1, pl2, tau, ApplyCpuLimits: restoreCpu,
                GpuPowerCapWatts: GameGpuCap(saved, false, null),
                ManageGpuPowerCap: true),
            processorPolicy);
        return true;
    }

    internal static ProcessorPolicyRequest BuildProcessorPolicyRequest(
        GameProfile game, ModeTuningConfig? modeProfile = null, bool includeBoost = true) =>
        ResolveGameProcessorPolicy(game.ApplyCpuProcessorPolicy, game.CpuPCoreMaxFrequencyMhz,
            game.CpuECoreMaxFrequencyMhz, game.ApplyCpuBoost ? game.CpuBoostMode : null, modeProfile, includeBoost);

    private static ProcessorPolicyRequest ResolveGameProcessorPolicy(bool applyFrequency, int? pCore, int? eCore,
        int? boostOverride, ModeTuningConfig? modeProfile, bool includeBoost)
    {
        bool inheritMode = modeProfile is { ApplyCpuProcessorPolicy: true };
        int? modeBoost = includeBoost && modeProfile is { ApplyCpuBoost: true }
            ? modeProfile.EffectiveCpuBoostMode
            : null;
        int? boost = includeBoost ? boostOverride ?? modeBoost : null;
        return new(
            ApplyEnabled: applyFrequency || inheritMode || boost.HasValue,
            PCoreMaxFrequencyMhz: (applyFrequency ? pCore : null)
                ?? (inheritMode ? modeProfile!.CpuPCoreMaxFrequencyMhz : null),
            ECoreMaxFrequencyMhz: (applyFrequency ? eCore : null)
                ?? (inheritMode ? modeProfile!.CpuECoreMaxFrequencyMhz : null),
            BoostMode: boost);
    }

    private async Task<bool> ApplyGameProcessorPolicyAsync(GameTuningPlan plan, byte mode)
    {
        if (plan.ProcessorPolicy is { ApplyEnabled: true } gamePolicy)
        {
            if (ProcessorSchemeStore is null && _hw is not ProductionHardwareService)
                return true;

            return await ApplyProcessorPolicyRequestAsync(gamePolicy);
        }

        return await ApplyCpuProcessorPolicyForModeAsync(mode);
    }

    private Task<bool> SwitchGameModeAsync(byte mode, bool restoring = false, bool restoreFanProfile = true,
        bool manageGpuPowerCap = true, bool applySavedCpuLimits = true) =>
        GameModeSwitcher?.Invoke(mode) ?? ApplyModeSwitchCoreAsync(mode, applyCpuBoost: !restoring,
            applyProcessorPolicy: false, restoreFanProfile: restoreFanProfile, manageGpuPowerCap: manageGpuPowerCap,
            applySavedCpuLimits: applySavedCpuLimits);

    internal DriverTuningResult ExecuteGameTuningPlan(GameTuningPlan plan) =>
        ExecuteRequestedTuning(plan.Apply);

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
            _activeGameTuning = plan;
            _gameRollbackMode = originalMode;
            changedMode = true;
            if (!await SwitchGameModeAsync(game.PowerMode, restoreFanProfile: !_exclusiveGameSession.IsActive,
                manageGpuPowerCap: false, applySavedCpuLimits: !plan.Apply.ApplyCpuLimits))
                throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage) ? LocalizationService.Get("Could_not_switch_Acer_mode") : DiagnosticMessage);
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
            if (_exclusiveGameSession.IsActive)
            {
                GameModeStatus = failure;
                return false;
            }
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

    internal DriverTuningResult RestoreGameTuningPlan(GameTuningPlan plan)
    {
        try
        {
            return ExecuteRequestedTuning(plan.Restore);
        }
        catch (Exception ex)
        {
            return new(false, ex.Message);
        }
    }

    private async Task<bool> RestoreActiveGameTuningAsync(byte finalMode, GlobalTuningSnapshot? snapshot = null)
    {
        if (_activeGameTuning is not { } plan) return true;
        if (!IsModeAvailable(plan.Restore.Mode))
            plan = plan with { Restore = plan.Restore with { ApplyCpuLimits = false, GpuPowerCapWatts = null } };
        if (snapshot is not null)
            plan = plan with { Restore = plan.Restore with { ManageGpuPowerCap = false } };
        var cleanup = await Task.Run(() => RestoreGameTuningPlan(plan));
        bool modeRestored;
        try { modeRestored = await SwitchGameModeAsync(finalMode, restoring: true, restoreFanProfile: snapshot is null,
            manageGpuPowerCap: snapshot is null); }
        catch (Exception ex) { GameModeStatus = ex.Message; return false; }
        bool processorPolicyRestored = modeRestored && await ApplyCpuProcessorPolicyForModeAsync(finalMode);
        if (cleanup.Success && modeRestored && processorPolicyRestored)
        {
            _activeGameTuning = null;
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
