using System;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Ipc;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Services;

internal interface IGameBarHost
{
    event EventHandler<string>? GameBarStateInvalidated;

    GameBarStateSnapshot CaptureGameBarStateSnapshot();
    GameBarCapabilities CaptureGameBarCapabilities();
    GameBarActiveSession CaptureGameBarActiveSession();

    Task SetPerformanceModeFromGameBarAsync(byte mode, CancellationToken cancellationToken);
    Task SetCpuPowerLimitsFromGameBarAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken);
    Task SetCpuBoostFromGameBarAsync(int boostMode, CancellationToken cancellationToken);
    Task SetGpuPowerLimitFromGameBarAsync(int? watts, CancellationToken cancellationToken);
    Task SetFanModeFromGameBarAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken);
    Task SetOverlayVisibilityFromGameBarAsync(bool visible, CancellationToken cancellationToken);

    Task SaveActiveGameProfileFromGameBarAsync(CancellationToken cancellationToken);
    Task RestoreSavedGameProfileFromGameBarAsync(CancellationToken cancellationToken);
    Task RestoreGlobalConfigFromGameBarAsync(CancellationToken cancellationToken);
}

/// <summary>
/// IGameBarIpcBackend adapter backed by MainViewModel and OverlayBridge so the
/// Xbox Game Bar widget shares the single hardware-control authority.
/// </summary>
public sealed class GameBarBackendAdapter : IGameBarIpcBackend, IDisposable
{
    private readonly IGameBarHost _host;
    private readonly bool _subscribeOverlayBridge;
    private int _disposed;

    public event EventHandler<GameBarStateChangedEvent>? StateChanged;

    public GameBarBackendAdapter(MainViewModel viewModel)
        : this(viewModel ?? throw new ArgumentNullException(nameof(viewModel)), subscribeOverlayBridge: true)
    {
    }

    internal GameBarBackendAdapter(IGameBarHost host, bool subscribeOverlayBridge = false)
    {
        _host = host ?? throw new ArgumentNullException(nameof(host));
        _subscribeOverlayBridge = subscribeOverlayBridge;

        _host.GameBarStateInvalidated += OnHostStateInvalidated;
        if (_subscribeOverlayBridge)
            OverlayBridge.EnabledChanged += OnOverlayEnabledChanged;
    }

    public Task<GameBarStateSnapshot> GetStateSnapshotAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(_host.CaptureGameBarStateSnapshot());
    }

    public Task<GameBarCapabilities> GetCapabilitiesAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(_host.CaptureGameBarCapabilities());
    }

    public Task<GameBarActiveSession> GetActiveSessionAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(_host.CaptureGameBarActiveSession());
    }

    public async Task<GameBarStateSnapshot> SetPerformanceModeAsync(byte mode, CancellationToken cancellationToken)
    {
        if (!GameBarIpcProtocol.ValidatePerformanceMode(mode, out string? error))
            throw new ArgumentOutOfRangeException(nameof(mode), error);

        await _host.SetPerformanceModeFromGameBarAsync(mode, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> SetCpuPowerLimitsAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken)
    {
        if (!GameBarIpcProtocol.ValidateCpuPowerLimits(pl1Watts, pl2Watts, tauSeconds, out string? error))
            throw new ArgumentOutOfRangeException(nameof(pl1Watts), error);

        await _host.SetCpuPowerLimitsFromGameBarAsync(pl1Watts, pl2Watts, tauSeconds, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> SetCpuBoostAsync(int boostMode, CancellationToken cancellationToken)
    {
        if (!GameBarIpcProtocol.ValidateCpuBoost(boostMode, out string? error))
            throw new ArgumentOutOfRangeException(nameof(boostMode), error);

        await _host.SetCpuBoostFromGameBarAsync(boostMode, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> SetGpuPowerLimitAsync(int? watts, CancellationToken cancellationToken)
    {
        var caps = _host.CaptureGameBarCapabilities();
        if (!GameBarIpcProtocol.ValidateGpuPowerLimit(watts, caps.GpuMaxWatts, out string? error))
            throw new ArgumentOutOfRangeException(nameof(watts), error);

        await _host.SetGpuPowerLimitFromGameBarAsync(watts, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> SetFanModeAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken)
    {
        if (!GameBarIpcProtocol.ValidateFanMode(fanMode, cpuDutyPercent, gpuDutyPercent, out string? error))
            throw new ArgumentOutOfRangeException(nameof(fanMode), error);

        await _host.SetFanModeFromGameBarAsync(fanMode, cpuDutyPercent, gpuDutyPercent, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public Task<GameBarStateSnapshot> SetMaxFanAsync(bool enabled, CancellationToken cancellationToken)
        => SetFanModeAsync(enabled ? FanControlMode.Max : FanControlMode.Auto, null, null, cancellationToken);

    public async Task<GameBarStateSnapshot> SetOverlayVisibilityAsync(bool visible, CancellationToken cancellationToken)
    {
        await _host.SetOverlayVisibilityFromGameBarAsync(visible, cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> SaveActiveGameProfileAsync(CancellationToken cancellationToken)
    {
        await _host.SaveActiveGameProfileFromGameBarAsync(cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> RestoreSavedGameProfileAsync(CancellationToken cancellationToken)
    {
        await _host.RestoreSavedGameProfileFromGameBarAsync(cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    public async Task<GameBarStateSnapshot> RestoreGlobalConfigAsync(CancellationToken cancellationToken)
    {
        await _host.RestoreGlobalConfigFromGameBarAsync(cancellationToken).ConfigureAwait(false);
        return _host.CaptureGameBarStateSnapshot();
    }

    private void OnHostStateInvalidated(object? sender, string reason)
        => PublishStateChanged(reason);

    private void OnOverlayEnabledChanged(bool _)
        => PublishStateChanged("OverlayVisibilityChanged");

    private void PublishStateChanged(string reason)
    {
        if (Volatile.Read(ref _disposed) != 0)
            return;

        try
        {
            var snapshot = _host.CaptureGameBarStateSnapshot();
            StateChanged?.Invoke(this, new GameBarStateChangedEvent
            {
                Reason = reason,
                State = snapshot
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"GameBarBackendAdapter state publish failed: {ex.Message}");
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;

        _host.GameBarStateInvalidated -= OnHostStateInvalidated;
        if (_subscribeOverlayBridge)
            OverlayBridge.EnabledChanged -= OnOverlayEnabledChanged;
    }
}
