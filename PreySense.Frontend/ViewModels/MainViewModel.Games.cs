using System.Collections.ObjectModel;
using System.Collections.Specialized;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private sealed class GameProfileCollection : ObservableCollection<GameProfile>
    {
        public void Append(IReadOnlyList<GameProfile> profiles)
        {
            if (profiles.Count == 1) { Add(profiles[0]); return; }
            // Both library windows sort and rebuild on each collection notification.
            CheckReentrancy();
            foreach (var profile in profiles) Items.Add(profile);
            OnPropertyChanged(new(nameof(Count)));
            OnPropertyChanged(new("Item[]"));
            OnCollectionChanged(new(NotifyCollectionChangedAction.Reset));
        }
    }

    private readonly GameProfileCollection _gameProfiles = new();
    public ObservableCollection<GameProfile> GameProfiles => _gameProfiles;
    public ObservableCollection<string> ScanDirectories { get; } = new();
    public double GameListHeight => 5 * 32 + 2;
    public IReadOnlyList<string> GameModeNames => ProfileManager.SourceProfileNames;
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(FooterBottomRowColumns))]
    private bool _isGameModeEnabled = true;
    public int FooterBottomRowColumns => 3;
    [ObservableProperty] private bool _artworkCacheEnabled = true;
    [ObservableProperty] private bool _showGamePerformanceModeControl = true;
    [ObservableProperty] private bool _showGameCpuBoostControl = true;
    [ObservableProperty] private bool _showGameCpuPowerLimitControl = true;
    [ObservableProperty] private bool _showGameGpuPowerLimitControl = true;
    [ObservableProperty] private GameProfile? _selectedGameProfile;
    [ObservableProperty] private string _gameModeStatus = "";
    public bool HasSelectedGameProfile => SelectedGameProfile != null;
    private GameLaunchWatcher? _gameLaunchWatcher;
    private int _gameWatcherRevision;
    internal GameModeSession GameModeSession => _exclusiveGameSession.Mode;
    internal bool IsExclusiveGameSessionActive => _exclusiveGameSession.IsActive;
    internal GameSessionCoordinator ExclusiveGameSession => _exclusiveGameSession;
    private readonly GameSessionCoordinator _exclusiveGameSession = new();
    internal event Action? GameLastPlayedChanged;
    private bool _gameModeReady;
    private bool _gameModeStopping;
    private readonly SemaphoreSlim _gameWatcherGate = new(1, 1);

    private void InitializeGameMode()
    {
        if (_disposed || _gameModeReady) return;
        var saved = ConfigurationService.Instance.GetCurrent().Games ?? new();
        IsGameModeEnabled = true;
        ArtworkCacheEnabled = true;
        ShowGamePerformanceModeControl = saved.ShowPerformanceModeControl;
        ShowGameCpuBoostControl = saved.ShowCpuBoostControl;
        ShowGameCpuPowerLimitControl = saved.ShowCpuPowerLimitControl;
        ShowGameGpuPowerLimitControl = saved.ShowGpuPowerLimitControl;
        ScanDirectories.Clear();
        foreach (string dir in saved.ScanDirectories ?? [])
            if (!string.IsNullOrWhiteSpace(dir)) ScanDirectories.Add(dir);
        foreach (var profile in saved.Profiles ?? [])
        {
            if (profile is null) continue;
            // Preserve unsupported PowerMode profiles in the collection so later saves do not delete them.
            GameProfiles.Add(profile.Copy());
        }
        SelectedGameProfile = GameProfiles.FirstOrDefault();
        OnPropertyChanged(nameof(GameListHeight));
        _gameModeReady = true;
        _ = UpdateGameWatcherAsync();
    }

    partial void OnIsGameModeEnabledChanged(bool value)
    {
        if (!_gameModeReady || _disposed) return;
        SaveGameProfiles();
        _ = UpdateGameWatcherAsync();
    }

    partial void OnArtworkCacheEnabledChanged(bool value)
    {
        if (_gameModeReady && !_disposed) SaveGameProfiles();
    }

    partial void OnShowGamePerformanceModeControlChanged(bool value)
    {
        if (_gameModeReady && !_disposed) SaveGameProfiles();
    }

    partial void OnShowGameCpuBoostControlChanged(bool value)
    {
        if (_gameModeReady && !_disposed) SaveGameProfiles();
    }

    partial void OnShowGameCpuPowerLimitControlChanged(bool value)
    {
        if (_gameModeReady && !_disposed) SaveGameProfiles();
    }

    partial void OnShowGameGpuPowerLimitControlChanged(bool value)
    {
        if (_gameModeReady && !_disposed) SaveGameProfiles();
    }

    private async Task UpdateGameWatcherAsync()
    {
        int revision = ++_gameWatcherRevision;
        await _gameWatcherGate.WaitAsync();
        try
        {
            if (_disposed || _gameModeStopping || revision != _gameWatcherRevision) return;
            var profiles = ConfigurationService.Instance.GetCurrent().Games?.Profiles?.ToArray() ?? [];

            if (_gameLaunchWatcher != null)
            {
                await _gameLaunchWatcher.UpdateProfilesAsync(profiles, enabled: true);
                return;
            }

            if (profiles.Length == 0)
                return;

            _gameLaunchWatcher = new GameLaunchWatcher(
                () => profiles,
                (profile, context) => RunOnDispatcherAsync(async () =>
                {
                    if (_disposed || _gameModeStopping || !_gameModeReady) return;
                    MarkGameDetected(profile, context);
                    await StartExclusiveGameSessionAsync(profile, context);
                }),
                () => RunOnDispatcherAsync(async () =>
                {
                    if (_gameModeReady && !_disposed && !_gameModeStopping)
                        await EndExclusiveGameSessionAsync();
                }),
                invokeOnHookThread: action =>
                {
                    if (_dispatcher == null || _dispatcher.CheckAccess()) action();
                    else _dispatcher.Invoke(action);
                },
                onUntunedGameDetected: (profile, context) => RunOnDispatcherAsync(() =>
                {
                    MarkGameDetected(profile, context);
                    return Task.CompletedTask;
                }),
                onHandoff: async (previousPid, context) =>
                {
                    await _exclusiveGameSession.ExecuteAsync(() => Task.FromResult(
                        _exclusiveGameSession.TryHandoff(previousPid, context.ProcessId, context.StartTimeUtc, context.ExecutablePath)));
                });
        }
        catch (Exception ex) { AppLogger.Error($"Game mode watcher update failed: {ex}"); }
        finally { _gameWatcherGate.Release(); }
    }

    internal GlobalTuningSnapshot CaptureGlobalTuningSnapshot()
    {
        byte mode = PeekPendingOrActiveMode();
        if (!ProfileManager.IsSupportedMode(mode))
            mode = 0x01;

        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        var modeConfig = ProfileForMode(tuning, mode);
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(mode), out var factory);

        int pl1 = Pl1Watts > 0 ? Pl1Watts : (modeConfig.CpuPl1Watts ?? factory?.CpuPl1Watts ?? 45);
        int pl2 = Pl2Watts > 0 ? Pl2Watts : (modeConfig.CpuPl2Watts ?? factory?.CpuPl2Watts ?? 80);
        int tau = TauSeconds >= 0 ? TauSeconds : (modeConfig.TauSeconds ?? factory?.TauSeconds ?? 56);
        int boost = CpuBoostMode is >= 0 and <= 6 ? CpuBoostMode : CpuBoostModeForMode(mode);
        // If a game starts again before the previous desktop cap has been
        // restored, capture the pending desktop intent, not the old game's readback.
        int? gpuCap = TryGetDeferredGpuPowerCapTarget(mode, out int? deferredCap)
            ? deferredCap
            : _ownedGpuPowerCap?.CapMilliwatts is int capMw and > 0
                ? (int)Math.Round(capMw / 1000.0)
                : modeConfig.GpuPowerCapWatts;

        FanCurveProfile fanProfile;
        lock (_fanControlGate)
        {
            fanProfile = _runningFanProfile?.Copy() ?? FanCurveStorage.Load(mode);
        }

        return new GlobalTuningSnapshot
        {
            PowerMode = mode,
            CpuPl1Watts = pl1,
            CpuPl2Watts = pl2,
            CpuTauSeconds = tau,
            CpuBoostMode = boost,
            GpuPowerLimitWatts = gpuCap,
            FanMode = fanProfile.ControlMode
        };
    }

    internal async Task<bool> StartExclusiveGameSessionAsync(GameProfile profile, GameLaunchContext context)
    {
        return await _exclusiveGameSession.ExecuteAsync(() => ActivateGameSessionAsync(profile, context));
    }

    /// <summary>
    /// After Quick Launch / Games Launch starts a process, activate the exclusive session by PID
    /// when available; otherwise fall back to a foreground re-check so Predator+G can open Game Tuning.
    /// </summary>
    internal async Task NotifyGameLaunchedAsync(GameProfile profile, GameLaunchResult result)
    {
        if (!result.Success || _disposed || _gameModeStopping)
            return;

        try
        {
            MarkGamePlayed(profile, DateTimeOffset.UtcNow);
            if (!_gameModeReady || _gameLaunchWatcher is not { } watcher)
                return;

            if (result.ProcessId is > 0 and not 4 &&
                await watcher.TryActivateKnownProcessAsync(result.ProcessId.Value))
                return;

            await watcher.EvaluateForegroundNowAsync();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch follow-up failed: {ex}");
        }
    }

    private async Task<bool> ActivateGameSessionAsync(GameProfile profile, GameLaunchContext context)
    {
        if (!profile.Enabled || _disposed || _gameModeStopping)
            return false;
        if (_exclusiveGameSession.Phase == GameSessionPhase.RecoveryRequired &&
            !await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None))
            return false;

        var globalSnapshot = CaptureGlobalTuningSnapshot();
        if (_disposed || _gameModeStopping)
            return false;
        if (!_exclusiveGameSession.TryBegin(profile, context.ProcessId, context.StartTimeUtc, context.ExecutablePath, globalSnapshot))
            return false;

        bool applied = await ApplyGameProfileWithOverridesAsync(profile);
        if (!applied)
        {
            if (_activeGameTuning.HasValue)
                await RestoreFailedActivationAsync();
            else
                _exclusiveGameSession.End();
            return false;
        }

        try
        {
            if (profile.ApplyFanOverride)
                await ApplyTemporaryFanModeAsync(profile.PowerMode, profile.FanMode, CancellationToken.None);
            else
                await Task.Run(RestoreFanMode);
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game profile fan mode failed: {ex.Message}");
            GameModeStatus = LocalizationService.Get("Could_not_apply");
            await RestoreFailedActivationAsync();
            return false;
        }

        GameModeStatus = profile.DisplayName;
        _exclusiveGameSession.CompleteActivation();
        QuickTuningSessionChanged?.Invoke();
        return true;
    }

    private void MarkGameDetected(GameProfile profile, GameLaunchContext context)
    {
        if (_disposed || _gameModeStopping || !_gameModeReady)
            return;
        var stamp = context.StartTimeUtc is DateTime started
            ? new DateTimeOffset(started.ToUniversalTime())
            : DateTimeOffset.UtcNow;
        MarkGamePlayed(profile, stamp);
    }

    private void MarkGamePlayed(GameProfile profile, DateTimeOffset stamp)
    {
        var match = GameProfiles?.FirstOrDefault(candidate => candidate.Id == profile.Id);
        if (match is null || match.LastPlayedUtc >= stamp)
            return;

        ConfigurationService.Instance.Update(config =>
        {
            var saved = config.Games.Profiles.FirstOrDefault(candidate => candidate.Id == profile.Id);
            if (saved is not null && !(saved.LastPlayedUtc >= stamp))
                saved.LastPlayedUtc = stamp;
        });
        match.LastPlayedUtc = stamp;
        profile.LastPlayedUtc = stamp;
        GameLastPlayedChanged?.Invoke();
    }

    private async Task RestoreFailedActivationAsync()
    {
        string activationError = GameModeStatus;
        if (await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None))
            GameModeStatus = activationError;
    }

    internal async Task<bool> EndExclusiveGameSessionAsync()
    {
        _exclusiveGameSession.RequestEnd();
        QuickTuningSessionChanged?.Invoke();
        return await _exclusiveGameSession.ExecuteAsync(() =>
            RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None));
    }

    internal bool MayNeedAutomaticDisplayReturn(bool requireNvidiaPanel)
    {
        if (IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive || IsDdsUnsupported(_lastDdsStatus))
            return false;
        if (!requireNvidiaPanel && ActiveGpuMuxMode == 1)
            return true;
        return ReadInternalPanelGpu()
            ?.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) == true;
    }

    private async Task<bool> RestoreGlobalTuningSnapshotAsync(bool endSession, CancellationToken cancellationToken)
    {
        // On normal game exit in Auto, avoid opening NVIDIA power-cap read
        // sessions while Advanced Optimus is trying to return the panel to iGPU.
        bool protectDisplayReturn = endSession && _gameModeReady &&
            _exclusiveGameSession.IsActive && !IsGpuIgpuOnlyActive &&
            await Task.Run(() => MayNeedAutomaticDisplayReturn(requireNvidiaPanel: false), cancellationToken);
        if (protectDisplayReturn)
            Interlocked.Increment(ref _gameExitRestoreInProgress);
        bool restored;
        try
        {
            if (protectDisplayReturn && _hw is ProductionHardwareService)
                await ReleaseNvidiaResourcesAsync();
            restored = await _exclusiveGameSession.RestoreAsync(
                () => ApplyGlobalTuningSnapshotAsync(cancellationToken), endSession);
        }
        finally
        {
            if (protectDisplayReturn)
                CompletePowerModeDisplayTransition();
        }
        if (restored && !_exclusiveGameSession.IsActive)
        {
            _quickTuningEdits = new();
            if (!protectDisplayReturn && _hw is ProductionHardwareService)
                await ReleaseNvidiaResourcesAsync();
            await RunOnDispatcherAsync(() => GameModeStatus = "");
        }
        return restored;
    }

    private async Task ReleaseNvidiaResourcesAsync()
    {
        try
        {
            using var policyLease = await GpuDisplayPolicyGate.EnterAsync();
            using var hardwareLease = await HardwareOperationGate.EnterDisplaySwitchAsync();
            await Task.Run(ReleaseNativeGpuResources);
            AppLogger.Debug("Released scoped NVIDIA telemetry and DDS resources.");
        }
        catch (Exception ex) { AppLogger.Error($"Performance-mode NVIDIA resource release failed: {ex.Message}"); }
    }

    private async Task<bool> ApplyGlobalTuningSnapshotAsync(CancellationToken cancellationToken)
    {
        var snapshot = _exclusiveGameSession.CapturedGlobalConfig;
        if (!_exclusiveGameSession.IsActive)
            return true;
        if (_disposed || _gameModeStopping || !await TryEnterModeSwitchGateAsync(cancellationToken))
            return false;

        try
        {
            byte? restoreMode = snapshot is null ? null :
                ProfileManager.ResolveFallbackMode(snapshot.PowerMode, SupportedPowerModes, _currentPowerSource);
            if (_activeGameTuning.HasValue)
            {
                if (!await RestoreModeAfterGameCoreAsync(ignoreManualModeChange: true, snapshot))
                    return false;
            }
            else if (restoreMode is byte targetMode)
            {
                if (PeekPendingOrActiveMode() != targetMode &&
                    !await SwitchGameModeAsync(targetMode, restoring: true, restoreFanProfile: false,
                        manageGpuPowerCap: false))
                    throw new InvalidOperationException("Could not restore the previous power mode.");
                if (!await ApplyCpuProcessorPolicyForModeAsync(targetMode))
                    throw new InvalidOperationException(string.IsNullOrEmpty(DiagnosticMessage)
                        ? "Could not restore the previous CPU processor policy."
                        : DiagnosticMessage);
            }

            if (snapshot != null)
            {
                if (restoreMode is byte target && (IsHardwareTuningEnabled || HasActiveGpuPowerCap))
                {
                    var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
                    var saved = ProfileForMode(tuning, target);
                    bool restoreOriginal = target == snapshot.PowerMode && IsHardwareTuningEnabled;
                    bool restoreCpu = restoreOriginal && saved.ApplyCpuLimits &&
                        (saved.CpuPl1Watts != snapshot.CpuPl1Watts || saved.CpuPl2Watts != snapshot.CpuPl2Watts ||
                         saved.TauSeconds != snapshot.CpuTauSeconds);
                    int? restoreCap = restoreOriginal ? snapshot.GpuPowerLimitWatts :
                        IsHardwareTuningEnabled ? saved.GpuPowerCapWatts : null;
                    var request = new DriverTuningRequest(
                        target,
                        snapshot.CpuPl1Watts,
                        snapshot.CpuPl2Watts,
                        snapshot.CpuTauSeconds,
                        ApplyCpuLimits: restoreCpu,
                        GpuPowerCapWatts: restoreCap,
                        ManageGpuPowerCap: restoreCap.HasValue || HasActiveGpuPowerCap);
                    var result = await Task.Run(() => ExecuteRequestedTuning(request), cancellationToken);
                    if (!result.Success)
                        throw new InvalidOperationException(result.Status);
                }

                if (restoreMode == snapshot.PowerMode)
                {
                    await ApplyTemporaryFanModeAsync(snapshot.PowerMode, snapshot.FanMode, cancellationToken, snapshot);
                    await RunOnDispatcherAsync(() =>
                    {
                        Pl1Watts = snapshot.CpuPl1Watts;
                        Pl2Watts = snapshot.CpuPl2Watts;
                        TauSeconds = snapshot.CpuTauSeconds;
                        CpuBoostMode = snapshot.CpuBoostMode;
                    });
                }
                else
                    await Task.Run(RestoreFanMode, cancellationToken);
            }

            return true;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            AppLogger.Error($"Game tuning restoration failed: {ex}");
            await RunOnDispatcherAsync(() => GameModeStatus = ex.Message);
            return false;
        }
        finally { ExitModeSwitchGate(); }
    }

    internal async Task<bool> RestoreModeAfterGameAsync()
    {
        if (_disposed || _gameModeStopping || !await TryEnterModeSwitchGateAsync()) return false;
        try { return await RestoreModeAfterGameCoreAsync(ignoreManualModeChange: false, snapshot: null); }
        finally { ExitModeSwitchGate(); }
    }

    private async Task<bool> RestoreModeAfterGameCoreAsync(bool ignoreManualModeChange, GlobalTuningSnapshot? snapshot)
    {
        byte current = PeekPendingOrActiveMode();
        byte? restore = ignoreManualModeChange
            ? (snapshot?.PowerMode ?? GameRestoreMode(current))
            : GameModeSession.RestoreMode(current);
        if (restore is byte requested)
            restore = ProfileManager.ResolveFallbackMode(requested, SupportedPowerModes, _currentPowerSource);
        bool hadTuning = _activeGameTuning.HasValue;
        bool cleaned = await RestoreActiveGameTuningAsync(
            restore ?? ProfileManager.ResolveFallbackMode(GameRestoreMode(current), SupportedPowerModes, _currentPowerSource),
            snapshot);
        if (!hadTuning && restore is byte mode)
        {
            cleaned &= await SwitchGameModeAsync(mode, restoring: true);
            if (cleaned)
                cleaned &= await ApplyCpuProcessorPolicyForModeAsync(mode);
        }
        if (cleaned) { GameModeSession.End(current); GameModeStatus = ""; }
        return cleaned;
    }

    private void StopGameMode()
    {
        _gameModeStopping = true;
        _gameModeReady = false;
        ++_gameWatcherRevision;
        _gameLaunchWatcher?.Dispose();
        _gameLaunchWatcher = null;
    }

    public async Task PrepareGameModeShutdownAsync(CancellationToken cancellationToken = default)
    {
        ++_gameWatcherRevision;
        _gameModeReady = false;
        _gameLaunchWatcher?.Dispose();
        _gameLaunchWatcher = null;
        _exclusiveGameSession.RequestEnd();
        QuickTuningSessionChanged?.Invoke();
        try
        {
            bool restored = await _exclusiveGameSession.ExecuteAsync(async () =>
            {
                try
                {
                    return _exclusiveGameSession.IsActive
                        ? await RestoreGlobalTuningSnapshotAsync(endSession: true, cancellationToken)
                        : await RestoreModeAfterGameAsync();
                }
                finally { StopGameMode(); }
            }, cancellationToken);
            if (!restored)
                AppLogger.Error($"Game tuning shutdown restoration incomplete: {GameModeStatus}");
            if (!await RestoreDeferredGpuPowerCapOnShutdownAsync(cancellationToken))
                AppLogger.Warn("Deferred GPU power-cap restoration could not be verified on shutdown.");
        }
        catch (Exception ex) { AppLogger.Error($"Game tuning shutdown restoration failed: {ex}"); }
    }

    partial void OnSelectedGameProfileChanged(GameProfile? value)
    {
        OnPropertyChanged(nameof(HasSelectedGameProfile));
    }

    private void SaveGameProfiles(IEnumerable<GameProfile>? profiles = null) => ConfigurationService.Instance.Update(config =>
    {
        var prev = config.Games;
        config.Games = new()
        {
            Enabled = true,
            ArtworkCacheEnabled = true,
            SteamGridDbApiKey = prev?.SteamGridDbApiKey,
            SteamGridDbApiKeyProtected = prev?.SteamGridDbApiKeyProtected,
            ShowPerformanceModeControl = ShowGamePerformanceModeControl,
            ShowCpuBoostControl = ShowGameCpuBoostControl,
            ShowCpuPowerLimitControl = ShowGameCpuPowerLimitControl,
            ShowGpuPowerLimitControl = ShowGameGpuPowerLimitControl,
            ScanDirectories = ScanDirectories.Where(d => !string.IsNullOrWhiteSpace(d)).Distinct(StringComparer.OrdinalIgnoreCase).ToList(),
            Profiles = (profiles ?? GameProfiles).Select(profile => profile.Copy()).ToList()
        };
    });

    [RelayCommand]
    public void AddGameProfile()
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_a_game_executable"),
                Filter = "Executable (*.exe)|*.exe", CheckFileExists = true
            };
            if (picker.ShowDialog() != true) return;
            AddGameProfilePath(picker.FileName);
        }
    }

    internal GameProfile? AddGameProfilePath(string executablePath)
    {
        string path = GameProfileStore.NormalizeExecutablePath(executablePath);
        if (string.IsNullOrWhiteSpace(path) || !path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) return null;
        var existing = GameProfiles.FirstOrDefault(p =>
            string.Equals(GameProfileStore.NormalizeExecutablePath(p.ExecutablePath), path, StringComparison.OrdinalIgnoreCase));
        if (existing != null) { SelectedGameProfile = existing; return existing; }
        var metadata = GameMetadataHelper.ExtractMetadata(path);
        var profile = new GameProfile
        {
            ExecutablePath = path,
            DisplayName = string.IsNullOrWhiteSpace(metadata.DisplayName)
                ? System.IO.Path.GetFileNameWithoutExtension(path)
                : metadata.DisplayName,
            WorkingDirectory = metadata.WorkingDirectory,
            InstallDirectory = metadata.WorkingDirectory
        };
        profile.DateAddedUtc = DateTimeOffset.UtcNow;
        return TryAddGameProfiles([profile]) ? profile : null;
    }

    private bool TryAddGameProfiles(IReadOnlyList<GameProfile> additions)
    {
        if (additions.Count == 0) return true;
        try { SaveGameProfiles(GameProfiles.Concat(additions)); }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or System.IO.IOException or UnauthorizedAccessException)
        {
            AppLogger.Error($"Could not add game profiles ({ex.GetType().Name}, 0x{ex.HResult:X8}).");
            GameModeStatus = LocalizationService.Get("Settings_Save_Failed");
            return false;
        }

        _gameProfiles.Append(additions);
        OnPropertyChanged(nameof(GameListHeight));
        SelectedGameProfile = additions[^1];
        if (_gameModeReady) _ = UpdateGameWatcherAsync();
        return true;
    }

    internal bool SaveEditedGameProfile(GameProfile original, GameProfile edited, out string errorStatus)
    {
        errorStatus = string.Empty;
        if (edited.Enabled && !TryCreateGameTuningPlan(edited, out _, out errorStatus))
        {
            GameModeStatus = errorStatus;
            return false;
        }

        int index = GameProfiles.IndexOf(original);
        var committed = edited.Copy();
        // A favorite or Last Played timestamp can update while the profile editor has an older draft open.
        committed.IsFavorite = original.IsFavorite;
        committed.DateAddedUtc ??= original.DateAddedUtc;
        committed.LastPlayedUtc = original.LastPlayedUtc ?? committed.LastPlayedUtc;
        var updatedProfiles = GameProfiles.ToList();
        if (index >= 0)
            updatedProfiles[index] = committed;
        else
            updatedProfiles.Add(committed);
        SaveGameProfiles(updatedProfiles);

        if (index >= 0)
            GameProfiles[index] = committed;
        else
            GameProfiles.Add(committed);

        SelectedGameProfile = committed;
        if (_gameModeReady) _ = UpdateGameWatcherAsync();
        return true;
    }

    internal void RemoveGameProfile(GameProfile profile)
    {
        if (profile == null) return;
        bool wasSelected = ReferenceEquals(SelectedGameProfile, profile);
        if (!GameProfiles.Remove(profile)) return;
        OnPropertyChanged(nameof(GameListHeight));
        if (wasSelected)
            SelectedGameProfile = GameProfiles.FirstOrDefault();
        SaveGameProfiles();
        if (_gameModeReady) _ = UpdateGameWatcherAsync();
    }

    internal int? AddDiscoveredGameProfiles(IEnumerable<GameProfile> candidates)
    {
        var existing = new GameImportIdentity(GameProfiles);

        List<GameProfile> additions = [];
        TuningConfig? tuning = null;
        foreach (var candidate in candidates)
        {
            if (candidate is null || existing.Contains(candidate)) continue;

            var profile = candidate.Copy();
            if (!ProfileManager.IsSupportedMode(profile.PowerMode))
                profile.PowerMode = 5;
            // Leave inherited values unset so future mode changes remain live.
            if (profile.ApplyCpuLimits || profile.ApplyGpuLimits)
            {
                tuning ??= (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
                var saved = ProfileForMode(tuning, profile.PowerMode);
                if (profile.ApplyCpuLimits)
                {
                    tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(profile.PowerMode), out var factory);
                    var inherited = InheritedCpuLimits(saved, factory);
                    profile.CpuPl1Watts ??= inherited.Pl1;
                    profile.CpuPl2Watts ??= inherited.Pl2;
                    profile.TauSeconds ??= inherited.Tau;
                }
                if (profile.ApplyGpuLimits) profile.GpuPowerCapWatts ??= saved.GpuPowerCapWatts;
            }
            profile.DateAddedUtc ??= DateTimeOffset.UtcNow;
            additions.Add(profile);
            existing.Add(profile);
        }

        return TryAddGameProfiles(additions) ? additions.Count : null;
    }

    internal void UpdateScanDirectories(IEnumerable<string> directories)
    {
        ScanDirectories.Clear();
        foreach (string dir in directories.Where(d => !string.IsNullOrWhiteSpace(d)).Distinct(StringComparer.OrdinalIgnoreCase))
            ScanDirectories.Add(dir);
        SaveGameProfiles();
    }

    internal void ClearCachedArtworkPaths()
    {
        bool changed = false;
        foreach (var profile in GameProfiles)
        {
            if (!string.IsNullOrEmpty(profile.CachedArtworkPath))
            {
                profile.CachedArtworkPath = null;
                changed = true;
            }
            if (!string.IsNullOrEmpty(profile.CachedLandscapeArtworkPath))
            {
                profile.CachedLandscapeArtworkPath = null;
                changed = true;
            }
        }
        if (changed) SaveGameProfiles();
    }

    [RelayCommand]
    public void SaveSelectedGameProfile()
    {
        if (SelectedGameProfile is { } game && !TryCreateGameTuningPlan(game, out _, out string status))
        { GameModeStatus = status; return; }
        SaveGameProfiles();
        // Recreate only on explicit edits; not on every foreground notification.
        if (_gameModeReady) _ = UpdateGameWatcherAsync();
    }

    [RelayCommand]
    public void RemoveSelectedGameProfile()
    {
        if (SelectedGameProfile == null) return;
        GameProfiles.Remove(SelectedGameProfile);
        OnPropertyChanged(nameof(GameListHeight));
        SelectedGameProfile = GameProfiles.FirstOrDefault();
        SaveGameProfiles();
        if (_gameModeReady) _ = UpdateGameWatcherAsync();
    }
}
