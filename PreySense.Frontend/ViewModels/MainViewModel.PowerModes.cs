using System;
using System.Threading;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        private readonly object _modeSwitchLock = new();
        private readonly SemaphoreSlim _modeSwitchGate = new(1, 1);
        private volatile bool _modeSwitchStopping;
        private bool _modeSwitchShutdownPrepared;
        private CancellationTokenSource? _modeSwitchTrailingCts;
        private byte _pendingHardwareMode = 0xFF;
        private byte _lastAppliedHardwareMode = 0xFF;
        private bool _modeSwitchCooldownActive;
        internal Task LastPowerSourceTransitionTask { get; private set; } = Task.CompletedTask;
        internal Func<byte, PowerSourceKind, Task>? WindowsPowerPolicyApplier { get; set; }
        internal Action<byte, string>? ModeToastPresenter { get; set; }

        internal void NotifyConfirmedPowerMode(byte mode)
        {
            void UpdateUi()
            {
                ActivePowerMode = mode;
                TauSeconds = TauForMode(mode);
                UpdateModeName(mode);
                NotifyModeSelectionsChanged();
            }
            if (_dispatcher == null || _dispatcher.CheckAccess())
                UpdateUi();
            else
                _dispatcher.Invoke(UpdateUi);
            ScheduleHotkeyLightingRestoreAfterModeSwitch();
            if (ModeToastPresenter is { } presenter) presenter(mode, GetModeTitle(mode));
            else ModeToastWindow.ShowConfirmedMode(mode, GetModeTitle(mode));
        }

        // Power Profiles (0=Quiet, 1=Balanced, 4=Performance, 5=Turbo, 6=Eco)
        [ObservableProperty] private byte _activePowerMode = 0x01; // Balanced
        [ObservableProperty] private string _powerModeName = "Balanced";
        public bool IsEcoActive => ActivePowerMode == 6;
        public bool IsQuietActive => ActivePowerMode == 0;
        public bool IsBalancedActive => ActivePowerMode == 1;
        public bool IsPerformActive => ActivePowerMode == 4;
        public bool IsTurboActive => ActivePowerMode == 5;

        private IReadOnlyList<byte>? _supportedPowerModes;
        private IReadOnlyList<string>? _supportedProfileNames;

        public IReadOnlyList<byte> SupportedPowerModes
        {
            get
            {
                if (_supportedPowerModes is { } modes) return modes;
                var detected = ResolveSupportedPowerModes();
                return detected.Count == 0 ? detected : (_supportedPowerModes = detected);
            }
        }

        private IReadOnlyList<byte> ResolveSupportedPowerModes()
        {
            var raw = _hw?.GetSupportedPowerModes();
            if (raw is null)
                return ProfileManager.AllModes;
            if (raw.Count == 0)
                return Array.Empty<byte>();

            var ordered = new System.Collections.Generic.List<byte>(ProfileManager.AllModes.Count);
            foreach (byte m in ProfileManager.AllModes)
            {
                if (raw.Contains(m))
                    ordered.Add(m);
            }
            return Array.AsReadOnly(ordered.ToArray());
        }

        public bool IsModeSupported(byte mode) => SupportedPowerModes.Contains(mode);
        public bool IsModeAvailable(byte mode) => IsModeSupported(mode) && ProfileManager.IsModeAvailableForPowerSource(mode, _currentPowerSource, SupportedPowerModes);

        public bool IsEcoSupported => IsModeSupported(0x06);
        public bool IsQuietSupported => IsModeSupported(0x00);
        public bool IsBalancedSupported => IsModeSupported(0x01);
        public bool IsPerformanceSupported => IsModeSupported(0x04);
        public bool IsTurboSupported => IsModeSupported(0x05);

        public bool IsEcoAvailable => IsModeAvailable(0x06);
        public bool IsQuietAvailable => IsModeAvailable(0x00);
        public bool IsBalancedAvailable => IsModeAvailable(0x01);
        public bool IsPerformanceAvailable => IsModeAvailable(0x04);
        public bool IsTurboAvailable => IsModeAvailable(0x05);

        public string? PerformanceModeTooltip => GetModeAvailabilityTooltip(0x04);
        public string? TurboModeTooltip => GetModeAvailabilityTooltip(0x05);

        private string? GetModeAvailabilityTooltip(byte mode) =>
            IsModeSupported(mode) && !IsModeAvailable(mode)
                ? Services.LocalizationService.Get("Mode_Requires_Ac_Power")
                : null;

        public IReadOnlyList<byte> GetAvailablePowerModes() =>
            ProfileManager.GetAvailableModes(SupportedPowerModes, _currentPowerSource);

        public IReadOnlyList<byte> AvailablePowerModes => GetAvailablePowerModes();

        public IReadOnlyList<string> SourceProfileNames =>
            SupportedPowerModes.Count == 0 ? Array.Empty<string>() :
                _supportedProfileNames ??= ProfileManager.BuildProfileNames(SupportedPowerModes);

        public IReadOnlyList<string> AvailableProfileNames =>
            ProfileManager.BuildAvailableProfileNames(SupportedPowerModes, _currentPowerSource);

        public IReadOnlyList<byte> AcAvailablePowerModes =>
            ProfileManager.GetAvailableModes(SupportedPowerModes, PowerSourceKind.Ac);

        public IReadOnlyList<string> AcAvailableProfileNames =>
            ProfileManager.BuildAvailableProfileNames(SupportedPowerModes, PowerSourceKind.Ac);

        public IReadOnlyList<byte> BatteryAvailablePowerModes =>
            ProfileManager.GetAvailableModes(SupportedPowerModes, PowerSourceKind.Battery);

        public IReadOnlyList<string> BatteryAvailableProfileNames =>
            ProfileManager.BuildAvailableProfileNames(SupportedPowerModes, PowerSourceKind.Battery);

        internal int AvailableProfileIndex(byte mode)
        {
            var modes = AvailablePowerModes;
            for (int i = 0; i < modes.Count; i++)
            {
                if (modes[i] == mode)
                    return i;
            }
            return -1;
        }

        internal byte AvailableProfileMode(int index)
        {
            var modes = AvailablePowerModes;
            if (index >= 0 && index < modes.Count)
                return modes[index];
            return ProfileManager.ResolveFallbackMode(0x01, SupportedPowerModes, _currentPowerSource);
        }

        public int AcAvailableModeIndex
        {
            get
            {
                var available = AcAvailablePowerModes;
                if (available.Count == 0) return -1;
                byte requested = AcPowerModeIndex >= 0 && AcPowerModeIndex < ProfileManager.SourceProfileNames.Length
                    ? ProfileManager.SourceProfileMode(AcPowerModeIndex)
                    : (byte)0x01;
                byte resolved = ProfileManager.ResolveFallbackMode(requested, SupportedPowerModes, PowerSourceKind.Ac);
                for (int i = 0; i < available.Count; i++)
                {
                    if (available[i] == resolved)
                        return i;
                }
                return 0;
            }
            set
            {
                var available = AcAvailablePowerModes;
                if (value >= 0 && value < available.Count)
                    AcPowerModeIndex = ProfileManager.SourceProfileIndex(available[value]);
            }
        }

        public int BatteryAvailableModeIndex
        {
            get
            {
                var available = BatteryAvailablePowerModes;
                if (available.Count == 0) return -1;
                byte requested = ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex);
                byte resolved = ProfileManager.ResolveFallbackMode(requested, SupportedPowerModes, PowerSourceKind.Battery);
                for (int i = 0; i < available.Count; i++)
                {
                    if (available[i] == resolved)
                        return i;
                }
                return 0;
            }
            set
            {
                var available = BatteryAvailablePowerModes;
                if (value >= 0 && value < available.Count)
                    BatteryPowerModeIndex = ProfileManager.SourceProfileIndex(available[value]);
            }
        }

        internal int SupportedProfileIndex(byte mode)
        {
            var modes = SupportedPowerModes;
            for (int i = 0; i < modes.Count; i++)
            {
                if (modes[i] == mode)
                    return i;
            }
            return -1;
        }

        internal byte SupportedProfileMode(int index)
        {
            var modes = SupportedPowerModes;
            if (index >= 0 && index < modes.Count)
                return modes[index];
            return ProfileManager.ResolveFallbackMode(0x01, modes, _currentPowerSource);
        }

        internal void RefreshSupportedPowerModes()
        {
            _supportedPowerModes = null;
            _supportedProfileNames = null;
            OnPropertyChanged(nameof(SupportedPowerModes));
            OnPropertyChanged(nameof(SourceProfileNames));
            NotifyModeSelectionsChanged();
        }

        [ObservableProperty] private int _acPowerModeIndex = ProfileManager.SourceProfileIndex(0x01);
        [ObservableProperty] private int _batteryPowerModeIndex = ProfileManager.SourceProfileIndex(0x06);

        private bool _suppressPowerProfile;

        // CPU Boost Mode — Windows PERFBOOSTMODE 0–6 (default Enabled)
        [ObservableProperty] private int _cpuBoostMode = 1;
        [ObservableProperty] private string _cpuBoostModeName = "Enabled";

        [RelayCommand(AllowConcurrentExecutions = true)]
        public async Task SetModeAsync(object? modeParam)
        {
            byte mode = modeParam switch
            {
                byte b => b,
                int i when i is >= 0 and <= 255 => (byte)i,
                string s when byte.TryParse(s, out byte parsed) => parsed,
                _ => 0xFF
            };
            if (_exclusiveGameSession?.IsActive == true || !IsModeAvailable(mode)) return;
            if (mode != ProfileManager.ModeKeyToggleTarget(_lastModeKeyBehavior)) _modeBeforeModeKey = null;
            if (mode == PeekPendingOrActiveMode())
            {
                if (await Task.Run(() => _hw.TryGetPowerMode(out byte live) && live == mode))
                {
                    RememberSourceProfile(mode);
                    QueuePersistSessionSettings();
                }
                return;
            }

            DiagnosticMessage = $"Switching to {GetModeTitle(mode)}...";

            bool applyNow;
            lock (_modeSwitchLock)
            {
                _pendingHardwareMode = mode;
                applyNow = !_modeSwitchCooldownActive;
                if (applyNow)
                    _modeSwitchCooldownActive = true;
            }

            if (!applyNow)
                return;

            // Fixed mode-transition window from the first click; later clicks only update pending.
            ScheduleTrailingModeApply();

            if (!await TryEnterModeSwitchGateAsync()) return;
            try
            {
                byte toApply;
                lock (_modeSwitchLock)
                    toApply = _pendingHardwareMode;
                if (toApply == 0xFF) return;
                bool applied = await ApplyManualModeAsync(toApply);
                lock (_modeSwitchLock)
                {
                    if (applied)
                        _lastAppliedHardwareMode = toApply;
                    if (_pendingHardwareMode == toApply)
                        _pendingHardwareMode = 0xFF;
                }
            }
            finally
            {
                ExitModeSwitchGate();
            }
        }

        private Task<bool> ApplyManualModeAsync(byte mode)
        {
            // The caller holds the mode gate. Game transitions acquire their session gate first.
            // Never wait for the session gate here, since this would invert the ordering.
            if (_exclusiveGameSession?.IsActive == true)
                return Task.FromResult(false);
            return ApplyAndRememberAsync();

            async Task<bool> ApplyAndRememberAsync()
            {
                var source = _currentPowerSource;
                bool protectDisplayReturn = _hw is ProductionHardwareService &&
                    await NeedsManualDisplayReturnProtectionAsync();
                if (protectDisplayReturn)
                    Interlocked.Increment(ref _gameExitRestoreInProgress);
                bool applied;
                try
                {
                    if (protectDisplayReturn)
                        await ReleaseNvidiaResourcesAsync();
                    applied = await ApplyModeSwitchCoreAsync(mode);
                }
                finally
                {
                    if (protectDisplayReturn)
                        CompletePowerModeDisplayTransition();
                }
                bool confirmed = applied || await Task.Run(() => _hw.TryGetPowerMode(out byte actual) && actual == mode);
                if (confirmed && source == _currentPowerSource && IsModeAvailable(mode))
                {
                    RememberSourceProfile(mode);
                    QueuePersistSessionSettings();
                }
                return applied;
            }
        }

        internal Task<bool> NeedsManualDisplayReturnProtectionAsync() => Task.Run(async () =>
        {
            if (!MayNeedAutomaticDisplayReturn(requireNvidiaPanel: true))
                return false;

            // NVIDIA Control Panel can switch from forced dGPU to Auto with no panel route change.
            if (!IsGpuNvidiaOnlyActive || _hw.GetNvidiaDisplayPowerState() != 1)
                return true;

            using var policyLease = await GpuDisplayPolicyGate.EnterAsync();
            return _hw.GetNvidiaDisplayPowerState() != 1 ||
                ReadLiveDdsStatus()?.Matches(DdsDisplayMode.NvidiaGpuOnly) != true;
        });

        /// <summary>
        /// First click applies immediately. Further clicks only update the pending mode;
        /// after the EC settle window the last pending mode is applied once (timer does not reset).
        /// </summary>
        private void ScheduleTrailingModeApply()
        {
            CancellationToken token;
            lock (_modeSwitchLock)
            {
                if (_modeSwitchTrailingCts != null)
                    return;
                _modeSwitchTrailingCts = new CancellationTokenSource();
                token = _modeSwitchTrailingCts.Token;
            }

            _ = Task.Run(async () =>
            {
                try
                {
                    await Task.Delay(AcerOperatingModeTiming.TransitionDelay, token).ConfigureAwait(false);
                }
                catch (OperationCanceledException)
                {
                    return;
                }

                if (!await TryEnterModeSwitchGateAsync()) return;
                try
                {
                    if (token.IsCancellationRequested || _disposed) return;

                    CancellationTokenSource? spent;
                    lock (_modeSwitchLock)
                    {
                        spent = _modeSwitchTrailingCts;
                        _modeSwitchTrailingCts = null;
                    }
                    spent?.Dispose();

                    byte toApply;
                    lock (_modeSwitchLock)
                        toApply = _pendingHardwareMode;
                    if (toApply == 0xFF)
                    {
                        lock (_modeSwitchLock)
                            _modeSwitchCooldownActive = false;
                        return;
                    }

                    bool alreadyApplied;
                    lock (_modeSwitchLock)
                        alreadyApplied = toApply == _lastAppliedHardwareMode;
                    bool applied = alreadyApplied || await ApplyManualModeAsync(toApply);

                    bool morePending;
                    lock (_modeSwitchLock)
                    {
                        if (applied)
                            _lastAppliedHardwareMode = toApply;
                        if (_pendingHardwareMode == toApply)
                        {
                            _pendingHardwareMode = 0xFF;
                            // A queued switch starts its own cooldown, even if no new click is waiting yet.
                            _modeSwitchCooldownActive = applied;
                            morePending = applied;
                        }
                        else
                        {
                            // Another mode was chosen while applying; keep cooldown and wait again.
                            _modeSwitchCooldownActive = true;
                            morePending = true;
                        }
                    }

                    if (morePending)
                        ScheduleTrailingModeApply();
                }
                finally
                {
                    ExitModeSwitchGate();
                }
            });
        }

        internal bool IsModeSelectionPending()
        {
            lock (_modeSwitchLock)
                return _pendingHardwareMode != 0xFF || _modeSwitchCooldownActive;
        }

        internal byte PeekPendingOrActiveMode()
        {
            lock (_modeSwitchLock)
                return _pendingHardwareMode != 0xFF ? _pendingHardwareMode : ActivePowerMode;
        }

        /// <summary>
        /// Chassis / turbo key order on AC and battery:
        /// Eco → Quiet → Balanced → Performance → Turbo → Eco,
        /// skipping unsupported or temporarily unavailable modes.
        /// </summary>
        internal byte CyclePerformanceMode(byte current) =>
            ProfileManager.CycleMode(current, GetAvailablePowerModes());

        internal async Task<bool> ApplyModeSwitchAsync(byte mode, bool applyCustomLimits = true, bool waitForTransition = false)
        {
            CancelPendingModeSwitch();
            if (!await TryEnterModeSwitchGateAsync()) return false;
            try
            {
                return await ApplyModeSwitchUnderGateAsync(mode, applyCustomLimits, waitForTransition);
            }
            finally { ExitModeSwitchGate(); }
        }

        private async Task<bool> ApplyModeSwitchUnderGateAsync(byte mode, bool applyCustomLimits = true, bool waitForTransition = false)
        {
            bool applied = await ApplyModeSwitchCoreAsync(mode, applyCustomLimits);
            lock (_modeSwitchLock)
            {
                if (applied)
                    _lastAppliedHardwareMode = mode;
            }
            if (applied && waitForTransition)
                await Task.Delay(AcerOperatingModeTiming.TransitionDelay);
            return applied;
        }

        private void CancelPendingModeSwitch()
        {
            lock (_modeSwitchLock)
            {
                _modeSwitchTrailingCts?.Cancel();
                _modeSwitchTrailingCts?.Dispose();
                _modeSwitchTrailingCts = null;
                _pendingHardwareMode = 0xFF;
                _modeSwitchCooldownActive = false;
            }
        }

        /// <summary>
        /// Acquire the mode-switch gate, or return false if PreySense is shutting down /
        /// the semaphore was already disposed. Callers must pair a true result with
        /// <see cref="ExitModeSwitchGate"/>.
        /// </summary>
        private async Task<bool> TryEnterModeSwitchGateAsync(CancellationToken cancellationToken = default)
        {
            if (_disposed || _modeSwitchStopping) return false;
            try
            {
                await _modeSwitchGate.WaitAsync(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                return false;
            }

            if (_disposed || _modeSwitchStopping)
            {
                ExitModeSwitchGate();
                return false;
            }

            return true;
        }

        internal async Task PrepareModeSwitchShutdownAsync()
        {
            _modeSwitchStopping = true;
            CancelDeferredGpuPowerCap();
            CancelPendingModeSwitch();
            // Yield the dispatcher so a current apply can finish its UI continuation
            // and release the gate before hardware is disposed.
            await _modeSwitchGate.WaitAsync();
            try { _modeSwitchShutdownPrepared = true; }
            finally { _modeSwitchGate.Release(); }
        }

        private void ExitModeSwitchGate()
        {
            try { _modeSwitchGate.Release(); }
            catch (ObjectDisposedException) { }
            catch (SemaphoreFullException) { }
        }

        /// <summary>
        /// Cancel trailing work, wait out any in-flight holder, then dispose the gate so
        /// shutdown cannot race WaitAsync/Release on a torn-down semaphore.
        /// </summary>
        private void DrainAndDisposeModeSwitchGate()
        {
            _modeSwitchStopping = true;
            CancelPendingModeSwitch();
            try
            {
                if (!_modeSwitchShutdownPrepared && _modeSwitchGate.Wait(TimeSpan.FromSeconds(3)))
                    _modeSwitchGate.Release();
            }
            catch (ObjectDisposedException) { }
            catch (SemaphoreFullException) { }

            try { _modeSwitchGate.Dispose(); }
            catch (ObjectDisposedException) { }
        }

        /// <returns>False when the Acer mode was not applied (caller must not mark it as last-applied).</returns>
        private async Task<bool> ApplyModeSwitchCoreAsync(byte mode, bool applyCustomLimits = true,
            bool applyCpuBoost = true, bool applyProcessorPolicy = true, bool restoreFanProfile = true,
            bool manageGpuPowerCap = true, bool applySavedCpuLimits = true)
        {
            if (!IsModeAvailable(mode)) return false;
            bool recheckPowerMode = false;
            if (applyCustomLimits && IsHardwareTuningEnabled)
            {
                IsBusy = true;
                try
                {
                    var result = await Task.Run(() => ApplySavedDriverTuning(mode, manageGpuPowerCap, applySavedCpuLimits));
                    if (!result.Success) throw new InvalidOperationException(result.Status);
                    recheckPowerMode = result.RecheckPowerMode;
                    DiagnosticMessage = result.Status;
                }
                catch (Exception ex)
                {
                    DiagnosticMessage = $"Could not apply automatic tuning: {ex.Message}";
                    await RefreshModeAfterFailedSwitchAsync();
                    if (IsModeAvailable(ActivePowerMode))
                    {
                        if (applyCpuBoost && CpuBoostWriter is not null) await ApplyCpuBoostForModeAsync(ActivePowerMode);
                        if (WindowsPowerPolicyApplier is not null)
                            await ApplyWindowsPowerPolicyAsync(ActivePowerMode);
                        await ApplyCpuProcessorPolicyForModeAsync(ActivePowerMode);
                        await Task.Run(RestoreFanMode);
                    }
                    return false;
                }
                finally { IsBusy = false; }
            }
            else
            {
                bool changed;
                try { changed = await Task.Run(() => TrySwitchFirmwareMode(mode)); }
                catch (Exception ex)
                {
                    AppLogger.Error($"Acer mode switch failed: {ex}");
                    DiagnosticMessage = $"Could not switch Acer mode: {ex.Message}";
                    await RefreshModeAfterFailedSwitchAsync();
                    return false;
                }
                if (!changed)
                {
                    DiagnosticMessage = "Could not switch Acer mode.";
                    await RefreshModeAfterFailedSwitchAsync();
                    return false;
                }
            }
            if (!await Task.Run(() =>
                {
                    if (recheckPowerMode && (!_hw.TryGetPowerMode(out byte actual) || actual != mode))
                        return false;
                    _hw.ReconcileCpuThermalLimit();
                    return true;
                }))
            {
                DiagnosticMessage = "Acer mode request was not confirmed.";
                await RefreshModeAfterFailedSwitchAsync();
                return false;
            }
            NotifyConfirmedPowerMode(mode);
            if (applyCpuBoost && CpuBoostWriter is not null && !await ApplyCpuBoostForModeAsync(mode))
                DiagnosticMessage = "Mode selected, but CPU boost failed.";
            if (WindowsPowerPolicyApplier is not null)
                await ApplyWindowsPowerPolicyAsync(mode);
            // Game callers that apply and verify their own effective processor policy
            // must not write the inherited policy first.
            if (applyProcessorPolicy)
                await ApplyCpuProcessorPolicyForModeAsync(mode);
            // OnPowerModeChanged skips RestoreFanMode while the mode-switch gate is held — load here.
            if (restoreFanProfile)
                await Task.Run(() => RestoreFanModeAfterSwitch(mode));
            QueuePersistSessionSettings();
            return true;
        }

        private async Task RefreshModeAfterFailedSwitchAsync()
        {
            byte? actual = null;
            try
            {
                actual = await Task.Run(() =>
                {
                    byte? mode = _hw.TryGetPowerMode(out byte current) ? current : null;
                    _hw.ReconcileCpuThermalLimit();
                    return mode;
                });
            }
            catch (Exception ex) { AppLogger.Error($"Could not read Acer mode after failed switch: {ex}"); }
            void UpdateUi()
            {
                ActivePowerMode = actual ?? 0xFF;
                OnPropertyChanged(nameof(ActivePowerMode));
                UpdateModeName(ActivePowerMode);
                NotifyModeSelectionsChanged();
            }
            if (_dispatcher == null || _dispatcher.CheckAccess())
                UpdateUi();
            else
                await _dispatcher.InvokeAsync(UpdateUi);
        }

        internal void ApplyPowerProfileForSource(PowerSourceKind source) =>
            LastPowerSourceTransitionTask = ApplyPowerProfileForSourceAsync(source);

        internal Task ApplyPowerProfileForSourceAsync(PowerSourceKind source)
        {
            if (source == PowerSourceKind.Unknown || _suppressPowerProfile || _isRestoringSession || _disposed)
                return Task.CompletedTask;

            byte requested = source == PowerSourceKind.Battery
                ? ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex)
                : (AcPowerModeIndex >= 0 && AcPowerModeIndex < ProfileManager.SourceProfileNames.Length
                    ? ProfileManager.SourceProfileMode(AcPowerModeIndex)
                    : (byte)0x01);
            byte mode = ProfileManager.ResolveFallbackMode(requested, SupportedPowerModes, source);
            bool sameMode = PeekPendingOrActiveMode() == mode &&
                !(source == PowerSourceKind.Battery && _exclusiveGameSession?.IsActive == true);
            if (!sameMode)
                CancelPendingModeSwitch();

            return ApplySourceModeAsync(source, mode, sameMode);
        }

        private async Task ApplySourceModeAsync(PowerSourceKind source, byte mode, bool sameMode)
        {
            try
            {
                if (_exclusiveGameSession is null)
                {
                    await ExecuteSourceTransitionAsync(source, mode, sameMode);
                    return;
                }

                await _exclusiveGameSession.ExecuteAsync(() => ExecuteSourceTransitionAsync(source, mode, sameMode));
            }
            catch (Exception ex) { AppLogger.Error($"Power source transition failed: {ex.Message}"); }
        }

        private async Task<bool> ExecuteSourceTransitionAsync(PowerSourceKind source, byte mode, bool sameMode)
        {
            if (_disposed || source != _currentPowerSource)
                return false;

            if (_exclusiveGameSession?.IsActive == true)
            {
                if (source != PowerSourceKind.Battery)
                {
                    if (!await TryEnterModeSwitchGateAsync())
                        return false;
                    try
                    {
                        if (_disposed || source != _currentPowerSource)
                            return false;
                        await ApplyWindowsPowerPolicyAsync(ActivePowerMode);
                        if (_disposed || source != _currentPowerSource)
                            return false;
                        await ApplyCpuProcessorPolicyForModeAsync(ActivePowerMode);
                    }
                    finally { ExitModeSwitchGate(); }
                    return false;
                }

                bool restored = await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None);
                if (!restored && IsModeAvailable(ActivePowerMode))
                    return false;
                // An incompatible AC-only mode must still yield to the battery profile.
                // The session keeps its restoration state if cleanup failed.
                sameMode = false;
            }

            if (!sameMode)
                return source == _currentPowerSource && await ApplyModeSwitchAsync(mode);

            if (!await TryEnterModeSwitchGateAsync())
                return false;
            try
            {
                if (_disposed || source != _currentPowerSource)
                    return false;
                if (ActivePowerMode != mode)
                {
                    CancelPendingModeSwitch();
                    return await ApplyModeSwitchUnderGateAsync(mode);
                }

                await ApplyWindowsPowerPolicyAsync(mode);
                if (_disposed || source != _currentPowerSource)
                    return false;
                await ApplyCpuProcessorPolicyForModeAsync(mode);
            }
            finally { ExitModeSwitchGate(); }

            if (_disposed || source != _currentPowerSource)
                return false;
            if (_exclusiveGameSession?.IsActive != true)
                await ReconcileGpuPowerCapForSourceAsync(source, mode);
            return true;
        }

        internal Task ApplyWindowsPowerPolicyAsync(byte mode)
        {
            if (WindowsPowerPolicyApplier is { } applier)
            {
                var source = _currentPowerSource != PowerSourceKind.Unknown
                    ? _currentPowerSource
                    : _hw.GetPowerSource();
                return Task.Run(async () =>
                {
                    if (_hw is not null && _hw.TryGetPowerMode(out byte current) && current == mode)
                        await applier(mode, source).ConfigureAwait(false);
                });
            }

            return _hw is ProductionHardwareService
                ? Task.Run(() =>
                {
                    var source = _hw.GetPowerSource();
                    if (_hw.TryGetPowerMode(out byte current) && current == mode)
                        PreySense.Core.Hardware.WindowsPowerModeService.ApplyForMode(mode, source);
                })
                : Task.CompletedTask;
        }

        private void RememberSourceProfile(byte mode)
        {
            if (_suppressPowerProfile || !IsModeSupported(mode))
                return;

            int index = ProfileManager.SourceProfileIndex(mode);
            _suppressPowerProfile = true;
            switch (_currentPowerSource)
            {
                case PowerSourceKind.Battery:
                    if (BatteryPowerModeIndex != index)
                        BatteryPowerModeIndex = index;
                    break;
                default:
                    if (AcPowerModeIndex != index)
                        AcPowerModeIndex = index;
                    break;
            }
            _suppressPowerProfile = false;
        }

        partial void OnAcPowerModeIndexChanged(int oldValue, int newValue)
        {
            OnPropertyChanged(nameof(AcAvailableModeIndex));
            if (_suppressPowerProfile || newValue < 0 || newValue >= ProfileManager.SourceProfileNames.Length)
                return;

            if (_currentPowerSource == PowerSourceKind.Ac)
            {
                _suppressPowerProfile = true;
                AcPowerModeIndex = oldValue;
                _suppressPowerProfile = false;
                _ = SetModeAsync(ProfileManager.SourceProfileMode(newValue));
            }
            else QueuePersistSessionSettings();
        }


        partial void OnBatteryPowerModeIndexChanged(int oldValue, int newValue)
        {
            OnPropertyChanged(nameof(BatteryAvailableModeIndex));
            if (_suppressPowerProfile)
                return;
            if (_currentPowerSource == PowerSourceKind.Battery)
            {
                _suppressPowerProfile = true;
                BatteryPowerModeIndex = oldValue;
                _suppressPowerProfile = false;
                _ = SetModeAsync(ProfileManager.ResolveFallbackMode(
                    ProfileManager.BatterySourceProfileModeOrDefault(newValue),
                    SupportedPowerModes,
                    PowerSourceKind.Battery));
                return;
            }

            if (newValue < 0 || newValue >= ProfileManager.SourceProfileNames.Length)
            {
                _suppressPowerProfile = true;
                byte fallback = ProfileManager.ResolveFallbackMode(ProfileManager.DefaultBatterySourceMode, SupportedPowerModes, PowerSourceKind.Battery);
                BatteryPowerModeIndex = ProfileManager.SourceProfileIndex(fallback);
                _suppressPowerProfile = false;
                OnPropertyChanged(nameof(BatteryAvailableModeIndex));
                QueuePersistSessionSettings();
                return;
            }

            QueuePersistSessionSettings();
        }

        private void NotifyModeSelectionsChanged()
        {
            OnPropertyChanged(nameof(IsEcoActive));
            OnPropertyChanged(nameof(IsQuietActive));
            OnPropertyChanged(nameof(IsBalancedActive));
            OnPropertyChanged(nameof(IsPerformActive));
            OnPropertyChanged(nameof(IsTurboActive));
            OnPropertyChanged(nameof(IsEcoSupported));
            OnPropertyChanged(nameof(IsQuietSupported));
            OnPropertyChanged(nameof(IsBalancedSupported));
            OnPropertyChanged(nameof(IsPerformanceSupported));
            OnPropertyChanged(nameof(IsTurboSupported));
            OnPropertyChanged(nameof(IsEcoAvailable));
            OnPropertyChanged(nameof(IsQuietAvailable));
            OnPropertyChanged(nameof(IsBalancedAvailable));
            OnPropertyChanged(nameof(IsPerformanceAvailable));
            OnPropertyChanged(nameof(IsTurboAvailable));
            OnPropertyChanged(nameof(PerformanceModeTooltip));
            OnPropertyChanged(nameof(TurboModeTooltip));
            OnPropertyChanged(nameof(AvailablePowerModes));
            OnPropertyChanged(nameof(AvailableProfileNames));
            OnPropertyChanged(nameof(AcAvailablePowerModes));
            OnPropertyChanged(nameof(AcAvailableProfileNames));
            OnPropertyChanged(nameof(BatteryAvailablePowerModes));
            OnPropertyChanged(nameof(BatteryAvailableProfileNames));
            OnPropertyChanged(nameof(AcAvailableModeIndex));
            OnPropertyChanged(nameof(BatteryAvailableModeIndex));
            NotifyGpuPowerCapAvailabilityChanged();
        }

        private void UpdateModeName(byte mode)
        {
            PowerModeName = GetModeTitle(mode);
        }

        internal static string GetCpuBoostModeName(int boostMode) =>
            CpuBoostModeNames[Math.Clamp(boostMode, 0, CpuBoostModeNames.Length - 1)];

        partial void OnCpuBoostModeChanged(int value)
        {
            int boost = Math.Clamp(value, 0, 6);
            CpuBoostModeName = GetCpuBoostModeName(boost);

        }
    }
}
