using System;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Mode;

namespace PreySense.Core.Ipc;

/// <summary>
/// Abstraction between the Game Bar Named Pipe IPC server and the host application's
/// hardware/tuning/session state.
/// </summary>
public interface IGameBarIpcBackend
{
    event EventHandler<GameBarStateChangedEvent>? StateChanged;

    Task<GameBarStateSnapshot> GetStateSnapshotAsync(CancellationToken cancellationToken);
    Task<GameBarCapabilities> GetCapabilitiesAsync(CancellationToken cancellationToken);
    Task<GameBarActiveSession> GetActiveSessionAsync(CancellationToken cancellationToken);

    Task<GameBarStateSnapshot> SetPerformanceModeAsync(byte mode, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetCpuPowerLimitsAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetCpuBoostAsync(int boostMode, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetGpuPowerLimitAsync(int? watts, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetFanModeAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetMaxFanAsync(bool enabled, CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> SetOverlayVisibilityAsync(bool visible, CancellationToken cancellationToken);

    Task<GameBarStateSnapshot> SaveActiveGameProfileAsync(CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> RestoreSavedGameProfileAsync(CancellationToken cancellationToken);
    Task<GameBarStateSnapshot> RestoreGlobalConfigAsync(CancellationToken cancellationToken);
}
