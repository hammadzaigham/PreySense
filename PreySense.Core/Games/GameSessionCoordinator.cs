using System;
using System.IO;
using PreySense.Mode;

namespace PreySense.Core.Games;

public enum GameSessionPhase { Idle, Activating, Active, Restoring, RecoveryRequired }

/// <summary>
/// Snapshot of the global tuning, power mode, and fan state captured before an exclusive gaming session starts.
/// </summary>
public sealed record GlobalTuningSnapshot
{
    public byte PowerMode { get; init; } = 0x01;
    public int CpuPl1Watts { get; init; }
    public int CpuPl2Watts { get; init; }
    public int CpuTauSeconds { get; init; }
    public int CpuBoostMode { get; init; } = 1;
    public CpuBoostPolicySnapshot? CpuBoostPolicy { get; init; }
    public int? GpuPowerLimitWatts { get; init; }
    public FanControlMode FanMode { get; init; } = FanControlMode.Auto;
    public int ManualCpuFanBoostPercent { get; init; } = 0;
    public int ManualGpuFanBoostPercent { get; init; } = 0;
    public bool FanCustomUseSlider { get; init; }
}

/// <summary>
/// Tracks the single active exclusive gaming session, its PID-reuse guard metadata,
/// the captured global configuration, and whether temporary manual overrides were applied.
/// </summary>
public sealed class GameSessionCoordinator
{
    private readonly object _gate = new();
    private readonly SemaphoreSlim _commands = new(1, 1);
    private GameSessionPhase _phase;
    private long _generation;
    private bool _endRequested;

    public event EventHandler<bool>? SessionActiveChanged;

    public GameModeSession Mode { get; } = new();

    public GameSessionPhase Phase
    {
        get { lock (_gate) return _phase; }
    }

    public long Generation
    {
        get { lock (_gate) return _generation; }
    }

    public async Task<T> ExecuteAsync<T>(Func<Task<T>> command, CancellationToken cancellationToken = default)
    {
        await _commands.WaitAsync(cancellationToken);
        try { return await command(); }
        finally { _commands.Release(); }
    }

    public async Task<bool> RestoreAsync(Func<Task<bool>> restore, bool endSession)
    {
        if (!IsActive)
            return true;
        lock (_gate)
        {
            _endRequested |= endSession;
            _phase = GameSessionPhase.Restoring;
        }
        bool restored = false;
        try
        {
            restored = await restore();
            return restored;
        }
        finally
        {
            lock (_gate)
            {
                if (restored && _endRequested)
                    End();
                else
                    _phase = restored ? GameSessionPhase.Active : GameSessionPhase.RecoveryRequired;
            }
            if (!restored)
                AppLogger.Warn("Game session restoration failed; recovery required.");
        }
    }

    public void CompleteActivation()
    {
        lock (_gate) _phase = GameSessionPhase.Active;
    }

    public bool AcceptsCommands(long generation)
    {
        lock (_gate)
            return _generation == generation && _phase == GameSessionPhase.Active && !_endRequested;
    }

    public void RequestEnd()
    {
        lock (_gate)
            if (_activeProfile is not null)
                _endRequested = true;
    }

    private GameProfile? _activeProfile;
    private uint _processId;
    private DateTime? _processStartTimeUtc;
    private string? _processName;
    private string? _executablePath;
    private GlobalTuningSnapshot? _capturedGlobalConfig;
    private bool _hasTemporaryOverrides;

    public bool IsActive
    {
        get { lock (_gate) return _activeProfile != null; }
    }

    public GameProfile? ActiveProfile
    {
        get { lock (_gate) return _activeProfile?.Copy(); }
    }

    public uint ProcessId
    {
        get { lock (_gate) return _processId; }
    }

    public DateTime? ProcessStartTimeUtc
    {
        get { lock (_gate) return _processStartTimeUtc; }
    }

    public string? ProcessName
    {
        get { lock (_gate) return _processName; }
    }

    public string? ExecutablePath
    {
        get { lock (_gate) return _executablePath; }
    }

    public GlobalTuningSnapshot? CapturedGlobalConfig
    {
        get { lock (_gate) return _capturedGlobalConfig; }
    }

    public bool HasTemporaryOverrides
    {
        get { lock (_gate) return _hasTemporaryOverrides; }
    }

    /// <summary>
    /// Atomically claims the exclusive gaming session if idle.
    /// Returns false if a session is already active.
    /// </summary>
    public bool TryBegin(
        GameProfile profile,
        uint processId,
        DateTime? processStartTimeUtc,
        string? executablePath,
        GlobalTuningSnapshot? capturedGlobalConfig)
    {
        ArgumentNullException.ThrowIfNull(profile);

        bool begun;
        lock (_gate)
        {
            if (_activeProfile != null)
                return false;

            _activeProfile = profile.Copy();
            ++_generation;
            _phase = GameSessionPhase.Activating;
            _processId = processId;
            _processStartTimeUtc = processStartTimeUtc;
            _executablePath = executablePath;
            _processName = !string.IsNullOrWhiteSpace(executablePath)
                ? Path.GetFileName(executablePath)
                : (!string.IsNullOrWhiteSpace(profile.ExeName) ? profile.ExeName : profile.DisplayName);
            _capturedGlobalConfig = capturedGlobalConfig;
            _hasTemporaryOverrides = false;
            begun = true;
        }

        if (begun)
        {
            AppLogger.Info($"Game session started: {profile.DisplayName} (PID {processId}).");
            SessionActiveChanged?.Invoke(this, true);
        }
        return begun;
    }

    public bool TryHandoff(uint previousProcessId, uint processId, DateTime? startTimeUtc, string? executablePath)
    {
        lock (_gate)
        {
            if (_phase != GameSessionPhase.Active || _processId != previousProcessId)
                return false;
            _processId = processId;
            _processStartTimeUtc = startTimeUtc;
            _executablePath = executablePath;
            if (!string.IsNullOrWhiteSpace(executablePath))
                _processName = Path.GetFileName(executablePath);
            return true;
        }
    }

    public void MarkTemporaryOverride()
    {
        lock (_gate)
        {
            if (_activeProfile != null)
                _hasTemporaryOverrides = true;
        }
    }

    public void ClearTemporaryOverrides()
    {
        lock (_gate)
        {
            _hasTemporaryOverrides = false;
        }
    }

    public void UpdateActiveProfile(GameProfile updatedProfile)
    {
        ArgumentNullException.ThrowIfNull(updatedProfile);
        lock (_gate)
        {
            if (_activeProfile != null)
            {
                _activeProfile = updatedProfile.Copy();
                _hasTemporaryOverrides = false;
            }
        }
    }

    /// <summary>
    /// Ends the active session and returns the captured global config (if any).
    /// </summary>
    public GlobalTuningSnapshot? End()
    {
        GlobalTuningSnapshot? captured;
        bool wasActive;
        lock (_gate)
        {
            captured = _capturedGlobalConfig;
            wasActive = _activeProfile != null;
            if (wasActive)
                ++_generation;
            _phase = GameSessionPhase.Idle;
            _endRequested = false;
            _activeProfile = null;
            _processId = 0;
            _processStartTimeUtc = null;
            _processName = null;
            _executablePath = null;
            _capturedGlobalConfig = null;
            _hasTemporaryOverrides = false;
        }

        if (wasActive)
        {
            AppLogger.Info("Game session ended.");
            SessionActiveChanged?.Invoke(this, false);
        }
        return captured;
    }

    public bool MatchesActiveProcess(uint processId, DateTime? startTimeUtc)
    {
        lock (_gate)
        {
            if (_activeProfile == null || _processId != processId)
                return false;

            if (_processStartTimeUtc.HasValue && startTimeUtc.HasValue)
                return _processStartTimeUtc.Value == startTimeUtc.Value;

            return true;
        }
    }
}
