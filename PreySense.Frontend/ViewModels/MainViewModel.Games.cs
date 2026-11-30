using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public ObservableCollection<GameProfile> GameProfiles { get; } = new();
    public ObservableCollection<string> ScanDirectories { get; } = new();
    public double GameListHeight => 5 * 32 + 2;
    public IReadOnlyList<string> GameModeNames => ProfileManager.SourceProfileNames;
    public IReadOnlyList<string> GameCpuBoostNames => CpuBoostModeNames.Select(LocalizationService.Translate).ToArray();
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(FooterBottomRowColumns))]
    private bool _isGameModeEnabled;
    public int FooterBottomRowColumns => IsGameModeEnabled ? 3 : 2;
    [ObservableProperty] private bool _artworkCacheEnabled = true;
    [ObservableProperty] private bool _showGamePerformanceModeControl = true;
    [ObservableProperty] private bool _showGameCpuBoostControl = true;
    [ObservableProperty] private bool _showGameCpuPowerLimitControl = true;
    [ObservableProperty] private bool _showGameGpuPowerLimitControl = true;
    [ObservableProperty] private GameProfile? _selectedGameProfile;
    [ObservableProperty] private string _selectedGameModeName = "";
    [ObservableProperty] private bool _selectedGameEnabled = true;
    [ObservableProperty] private string _gameModeStatus = "";
    public bool HasSelectedGameProfile => SelectedGameProfile != null;
    private GameLaunchWatcher? _gameLaunchWatcher;
    private int _gameWatcherRevision;
    private readonly GameModeSession _gameModeSession = new();
    private readonly ExclusiveGameSession _exclusiveGameSession = new();
    private bool _loadingGameProfile;
    private bool _gameModeReady;
    private bool _gameModeStopping;
    private readonly SemaphoreSlim _gameWatcherGate = new(1, 1);

    private void InitializeGameMode()
    {
        if (_disposed || _gameModeReady) return;
        var saved = ConfigurationService.Instance.GetCurrent().Games ?? new();
        IsGameModeEnabled = saved.Enabled;
        ArtworkCacheEnabled = saved.ArtworkCacheEnabled;
        ShowGamePerformanceModeControl = saved.ShowPerformanceModeControl;
        ShowGameCpuBoostControl = saved.ShowCpuBoostControl;
        ShowGameCpuPowerLimitControl = saved.ShowCpuPowerLimitControl;
        ShowGameGpuPowerLimitControl = saved.ShowGpuPowerLimitControl;
        ScanDirectories.Clear();
        foreach (string dir in saved.ScanDirectories ?? [])
            if (!string.IsNullOrWhiteSpace(dir)) ScanDirectories.Add(dir);
        foreach (var profile in saved.Profiles ?? [])
            if (profile != null && ProfileManager.IsSupportedMode(profile.PowerMode)) GameProfiles.Add(profile.Copy());
        SelectedGameProfile = GameProfiles.FirstOrDefault();
        OnPropertyChanged(nameof(GameListHeight));
        OnPropertyChanged(nameof(IsGameModeEnabled));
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
                await _gameLaunchWatcher.UpdateProfilesAsync(profiles, IsGameModeEnabled);
                if (!IsGameModeEnabled)
                {
                    _gameLaunchWatcher.Dispose();
                    _gameLaunchWatcher = null;
                }
                return;
            }

            if (!IsGameModeEnabled || !profiles.Any(profile => profile.Enabled))
                return;

            _gameLaunchWatcher = new GameLaunchWatcher(
                () => profiles,
                (profile, context) => RunOnDispatcherAsync(async () =>
                {
                    if (_disposed || _gameModeStopping || !IsGameModeEnabled || revision != _gameWatcherRevision) return;
                    await StartExclusiveGameSessionAsync(profile, context);
                }),
                () => RunOnDispatcherAsync(async () =>
                {
                    if (revision == _gameWatcherRevision && !_disposed && !_gameModeStopping)
                        await EndExclusiveGameSessionAsync();
                }),
                invokeOnHookThread: action =>
                {
                    if (_dispatcher == null || _dispatcher.CheckAccess()) action();
                    else _dispatcher.Invoke(action);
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
        int? gpuCap = GpuPowerCapState?.CapMilliwatts is int capMw and > 0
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
            FanMode = fanProfile.ControlMode,
            ManualCpuFanDutyPercent = Math.Clamp(fanProfile.ManualCpuDutyPercent, 0, 100),
            ManualGpuFanDutyPercent = Math.Clamp(fanProfile.ManualGpuDutyPercent, 0, 100),
            FanCustomUseSlider = FanCustomUseSlider
        };
    }

    internal async Task<bool> StartExclusiveGameSessionAsync(GameProfile profile, GameLaunchContext context)
    {
        var globalSnapshot = CaptureGlobalTuningSnapshot();
        if (!_exclusiveGameSession.TryBegin(profile, context.ProcessId, context.StartTimeUtc, context.ExecutablePath, globalSnapshot))
            return false;

        bool applied = await ApplyGameProfileWithOverridesAsync(profile);
        if (!applied)
        {
            _exclusiveGameSession.End();
            return false;
        }

        if (profile.ApplyFanSettings)
        {
            var fanMode = Enum.IsDefined((FanControlMode)profile.FanMode)
                ? (FanControlMode)profile.FanMode
                : FanControlMode.Auto;
            try
            {
                await ApplyTemporaryFanModeAsync(
                    profile.PowerMode,
                    fanMode,
                    profile.ManualCpuFanPercent,
                    profile.ManualGpuFanPercent,
                    CancellationToken.None);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Game profile fan settings failed: {ex.Message}");
            }
        }

        _temporaryGpuPowerLimitWatts = profile.ApplyGpuLimits ? profile.GpuPowerCapWatts : null;
        GameModeStatus = profile.DisplayName;
        NotifyGameBarStateChanged("GameSessionStarted");
        return true;
    }

    internal async Task<bool> EndExclusiveGameSessionAsync()
    {
        bool restored = await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None);
        NotifyGameBarStateChanged("GameSessionEnded");
        return restored;
    }

    internal async Task<bool> RestoreGlobalTuningSnapshotAsync(bool endSession, CancellationToken cancellationToken)
    {
        var snapshot = endSession ? _exclusiveGameSession.End() : _exclusiveGameSession.CapturedGlobalConfig;
        _temporaryGpuPowerLimitWatts = null;

        bool cleaned = true;
        if (_activeGameTuning.HasValue)
        {
            cleaned = await RestoreModeAfterGameAsync(ignoreManualModeChange: true);
        }
        else if (snapshot != null && !_disposed && !_gameModeStopping)
        {
            if (await TryEnterModeSwitchGateAsync())
            {
                try
                {
                    if (PeekPendingOrActiveMode() != snapshot.PowerMode)
                        cleaned &= await SwitchGameModeAsync(snapshot.PowerMode);
                }
                finally { ExitModeSwitchGate(); }
            }
        }

        if (snapshot != null && !_disposed && !_gameModeStopping)
        {
            if (IsHardwareTuningEnabled)
            {
                var restoreReq = new DriverTuningRequest(
                    snapshot.PowerMode,
                    snapshot.CpuPl1Watts,
                    snapshot.CpuPl2Watts,
                    snapshot.CpuTauSeconds,
                    ApplyCpuLimits: true,
                    GpuPowerCapWatts: snapshot.GpuPowerLimitWatts,
                    ManageGpuPowerCap: EnableGpuPowerLimitControl);
                await Task.Run(() => ExecuteRequestedTuning(restoreReq), cancellationToken);
            }

            await Task.Run(() => (CpuBoostWriter ?? PowerLimitController.SetCpuBoost)(snapshot.CpuBoostMode), cancellationToken);
            await RunOnDispatcherAsync(() =>
            {
                Pl1Watts = snapshot.CpuPl1Watts;
                Pl2Watts = snapshot.CpuPl2Watts;
                TauSeconds = snapshot.CpuTauSeconds;
                CpuBoostMode = snapshot.CpuBoostMode;
            });

            await Task.Run(RestoreFanMode, cancellationToken);
        }

        if (endSession)
        {
            _exclusiveGameSession.ClearTemporaryOverrides();
            await RunOnDispatcherAsync(() => GameModeStatus = "");
        }

        return cleaned;
    }

    internal Task<bool> RestoreModeAfterGameAsync() => RestoreModeAfterGameAsync(ignoreManualModeChange: false);

    private async Task<bool> RestoreModeAfterGameAsync(bool ignoreManualModeChange)
    {
        if (_disposed || _gameModeStopping || !await TryEnterModeSwitchGateAsync()) return false;
        try
        {
            byte current = PeekPendingOrActiveMode();
            byte? restore = ignoreManualModeChange
                ? (_exclusiveGameSession.CapturedGlobalConfig?.PowerMode ?? GameRestoreMode(current))
                : _gameModeSession.RestoreMode(current);
            bool hadTuning = _activeGameTuning.HasValue;
            // A manual/AC mode takes precedence, but an inactive game GPU table still
            // needs its original bytes restored before leaving that mode behind.
            bool cleaned = await RestoreActiveGameTuningAsync(
                ignoreManualModeChange ? (restore ?? current) : GameRestoreMode(current));
            if (!hadTuning && restore is byte mode) cleaned &= await SwitchGameModeAsync(mode);
            if (cleaned) { _gameModeSession.End(current); GameModeStatus = ""; }
            return cleaned;
        }
        finally { ExitModeSwitchGate(); }
    }

    private void StopGameMode()
    {
        _gameModeStopping = true;
        _gameModeReady = false;
        ++_gameWatcherRevision;
        _gameLaunchWatcher?.Dispose();
        _gameLaunchWatcher = null;
        _exclusiveGameSession?.End();
    }

    public async Task PrepareGameModeShutdownAsync()
    {
        ++_gameWatcherRevision;
        _gameModeReady = false;
        _gameLaunchWatcher?.Dispose();
        _gameLaunchWatcher = null;
        try
        {
            bool restored = _exclusiveGameSession?.IsActive == true
                ? await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None)
                : await RestoreModeAfterGameAsync();
            if (!restored)
                AppLogger.Error($"Game tuning shutdown restoration incomplete: {GameModeStatus}");
        }
        finally { StopGameMode(); }
    }

    partial void OnSelectedGameProfileChanged(GameProfile? value)
    {
        OnPropertyChanged(nameof(HasSelectedGameProfile));
        if (value == null)
        {
            SelectedGameModeName = "";
            return;
        }
        _loadingGameProfile = true;
        try { SelectedGameModeName = value.ModeTitle; SelectedGameEnabled = value.Enabled; }
        finally { _loadingGameProfile = false; }
    }

    partial void OnSelectedGameModeNameChanged(string value)
    {
        if (_loadingGameProfile || SelectedGameProfile == null) return;
        int index = Array.IndexOf(ProfileManager.SourceProfileNames, value);
        if (index >= 0) SelectedGameProfile.PowerMode = ProfileManager.SourceProfileMode(index);
    }
    partial void OnSelectedGameEnabledChanged(bool value)
    {
        if (!_loadingGameProfile && SelectedGameProfile != null) SelectedGameProfile.Enabled = value;
    }

    private void SaveGameProfiles() => ConfigurationService.Instance.Update(config =>
    {
        var prev = config.Games;
        config.Games = new()
        {
            Enabled = IsGameModeEnabled,
            ArtworkCacheEnabled = ArtworkCacheEnabled,
            EnableGameBarIpc = prev?.EnableGameBarIpc ?? true,
            SteamGridDbApiKey = prev?.SteamGridDbApiKey,
            ShowPerformanceModeControl = ShowGamePerformanceModeControl,
            ShowCpuBoostControl = ShowGameCpuBoostControl,
            ShowCpuPowerLimitControl = ShowGameCpuPowerLimitControl,
            ShowGpuPowerLimitControl = ShowGameGpuPowerLimitControl,
            ScanDirectories = ScanDirectories.Where(d => !string.IsNullOrWhiteSpace(d)).Distinct(StringComparer.OrdinalIgnoreCase).ToList(),
            Profiles = GameProfiles.Select(profile => profile.Copy()).ToList()
        };
    });

    [RelayCommand]
    public void AddGameProfile()
    {
        bool previousSuppression = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Translate("Select a game executable"),
                Filter = "Executable (*.exe)|*.exe", CheckFileExists = true
            };
            if (picker.ShowDialog() != true) return;
            AddGameProfilePath(picker.FileName);
        }
        finally { App.SuppressAutoHide = previousSuppression; }
    }

    internal GameProfile? AddGameProfilePath(string executablePath)
    {
        string path = GameProfileStore.NormalizeExecutablePath(executablePath);
        if (string.IsNullOrWhiteSpace(path) || !path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) return null;
        var existing = GameProfiles.FirstOrDefault(p => string.Equals(p.ExecutablePath, path, StringComparison.OrdinalIgnoreCase));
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
        PopulateDefaultTuning(profile);
        GameProfiles.Add(profile);
        OnPropertyChanged(nameof(GameListHeight));
        SelectedGameProfile = profile;
        SaveGameProfiles();
        if (IsGameModeEnabled && _gameModeReady) _ = UpdateGameWatcherAsync();
        return profile;
    }

    internal void PopulateDefaultTuning(GameProfile profile)
    {
        var tuning = TuningStore.GetCurrent().Tuning;
        var saved = ProfileForMode(tuning, profile.PowerMode);
        tuning.FactoryDefaults.TryGetValue(ProfileManager.ModeToProfileName(profile.PowerMode), out var factory);
        profile.CpuPl1Watts ??= saved.CpuPl1Watts ?? factory?.CpuPl1Watts;
        profile.CpuPl2Watts ??= saved.CpuPl2Watts ?? factory?.CpuPl2Watts;
        profile.TauSeconds ??= saved.TauSeconds ?? factory?.TauSeconds;
        profile.GpuPowerCapWatts ??= saved.GpuPowerCapWatts;
        profile.CpuBoostMode ??= saved.EffectiveCpuBoostMode ?? 1;
    }

    internal bool SaveEditedGameProfile(GameProfile original, GameProfile edited, out string errorStatus)
    {
        if (!TryCreateGameTuningPlan(edited, out _, out errorStatus))
        {
            GameModeStatus = errorStatus;
            return false;
        }

        int index = GameProfiles.IndexOf(original);
        var committed = edited.Copy();
        if (index >= 0)
            GameProfiles[index] = committed;
        else
            GameProfiles.Add(committed);

        SelectedGameProfile = committed;
        SaveGameProfiles();
        if (IsGameModeEnabled && _gameModeReady) _ = UpdateGameWatcherAsync();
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

    internal int AddDiscoveredGameProfiles(IEnumerable<GameProfile> candidates)
    {
        int added = 0;
        GameProfile? lastAdded = null;
        foreach (var candidate in candidates)
        {
            if (candidate == null) continue;
            string normExe = GameProfileStore.NormalizeExecutablePath(candidate.ExecutablePath);
            bool duplicate = GameProfiles.Any(existing =>
                (!string.IsNullOrEmpty(existing.Id) && string.Equals(existing.Id, candidate.Id, StringComparison.OrdinalIgnoreCase)) ||
                (candidate.SteamAppId is int appId && appId > 0 && existing.SteamAppId == appId) ||
                (!string.IsNullOrEmpty(normExe) && string.Equals(GameProfileStore.NormalizeExecutablePath(existing.ExecutablePath), normExe, StringComparison.OrdinalIgnoreCase)));
            if (duplicate) continue;

            var profile = candidate.Copy();
            if (!ProfileManager.IsSupportedMode(profile.PowerMode))
                profile.PowerMode = 5;
            PopulateDefaultTuning(profile);
            GameProfiles.Add(profile);
            lastAdded = profile;
            added++;
        }

        if (added > 0)
        {
            OnPropertyChanged(nameof(GameListHeight));
            SelectedGameProfile = lastAdded ?? SelectedGameProfile;
            SaveGameProfiles();
            if (IsGameModeEnabled && _gameModeReady) _ = UpdateGameWatcherAsync();
        }
        return added;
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
        if (IsGameModeEnabled && _gameModeReady) _ = UpdateGameWatcherAsync();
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
