using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Windows.Input;
using PreySense.GameBar.Models;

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

    public sealed class WidgetViewModel : INotifyPropertyChanged
    {
        private readonly TuningSnapshot _globalSavedConfig;
        private TuningSnapshot _gameSavedProfile;
        private TuningSnapshot _current;

        private bool _isGameSessionActive;
        private string _simulatedGameTitle;
        private bool _isAdvancedExpanded;
        private bool _isCompactMode;
        private bool _isPinned;
        private double _widgetWidth;
        private string _statusMessage;

        public WidgetViewModel()
        {
            _globalSavedConfig = TuningSnapshot.CreateModeDefault(PerformanceMode.Balanced);
            _gameSavedProfile = TuningSnapshot.CreateModeDefault(PerformanceMode.Performance);
            _gameSavedProfile.ShowPerformanceOverlay = true;

            _isGameSessionActive = true;
            _simulatedGameTitle = "Cyberpunk 2077";
            _current = _gameSavedProfile.Clone();
            _widgetWidth = 400;
            _statusMessage = "Loaded saved game profile for Cyberpunk 2077 (simulated).";

            SaveForGameCommand = new RelayCommand(SaveForCurrentGame, () => IsGameSessionActive);
            RestoreSavedProfileCommand = new RelayCommand(RestoreSavedGameProfile, () => IsGameSessionActive && HasSavedGameProfile);
            RestoreGlobalConfigCommand = new RelayCommand(RestoreGlobalConfig, () => IsGameSessionActive || HasTemporarySessionChanges);
            ToggleAdvancedCommand = new RelayCommand(() => IsAdvancedExpanded = !IsAdvancedExpanded);

            DecrementPl1Command = new RelayCommand(() => CpuPl1Watts -= TuningSnapshot.PowerStepWatts, () => CpuPl1Watts > TuningSnapshot.MinPowerWatts);
            IncrementPl1Command = new RelayCommand(() => CpuPl1Watts += TuningSnapshot.PowerStepWatts, () => CpuPl1Watts < TuningSnapshot.MaxCpuPowerWatts);

            DecrementPl2Command = new RelayCommand(() => CpuPl2Watts -= TuningSnapshot.PowerStepWatts, () => CpuPl2Watts > TuningSnapshot.MinPowerWatts);
            IncrementPl2Command = new RelayCommand(() => CpuPl2Watts += TuningSnapshot.PowerStepWatts, () => CpuPl2Watts < TuningSnapshot.MaxCpuPowerWatts);

            DecrementGpuPowerCommand = new RelayCommand(() => GpuPowerLimitWatts -= TuningSnapshot.PowerStepWatts, () => GpuPowerLimitWatts > TuningSnapshot.MinPowerWatts);
            IncrementGpuPowerCommand = new RelayCommand(() => GpuPowerLimitWatts += TuningSnapshot.PowerStepWatts, () => GpuPowerLimitWatts < TuningSnapshot.MaxGpuPowerWatts);

            DecrementTauCommand = new RelayCommand(() => CpuTauIndex -= 1, () => CpuTauIndex > 0);
            IncrementTauCommand = new RelayCommand(() => CpuTauIndex += 1, () => CpuTauIndex < TuningSnapshot.TauSteps.Length - 1);

            DecrementCpuFanCommand = new RelayCommand(() => CustomCpuFanPercent -= 5, () => IsCustomFanMode && CustomCpuFanPercent > 0);
            IncrementCpuFanCommand = new RelayCommand(() => CustomCpuFanPercent += 5, () => IsCustomFanMode && CustomCpuFanPercent < 100);

            DecrementGpuFanCommand = new RelayCommand(() => CustomGpuFanPercent -= 5, () => IsCustomFanMode && CustomGpuFanPercent > 0);
            IncrementGpuFanCommand = new RelayCommand(() => CustomGpuFanPercent += 5, () => IsCustomFanMode && CustomGpuFanPercent < 100);
        }

        public event PropertyChangedEventHandler PropertyChanged;

        public string PrototypeBannerText => "PROTOTYPE \u2014 SIMULATED STATE (Not connected to PreySense hardware)";

        public IReadOnlyList<string> CpuBoostPolicyOptions => TuningSnapshot.CpuBoostPolicies;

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
                if (_isGameSessionActive)
                {
                    _current = (_gameSavedProfile ?? _globalSavedConfig).Clone();
                    StatusMessage = HasSavedGameProfile
                        ? "Gaming session active: loaded saved profile for " + _simulatedGameTitle + "."
                        : "Gaming session active: using global config for " + _simulatedGameTitle + ".";
                }
                else
                {
                    _current = _globalSavedConfig.Clone();
                    StatusMessage = "No active game session: reverted to global configuration.";
                }

                RaiseAllTuningPropertiesChanged();
                OnPropertyChanged();
                OnPropertyChanged(nameof(ActiveGameName));
                OnPropertyChanged(nameof(SessionStateBadgeText));
                OnPropertyChanged(nameof(ActiveProfileSourceLabel));
                OnPropertyChanged(nameof(HasTemporarySessionChanges));
                OnPropertyChanged(nameof(SessionBaselineSummary));
                RefreshCommandStates();
            }
        }

        public string ActiveGameName => IsGameSessionActive ? _simulatedGameTitle : "No Active Game";

        public string SessionStateBadgeText => IsGameSessionActive ? "GAMING SESSION ACTIVE" : "IDLE / GLOBAL";

        public bool HasSavedGameProfile => _gameSavedProfile != null;

        public bool HasTemporarySessionChanges
        {
            get
            {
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

                if (IsGameSessionActive && _gameSavedProfile != null)
                {
                    return "Saved Game Profile (" + _simulatedGameTitle + ")";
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
                    return "Matches saved profile for " + _simulatedGameTitle + ".";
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
                StatusMessage = "Switched to " + value + " mode defaults (simulated).";
                RaiseAllTuningPropertiesChanged();
                RefreshBaselineIndicators();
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
                    _current.CpuBoostPolicyIndex = 4; // Efficient Aggressive
                }

                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuBoostPolicyIndex));
                OnPropertyChanged(nameof(CpuBoostPolicyLabel));
                RefreshBaselineIndicators();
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
            }
        }

        public string CpuBoostPolicyLabel => TuningSnapshot.CpuBoostPolicies[CpuBoostPolicyIndex];

        public int CpuPl1Watts
        {
            get { return _current.CpuPl1Watts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, TuningSnapshot.MaxCpuPowerWatts);
                if (_current.CpuPl1Watts == snapped)
                {
                    return;
                }

                _current.CpuPl1Watts = snapped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuPl1Label));
                RefreshBaselineIndicators();
                RefreshCommandStates();
            }
        }

        public string CpuPl1Label => CpuPl1Watts + " W";

        public int CpuPl2Watts
        {
            get { return _current.CpuPl2Watts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, TuningSnapshot.MaxCpuPowerWatts);
                if (_current.CpuPl2Watts == snapped)
                {
                    return;
                }

                _current.CpuPl2Watts = snapped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(CpuPl2Label));
                RefreshBaselineIndicators();
                RefreshCommandStates();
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
            }
        }

        public string CpuTauLabel => TuningSnapshot.FormatTau(CpuTauIndex);

        public int GpuPowerLimitWatts
        {
            get { return _current.GpuPowerLimitWatts; }
            set
            {
                int snapped = SnapPower(value, TuningSnapshot.MinPowerWatts, TuningSnapshot.MaxGpuPowerWatts);
                if (_current.GpuPowerLimitWatts == snapped)
                {
                    return;
                }

                _current.GpuPowerLimitWatts = snapped;
                OnPropertyChanged();
                OnPropertyChanged(nameof(GpuPowerLimitLabel));
                RefreshBaselineIndicators();
                RefreshCommandStates();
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
                SelectedFanMode = value ? FanMode.Max : FanMode.Auto;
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
                StatusMessage = value
                    ? "Simulated PreySense Performance Overlay enabled."
                    : "Simulated PreySense Performance Overlay disabled.";
                RefreshBaselineIndicators();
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

        private void SaveForCurrentGame()
        {
            if (!IsGameSessionActive)
            {
                return;
            }

            _gameSavedProfile = _current.Clone();
            StatusMessage = "Saved current tuning to profile for " + _simulatedGameTitle + " (simulated).";
            OnPropertyChanged(nameof(HasSavedGameProfile));
            RefreshBaselineIndicators();
            RefreshCommandStates();
        }

        private void RestoreSavedGameProfile()
        {
            if (!IsGameSessionActive || _gameSavedProfile == null)
            {
                return;
            }

            _current = _gameSavedProfile.Clone();
            StatusMessage = "Restored saved profile for " + _simulatedGameTitle + " (simulated).";
            RaiseAllTuningPropertiesChanged();
            RefreshBaselineIndicators();
            RefreshCommandStates();
        }

        private void RestoreGlobalConfig()
        {
            _current = _globalSavedConfig.Clone();
            StatusMessage = "Restored PreySense global config (simulated).";
            RaiseAllTuningPropertiesChanged();
            RefreshBaselineIndicators();
            RefreshCommandStates();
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
    }
}
