using System;
using System.Collections.ObjectModel;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Gpu;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        // Display & Vision
        [ObservableProperty] private int _currentRefreshRate;
        [ObservableProperty] private bool _isAutoRefreshRateEnabled = false;
        [ObservableProperty] private bool _is60HzSupported = false;
        [ObservableProperty] private bool _is120HzSupported = false;
        [ObservableProperty] private bool _is240HzSupported;
        [ObservableProperty] private bool _isAutoRefreshRateVisible = true;

        public ObservableCollection<string> AvailableRefreshRates { get; } = new();
        [ObservableProperty] private string? _selectedRefreshRateOption;

        private readonly object _displaySettingsDebounceLock = new();
        private CancellationTokenSource? _displaySettingsDebounceCts;
        private RefreshRatePreview? _refreshRatePreview;
        private bool _refreshRateStopping;
        [ObservableProperty] private bool _hasPendingRefreshRate;

        private sealed record RefreshRatePreview(int Previous, int Applied);


        public bool Is240HzActive => CurrentRefreshRate == 240;
        public bool Is120HzActive => CurrentRefreshRate == 120;
        public bool Is60HzActive => CurrentRefreshRate == 60;

        private void NotifyRefreshRateChanged()
        {
            OnPropertyChanged(nameof(Is240HzActive));
            OnPropertyChanged(nameof(Is120HzActive));
            OnPropertyChanged(nameof(Is60HzActive));
        }

        private void InitializeRefreshRates()
        {
            System.Collections.Generic.List<int>? supportedRates = null;
            int hwRate = 0;
            try
            {
                supportedRates = _hw.GetSupportedRefreshRates();
                hwRate = _hw.GetDisplayRefreshRate();
            }
            catch { }

            ApplyRefreshRateOptions(supportedRates, hwRate);
        }

        private int _awaitingDisplayReturnAfterGameExit;
        private long _gameExitTransitionStartTicks;
        private static readonly long PostGameExitSafetyCeilingTicks = System.Diagnostics.Stopwatch.Frequency * 15;

        internal void MarkGameSessionExitedForDisplayTransition()
        {
            Volatile.Write(ref _gameExitTransitionStartTicks, System.Diagnostics.Stopwatch.GetTimestamp());
            Volatile.Write(ref _awaitingDisplayReturnAfterGameExit, 1);
        }

        private bool ShouldDeferDdsProbeDuringGameExit(bool biosDiscrete, bool? nvidiaDisabled)
        {
            if (Volatile.Read(ref _awaitingDisplayReturnAfterGameExit) == 0)
                return false;

            if (biosDiscrete || nvidiaDisabled == true || _exclusiveGameSession.IsActive)
            {
                Volatile.Write(ref _awaitingDisplayReturnAfterGameExit, 0);
                return false;
            }

            int? powerState = _hw.GetNvidiaDisplayPowerState();
            string? panelGpu = PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName();
            bool panelIsNvidia = panelGpu?.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) == true;

            // Display has returned to iGPU (dGPU sleeping in D2-D3 or primary display switched off NVIDIA).
            if (powerState is >= 2 and <= 4 || (!string.IsNullOrEmpty(panelGpu) && !panelIsNvidia))
            {
                Volatile.Write(ref _awaitingDisplayReturnAfterGameExit, 0);
                return false;
            }

            long startTicks = Volatile.Read(ref _gameExitTransitionStartTicks);
            if (startTicks == 0 || System.Diagnostics.Stopwatch.GetTimestamp() - startTicks >= PostGameExitSafetyCeilingTicks)
            {
                Volatile.Write(ref _awaitingDisplayReturnAfterGameExit, 0);
                return false;
            }

            return true;
        }

        private void OnDisplaySettingsChanged(object? sender, EventArgs e)
        {
            if (_disposed) return;
            PreySense.Helpers.DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
            TriggerDisplayStateRefresh();
        }

        public void TriggerDisplayStateRefresh(int delayMs = 300)
        {
            if (_disposed) return;
            var lockObj = _displaySettingsDebounceLock ?? this;
            lock (lockObj)
            {
                _displaySettingsDebounceCts?.Cancel();
                _displaySettingsDebounceCts?.Dispose();
                _displaySettingsDebounceCts = new CancellationTokenSource();
                var token = _displaySettingsDebounceCts.Token;

                _ = Task.Run(async () =>
                {
                    try
                    {
                        await Task.Delay(delayMs, token).ConfigureAwait(false);
                        if (token.IsCancellationRequested || _disposed) return;
                        await RefreshDisplayAndDdsStateAsync().ConfigureAwait(false);
                    }
                    catch (OperationCanceledException) { }
                });
            }
        }

        private void DisposeDisplaySettingsWatcher()
        {
            var lockObj = _displaySettingsDebounceLock ?? this;
            lock (lockObj)
            {
                _displaySettingsDebounceCts?.Cancel();
                _displaySettingsDebounceCts?.Dispose();
                _displaySettingsDebounceCts = null;
            }
        }

        private bool _pendingDisplayRefreshAfterSwitch;
        private int _displayReadGeneration;

        private bool ShouldDeferDisplayRefresh()
        {
            lock (_displaySettingsDebounceLock ?? this)
            {
                if (Volatile.Read(ref _gpuSwitchInProgress) == 0)
                    return false;
                _pendingDisplayRefreshAfterSwitch = true;
                return true;
            }
        }

        public async Task RefreshDisplayAndDdsStateAsync()
        {
            if (_disposed) return;
            int revision = Volatile.Read(ref _gpuDisplayRevision);
            if (ShouldDeferDisplayRefresh()) return;
            int readGeneration = Interlocked.Increment(ref _displayReadGeneration);
            bool awaitingReturn = _hw is PreySense.Frontend.Services.ProductionHardwareService &&
                                  Volatile.Read(ref _awaitingDisplayReturnAfterGameExit) != 0;

            var result = await Task.Run(() =>
            {
                bool biosDiscrete = false;
                DdsStatus? dds = _lastDdsStatus;
                bool? nvidiaDisabled = NvidiaDisplayDisabled;
                bool deferred = false;

                if (awaitingReturn)
                {
                    try
                    {
                        biosDiscrete = _hw.IsBiosDiscreteGpuActive;
                        nvidiaDisabled = _hw.ReadNvidiaDisplayDisabled();
                    }
                    catch { }

                    deferred = ShouldDeferDdsProbeDuringGameExit(biosDiscrete, nvidiaDisabled);
                }

                if (!deferred)
                {
                    using var gpuLease = _hw is PreySense.Frontend.Services.ProductionHardwareService
                        ? PreySense.Core.Services.HardwareOperationGate.TryEnterTelemetry()
                        : null;
                    if (_hw is not PreySense.Frontend.Services.ProductionHardwareService || gpuLease != null)
                        (biosDiscrete, dds, nvidiaDisabled) = ReadGpuDisplayState(passive: true);
                    else
                    {
                        biosDiscrete = IsBiosDiscreteGpuActive;
                        nvidiaDisabled = ReadWindowsNvidiaDisplayState();
                    }
                }

                System.Collections.Generic.List<int>? supportedRates = null;
                int currentRate = 0;
                try
                {
                    (supportedRates, currentRate) = ReadRefreshRateOptionsWithRetry();
                }
                catch (Exception ex)
                {
                    AppLogger.Error($"Display refresh rate read failed: {ex.Message}");
                }

                return (biosDiscrete, dds, nvidiaDisabled, supportedRates, currentRate, deferred);
            });

            if (_disposed || ShouldDeferDisplayRefresh() ||
                revision != Volatile.Read(ref _gpuDisplayRevision) ||
                readGeneration != Volatile.Read(ref _displayReadGeneration))
                return;

            if (result.deferred)
                TriggerDisplayStateRefresh(delayMs: 1000);

            var displayResult = (result.biosDiscrete, result.dds, result.nvidiaDisabled, result.supportedRates, result.currentRate);
            if (_dispatcher == null || _dispatcher.CheckAccess())
            {
                ApplyDisplayAndDdsState(displayResult, revision, readGeneration);
            }
            else
            {
                await _dispatcher.InvokeAsync(() => ApplyDisplayAndDdsState(displayResult, revision, readGeneration));
            }
        }

        private void ApplyDisplayAndDdsState(
            (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled, System.Collections.Generic.List<int>? supportedRates, int currentRate) result,
            int revision, int readGeneration)
        {
            if (_disposed || ShouldDeferDisplayRefresh() ||
                revision != Volatile.Read(ref _gpuDisplayRevision) ||
                readGeneration != Volatile.Read(ref _displayReadGeneration))
                return;

            ApplyGpuDisplayState(result.biosDiscrete, result.dds, result.nvidiaDisabled);

            ApplyRefreshRateOptions(result.supportedRates, result.currentRate);
        }

        private void UpdateLiveRefreshRate(int hz)
        {
            CurrentRefreshRate = hz;
            string option = $"{hz} Hz";
            if (!AvailableRefreshRates.Contains(option)) AvailableRefreshRates.Add(option);
            SelectedRefreshRateOption = option;
            NotifyRefreshRateChanged();
        }

        private void ApplyRefreshRateOptions(System.Collections.Generic.List<int>? supportedRates, int hwRate)
        {
            if (supportedRates == null || supportedRates.Count == 0)
                supportedRates = new System.Collections.Generic.List<int>();

            CurrentRefreshRate = Math.Max(0, hwRate);

            var orderedRates = supportedRates.Distinct().ToList();
            if (CurrentRefreshRate > 0 && !orderedRates.Contains(CurrentRefreshRate))
                orderedRates.Add(CurrentRefreshRate);
            string[] nextRates = orderedRates.OrderByDescending(r => r).Select(r => $"{r} Hz").ToArray();
            bool optionsChanged = !AvailableRefreshRates.SequenceEqual(nextRates);
            if (optionsChanged)
            {
                AvailableRefreshRates.Clear();
                foreach (string rate in nextRates)
                    AvailableRefreshRates.Add(rate);
            }

            Is60HzSupported = supportedRates.Contains(60);
            Is120HzSupported = supportedRates.Contains(120);
            Is240HzSupported = supportedRates.Contains(240);

            string selection = CurrentRefreshRate > 0 ? $"{CurrentRefreshRate} Hz" : "—";
            bool selectionUnchanged = SelectedRefreshRateOption == selection;
            SelectedRefreshRateOption = selection;
            // Clearing ItemsSource also clears the ComboBox selection, even when the
            // current refresh rate has not changed. Refresh the one-way binding.
            if (optionsChanged && selectionUnchanged)
                OnPropertyChanged(nameof(SelectedRefreshRateOption));

            NotifyRefreshRateChanged();
        }

        // Called on a worker thread. Display routes can briefly be unavailable even
        // after DDS confirms the switch; retry only Windows internal-panel reads.
        internal (System.Collections.Generic.List<int> Rates, int Current) ReadRefreshRateOptionsWithRetry()
        {
            System.Collections.Generic.List<int> rates = new();
            int current = 0;
            for (int attempt = 0; attempt < 5; attempt++)
            {
                if (_disposed) break;
                rates = _hw.GetSupportedRefreshRates();
                current = _hw.GetDisplayRefreshRate();
                if (current > 1 && rates.Contains(current))
                    break;
                if (attempt < 4) Thread.Sleep(250);
            }
            return (rates, current);
        }

        private (System.Collections.Generic.List<int> Rates, int Current) ReadRefreshAfterDdsSwitch(
            int previousRate, bool autoRefresh, bool onAc)
        {
            var (rates, current) = ReadRefreshRateOptionsWithRetry();
            if (current > 0 && rates.Count > 0)
            {
                int desired = autoRefresh ? (onAc ? rates.Max() : 60) : previousRate;
                if (desired != current && rates.Contains(desired))
                {
                    _hw.SetDisplayRefreshRate(desired);
                    current = _hw.GetDisplayRefreshRate();
                }
            }
            return (rates, current);
        }

        [RelayCommand]
        public Task SetRefreshRateAsync(object? hzParam) => ApplyRefreshRateAsync(hzParam, null);

        internal Task PreviewRefreshRateAsync(object? hzParam, TimeSpan? timeout = null) =>
            ApplyRefreshRateAsync(hzParam, timeout ?? TimeSpan.FromSeconds(15));

        private async Task ApplyRefreshRateAsync(object? hzParam, TimeSpan? previewTimeout)
        {
            int hz = hzParam switch
            {
                int i => i,
                string s when int.TryParse(s.Replace("Hz", "").Trim(), out int parsed) => parsed,
                _ => 0
            };
            if (hz <= 0) return;
            try
            {
                using var hardwareLease = await PreySense.Core.Services.HardwareOperationGate.EnterDisplaySwitchAsync();
                if (_disposed || _refreshRateStopping || HasPendingRefreshRate || Volatile.Read(ref _gpuSwitchInProgress) != 0) return;
                var result = await Task.Run(() =>
                {
                    int previous = _hw.GetDisplayRefreshRate();
                    if (previous == hz) return (applied: true, actual: hz, previous);
                    if (previewTimeout.HasValue && previous <= 0)
                        return (applied: false, actual: previous, previous);
                    bool applied = _hw.SetDisplayRefreshRate(hz);
                    int actual = _hw.GetDisplayRefreshRate();
                    return (applied, actual, previous);
                });
                if (_disposed) return;
                UpdateLiveRefreshRate(result.actual > 0 ? result.actual : CurrentRefreshRate);
                DiagnosticMessage = !result.applied
                    ? $"Display rejected {hz}Hz. Still at {CurrentRefreshRate}Hz."
                    : result.actual != hz
                        ? $"{hz}Hz was not confirmed. Still at {CurrentRefreshRate}Hz."
                        : $"Display: {hz}Hz";
                if (previewTimeout is { } timeout && result.previous > 0 && result.actual != result.previous &&
                    (result.actual > 0 || result.applied))
                {
                    var preview = new RefreshRatePreview(result.previous, result.actual > 0 ? result.actual : hz);
                    _refreshRatePreview = preview;
                    HasPendingRefreshRate = true;
                    _ = RevertRefreshRateAfterDelayAsync(preview, timeout);
                }
            }
            catch (Exception ex)
            {
                if (!_disposed) UpdateLiveRefreshRate(CurrentRefreshRate);
                DiagnosticMessage = $"Could not change refresh rate: {ex.Message}";
            }
        }

        private async Task RevertRefreshRateAfterDelayAsync(RefreshRatePreview preview, TimeSpan timeout)
        {
            await Task.Delay(timeout);
            await RevertRefreshRateAsync(preview);
        }

        [RelayCommand]
        private void KeepRefreshRate()
        {
            if (_refreshRatePreview is null) return;
            _refreshRatePreview = null;
            HasPendingRefreshRate = false;
        }

        [RelayCommand]
        internal Task RevertRefreshRateAsync() => RevertRefreshRateAsync(_refreshRatePreview);

        internal async Task PrepareRefreshRateShutdownAsync()
        {
            _refreshRateStopping = true;
            using (await PreySense.Core.Services.HardwareOperationGate.EnterDisplaySwitchAsync()) { }
            await RevertRefreshRateAsync();
        }

        private async Task RevertRefreshRateAsync(RefreshRatePreview? preview)
        {
            if (preview is null || !ReferenceEquals(preview, _refreshRatePreview)) return;
            try
            {
                using var lease = await PreySense.Core.Services.HardwareOperationGate.EnterDisplaySwitchAsync();
                if (_disposed || !ReferenceEquals(preview, _refreshRatePreview)) return;
                _refreshRatePreview = null;
                var result = await Task.Run(() =>
                {
                    int rate = _hw.GetDisplayRefreshRate();
                    if (rate > 0 && rate != preview.Applied) return (rate, attempted: false);
                    _hw.SetDisplayRefreshRate(preview.Previous);
                    return (rate: _hw.GetDisplayRefreshRate(), attempted: true);
                });
                if (result.rate > 0) UpdateLiveRefreshRate(result.rate);
                if (result.attempted && result.rate != preview.Previous)
                    DiagnosticMessage = $"Could not restore {preview.Previous}Hz. Still at {CurrentRefreshRate}Hz.";
            }
            catch (Exception ex) { DiagnosticMessage = $"Could not restore the refresh rate: {ex.Message}"; }
            finally
            {
                if (_refreshRatePreview is null) HasPendingRefreshRate = false;
            }
        }

        partial void OnIsAutoRefreshRateEnabledChanged(bool value)
        {
            if (_suppressPowerProfile || _isRestoringSession || _disposed)
                return;
            if (value)
                ApplyAutoRefreshForPower(IsAcConnected);
        }

        [RelayCommand]
        public void ToggleAutoRefreshRate()
        {
            IsAutoRefreshRateEnabled = !IsAutoRefreshRateEnabled;
            QueuePersistSessionSettings();
            DiagnosticMessage = IsAutoRefreshRateEnabled
                ? "Auto Refresh Rate: 60 Hz on battery, highest rate when plugged in"
                : "Auto Refresh Rate: Disabled";
        }

        internal void ApplyAutoRefreshForPower(bool onExternalPower)
        {
            if (!IsAutoRefreshRateEnabled)
                return;
            _ = ApplyAutoRefreshAsync(onExternalPower);
        }

        private async Task ApplyAutoRefreshAsync(bool onExternalPower)
        {
            await RevertRefreshRateAsync();
            if (!IsAutoRefreshRateEnabled || _disposed) return;
            int highest = AvailableRefreshRates.Select(r => int.TryParse(r.Replace("Hz", "", StringComparison.OrdinalIgnoreCase).Trim(), out int val) ? val : 0)
                .DefaultIfEmpty(0).Max();
            await SetRefreshRateAsync(onExternalPower ? highest : 60);
        }


    }
}
