using System;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        // Battery Care Limit
        [ObservableProperty] private bool _isBatteryLimitEnabled = true;
        [ObservableProperty] private int _batteryLimitPercent = 80;

        // Platform Features
        [ObservableProperty] private bool _isRunOnStartupEnabled = false;

        private int _startupPreferenceRevision;
        private int _startupPreferenceReads;
        private bool _startupPreferenceWriteInProgress;
        public bool CanChangeRunOnStartup => !ExperimentalBuild.IsEnabled && _startupPreferenceReads == 0 && !_startupPreferenceWriteInProgress;

        private readonly IStartupTaskService? _startupTaskService;
        private Task? _startupPreferenceRefresh;
        internal Func<bool>? StartupPreferenceReader { get; set; }

        internal Task RefreshStartupPreferenceAsync()
        {
            if (_disposed || ExperimentalBuild.IsEnabled) return Task.CompletedTask;
            // Opening Settings during initial discovery shares the active query.
            if (_startupPreferenceRefresh is { IsCompleted: false }) return _startupPreferenceRefresh;
            return _startupPreferenceRefresh = RefreshStartupPreferenceCoreAsync();
        }

        private async Task RefreshStartupPreferenceCoreAsync()
        {
            _startupPreferenceReads++;
            OnPropertyChanged(nameof(CanChangeRunOnStartup));
            try
            {
                int revision = _startupPreferenceRevision;
                var startupTasks = _startupTaskService ?? StartupTaskService.Current;
                var read = StartupPreferenceReader ?? startupTasks.ReconcileExistingTask;
                bool enabled = await Task.Run(read);
                if (!_disposed && revision == _startupPreferenceRevision) IsRunOnStartupEnabled = enabled;
            }
            catch (Exception ex) { AppLogger.Error($"Startup preference read failed: {ex}"); }
            finally
            {
                _startupPreferenceReads--;
                OnPropertyChanged(nameof(CanChangeRunOnStartup));
            }
        }

        [RelayCommand]
        public async Task ToggleRunOnStartupAsync()
        {
            if (_disposed || ExperimentalBuild.IsEnabled) return;
            _startupPreferenceRevision++;
            _startupPreferenceWriteInProgress = true;
            OnPropertyChanged(nameof(CanChangeRunOnStartup));
            try
            {
                bool enable = IsRunOnStartupEnabled;
                var startupTasks = _startupTaskService ?? StartupTaskService.Current;
                var result = await Task.Run(() =>
                {
                    bool success = startupTasks.SetStartupEnabled(enable);
                    // Create already verifies XML readback; a successful delete is serialized with repair.
                    return (success, enabled: success ? enable : startupTasks.IsStartupEnabled());
                });
                if (_disposed) return;
                IsRunOnStartupEnabled = result.enabled;
                bool success = result.success && result.enabled == enable;
                if (success)
                {
                    DiagnosticMessage = enable ? "Run on Startup: Enabled (Elevated Task)" : "Run on Startup: Disabled";
                }
                else
                {
                    IsRunOnStartupEnabled = result.enabled;
                    DiagnosticMessage = "Startup config failed: check permissions";
                }
            }
            catch (Exception ex)
            {
                IsRunOnStartupEnabled = !IsRunOnStartupEnabled;
                DiagnosticMessage = $"Startup config failed: {ex.Message}";
            }
            finally
            {
                _startupPreferenceWriteInProgress = false;
                OnPropertyChanged(nameof(CanChangeRunOnStartup));
            }
        }

        [RelayCommand]
        public async Task ToggleBatteryLimitAsync()
        {
            if (_disposed) return;
            bool enabled = !IsBatteryLimitEnabled;
            try
            {
                bool applied = await Task.Run(() => _hw.SetBatteryChargeLimit(enabled ? 1 : 0));
                if (_disposed) return;
                if (!applied)
                {
                    OnPropertyChanged(nameof(IsBatteryLimitEnabled));
                    DiagnosticMessage = "Battery limit update failed.";
                    return;
                }
                IsBatteryLimitEnabled = enabled;
                BatteryLimitPercent = enabled ? 80 : 100;
                QueuePersistSessionSettings();
                DiagnosticMessage = enabled ? "Battery Care Limit Active (80%)" : "Battery Charge Limit Disabled (100%)";
            }
            catch (Exception ex)
            {
                OnPropertyChanged(nameof(IsBatteryLimitEnabled));
                DiagnosticMessage = $"Battery limit update failed: {ex.Message}";
            }
        }

    }
}
