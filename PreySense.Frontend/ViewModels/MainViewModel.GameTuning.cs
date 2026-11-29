using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal readonly record struct GameTuningPlan(DriverTuningRequest Apply, DriverTuningRequest Restore, int? CpuBoost);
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
        if (!ProfileManager.IsSupportedMode(game.PowerMode)) { status = "Invalid power mode."; return false; }
        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        bool applyCpu = tuning.EnableCpuPowerLimitControl && game.ApplyCpuLimits;
        bool applyGpu = tuning.EnableGpuPowerLimitControl && game.ApplyGpuLimits;
        int? gpuCap = applyGpu ? game.GpuPowerCapWatts : null;
        bool applyBoost = tuning.EnableCpuBoostTuningControl && game.ApplyCpuBoost;
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(game.PowerMode), out var factory);
        if ((applyCpu || applyGpu) && (!IsHardwareTuningEnabled || !tuning.HasFactoryDefaults || factory is null))
        { status = "Tuning is unavailable until factory defaults are ready."; return false; }
        factory ??= new();
        var saved = ProfileForMode(tuning, game.PowerMode);
        if (applyCpu && (
            game.CpuPl1Watts is not (>= 5 and <= 300) || game.CpuPl2Watts is not (>= 5 and <= 300) ||
            game.CpuPl2Watts < game.CpuPl1Watts || game.TauSeconds is not (>= 0 and <= 449)))
        { status = "CPU limits are out of range."; return false; }
        if (applyBoost && game.CpuBoostMode is < 0 or > 6)
        { status = "Choose a CPU boost option."; return false; }
        if (gpuCap is < 5 or > 999)
        { status = "GPU power limit is out of range."; return false; }
        bool restoreCpu = applyCpu || (tuning.EnableCpuPowerLimitControl && saved.ApplyCpuLimits);
        int pl1 = (saved.ApplyCpuLimits ? saved.CpuPl1Watts ?? factory.CpuPl1Watts : factory.CpuPl1Watts) ?? 0;
        int pl2 = (saved.ApplyCpuLimits ? saved.CpuPl2Watts ?? factory.CpuPl2Watts : factory.CpuPl2Watts) ?? 0;
        int tau = (saved.ApplyCpuLimits ? saved.TauSeconds ?? factory.TauSeconds : factory.TauSeconds) ?? 0;
        if (restoreCpu && (pl1 is < 5 or > 300 || pl2 < pl1 || pl2 > 300 || tau is < 0 or > 449))
        { status = "The saved CPU profile cannot be restored."; return false; }
        plan = new(new(game.PowerMode, game.CpuPl1Watts ?? 0, game.CpuPl2Watts ?? 0, game.TauSeconds ?? 0,
                ApplyCpuLimits: applyCpu,
                GpuPowerCapWatts: gpuCap, ManageGpuPowerCap: tuning.EnableGpuPowerLimitControl),
            new(game.PowerMode, pl1, pl2, tau, ApplyCpuLimits: restoreCpu,
                GpuPowerCapWatts: tuning.EnableGpuPowerLimitControl ? saved.GpuPowerCapWatts : null,
                ManageGpuPowerCap: tuning.EnableGpuPowerLimitControl),
            applyBoost ? game.CpuBoostMode ?? CpuBoostModeForMode(game.PowerMode) : null);
        return true;
    }

    private Task<bool> SwitchGameModeAsync(byte mode) => GameModeSwitcher?.Invoke(mode) ?? ApplyModeSwitchCoreAsync(mode);

    internal DriverTuningResult ExecuteGameTuningPlan(GameTuningPlan plan)
    {
        var applied = ExecuteRequestedTuning(plan.Apply);
        if (!applied.Success) return applied;
        if (plan.CpuBoost is int boost && !(CpuBoostWriter ?? PowerLimitController.SetCpuBoost)(boost))
            return new(false, "Could not apply CPU boost.");
        return new(true, "Applied and read back successfully.");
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
                _gameModeSession.End(originalMode);
                originalMode = restore;
            }
            var boostBefore = plan.CpuBoost.HasValue ? await Task.Run(GameBoostPolicyReader ?? WindowsCpuBoostPolicy.Read) : null;
            if (plan.CpuBoost.HasValue && boostBefore == null)
            { GameModeStatus = "Could not read the current CPU boost policy."; return false; }
            _activeGameTuning = plan;
            _gameBoostBefore = boostBefore;
            _gameRollbackMode = originalMode;
            changedMode = true;
            if (!await SwitchGameModeAsync(game.PowerMode))
                throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage) ? "Could not switch Acer mode." : DiagnosticMessage);
            var result = await Task.Run(() => ExecuteGameTuningPlan(plan));
            if (!result.Success) throw new InvalidOperationException(result.Status);
            _gameModeSession.Begin(originalMode, game.PowerMode);
            return true;
        }
        catch (Exception ex)
        {
            string failure = ex.Message;
            bool hadTuning = _activeGameTuning.HasValue;
            bool cleaned = await RestoreActiveGameTuningAsync(originalMode);
            if (changedMode && !hadTuning) cleaned &= await SwitchGameModeAsync(originalMode);
            GameModeStatus = cleaned ? failure : failure + " Previous game settings could not be fully restored.";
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
                errors.Add("Could not restore the previous CPU boost policy.");
        }
        catch (Exception ex) { errors.Add(ex.Message); }
        return new(errors.Count == 0, string.Join(" ", errors));
    }

    private async Task<bool> RestoreActiveGameTuningAsync(byte finalMode)
    {
        if (_activeGameTuning is not { } plan) return true;
        var cleanup = await Task.Run(() => RestoreGameTuningPlan(plan, _gameBoostBefore));
        bool modeRestored;
        try { modeRestored = await SwitchGameModeAsync(finalMode); }
        catch (Exception ex) { GameModeStatus = ex.Message; return false; }
        if (cleanup.Success && modeRestored)
        {
            _activeGameTuning = null; _gameBoostBefore = null;
            _gameRollbackMode = null;
            return true;
        }
        GameModeStatus = cleanup.Success ? "Could not restore the previous power mode." : cleanup.Status;
        return false;
    }

    private byte GameRestoreMode(byte current) => _gameModeSession.RestoreMode(current)
        ?? (_activeGameTuning is { } active && current == active.Apply.Mode ? _gameRollbackMode ?? current : current);
}
