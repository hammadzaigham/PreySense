using System;
using System.IO;
using PreySense.Mode;

namespace PreySense.Frontend.Services;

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
    public int? GpuPowerLimitWatts { get; init; }
    public FanControlMode FanMode { get; init; } = FanControlMode.Auto;
    public int ManualCpuFanDutyPercent { get; init; } = 50;
    public int ManualGpuFanDutyPercent { get; init; } = 50;
    public bool FanCustomUseSlider { get; init; }
}

/// <summary>
/// Tracks the single active exclusive gaming session, its PID-reuse guard metadata,
/// the captured global configuration, and whether temporary manual overrides were applied.
/// </summary>
public sealed class ExclusiveGameSession
{
    private readonly object _gate = new();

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

        lock (_gate)
        {
            if (_activeProfile != null)
                return false;

            _activeProfile = profile.Copy();
            _processId = processId;
            _processStartTimeUtc = processStartTimeUtc;
            _executablePath = executablePath;
            _processName = !string.IsNullOrWhiteSpace(executablePath)
                ? Path.GetFileName(executablePath)
                : (!string.IsNullOrWhiteSpace(profile.ExeName) ? profile.ExeName : profile.DisplayName);
            _capturedGlobalConfig = capturedGlobalConfig;
            _hasTemporaryOverrides = false;
            return true;
        }
    }

    public void SetCapturedGlobalConfig(GlobalTuningSnapshot snapshot)
    {
        ArgumentNullException.ThrowIfNull(snapshot);
        lock (_gate)
        {
            if (_activeProfile == null)
                return;
            _capturedGlobalConfig ??= snapshot;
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
        lock (_gate)
        {
            var captured = _capturedGlobalConfig;
            _activeProfile = null;
            _processId = 0;
            _processStartTimeUtc = null;
            _processName = null;
            _executablePath = null;
            _capturedGlobalConfig = null;
            _hasTemporaryOverrides = false;
            return captured;
        }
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
