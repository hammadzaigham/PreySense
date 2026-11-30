using System;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Ipc;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel : IGameBarHost
{
    private GameBarBackendAdapter? _gameBarBackendAdapter;
    private GameBarIpcServer? _gameBarIpcServer;
    private readonly object _gameBarIpcLifecycleGate = new();
    private int? _temporaryGpuPowerLimitWatts;

    public event EventHandler<string>? GameBarStateInvalidated;

    internal void NotifyGameBarStateChanged(string reason)
    {
        if (_disposed)
            return;

        GameBarStateInvalidated?.Invoke(this, reason);
    }

    public void StartGameBarIpcIfEnabled()
    {
        if (_disposed)
            return;

        bool enabled = false;
        try
        {
            enabled = (TuningConfigurationReader?.Invoke() ?? ConfigurationService.Instance.GetCurrent()).Games.EnableGameBarIpc;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not read Game Bar IPC setting: {ex.Message}");
        }

        lock (_gameBarIpcLifecycleGate)
        {
            if (_disposed || !enabled || _gameBarIpcServer != null)
                return;

            var adapter = new GameBarBackendAdapter(this);
            var server = new GameBarIpcServer(adapter);
            try
            {
                server.Start();
                _gameBarBackendAdapter = adapter;
                _gameBarIpcServer = server;
                AppLogger.Log("GameBarIpcServer started.");
            }
            catch (Exception ex)
            {
                server.Dispose();
                adapter.Dispose();
                AppLogger.Error($"GameBarIpcServer failed to start: {ex.Message}");
            }
        }
    }

    public void StopGameBarIpc()
    {
        GameBarIpcServer? server;
        GameBarBackendAdapter? adapter;

        lock (_gameBarIpcLifecycleGate)
        {
            server = _gameBarIpcServer;
            adapter = _gameBarBackendAdapter;
            _gameBarIpcServer = null;
            _gameBarBackendAdapter = null;
        }

        try { server?.Dispose(); }
        catch (Exception ex) { AppLogger.Error($"GameBarIpcServer dispose failed: {ex.Message}"); }

        try { adapter?.Dispose(); }
        catch (Exception ex) { AppLogger.Error($"GameBarBackendAdapter dispose failed: {ex.Message}"); }
    }

    private Task RunOnDispatcherAsync(Action action)
    {
        if (_dispatcher == null || _dispatcher.CheckAccess())
        {
            action();
            return Task.CompletedTask;
        }

        return _dispatcher.InvokeAsync(action).Task;
    }

    private Task RunOnDispatcherAsync(Func<Task> action)
    {
        if (_dispatcher == null || _dispatcher.CheckAccess())
            return action();

        return _dispatcher.InvokeAsync(action).Task.Unwrap();
    }

    public GameBarStateSnapshot CaptureGameBarStateSnapshot()
    {
        byte mode = PeekPendingOrActiveMode();
        if (!ProfileManager.IsSupportedMode(mode))
            mode = 0x01;

        var config = TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent();
        var tuning = config.Tuning;
        var modeConfig = ProfileForMode(tuning, mode);
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(mode), out var factory);

        int pl1 = Pl1Watts > 0 ? Pl1Watts : (modeConfig.CpuPl1Watts ?? factory?.CpuPl1Watts ?? 45);
        int pl2 = Pl2Watts > 0 ? Pl2Watts : (modeConfig.CpuPl2Watts ?? factory?.CpuPl2Watts ?? 80);
        int tau = TauSeconds >= 0 ? TauSeconds : (modeConfig.TauSeconds ?? factory?.TauSeconds ?? 56);
        int boost = CpuBoostMode is >= 0 and <= 6 ? CpuBoostMode : CpuBoostModeForMode(mode);

        int? gpuCap = _temporaryGpuPowerLimitWatts
            ?? (GpuPowerCapState?.CapMilliwatts is int capMw and > 0
                ? (int)Math.Round(capMw / 1000.0)
                : modeConfig.GpuPowerCapWatts);

        FanCurveProfile fanProfile;
        lock (_fanControlGate)
        {
            fanProfile = _runningFanProfile?.Copy() ?? FanCurveStorage.Load(mode);
        }

        return new GameBarStateSnapshot
        {
            PerformanceMode = mode,
            PerformanceModeName = ProfileManager.ModeToProfileName(mode),
            IsCustomTuning = IsHardwareTuningEnabled,
            CpuPl1Watts = pl1,
            CpuPl2Watts = pl2,
            CpuTauSeconds = tau,
            CpuBoostMode = boost,
            GpuPowerLimitWatts = gpuCap,
            FanMode = fanProfile.ControlMode,
            IsMaxFanEnabled = fanProfile.ControlMode == FanControlMode.Max,
            ManualCpuFanDutyPercent = Math.Clamp(fanProfile.ManualCpuDutyPercent, 0, 100),
            ManualGpuFanDutyPercent = Math.Clamp(fanProfile.ManualGpuDutyPercent, 0, 100),
            IsOverlayVisible = OverlayBridge.IsEnabled,
            ActiveSession = CaptureGameBarActiveSession(),
            TimestampUtc = DateTimeOffset.UtcNow
        };
    }

    public GameBarCapabilities CaptureGameBarCapabilities()
    {
        var config = TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent();
        var tuning = config.Tuning;
        int gpuMax = GpuPowerCapState?.MaximumWatts is int maxW and > 0
            ? Math.Min(maxW, GpuPowerLimitConfiguration.MaximumPowerLimitWatts)
            : GpuPowerLimitConfiguration.MaximumPowerLimitWatts;

        return new GameBarCapabilities
        {
            ProtocolVersion = GameBarIpcProtocol.ProtocolVersion,
            SupportedPerformanceModes = [0x06, 0x00, 0x01, 0x04, 0x05],
            CpuPowerLimitsSupported = IsHardwareTuningEnabled && tuning.EnableCpuPowerLimitControl,
            CpuPl1MinWatts = 5,
            CpuPl1MaxWatts = Pl1Max > 0 ? Pl1Max : CpuPowerLimitConfiguration.MaxPowerLimitWatts,
            CpuPl2MinWatts = 5,
            CpuPl2MaxWatts = Pl2Max > 0 ? Pl2Max : CpuPowerLimitConfiguration.MaxPowerLimitWatts,
            SupportedTauStepsSeconds = CpuPowerLimitConfiguration.TauSliderSteps,
            CpuBoostSupported = tuning.EnableCpuBoostTuningControl,
            CpuBoostMinMode = 0,
            CpuBoostMaxMode = 6,
            GpuPowerLimitSupported = IsHardwareTuningEnabled && tuning.EnableGpuPowerLimitControl && IsModeGpuPowerTuningAvailable,
            GpuMinWatts = 5,
            GpuMaxWatts = gpuMax,
            FanControlSupported = true,
            FanDutyMinPercent = 0,
            FanDutyMaxPercent = 100,
            OverlaySupported = true,
            GameProfilesSupported = true
        };
    }

    public GameBarActiveSession CaptureGameBarActiveSession()
    {
        var activeProfile = _exclusiveGameSession.ActiveProfile;
        if (activeProfile == null)
        {
            return new GameBarActiveSession
            {
                IsActive = false
            };
        }

        bool hasSavedProfile = GameProfiles?.Any(p =>
            string.Equals(p.Id, activeProfile.Id, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(
                GameProfileStore.NormalizeExecutablePath(p.ExecutablePath),
                GameProfileStore.NormalizeExecutablePath(activeProfile.ExecutablePath),
                StringComparison.OrdinalIgnoreCase)) ?? true;

        return new GameBarActiveSession
        {
            IsActive = true,
            GameName = string.IsNullOrWhiteSpace(activeProfile.DisplayName) ? activeProfile.ExeName : activeProfile.DisplayName,
            ProcessName = _exclusiveGameSession.ProcessName ?? activeProfile.ExeName,
            HasSavedProfile = hasSavedProfile,
            HasTemporaryOverrides = _exclusiveGameSession.HasTemporaryOverrides
        };
    }

    public async Task SetPerformanceModeFromGameBarAsync(byte mode, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        if (_exclusiveGameSession.IsActive)
        {
            if (!await TryEnterModeSwitchGateAsync())
                throw new InvalidOperationException("Mode switch gate is busy.");

            try
            {
                bool switched = await SwitchGameModeAsync(mode).ConfigureAwait(false);
                if (!switched)
                    throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage) ? "Could not switch performance mode." : DiagnosticMessage);

                _exclusiveGameSession.MarkTemporaryOverride();
            }
            finally
            {
                ExitModeSwitchGate();
            }

            NotifyGameBarStateChanged("PerformanceModeChanged");
            return;
        }

        await RunOnDispatcherAsync(() => SetModeAsync(mode)).ConfigureAwait(false);
        NotifyGameBarStateChanged("PerformanceModeChanged");
    }

    public async Task SetCpuPowerLimitsFromGameBarAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        byte mode = PeekPendingOrActiveMode();
        if (!ProfileManager.IsSupportedMode(mode))
            mode = 0x01;

        var request = new DriverTuningRequest(mode, pl1Watts, pl2Watts, tauSeconds, ApplyCpuLimits: true);
        var result = await Task.Run(() => ExecuteDriverTuning(request), cancellationToken).ConfigureAwait(false);
        if (!result.Success)
            throw new InvalidOperationException(result.Status);

        await RunOnDispatcherAsync(() =>
        {
            Pl1Watts = pl1Watts;
            Pl2Watts = pl2Watts;
            TauSeconds = tauSeconds;

            if (_exclusiveGameSession.IsActive)
            {
                _exclusiveGameSession.MarkTemporaryOverride();
            }
            else
            {
                int modeIndex = ProfileManager.SourceProfileIndex(mode);
                if (modeIndex >= 0)
                {
                    switch (modeIndex)
                    {
                        case 0: CustomEcoPl1 = pl1Watts; CustomEcoPl2 = pl2Watts; break;
                        case 1: CustomQuietPl1 = pl1Watts; CustomQuietPl2 = pl2Watts; break;
                        case 2: CustomBalancedPl1 = pl1Watts; CustomBalancedPl2 = pl2Watts; break;
                        case 3: CustomPerfPl1 = pl1Watts; CustomPerfPl2 = pl2Watts; break;
                        case 4: CustomTurboPl1 = pl1Watts; CustomTurboPl2 = pl2Watts; break;
                    }
                    SetTauForModeIndex(modeIndex, tauSeconds);
                }

                TuningStore.Update(config =>
                {
                    var profile = ProfileForMode(config.Tuning, mode);
                    profile.ApplyCpuLimits = true;
                    profile.CpuPl1Watts = pl1Watts;
                    profile.CpuPl2Watts = pl2Watts;
                    profile.TauSeconds = tauSeconds;
                });
            }
        }).ConfigureAwait(false);

        NotifyGameBarStateChanged("CpuPowerLimitsChanged");
    }

    public async Task SetCpuBoostFromGameBarAsync(int boostMode, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        bool ok = await Task.Run(() => (CpuBoostWriter ?? PowerLimitController.SetCpuBoost)(boostMode), cancellationToken).ConfigureAwait(false);
        if (!ok)
            throw new InvalidOperationException("Could not apply CPU boost.");

        await RunOnDispatcherAsync(() =>
        {
            CpuBoostMode = boostMode;
            CpuBoostModeName = boostMode >= 0 && boostMode < CpuBoostModeNames.Length
                ? LocalizationService.Translate(CpuBoostModeNames[boostMode])
                : CpuBoostModeName;

            if (_exclusiveGameSession.IsActive)
            {
                _exclusiveGameSession.MarkTemporaryOverride();
            }
            else
            {
                byte mode = PeekPendingOrActiveMode();
                int modeIndex = ProfileManager.SourceProfileIndex(mode);
                if (modeIndex >= 0)
                    SetCpuBoostForModeIndex(modeIndex, boostMode);

                TuningStore.Update(config =>
                {
                    var profile = ProfileForMode(config.Tuning, mode);
                    profile.ApplyCpuBoost = true;
                    profile.CpuBoostMode = boostMode;
                    profile.CpuBoost = boostMode > 0;
                });
            }
        }).ConfigureAwait(false);

        NotifyGameBarStateChanged("CpuBoostChanged");
    }

    public async Task SetGpuPowerLimitFromGameBarAsync(int? watts, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        await Task.Run(() => ApplyModeGpuPowerCap(watts), cancellationToken).ConfigureAwait(false);

        if (_exclusiveGameSession.IsActive)
        {
            _temporaryGpuPowerLimitWatts = watts;
            _exclusiveGameSession.MarkTemporaryOverride();
        }
        else
        {
            _temporaryGpuPowerLimitWatts = null;
            byte mode = PeekPendingOrActiveMode();
            TuningStore.Update(config =>
            {
                var profile = ProfileForMode(config.Tuning, mode);
                profile.ApplyGpuLimits = watts.HasValue;
                profile.GpuPowerCapWatts = watts;
            });
        }

        NotifyGameBarStateChanged("GpuPowerLimitChanged");
    }

    public async Task SetFanModeFromGameBarAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        byte mode = PeekPendingOrActiveMode();
        if (!ProfileManager.IsSupportedMode(mode))
            mode = 0x01;

        if (_exclusiveGameSession.IsActive)
        {
            await ApplyTemporaryFanModeAsync(mode, fanMode, cpuDutyPercent, gpuDutyPercent, cancellationToken).ConfigureAwait(false);
            _exclusiveGameSession.MarkTemporaryOverride();
            NotifyGameBarStateChanged("FanModeChanged");
            return;
        }

        FanCurveProfile profile = FanCurveStorage.Load(mode);
        profile.ControlMode = fanMode;
        if (fanMode == FanControlMode.Custom)
        {
            profile.UseSlider = true;
            profile.ManualCpuDutyPercent = Math.Clamp(cpuDutyPercent ?? profile.ManualCpuDutyPercent, 0, 100);
            profile.ManualGpuDutyPercent = Math.Clamp(gpuDutyPercent ?? profile.ManualGpuDutyPercent, 0, 100);
            await ApplyManualFanDutyAsync(mode, profile).ConfigureAwait(false);
        }
        else
        {
            await Task.Run(() => FanCurveStorage.Save(mode, profile), cancellationToken).ConfigureAwait(false);
            await ApplyFanProfileAsync().ConfigureAwait(false);
        }

        NotifyGameBarStateChanged("FanModeChanged");
    }

    private async Task ApplyTemporaryFanModeAsync(
        byte mode,
        FanControlMode fanMode,
        int? cpuDutyPercent,
        int? gpuDutyPercent,
        CancellationToken cancellationToken)
    {
        await Task.Run(() =>
        {
            lock (_fanControlGate)
            {
                ResetFanFollower();
                var tempProfile = _runningFanProfile?.Copy() ?? FanCurveStorage.Load(mode);
                tempProfile.ControlMode = fanMode;
                _runningFanProfile = tempProfile;
                _runningFanProfileMode = mode;
                _hw.InvalidateFanTargets();

                if (fanMode == FanControlMode.Auto)
                {
                    if (!_hw.SetFanMode(0, 0))
                    {
                        FanWriteFailed();
                        throw new InvalidOperationException("Could not set Auto fan mode.");
                    }
                    _fanOverrideActive = false;
                    _autoFanModeApplied = true;
                    _sentMaxFanMode = false;
                    _sentCpuFan = _sentGpuFan = null;
                    _fanControllerState = FanControllerState.FirmwareAuto;
                }
                else if (fanMode == FanControlMode.Max)
                {
                    if (!_hw.SetFanMode(1, 1))
                    {
                        FanWriteFailed();
                        throw new InvalidOperationException("Could not set Max fan mode.");
                    }
                    _fanOverrideActive = true;
                    _sentMaxFanMode = true;
                    _autoFanModeApplied = false;
                    _sentCpuFan = _sentGpuFan = null;
                    _fanControllerState = FanControllerState.HardwareMax;
                }
                else if (fanMode == FanControlMode.Custom)
                {
                    int cpu = Math.Clamp(cpuDutyPercent ?? tempProfile.ManualCpuDutyPercent, 0, 100);
                    int gpu = Math.Clamp(gpuDutyPercent ?? tempProfile.ManualGpuDutyPercent, 0, 100);
                    tempProfile.UseSlider = true;
                    tempProfile.ManualCpuDutyPercent = cpu;
                    tempProfile.ManualGpuDutyPercent = gpu;

                    if (!_hw.SetFanSpeeds((byte)cpu, (byte)gpu))
                    {
                        FanWriteFailed();
                        throw new InvalidOperationException("Could not apply manual fan speeds.");
                    }

                    _sentCpuFan = cpu;
                    _sentGpuFan = gpu;
                    _fanOverrideActive = true;
                    _autoFanModeApplied = _sentMaxFanMode = false;
                    _fanControllerState = FanControllerState.ManualDuty;
                }

                UpdateFanDemand();
            }
        }, cancellationToken).ConfigureAwait(false);
    }

    public async Task SetOverlayVisibilityFromGameBarAsync(bool visible, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        await RunOnDispatcherAsync(() =>
        {
            if (OverlayBridge.IsEnabled != visible)
                OverlayBridge.Toggle();
        }).ConfigureAwait(false);
    }

    public async Task SaveActiveGameProfileFromGameBarAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        var active = _exclusiveGameSession.ActiveProfile
            ?? throw new InvalidOperationException("No active game session.");

        var snapshot = CaptureGameBarStateSnapshot();

        GameProfile? savedCopy = null;
        await RunOnDispatcherAsync(() =>
        {
            var existing = GameProfiles?.FirstOrDefault(p =>
                string.Equals(p.Id, active.Id, StringComparison.OrdinalIgnoreCase) ||
                string.Equals(
                    GameProfileStore.NormalizeExecutablePath(p.ExecutablePath),
                    GameProfileStore.NormalizeExecutablePath(active.ExecutablePath),
                    StringComparison.OrdinalIgnoreCase));

            var target = existing ?? active.Copy();
            target.PowerMode = snapshot.PerformanceMode;
            target.ApplyCpuLimits = true;
            target.CpuPl1Watts = snapshot.CpuPl1Watts;
            target.CpuPl2Watts = snapshot.CpuPl2Watts;
            target.TauSeconds = snapshot.CpuTauSeconds;
            target.ApplyCpuBoost = true;
            target.CpuBoostMode = snapshot.CpuBoostMode;
            target.ApplyGpuLimits = snapshot.GpuPowerLimitWatts.HasValue;
            target.GpuPowerCapWatts = snapshot.GpuPowerLimitWatts;
            target.ApplyFanSettings = true;
            target.FanMode = (byte)snapshot.FanMode;
            target.ManualCpuFanPercent = snapshot.ManualCpuFanDutyPercent;
            target.ManualGpuFanPercent = snapshot.ManualGpuFanDutyPercent;

            if (existing == null && GameProfiles != null)
                GameProfiles.Add(target);

            savedCopy = target.Copy();
            SaveGameProfiles();
            _exclusiveGameSession.UpdateActiveProfile(savedCopy);
            GameModeStatus = savedCopy.DisplayName;
        }).ConfigureAwait(false);

        if (_gameLaunchWatcher != null && GameProfiles != null)
        {
            await _gameLaunchWatcher.UpdateProfilesAsync(GameProfiles.ToArray(), IsGameModeEnabled).ConfigureAwait(false);
        }

        NotifyGameBarStateChanged("GameProfileSaved");
    }

    public async Task RestoreSavedGameProfileFromGameBarAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        var active = _exclusiveGameSession.ActiveProfile
            ?? throw new InvalidOperationException("No active game session.");

        GameProfile savedProfile = active;
        await RunOnDispatcherAsync(() =>
        {
            var fromList = GameProfiles?.FirstOrDefault(p =>
                string.Equals(p.Id, active.Id, StringComparison.OrdinalIgnoreCase) ||
                string.Equals(
                    GameProfileStore.NormalizeExecutablePath(p.ExecutablePath),
                    GameProfileStore.NormalizeExecutablePath(active.ExecutablePath),
                    StringComparison.OrdinalIgnoreCase));
            if (fromList != null)
                savedProfile = fromList.Copy();
        }).ConfigureAwait(false);

        bool applied = await ApplyGameProfileWithOverridesAsync(savedProfile).ConfigureAwait(false);
        if (!applied)
            throw new InvalidOperationException(string.IsNullOrEmpty(GameModeStatus) ? "Could not restore saved game profile." : GameModeStatus);

        if (savedProfile.ApplyFanSettings)
        {
            var fanMode = Enum.IsDefined((FanControlMode)savedProfile.FanMode)
                ? (FanControlMode)savedProfile.FanMode
                : FanControlMode.Auto;
            await ApplyTemporaryFanModeAsync(
                savedProfile.PowerMode,
                fanMode,
                savedProfile.ManualCpuFanPercent,
                savedProfile.ManualGpuFanPercent,
                cancellationToken).ConfigureAwait(false);
        }

        _temporaryGpuPowerLimitWatts = savedProfile.ApplyGpuLimits ? savedProfile.GpuPowerCapWatts : null;
        _exclusiveGameSession.UpdateActiveProfile(savedProfile);
        await RunOnDispatcherAsync(() => GameModeStatus = savedProfile.DisplayName).ConfigureAwait(false);
        NotifyGameBarStateChanged("GameProfileRestored");
    }

    public async Task RestoreGlobalConfigFromGameBarAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        if (_exclusiveGameSession.IsActive)
        {
            await RestoreGlobalTuningSnapshotAsync(endSession: false, cancellationToken).ConfigureAwait(false);
            _exclusiveGameSession.ClearTemporaryOverrides();
            NotifyGameBarStateChanged("GlobalConfigRestored");
            return;
        }

        await RestoreSessionSettingsAsync("gamebar_restore").ConfigureAwait(false);
        NotifyGameBarStateChanged("GlobalConfigRestored");
    }
}
