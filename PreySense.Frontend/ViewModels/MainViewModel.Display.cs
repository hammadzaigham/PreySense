using System;
using System.Collections.ObjectModel;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Helpers;
using CommunityToolkit.Mvvm.Input;
using PreySense.Gpu;
using PreySense.Frontend.Services;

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

        public ObservableCollection<string> AvailableRefreshRates { get; } = new();
        [ObservableProperty] private string? _selectedRefreshRateOption;

        private readonly object _displaySettingsDebounceLock = new();
        private CancellationTokenSource? _displaySettingsDebounceCts;
        private RefreshRatePreview? _refreshRatePreview;
        private bool _refreshRateStopping;
        [ObservableProperty] private bool _hasPendingRefreshRate;

        // Issue #95: ComboBox ItemsSource+SelectedItem Clear/republish while the Dashboard
        // is hidden during Automatic Optimus transitions blocks iGPU return. Authoritative
        // backend rates stay live; ComboBox-bound presentation syncs only while visible.
        private volatile bool _refreshRateUiActive;
        private bool _refreshRateUiDeferred;
        private System.Collections.Generic.List<int> _authoritativeSupportedRates = new();
        private int _authoritativeCurrentRate;

        private sealed record RefreshRatePreview(int Previous, int Applied, DisplayRouteBinding? Target = null, bool External = false);

        private int _expectedDisplaySnapshotGeneration;
        private int _committedDisplaySnapshotGeneration;
        private string? _authoritativePanelGpu;

        /// <summary>Enables ComboBox-bound refresh-rate presentation while the Dashboard is visible.</summary>
        internal void SetRefreshRateUiActive(bool active)
        {
            if (_disposed) active = false;
            if (_refreshRateUiActive == active) return;
            _refreshRateUiActive = active;
            if (active)
            {
                FlushDeferredRefreshRateUi();
                if (_hw is PreySense.Frontend.Services.ProductionHardwareService && IsAuthoritativeDisplaySnapshotStale())
                    _ = RefreshWindowsDisplayStateAsync();
            }
        }

        private bool IsAuthoritativeDisplaySnapshotStale()
        {
            if (_authoritativeCurrentRate <= 1 || _authoritativeSupportedRates.Count == 0)
                return true;
            if (Volatile.Read(ref _committedDisplaySnapshotGeneration) != Volatile.Read(ref _expectedDisplaySnapshotGeneration))
                return true;
            // Restrict UI-thread check to cached metadata; cache misses trigger background refresh.
            string? cachedPanelGpu = PreySense.Helpers.DisplayManager.TryGetCachedInternalDisplayGpuName();
            if (string.IsNullOrEmpty(cachedPanelGpu))
                return true;
            if (!string.Equals(_authoritativePanelGpu, cachedPanelGpu, StringComparison.OrdinalIgnoreCase))
                return true;
            return false;
        }

        private void FlushDeferredRefreshRateUi()
        {
            if (!_refreshRateUiDeferred || !_refreshRateUiActive || _disposed) return;
            _refreshRateUiDeferred = false;
            // Presentation-only: never issues SetDisplayRefreshRate.
            SyncRefreshRateUiFromAuthoritative();
        }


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

        private int _gameExitRestoreInProgress;
        private long _gameExitTransitionStartTicks;
        private static readonly long PostGameExitSafetyCeilingTicks = System.Diagnostics.Stopwatch.Frequency * 15;

        internal Func<string?>? InternalPanelGpuReader { get; set; }

        private string? ReadInternalPanelGpu() => InternalPanelGpuReader is { } read ? read() :
            _hw is ProductionHardwareService ? PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName() : null;

        private void CompletePowerModeDisplayTransition()
        {
            Volatile.Write(ref _gameExitTransitionStartTicks, System.Diagnostics.Stopwatch.GetTimestamp());
            Interlocked.Decrement(ref _gameExitRestoreInProgress);
            TriggerDisplayStateRefresh();
        }

        private bool ShouldDeferBackgroundNvidiaAccessDuringGameExit(int? knownPowerState = null)
        {
            if (Volatile.Read(ref _gameExitRestoreInProgress) != 0)
                return true;
            long startTicks = Volatile.Read(ref _gameExitTransitionStartTicks);
            if (startTicks == 0)
                return false;

            if (IsBiosDiscreteGpuActive || NvidiaDisplayDisabled == true ||
                _exclusiveGameSession.Phase is PreySense.Core.Games.GameSessionPhase.Activating or PreySense.Core.Games.GameSessionPhase.Active ||
                System.Diagnostics.Stopwatch.GetTimestamp() - startTicks >= PostGameExitSafetyCeilingTicks)
            {
                return FinishReturnCheck();
            }

            int? powerState = knownPowerState ?? _hw.GetNvidiaDisplayPowerState();
            string? panelGpu = powerState is >= 2 and <= 4 ? null : ReadInternalPanelGpu();

            if (powerState is >= 2 and <= 4 || (!string.IsNullOrWhiteSpace(panelGpu) &&
                !panelGpu.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase)))
            {
                return FinishReturnCheck();
            }

            return true;

            bool FinishReturnCheck()
            {
                Interlocked.CompareExchange(ref _gameExitTransitionStartTicks, 0, startTicks);
                return Volatile.Read(ref _gameExitTransitionStartTicks) != 0 ||
                    Volatile.Read(ref _gameExitRestoreInProgress) != 0;
            }
        }

        private void OnDisplaySettingsChanged(object? sender, EventArgs e)
        {
            if (_disposed) return;
            Interlocked.Increment(ref _expectedDisplaySnapshotGeneration);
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
            int expectedSnapshotGen = Volatile.Read(ref _expectedDisplaySnapshotGeneration);
            int readGeneration = Interlocked.Increment(ref _displayReadGeneration);
            var result = await Task.Run(async () =>
            {
                bool biosDiscrete = IsBiosDiscreteGpuActive;
                DdsStatus? dds = _lastDdsStatus;
                bool? nvidiaDisabled = NvidiaDisplayDisabled;
                bool deferred = ShouldDeferBackgroundNvidiaAccessDuringGameExit();

                if (!deferred)
                {
                    // Hold only the policy gate for DDS; release it before enumerating display modes.
                    using var policyLease = await PreySense.Core.Services.GpuDisplayPolicyGate.EnterAsync().ConfigureAwait(false);
                    if (!_disposed && revision == Volatile.Read(ref _gpuDisplayRevision) &&
                        readGeneration == Volatile.Read(ref _displayReadGeneration) && !ShouldDeferDisplayRefresh())
                    {
                        // Recheck after acquiring the gate: game exit may have started while queued.
                        deferred = ShouldDeferBackgroundNvidiaAccessDuringGameExit();
                        if (!deferred)
                            (biosDiscrete, dds, nvidiaDisabled) = ReadGpuDisplayState(passive: true,
                                allowKnownPolicyProbe: CanReadDdsAfterDisplayChange());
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

                var targets = ReadDashboardDisplayTargets();
                string? panelGpu = targets?.FirstOrDefault(t => t.IsInternal)?.GpuName
                    ?? (_hw is PreySense.Frontend.Services.ProductionHardwareService
                        ? PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName()
                        : null);
                return (biosDiscrete, dds, nvidiaDisabled, supportedRates, currentRate, deferred, targets, panelGpu);
            });

            if (_disposed || ShouldDeferDisplayRefresh() ||
                revision != Volatile.Read(ref _gpuDisplayRevision) ||
                readGeneration != Volatile.Read(ref _displayReadGeneration))
                return;

            var displayResult = (result.biosDiscrete, result.dds, result.nvidiaDisabled, result.supportedRates,
                result.currentRate, result.deferred, result.targets, result.panelGpu);
            if (_dispatcher == null || _dispatcher.CheckAccess())
            {
                ApplyDisplayAndDdsState(displayResult, revision, readGeneration, expectedSnapshotGen);
            }
            else
            {
                await _dispatcher.InvokeAsync(() => ApplyDisplayAndDdsState(displayResult, revision, readGeneration, expectedSnapshotGen));
            }
        }

        private bool CanReadDdsAfterDisplayChange()
        {
            // A physical route change in Auto may leave a game on the NVIDIA panel.
            // Keep the confirmed policy and update the Windows display state separately.
            if (_hw is not ProductionHardwareService || !HasKnownDdsSelection(_lastDdsStatus))
                return true;
            string? panelGpu = ReadInternalPanelGpu();
            return !string.IsNullOrWhiteSpace(panelGpu) &&
                !panelGpu.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) &&
                _hw.GetNvidiaDisplayPowerState() == 1;
        }

        private async Task RefreshWindowsDisplayStateAsync()
        {
            if (_disposed || Volatile.Read(ref _gpuSwitchInProgress) != 0) return;
            int revision = Volatile.Read(ref _gpuDisplayRevision);
            int expectedSnapshotGen = Volatile.Read(ref _expectedDisplaySnapshotGeneration);
            int readGeneration = Interlocked.Increment(ref _displayReadGeneration);

            var result = await Task.Run(() =>
            {
                System.Collections.Generic.List<int>? supportedRates = null;
                int currentRate = 0;
                try
                {
                    (supportedRates, currentRate) = ReadRefreshRateOptionsWithRetry();
                }
                catch (Exception ex)
                {
                    AppLogger.Error($"Lightweight display refresh rate read failed: {ex.Message}");
                }
                var targets = ReadDashboardDisplayTargets();
                string? panelGpu = targets?.FirstOrDefault(t => t.IsInternal)?.GpuName
                    ?? PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName();
                return (supportedRates, currentRate, targets, panelGpu);
            });

            if (_disposed || Volatile.Read(ref _gpuSwitchInProgress) != 0 ||
                revision != Volatile.Read(ref _gpuDisplayRevision) ||
                readGeneration != Volatile.Read(ref _displayReadGeneration))
                return;

            void Apply()
            {
                if (_disposed || Volatile.Read(ref _gpuSwitchInProgress) != 0 ||
                    revision != Volatile.Read(ref _gpuDisplayRevision) ||
                    readGeneration != Volatile.Read(ref _displayReadGeneration))
                    return;
                _displayTargets = result.targets;
                _authoritativePanelGpu = result.panelGpu;
                Volatile.Write(ref _committedDisplaySnapshotGeneration, expectedSnapshotGen);
                ApplyRefreshRateOptions(result.supportedRates, result.currentRate);
            }

            if (_dispatcher == null || _dispatcher.CheckAccess())
                Apply();
            else
                await _dispatcher.InvokeAsync(Apply);
        }

        private void ApplyDisplayAndDdsState(
            (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled, System.Collections.Generic.List<int>? supportedRates,
                int currentRate, bool deferred, System.Collections.Generic.IReadOnlyList<DisplayTarget>? targets, string? panelGpu) result,
            int revision, int readGeneration, int expectedSnapshotGen)
        {
            if (_disposed || ShouldDeferDisplayRefresh() ||
                revision != Volatile.Read(ref _gpuDisplayRevision) ||
                readGeneration != Volatile.Read(ref _displayReadGeneration))
                return;

            if (!result.deferred)
                ApplyGpuDisplayState(result.biosDiscrete, result.dds, result.nvidiaDisabled);
            _displayTargets = result.targets;
            _authoritativePanelGpu = result.panelGpu;
            Volatile.Write(ref _committedDisplaySnapshotGeneration, expectedSnapshotGen);

            ApplyRefreshRateOptions(result.supportedRates, result.currentRate, deferPresentation: result.deferred);
        }

        private void UpdateLiveRefreshRate(int hz)
        {
            CurrentRefreshRate = Math.Max(0, hz);
            _authoritativeCurrentRate = CurrentRefreshRate;
            _authoritativeSupportedRates ??= new System.Collections.Generic.List<int>();
            if (CurrentRefreshRate > 0 && !_authoritativeSupportedRates.Contains(CurrentRefreshRate))
            {
                _authoritativeSupportedRates = _authoritativeSupportedRates
                    .Append(CurrentRefreshRate)
                    .Distinct()
                    .OrderByDescending(static r => r)
                    .ToList();
            }

            Is60HzSupported = _authoritativeSupportedRates.Contains(60);
            Is120HzSupported = _authoritativeSupportedRates.Contains(120);
            Is240HzSupported = _authoritativeSupportedRates.Contains(240);

            if (!_refreshRateUiActive)
            {
                _refreshRateUiDeferred = true;
                NotifyRefreshRateChanged();
                return;
            }

            SyncRefreshRateUiFromAuthoritative();
        }

        private void ApplyRefreshRateOptions(System.Collections.Generic.List<int>? supportedRates, int hwRate,
            bool deferPresentation = false)
        {
            if (supportedRates == null || supportedRates.Count == 0)
                supportedRates = new System.Collections.Generic.List<int>();

            CurrentRefreshRate = Math.Max(0, hwRate);

            var orderedRates = supportedRates.Distinct().ToList();
            if (CurrentRefreshRate > 0 && !orderedRates.Contains(CurrentRefreshRate))
                orderedRates.Add(CurrentRefreshRate);
            orderedRates = orderedRates.OrderByDescending(static r => r).ToList();

            _authoritativeSupportedRates = orderedRates;
            _authoritativeCurrentRate = CurrentRefreshRate;
            Is60HzSupported = orderedRates.Contains(60);
            Is120HzSupported = orderedRates.Contains(120);
            Is240HzSupported = orderedRates.Contains(240);

            // Authoritative backend snapshot stays live while hidden; ComboBox presentation
            // is deferred until the Dashboard is visible again (Issue #95).
            if (!_refreshRateUiActive || deferPresentation)
            {
                _refreshRateUiDeferred = true;
                NotifyRefreshRateChanged();
                return;
            }

            _refreshRateUiDeferred = false;
            SyncRefreshRateUiFromAuthoritative();
        }

        /// <summary>Pushes the authoritative rate snapshot into ComboBox-bound properties. Never writes display hardware.</summary>
        private void SyncRefreshRateUiFromAuthoritative() => SyncRefreshRateUiFromAuthoritative(ResolveDashboardDisplay());

        private void SyncRefreshRateUiFromAuthoritative(DisplayTarget? target)
        {
            _authoritativeSupportedRates ??= new System.Collections.Generic.List<int>();
            SyncDashboardDisplayTargets(target);
            var rates = _displayTargets is null ? _authoritativeSupportedRates : target?.CompatibleRates ?? [];
            int current = _displayTargets is null ? _authoritativeCurrentRate : target?.CurrentRate ?? 0;
            string[] nextRates = rates.OrderByDescending(static r => r).Select(static r => $"{r} Hz").ToArray();
            bool optionsChanged = !AvailableRefreshRates.SequenceEqual(nextRates);
            if (optionsChanged)
            {
                AvailableRefreshRates.Clear();
                foreach (string rate in nextRates)
                    AvailableRefreshRates.Add(rate);
            }

            string selection = current > 0 ? $"{current} Hz" : "—";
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

        private (System.Collections.Generic.List<int> Rates, int Current, System.Collections.Generic.IReadOnlyList<DisplayTarget>? Targets, string? PanelGpu, int ExpectedSnapshotGen)
            ReadPostSwitchDisplaySnapshot(bool applyAutoOrPrevious = false, int previousRate = 0, bool autoRefresh = false, bool onAc = false)
        {
            int expectedSnapshotGen = Volatile.Read(ref _expectedDisplaySnapshotGeneration);
            PreySense.Helpers.DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
            var (rates, current) = applyAutoOrPrevious
                ? ReadRefreshAfterDdsSwitch(previousRate, autoRefresh, onAc)
                : ReadRefreshRateOptionsWithRetry();
            var targets = ReadDashboardDisplayTargets();
            string? panelGpu = targets?.FirstOrDefault(t => t.IsInternal)?.GpuName
                ?? (_hw is PreySense.Frontend.Services.ProductionHardwareService
                    ? PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName()
                    : null);
            return (rates, current, targets, panelGpu, expectedSnapshotGen);
        }

        private void ApplyPostSwitchDisplaySnapshot(
            (System.Collections.Generic.List<int> Rates, int Current, System.Collections.Generic.IReadOnlyList<DisplayTarget>? Targets, string? PanelGpu, int ExpectedSnapshotGen) snapshot)
        {
            _displayTargets = snapshot.Targets;
            _authoritativePanelGpu = snapshot.PanelGpu;
            Volatile.Write(ref _committedDisplaySnapshotGeneration, snapshot.ExpectedSnapshotGen);
            ApplyRefreshRateOptions(snapshot.Rates, snapshot.Current);
        }

        [RelayCommand]
        public Task SetRefreshRateAsync(object? hzParam) => ApplyRefreshRateAsync(hzParam, null);

        internal Task PreviewRefreshRateAsync(object? hzParam, TimeSpan? timeout = null) =>
            ApplyRefreshRateAsync(hzParam, timeout ?? TimeSpan.FromSeconds(15));

        private async Task ApplyRefreshRateAsync(object? hzParam, TimeSpan? previewTimeout)
        {
            var manualTarget = previewTimeout.HasValue ? ActiveDisplayTarget : null;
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
                if (_disposed || _refreshRateStopping ||
                    (HasPendingRefreshRate && (previewTimeout.HasValue || _refreshRatePreview?.External != true)) ||
                    Volatile.Read(ref _gpuSwitchInProgress) != 0) return;
                if (previewTimeout is { } manualTimeout && _hw is PreySense.Frontend.Services.ProductionHardwareService)
                {
                    if (manualTarget is not null)
                        await PreviewBoundRefreshRateAsync(manualTarget, hz, manualTimeout);
                    return;
                }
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

        private Task RevertInternalRefreshRatePreviewAsync() =>
            _refreshRatePreview?.External == true ? Task.CompletedTask : RevertRefreshRateAsync();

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
                if (preview.Target is { } target)
                {
                    int actual = await Task.Run(() =>
                    {
                        DisplayManager.SetBoundDisplayRate(target, preview.Previous, preview.Applied);
                        return DisplayManager.ReadBoundDisplayRate(target);
                    });
                    if (!_disposed)
                    {
                        UpdateBoundRate(target, actual);
                        if (actual != preview.Previous)
                            DiagnosticMessage = PreySense.Frontend.Services.LocalizationService.Get("Display_RestoreSkipped");
                    }
                    return;
                }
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
            await RevertInternalRefreshRatePreviewAsync();
            if (!IsAutoRefreshRateEnabled || _disposed) return;

            // Use authoritative backend rates — never a potentially deferred ComboBox collection.
            System.Collections.Generic.List<int> rates =
                _authoritativeSupportedRates ?? new System.Collections.Generic.List<int>();
            if (rates.Count == 0)
            {
                var fresh = await Task.Run(ReadRefreshRateOptionsWithRetry);
                if (_disposed || !IsAutoRefreshRateEnabled) return;
                ApplyRefreshRateOptions(fresh.Rates, fresh.Current);
                rates = _authoritativeSupportedRates ?? new System.Collections.Generic.List<int>();
            }

            int highest = rates.DefaultIfEmpty(0).Max();
            await SetRefreshRateAsync(onExternalPower ? highest : 60);
        }


    }
}
