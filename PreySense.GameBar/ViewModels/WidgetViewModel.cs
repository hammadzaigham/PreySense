using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Input;
using PreySense.GameBar.Models;
using PreySense.GameBar.Services;
using Windows.UI.Core;
using Windows.UI.Xaml;

namespace PreySense.GameBar.ViewModels
{
    public sealed class RelayCommand : ICommand
    {
        private readonly Action _execute;
        private readonly Func<bool> _canExecute;

        public RelayCommand(Action execute, Func<bool> canExecute = null)
        {
            _execute = execute ?? throw new ArgumentNullException(nameof(execute));
            _canExecute = canExecute;
        }

        public event EventHandler CanExecuteChanged;

        public bool CanExecute(object parameter)
        {
            return _canExecute == null || _canExecute();
        }

        public void Execute(object parameter)
        {
            if (CanExecute(parameter))
            {
                _execute();
            }
        }

        public void RaiseCanExecuteChanged()
        {
            CanExecuteChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    public sealed class WidgetViewModel : INotifyPropertyChanged, IDisposable
    {
        private static readonly TimeSpan SliderDebounceInterval = TimeSpan.FromMilliseconds(150);

        private readonly GameBarIpcClient _ipcClient;
        private readonly CoreDispatcher _dispatcher;
        private readonly DispatcherTimer _cpuPowerDebounceTimer;
        private readonly DispatcherTimer _gpuPowerDebounceTimer;
        private readonly DispatcherTimer _fanDutyDebounceTimer;

        private readonly TuningSnapshot _globalSavedConfig;
        private TuningSnapshot _gameSavedProfile;
        private TuningSnapshot _current;
        private GameBarIpcCapabilities _capabilities;

        private bool _isConnected;
        private bool _isConnecting;
        private bool _isApplyingRemoteState;
        private bool _isDisposed;

        private bool _remoteIsCustomTuning;
        private bool _remoteHasSavedProfile;
        private bool _remoteHasTemporaryOverrides;

        private bool _isGameSessionActive;
        private string _activeGameTitle;
        private bool _isAdvancedExpanded;
        private bool _isCompactMode;
        private bool _isPinned;
        private double _widgetWidth;
        private string _statusMessage;

        public WidgetViewModel()
        {
            _ipcClient = new GameBarIpcClient();
            _ipcClient.StateChanged += IpcClient_StateChanged;
            _ipcClient.Disconnected += IpcClient_Disconnected;

            _dispatcher = Window.Current != null ? Window.Current.Dispatcher : null;

            _cpuPowerDebounceTimer = CreateDebounceTimer(CpuPowerDebounceTimer_Tick);
            _gpuPowerDebounceTimer = CreateDebounceTimer(GpuPowerDebounceTimer_Tick);
            _fanDutyDebounceTimer = CreateDebounceTimer(FanDutyDebounceTimer_Tick);

            _capabilities = new GameBarIpcCapabilities();
            _globalSavedConfig = TuningSnapshot.CreateModeDefault(PerformanceMode.Balanced);
            _gameSavedProfile = TuningSnapshot.CreateModeDefault(PerformanceMode.Performance);
            _gameSavedProfile.ShowPerformanceOverlay = true;

            _isGameSessionActive = true;
            _activeGameTitle = "Cyberpunk 2077";
            _current = _gameSavedProfile.Clone();
            _widgetWidth = 400;
            _statusMessage = "PreySense not running \u2014 Preview Mode";

            ReconnectCommand = new RelayCommand(ExecuteReconnect, () => !IsConnecting);
            SaveForGameCommand = new RelayCommand(SaveForCurrentGame, () => IsGameSessionActive);
            RestoreSavedProfileCommand = new RelayCommand(RestoreSavedGameProfile, () => IsGameSessionActive && HasSavedGameProfile);
            RestoreGlobalConfigCommand = new RelayCommand(RestoreGlobalConfig, () => IsConnected || IsGameSessionActive || HasTemporarySessionChanges);
            ToggleAdvancedCommand = new RelayCommand(() => IsAdvancedExpanded = !IsAdvancedExpanded);

            DecrementPl1Command = new RelayCommand(() => CpuPl1Watts -= TuningSnapshot.PowerStepWatts, () => CpuPl1Watts > TuningSnapshot.MinPowerWatts);
            IncrementPl1Command = new RelayCommand(() => CpuPl1Watts += TuningSnapshot.PowerStepWatts, () => CpuPl1Watts < MaxCpuPowerWatts);

            DecrementPl2Command = new RelayCommand(() => CpuPl2Watts -= TuningSnapshot.PowerStepWatts, () => CpuPl2Watts > TuningSnapshot.MinPowerWatts);
            IncrementPl2Command = new RelayCommand(() => CpuPl2Watts += TuningSnapshot.PowerStepWatts, () => CpuPl2Watts < MaxCpuPowerWatts);

            DecrementGpuPowerCommand = new RelayCommand(() => GpuPowerLimitWatts -= TuningSnapshot.PowerStepWatts, () => GpuPowerLimitWatts > TuningSnapshot.MinPowerWatts);
            IncrementGpuPowerCommand = new RelayCommand(() => GpuPowerLimitWatts += TuningSnapshot.PowerStepWatts, () => GpuPowerLimitWatts < MaxGpuPowerWatts);

            DecrementTauCommand = new RelayCommand(() => CpuTauIndex -= 1, () => CpuTauIndex > 0);
            IncrementTauCommand = new RelayCommand(() => CpuTauIndex += 1, () => CpuTauIndex < TuningSnapshot.TauSteps.Length - 1);

            DecrementCpuFanCommand = new RelayCommand(() => CustomCpuFanPercent -= 5, () => IsCustomFanMode && CustomCpuFanPercent > 0);
            IncrementCpuFanCommand = new RelayCommand(() => CustomCpuFanPercent += 5, () => IsCustomFanMode && CustomCpuFanPercent < 100);

            DecrementGpuFanCommand = new RelayCommand(() => CustomGpuFanPercent -= 5, () => IsCustomFanMode && CustomGpuFanPercent > 0);
            IncrementGpuFanCommand = new RelayCommand(() => CustomGpuFanPercent += 5, () => IsCustomFanMode && CustomGpuFanPercent < 100);
        }

        public event PropertyChangedEventHandler PropertyChanged;

        public string ConnectionBannerText
        {
            get
            {
                if (IsConnecting)
                {
                    return "Connecting to PreySense...";
                }

                return IsConnected
                    ? "Connected to PreySense"
                    : "PreySense not running \u2014 Preview Mode";
            }
        }

        public bool IsConnected
        {
            get { return _isConnected; }
            private set
            {
                if (SetField(ref _isConnected, value))
                {
                    OnPropertyChanged(nameof(IsPreviewMode));
                    OnPropertyChanged(nameof(ConnectionBannerText));
                    OnPropertyChanged(nameof(OverlaySubtitleText));
                    RefreshBaselineIndicators();
                }
            }
        }

        public bool IsPreviewMode => !IsConnected;

        public bool IsConnecting
        {
            get { return _isConnecting; }
            private set
            {
                if (SetField(ref _isConnecting, value))
                {
                    OnPropertyChanged(nameof(ConnectionBannerText));
                    ReconnectCommand.RaiseCanExecuteChanged();
                }
            }
        }

        public string OverlaySubtitleText => IsConnected
            ? "Toggles PreySense's metrics overlay"
            : "Toggles PreySense's existing metrics overlay (preview)";

        public int MaxCpuPowerWatts => _capabilities != null ? _capabilities.CpuPl1MaxWatts : TuningSnapshot.MaxCpuPowerWatts;
        public int MaxGpuPowerWatts => _capabilities != null ? _capabilities.GpuMaxWatts : TuningSnapshot.MaxGpuPowerWatts;

        public IReadOnlyList<string> CpuBoostPolicyOptions => TuningSnapshot.CpuBoostPolicies;

        public RelayCommand ReconnectCommand { get; }
        public RelayCommand SaveForGameCommand { get; }
        public RelayCommand RestoreSavedProfileCommand { get; }
        public RelayCommand RestoreGlobalConfigCommand { get; }
        public RelayCommand ToggleAdvancedCommand { get; }

        public RelayCommand DecrementPl1Command { get; }
        public RelayCommand IncrementPl1Command { get; }
        public RelayCommand DecrementPl2Command { get; }
        public RelayCommand IncrementPl2Command { get; }
        public RelayCommand DecrementGpuPowerCommand { get; }
        public RelayCommand IncrementGpuPowerCommand { get; }
        public RelayCommand DecrementTauCommand { get; }
        public RelayCommand IncrementTauCommand { get; }
        public RelayCommand DecrementCpuFanCommand { get; }
        public RelayCommand IncrementCpuFanCommand { get; }
        public RelayCommand DecrementGpuFanCommand { get; }
        public RelayCommand IncrementGpuFanCommand { get; }

        public async Task ConnectAndSyncAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            if (_isDisposed || IsConnecting)
            {
                return;
            }

            IsConnecting = true;
            try
            {
                bool connected = await _ipcClient.ConnectAsync(cancellationToken);
                if (!connected)
                {
                    IsConnected = false;
                    StatusMessage = "PreySense not running \u2014 Preview Mode";
                    return;
                }

                GameBarIpcResponse capResponse = await _ipcClient.GetCapabilitiesAsync(cancellationToken);
                if (capResponse.Success && capResponse.Capabilities != null)
                {
                    _capabilities = capResponse.Capabilities;
                    OnPropertyChanged(nameof(MaxCpuPowerWatts));
                    OnPropertyChanged(nameof(MaxGpuPowerWatts));
                }

                GameBarIpcResponse stateResponse = await _ipcClient.GetStateSnapshotAsync(cancellationToken);
                if (stateResponse.Success && stateResponse.State != null)
                {
                    IsConnected = true;
                    ApplyRemoteStateSnapshot(stateResponse.State);
                    StatusMessage = "Connected to PreySense.";
                }
                else
                {
                    _ipcClient.Disconnect();
                    IsConnected = false;
                    StatusMessage = stateResponse.ErrorMessage ?? "Failed to read PreySense state.";
                }
            }
            catch (Exception ex)
            {
                _ipcClient.Disconnect();
                IsConnected = false;
                StatusMessage = "Connection error: " + ex.Message;
            }
            finally
            {
                IsConnecting = false;
            }
        }

        public void Disconnect()
        {
            StopAllDebounceTimers();
            _ipcClient.Disconnect();
            if (IsConnected)
            {
                IsConnected = false;
                StatusMessage = "Disconnected from PreySense.";
            }
        }

        public bool IsGameSessionActive
        {
            get { return _isGameSessionActive; }
            set
            {
                if (_isGameSessionActive == value)
                {
                    return;
                }

                _isGameSessionActive = value;
                if (!_isApplyingRemoteState && !IsConnected)
                {
                    if (_isGameSessionActive)
                    {
                        _current = (_gameSavedProfile ?? _globalSavedConfig).Clone();
                        StatusMessage = HasSavedGameProfile
                            ? "Gaming session active: loaded saved profile for " + _activeGameTitle + "."
                            : "Gaming session active: using global config for " + _activeGameTitle + ".";
                    }
                    else
                    {
                        _current = _globalSavedConfig.Clone();
                        StatusMessage = "No active game session: reverted to global configuration.";
                    }

                    RaiseAllTuningPropertiesChanged();
                }

                OnPropertyChanged();
                OnPropertyChanged(nameof(ActiveGameName));
                OnPropertyChanged(nameof(SessionStateBadgeText));
                OnPropertyChanged(nameof(ActiveProfileSourceLabel));
                OnPropertyChanged(nameof(HasTemporarySessionChanges));
                OnPropertyChanged(nameof(SessionBaselineSummary));
                RefreshCommandStates();
            }
        }

        public string ActiveGameName => IsGameSessionActive
            ? (!string.IsNullOrWhiteSpace(_activeGameTitle) ? _activeGameTitle : "Active Game")
            : "No Active Game";

        public string SessionStateBadgeText => IsGameSessionActive ? "GAMING SESSION ACTIVE" : "IDLE / GLOBAL";

        public bool HasSavedGameProfile => IsConnected ? _remoteHasSavedProfile : (_gameSavedProfile != null);

        public bool HasTemporarySessionChanges
        {
            get
            {
                if (IsConnected)
                {
                    return _remoteHasTemporaryOverrides;
                }

                TuningSnapshot baseline = IsGameSessionActive && _gameSavedProfile != null
                    ? _gameSavedProfile
                    : _globalSavedConfig;
                return !_current.MatchesTuning(baseline);
            }
        }

        public string ActiveProfileSourceLabel
        {
            get
            {
                if (HasTemporarySessionChanges)
                {
                    return IsGameSessionActive
                        ? "Temporary Session Override (unsaved)"
                        : "Unsaved Global Adjustment";
                }

                if (IsGameSessionActive && HasSavedGameProfile)
                {
                    return "Saved Game Profile (" + ActiveGameName + ")";
                }

                return "Global Config";
            }
        }

        public string SessionBaselineSummary
        {
            get
            {
                if (HasTemporarySessionChanges)
                {
                    return "Changes apply to this session only until you click Save for this game.";
                }

                if (IsGameSessionActive)
                {
                    return HasSavedGameProfile
                        ? "Matches saved profile for " + ActiveGameName + "."
                        : "Using PreySense global baseline for " + ActiveGameName + ".";
                }

                return "Using PreySense global baseline.";
            }
        }

        public string StatusMessage
        {
            get { return _statusMessage; }
            private set { SetField(ref _statusMessage, value); }
        }

        public PerformanceMode SelectedMode
        {
            get { return _current.Mode; }
            set
            {
                if (_current.Mode == value && !IsCustomProfile)
                {
                    return;
                }

                bool preserveOverlay = _current.ShowPerformanceOverlay;
                _current = TuningSnapshot.CreateModeDefault(value);
                _current.ShowPerformanceOverlay = preserveOverlay;

                if (_isApplyingRemoteState)
                {
                    RaiseAllTuningPropertiesChanged();
                    RefreshBaselineIndicators();
                    return;
                }

                if (IsConnected)
                {
                    StatusMessage = "Applying " + value + " mode...";
                    RaiseAllTuningPropertiesChanged();
                    RefreshBaselineIndicators();
                    FireAndForgetCommand(() => _ipcClient.SetPerformanceModeAsync(MapModeToByte(value)));
                }
                else
                {
                    StatusMessage = "Switched to " + value + " mode defaults (preview).";
                    RaiseAllTuningPropertiesChanged();
                    RefreshBaselineIndicators();
                }
            }
        }

        public bool IsEcoMode => SelectedMode == PerformanceMode.Eco;
        public bool IsQuietMode => SelectedMode == PerformanceMode.Quiet;
        public bool IsBalancedMode => SelectedMode == PerformanceMode.Balanced;
        public bool IsPerformanceMode => SelectedMode == PerformanceMode.Performance;
        public bool IsTurboMode => SelectedMode == PerformanceMode.Turbo;

        public bool IsCustomProfile
        {
            get
            {
                if (IsConnected)
                {
                    return _remoteIsCustomTuning;
                }

                TuningSnapshot factory = TuningSnapshot.CreateModeDefault(_current.Mode);
                factory.ShowPerformanceOverlay = _current.ShowPerformanceOverlay;
                return !_current.MatchesTuning(factory);
            }
        }

        public string ActiveModeSummaryLabel => IsCustomProfile
            ? SelectedMode + " \u2022 Custom"
            : SelectedMode.ToString();

        public bool CpuBoostEnabled
        {
            get { return _current.CpuBoostEnabled; }
            set
            {
                if (_current.CpuBoostEnabled == value)
                {
                    return;
                }

                _current.CpuBoostEnabled = value;
                if (!value)
                {
                    _current.CpuBoostPolicyIndex = 0;
                }
                else if (_current.CpuBoostPolicyIndex == 0)
                {
                    _current.CpuBoostPolicyIndex = 4;
                }

                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuBoostPolicyIndex));
                OnPropertyChanged(nameof(CpuBoostPolicyLabel));
                RefreshBaselineIndicators();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    int boostMode = _current.CpuBoostPolicyIndex;
                    FireAndForgetCommand(() => _ipcClient.SetCpuBoostAsync(boostMode));
                }
            }
        }

        public int CpuBoostPolicyIndex
        {
            get { return _current.CpuBoostPolicyIndex; }
            set
            {
                int clamped = Math.Max(0, Math.Min(TuningSnapshot.CpuBoostPolicies.Length - 1, value));
                if (_current.CpuBoostPolicyIndex == clamped)
                {
                    return;
                }

                _current.CpuBoostPolicyIndex = clamped;
                _current.CpuBoostEnabled = clamped > 0;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuBoostEnabled));
                OnPropertyChanged(nameof(CpuBoostPolicyLabel));
                RefreshBaselineIndicators();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    FireAndForgetCommand(() => _ipcClient.SetCpuBoostAsync(clamped));
                }
            }
        }

        public string CpuBoostPolicyLabel => TuningSnapshot.CpuBoostPolicies[CpuBoostPolicyIndex];

        public int CpuPl1Watts
        {
            get { return _current.CpuPl1Watts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, MaxCpuPowerWatts);
                if (_current.CpuPl1Watts == snapped)
                {
                    return;
                }

                _current.CpuPl1Watts = snapped;
                if (_current.CpuPl2Watts < snapped)
                {
                    _current.CpuPl2Watts = snapped;
                    OnPropertyChanged(nameof(CpuPl2Watts));
                    OnPropertyChanged(nameof(CpuPl2Label));
                }

                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuPl1Label));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    RestartTimer(_cpuPowerDebounceTimer);
                }
            }
        }

        public string CpuPl1Label => CpuPl1Watts + " W";

        public int CpuPl2Watts
        {
            get { return _current.CpuPl2Watts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, MaxCpuPowerWatts);
                if (snapped < _current.CpuPl1Watts)
                {
                    snapped = _current.CpuPl1Watts;
                }

                if (_current.CpuPl2Watts == snapped)
                {
                    return;
                }

                _current.CpuPl2Watts = snapped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuPl2Label));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    RestartTimer(_cpuPowerDebounceTimer);
                }
            }
        }

        public string CpuPl2Label => CpuPl2Watts + " W";

        public int CpuTauIndex
        {
            get { return _current.CpuTauIndex; }
            set
            {
                int clamped = Math.Max(0, Math.Min(TuningSnapshot.TauSteps.Length - 1, value));
                if (_current.CpuTauIndex == clamped)
                {
                    return;
                }

                _current.CpuTauIndex = clamped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuTauLabel));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    RestartTimer(_cpuPowerDebounceTimer);
                }
            }
        }

        public string CpuTauLabel => TuningSnapshot.FormatTau(CpuTauIndex);

        public int GpuPowerLimitWatts
        {
            get { return _current.GpuPowerLimitWatts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, MaxGpuPowerWatts);
                if (_current.GpuPowerLimitWatts == snapped)
                {
                    return;
                }

                _current.GpuPowerLimitWatts = snapped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(GpuPowerLimitLabel));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    RestartTimer(_gpuPowerDebounceTimer);
                }
            }
        }

        public string GpuPowerLimitLabel => GpuPowerLimitWatts + " W";

        public FanMode SelectedFanMode
        {
            get { return _current.FanMode; }
            set
            {
                if (_current.FanMode == value)
                {
                    return;
                }

                _current.FanMode = value;
                OnPropertyChanged();
                OnPropertyChanged(nameof(IsAutoFanMode));
                OnPropertyChanged(nameof(IsMaxFanMode));
                OnPropertyChanged(nameof(IsCustomFanMode));
                OnPropertyChanged(nameof(IsMaxFanQuickToggle));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    int? cpuDuty = value == FanMode.Custom ? _current.CustomCpuFanPercent : (int?)null;
                    int? gpuDuty = value == FanMode.Custom ? _current.CustomGpuFanPercent : (int?)null;
                    FireAndForgetCommand(() => _ipcClient.SetFanModeAsync(value, cpuDuty, gpuDuty));
                }
            }
        }

        public bool IsAutoFanMode => SelectedFanMode == FanMode.Auto;
        public bool IsMaxFanMode => SelectedFanMode == FanMode.Max;
        public bool IsCustomFanMode => SelectedFanMode == FanMode.Custom;

        public bool IsMaxFanQuickToggle
        {
            get { return SelectedFanMode == FanMode.Max; }
            set
            {
                FanMode target = value ? FanMode.Max : FanMode.Auto;
                if (_current.FanMode == target)
                {
                    return;
                }

                _current.FanMode = target;
                OnPropertyChanged(nameof(SelectedFanMode));
                OnPropertyChanged(nameof(IsAutoFanMode));
                OnPropertyChanged(nameof(IsMaxFanMode));
                OnPropertyChanged(nameof(IsCustomFanMode));
                OnPropertyChanged();
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected)
                {
                    FireAndForgetCommand(() => _ipcClient.SetMaxFanAsync(value));
                }
            }
        }

        public int CustomCpuFanPercent
        {
            get { return _current.CustomCpuFanPercent; }
            set
            {
                int clamped = Math.Max(0, Math.Min(100, value));
                if (_current.CustomCpuFanPercent == clamped)
                {
                    return;
                }

                _current.CustomCpuFanPercent = clamped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CustomCpuFanLabel));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected && SelectedFanMode == FanMode.Custom)
                {
                    RestartTimer(_fanDutyDebounceTimer);
                }
            }
        }

        public string CustomCpuFanLabel => CustomCpuFanPercent + "%";

        public int CustomGpuFanPercent
        {
            get { return _current.CustomGpuFanPercent; }
            set
            {
                int clamped = Math.Max(0, Math.Min(100, value));
                if (_current.CustomGpuFanPercent == clamped)
                {
                    return;
                }

                _current.CustomGpuFanPercent = clamped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CustomGpuFanLabel));
                RefreshBaselineIndicators();
                RefreshCommandStates();

                if (!_isApplyingRemoteState && IsConnected && SelectedFanMode == FanMode.Custom)
                {
                    RestartTimer(_fanDutyDebounceTimer);
                }
            }
        }

        public string CustomGpuFanLabel => CustomGpuFanPercent + "%";

        public bool ShowPerformanceOverlay
        {
            get { return _current.ShowPerformanceOverlay; }
            set
            {
                if (_current.ShowPerformanceOverlay == value)
                {
                    return;
                }

                _current.ShowPerformanceOverlay = value;
                OnPropertyChanged();
                RefreshBaselineIndicators();

                if (_isApplyingRemoteState)
                {
                    return;
                }

                if (IsConnected)
                {
                    StatusMessage = value
                        ? "Enabling PreySense Performance Overlay..."
                        : "Disabling PreySense Performance Overlay...";
                    FireAndForgetCommand(() => _ipcClient.SetOverlayVisibilityAsync(value));
                }
                else
                {
                    StatusMessage = value
                        ? "Simulated PreySense Performance Overlay enabled."
                        : "Simulated PreySense Performance Overlay disabled.";
                }
            }
        }

        public bool IsAdvancedExpanded
        {
            get { return _isAdvancedExpanded; }
            set
            {
                if (SetField(ref _isAdvancedExpanded, value))
                {
                    OnPropertyChanged(nameof(AdvancedToggleLabel));
                }
            }
        }

        public string AdvancedToggleLabel => IsAdvancedExpanded ? "Hide Advanced Tuning" : "Advanced Tuning";

        public bool IsCompactMode
        {
            get { return _isCompactMode; }
            set
            {
                if (SetField(ref _isCompactMode, value))
                {
                    OnPropertyChanged(nameof(IsNarrowLayout));
                }
            }
        }

        public bool IsPinned
        {
            get { return _isPinned; }
            set { SetField(ref _isPinned, value); }
        }

        public double WidgetWidth
        {
            get { return _widgetWidth; }
            set
            {
                if (SetField(ref _widgetWidth, value))
                {
                    OnPropertyChanged(nameof(IsNarrowLayout));
                }
            }
        }

        public bool IsNarrowLayout => IsCompactMode || WidgetWidth < 380;

        private async void ExecuteReconnect()
        {
            await ConnectAndSyncAsync();
        }

        private void SaveForCurrentGame()
        {
            if (!IsGameSessionActive)
            {
                return;
            }

            if (IsConnected)
            {
                StatusMessage = "Saving profile for " + ActiveGameName + "...";
                FireAndForgetCommand(() => _ipcClient.SaveActiveGameProfileAsync());
                return;
            }

            _gameSavedProfile = _current.Clone();
            StatusMessage = "Saved current tuning to profile for " + ActiveGameName + " (preview).";
            OnPropertyChanged(nameof(HasSavedGameProfile));
            RefreshBaselineIndicators();
            RefreshCommandStates();
        }

        private void RestoreSavedGameProfile()
        {
            if (!IsGameSessionActive || !HasSavedGameProfile)
            {
                return;
            }

            if (IsConnected)
            {
                StatusMessage = "Restoring saved profile for " + ActiveGameName + "...";
                FireAndForgetCommand(() => _ipcClient.RestoreSavedGameProfileAsync());
                return;
            }

            _current = _gameSavedProfile.Clone();
            StatusMessage = "Restored saved profile for " + ActiveGameName + " (preview).";
            RaiseAllTuningPropertiesChanged();
            RefreshBaselineIndicators();
            RefreshCommandStates();
        }

        private void RestoreGlobalConfig()
        {
            if (IsConnected)
            {
                StatusMessage = "Restoring PreySense global config...";
                FireAndForgetCommand(() => _ipcClient.RestoreGlobalConfigAsync());
                return;
            }

            _current = _globalSavedConfig.Clone();
            StatusMessage = "Restored PreySense global config (preview).";
            RaiseAllTuningPropertiesChanged();
            RefreshBaselineIndicators();
            RefreshCommandStates();
        }

        private async void FireAndForgetCommand(Func<Task<GameBarIpcResponse>> action)
        {
            try
            {
                GameBarIpcResponse response = await action();
                await RunOnUiThreadAsync(() =>
                {
                    if (_isDisposed)
                    {
                        return;
                    }

                    if (response.Success)
                    {
                        if (response.State != null)
                        {
                            ApplyRemoteStateSnapshot(response.State);
                        }
                        StatusMessage = "Applied to PreySense.";
                    }
                    else
                    {
                        StatusMessage = response.ErrorMessage ?? "PreySense command failed.";
                    }
                });
            }
            catch (Exception ex)
            {
                await RunOnUiThreadAsync(() =>
                {
                    if (!_isDisposed)
                    {
                        StatusMessage = "IPC error: " + ex.Message;
                    }
                });
            }
        }

        private async void IpcClient_StateChanged(object sender, GameBarStateChangedEventArgs e)
        {
            if (_isDisposed || e == null || e.State == null)
            {
                return;
            }

            await RunOnUiThreadAsync(() =>
            {
                if (_isDisposed || !IsConnected)
                {
                    return;
                }

                ApplyRemoteStateSnapshot(e.State);
                if (!string.IsNullOrWhiteSpace(e.Reason))
                {
                    StatusMessage = "Synced: " + e.Reason;
                }
            });
        }

        private async void IpcClient_Disconnected(object sender, EventArgs e)
        {
            if (_isDisposed)
            {
                return;
            }

            await RunOnUiThreadAsync(() =>
            {
                if (_isDisposed)
                {
                    return;
                }

                StopAllDebounceTimers();
                IsConnected = false;
                StatusMessage = "PreySense not running \u2014 Preview Mode";
            });
        }

        private void ApplyRemoteStateSnapshot(GameBarIpcStateSnapshot snapshot)
        {
            if (snapshot == null)
            {
                return;
            }

            _isApplyingRemoteState = true;
            try
            {
                _current.Mode = MapByteToMode(snapshot.PerformanceMode);
                _current.CpuPl1Watts = SnapPower(snapshot.CpuPl1Watts, TuningSnapshot.MinPowerWatts, MaxCpuPowerWatts);
                _current.CpuPl2Watts = SnapPower(snapshot.CpuPl2Watts, TuningSnapshot.MinPowerWatts, MaxCpuPowerWatts);
                _current.CpuTauIndex = FindClosestTauIndex(snapshot.CpuTauSeconds);
                _current.CpuBoostPolicyIndex = Math.Max(0, Math.Min(TuningSnapshot.CpuBoostPolicies.Length - 1, snapshot.CpuBoostMode));
                _current.CpuBoostEnabled = _current.CpuBoostPolicyIndex > 0;
                _current.GpuPowerLimitWatts = snapshot.GpuPowerLimitWatts.HasValue
                    ? SnapPower(snapshot.GpuPowerLimitWatts.Value, TuningSnapshot.MinPowerWatts, MaxGpuPowerWatts)
                    : MaxGpuPowerWatts;
                _current.FanMode = snapshot.IsMaxFanEnabled ? FanMode.Max : snapshot.FanMode;
                _current.CustomCpuFanPercent = Math.Max(0, Math.Min(100, snapshot.ManualCpuFanDutyPercent));
                _current.CustomGpuFanPercent = Math.Max(0, Math.Min(100, snapshot.ManualGpuFanDutyPercent));
                _current.ShowPerformanceOverlay = snapshot.IsOverlayVisible;

                _remoteIsCustomTuning = snapshot.IsCustomTuning;

                if (snapshot.ActiveSession != null)
                {
                    _isGameSessionActive = snapshot.ActiveSession.IsActive;
                    _activeGameTitle = !string.IsNullOrWhiteSpace(snapshot.ActiveSession.GameName)
                        ? snapshot.ActiveSession.GameName
                        : snapshot.ActiveSession.ProcessName;
                    _remoteHasSavedProfile = snapshot.ActiveSession.HasSavedProfile;
                    _remoteHasTemporaryOverrides = snapshot.ActiveSession.HasTemporaryOverrides;
                }
                else
                {
                    _isGameSessionActive = false;
                    _activeGameTitle = null;
                    _remoteHasSavedProfile = false;
                    _remoteHasTemporaryOverrides = false;
                }

                RaiseAllTuningPropertiesChanged();
                OnPropertyChanged(nameof(IsGameSessionActive));
                OnPropertyChanged(nameof(ActiveGameName));
                OnPropertyChanged(nameof(SessionStateBadgeText));
                OnPropertyChanged(nameof(HasSavedGameProfile));
                RefreshBaselineIndicators();
            }
            finally
            {
                _isApplyingRemoteState = false;
            }
        }

        private DispatcherTimer CreateDebounceTimer(EventHandler<object> handler)
        {
            DispatcherTimer timer = new DispatcherTimer
            {
                Interval = SliderDebounceInterval
            };
            timer.Tick += handler;
            return timer;
        }

        private void RestartTimer(DispatcherTimer timer)
        {
            timer.Stop();
            timer.Start();
        }

        private void StopAllDebounceTimers()
        {
            _cpuPowerDebounceTimer.Stop();
            _gpuPowerDebounceTimer.Stop();
            _fanDutyDebounceTimer.Stop();
        }

        private void CpuPowerDebounceTimer_Tick(object sender, object e)
        {
            _cpuPowerDebounceTimer.Stop();
            if (_isDisposed || !IsConnected)
            {
                return;
            }

            int pl1 = _current.CpuPl1Watts;
            int pl2 = _current.CpuPl2Watts;
            int tauSeconds = TuningSnapshot.TauSteps[_current.CpuTauIndex];
            FireAndForgetCommand(() => _ipcClient.SetCpuPowerLimitsAsync(pl1, pl2, tauSeconds));
        }

        private void GpuPowerDebounceTimer_Tick(object sender, object e)
        {
            _gpuPowerDebounceTimer.Stop();
            if (_isDisposed || !IsConnected)
            {
                return;
            }

            int watts = _current.GpuPowerLimitWatts;
            FireAndForgetCommand(() => _ipcClient.SetGpuPowerLimitAsync(watts));
        }

        private void FanDutyDebounceTimer_Tick(object sender, object e)
        {
            _fanDutyDebounceTimer.Stop();
            if (_isDisposed || !IsConnected || SelectedFanMode != FanMode.Custom)
            {
                return;
            }

            int cpuDuty = _current.CustomCpuFanPercent;
            int gpuDuty = _current.CustomGpuFanPercent;
            FireAndForgetCommand(() => _ipcClient.SetFanModeAsync(FanMode.Custom, cpuDuty, gpuDuty));
        }

        private Task RunOnUiThreadAsync(Action action)
        {
            if (_dispatcher == null || _dispatcher.HasThreadAccess)
            {
                action();
                return Task.CompletedTask;
            }

            return _dispatcher.RunAsync(CoreDispatcherPriority.Normal, () => action()).AsTask();
        }

        private static byte MapModeToByte(PerformanceMode mode)
        {
            switch (mode)
            {
                case PerformanceMode.Eco:
                    return 0x06;
                case PerformanceMode.Quiet:
                    return 0x00;
                case PerformanceMode.Performance:
                    return 0x04;
                case PerformanceMode.Turbo:
                    return 0x05;
                case PerformanceMode.Balanced:
                default:
                    return 0x01;
            }
        }

        private static PerformanceMode MapByteToMode(byte mode)
        {
            switch (mode)
            {
                case 0x06:
                    return PerformanceMode.Eco;
                case 0x00:
                    return PerformanceMode.Quiet;
                case 0x04:
                    return PerformanceMode.Performance;
                case 0x05:
                    return PerformanceMode.Turbo;
                case 0x01:
                default:
                    return PerformanceMode.Balanced;
            }
        }

        private static int FindClosestTauIndex(int tauSeconds)
        {
            int bestIndex = TuningSnapshot.FactoryTauIndex;
            int bestDiff = int.MaxValue;
            for (int i = 0; i < TuningSnapshot.TauSteps.Length; i++)
            {
                int diff = Math.Abs(TuningSnapshot.TauSteps[i] - tauSeconds);
                if (diff < bestDiff)
                {
                    bestDiff = diff;
                    bestIndex = i;
                }
            }
            return bestIndex;
        }

        private static int SnapPower(int watts, int min, int max)
        {
            int clamped = Math.Max(min, Math.Min(max, watts));
            int snapped = ((clamped + (TuningSnapshot.PowerStepWatts / 2)) / TuningSnapshot.PowerStepWatts) * TuningSnapshot.PowerStepWatts;
            return Math.Max(min, Math.Min(max, snapped));
        }

        private void RefreshBaselineIndicators()
        {
            OnPropertyChanged(nameof(IsCustomProfile));
            OnPropertyChanged(nameof(ActiveModeSummaryLabel));
            OnPropertyChanged(nameof(HasTemporarySessionChanges));
            OnPropertyChanged(nameof(ActiveProfileSourceLabel));
            OnPropertyChanged(nameof(SessionBaselineSummary));
            RefreshCommandStates();
        }

        private void RaiseAllTuningPropertiesChanged()
        {
            OnPropertyChanged(nameof(SelectedMode));
            OnPropertyChanged(nameof(IsEcoMode));
            OnPropertyChanged(nameof(IsQuietMode));
            OnPropertyChanged(nameof(IsBalancedMode));
            OnPropertyChanged(nameof(IsPerformanceMode));
            OnPropertyChanged(nameof(IsTurboMode));
            OnPropertyChanged(nameof(IsCustomProfile));
            OnPropertyChanged(nameof(ActiveModeSummaryLabel));
            OnPropertyChanged(nameof(CpuBoostEnabled));
            OnPropertyChanged(nameof(CpuBoostPolicyIndex));
            OnPropertyChanged(nameof(CpuBoostPolicyLabel));
            OnPropertyChanged(nameof(CpuPl1Watts));
            OnPropertyChanged(nameof(CpuPl1Label));
            OnPropertyChanged(nameof(CpuPl2Watts));
            OnPropertyChanged(nameof(CpuPl2Label));
            OnPropertyChanged(nameof(CpuTauIndex));
            OnPropertyChanged(nameof(CpuTauLabel));
            OnPropertyChanged(nameof(GpuPowerLimitWatts));
            OnPropertyChanged(nameof(GpuPowerLimitLabel));
            OnPropertyChanged(nameof(SelectedFanMode));
            OnPropertyChanged(nameof(IsAutoFanMode));
            OnPropertyChanged(nameof(IsMaxFanMode));
            OnPropertyChanged(nameof(IsCustomFanMode));
            OnPropertyChanged(nameof(IsMaxFanQuickToggle));
            OnPropertyChanged(nameof(CustomCpuFanPercent));
            OnPropertyChanged(nameof(CustomCpuFanLabel));
            OnPropertyChanged(nameof(CustomGpuFanPercent));
            OnPropertyChanged(nameof(CustomGpuFanLabel));
            OnPropertyChanged(nameof(ShowPerformanceOverlay));
        }

        private void RefreshCommandStates()
        {
            ReconnectCommand.RaiseCanExecuteChanged();
            SaveForGameCommand.RaiseCanExecuteChanged();
            RestoreSavedProfileCommand.RaiseCanExecuteChanged();
            RestoreGlobalConfigCommand.RaiseCanExecuteChanged();
            DecrementPl1Command.RaiseCanExecuteChanged();
            IncrementPl1Command.RaiseCanExecuteChanged();
            DecrementPl2Command.RaiseCanExecuteChanged();
            IncrementPl2Command.RaiseCanExecuteChanged();
            DecrementGpuPowerCommand.RaiseCanExecuteChanged();
            IncrementGpuPowerCommand.RaiseCanExecuteChanged();
            DecrementTauCommand.RaiseCanExecuteChanged();
            IncrementTauCommand.RaiseCanExecuteChanged();
            DecrementCpuFanCommand.RaiseCanExecuteChanged();
            IncrementCpuFanCommand.RaiseCanExecuteChanged();
            DecrementGpuFanCommand.RaiseCanExecuteChanged();
            IncrementGpuFanCommand.RaiseCanExecuteChanged();
        }

        private bool SetField<T>(ref T field, T value, [CallerMemberName] string propertyName = null)
        {
            if (EqualityComparer<T>.Default.Equals(field, value))
            {
                return false;
            }

            field = value;
            OnPropertyChanged(propertyName);
            return true;
        }

        private void OnPropertyChanged([CallerMemberName] string propertyName = null)
        {
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
        }

        public void Dispose()
        {
            if (_isDisposed)
            {
                return;
            }

            _isDisposed = true;
            StopAllDebounceTimers();
            _ipcClient.StateChanged -= IpcClient_StateChanged;
            _ipcClient.Disconnected -= IpcClient_Disconnected;
            _ipcClient.Dispose();
        }
    }
}
