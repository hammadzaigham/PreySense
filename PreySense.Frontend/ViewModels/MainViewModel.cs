using System;
using System.Diagnostics;
using System.Linq;
using System.Threading.Tasks;
using System.Windows.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using Microsoft.Win32;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense;
using PreySense.Frontend.Services;
using PreySense.Gpu;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel : ObservableObject, IDisposable
    {
        private readonly IHardwareService _hw;
        internal IHardwareService HardwareService => _hw;
        private readonly Dispatcher _dispatcher;
        private readonly TurboKeyWatcher _turboKeyWatcher;
        private readonly HidModeKeyWatcher _hidModeKeyWatcher;
        private DateTime _lastPhysicalModeKeyUtc;
        private byte? _modeBeforeModeKey;
        private Core.Configuration.ModeKeyBehavior _lastModeKeyBehavior;
        private int _powerSourceUpdateQueued;
        private int _telemetryUiUpdateQueued;
        private TelemetrySnapshot _latestUiSnapshot = TelemetrySnapshot.Empty;
        private bool _disposed;
        private Task<bool>? _startupBatteryCalibrationReconciliation;

        [ObservableProperty] private bool _isAcConnected = true;

        // Status Feedback
        private string _diagnosticMessage = string.Empty;
        // Operation details are logged, not exposed as application status UI.
        public string DiagnosticMessage
        {
            get => _diagnosticMessage;
            private set { _diagnosticMessage = value; AppLogger.Log(value); }
        }
        [ObservableProperty] private bool _isBusy = false;

        private bool? _lastAcState = null;
        private PowerSourceKind _currentPowerSource = PowerSourceKind.Unknown;
        private PowerSourceKind? _latestPowerSourceEvent;
        private readonly object _powerSourceEventLock = new();

        private bool UpdatePowerSourceState(PowerSourceKind source)
        {
            _currentPowerSource = source;
            if (source == PowerSourceKind.Unknown)
            {
                DiagnosticMessage = "Power source: —. Automatic power-source changes are paused.";
                return IsAcConnected;
            }
            IsAcConnected = source == PowerSourceKind.Ac;
            return IsAcConnected;
        }

        // Acer APGeEvent (category 0x08) is the authority for AC/battery transitions.
        private void OnAcerPowerSourceReceived(object? sender, PowerSourceKind source) =>
            QueuePowerSourceChange(source);

        private void QueuePowerSourceChange(PowerSourceKind source)
        {
            if (_disposed || source == PowerSourceKind.Unknown)
                return;

            lock (_powerSourceEventLock)
                _latestPowerSourceEvent = source;

            if (Interlocked.Exchange(ref _powerSourceUpdateQueued, 1) != 0)
                return;

            _dispatcher.BeginInvoke(() =>
            {
                try
                {
                    while (!_disposed)
                    {
                        PowerSourceKind pending;
                        lock (_powerSourceEventLock)
                        {
                            if (_latestPowerSourceEvent is not PowerSourceKind queued)
                                break;
                            pending = queued;
                            _latestPowerSourceEvent = null;
                        }

                        ApplyPowerSourceTransition(pending);
                    }
                }
                finally
                {
                    Volatile.Write(ref _powerSourceUpdateQueued, 0);
                    PowerSourceKind? again;
                    lock (_powerSourceEventLock)
                        again = _latestPowerSourceEvent;
                    if (again is PowerSourceKind pending && !_disposed)
                        QueuePowerSourceChange(pending);
                }
            });
        }

        public event EventHandler<PreySense.Battery.BatteryCalibrationEventOutcome>? BatteryCalibrationChanged;

        private void OnBatteryCalibrationEventReceived(object? sender, PreySense.Battery.BatteryCalibrationEventOutcome outcome)
        {
            PreySense.Battery.BatteryCalibrationService.HandleCalibrationEvent(outcome, DateTimeOffset.UtcNow,
                readStatus: _hw.ReadBatteryHealthControlStatus);
            if (_disposed) return;
            _dispatcher.BeginInvoke(() =>
            {
                if (!_disposed)
                    BatteryCalibrationChanged?.Invoke(this, outcome);
            });
        }

        private async Task<bool> ReconcileBatteryCalibrationBeforeRestoreAsync(bool refreshSleepGuard)
        {
            try
            {
                (PreySense.Battery.BatteryHealthControlReading reading, bool canApplyChargeLimit) result;

                // Resume can briefly leave WMI unavailable while the embedded controller wakes.
                // Release the operation gate between read attempts so calibration controls remain usable.
                int attempt = 0;
                do
                {
                    if (_disposed)
                        return false;

                    bool refresh = refreshSleepGuard && attempt == 0;
                    result = await Task.Run(() => PreySense.Battery.BatteryCalibrationService.ReconcileLiveFirmwareState(
                        _hw.ReadBatteryHealthControlStatus, refresh));
                    if (result.reading.State is not PreySense.Battery.BatteryHealthControlState.Unknown
                        and not PreySense.Battery.BatteryHealthControlState.TemporarilyInaccessible)
                        break;

                    if (attempt < 2)
                        await Task.Delay(250);
                } while (++attempt < 3);

                if (_disposed)
                    return false;

                var (reading, canApplyChargeLimit) = result;
                if (!canApplyChargeLimit)
                {
                    AppLogger.Log(
                        $"Battery charge-limit restore deferred because firmware state is {reading.State}: {reading.Detail}");
                }

                return canApplyChargeLimit;
            }
            catch (Exception ex)
            {
                if (!_disposed)
                    AppLogger.Log($"Battery calibration reconciliation skipped: {ex.Message}");
                return false;
            }
        }

        private void ApplyPowerSourceTransition(PowerSourceKind source)
        {
            bool onAc = UpdatePowerSourceState(source);
            if (source == PowerSourceKind.Unknown)
            {
                _lastAcState = null;
                return;
            }

            if (_lastAcState.HasValue && _lastAcState.Value != onAc)
            {
                NotifyModeSelectionsChanged();
                ApplyAutoRefreshForPower(onAc);
                InvalidateSoftwareCpuThermalLimitCache();
            }

            _lastAcState = onAc;
            AppLogger.Log($"Power source transition: {source}; applying {(onAc ? "AC" : "battery")} profile.");
            ApplyPowerProfileForSource(source);
        }

        public MainViewModel(IHardwareService hw)
        {
            _hw = hw;
            if (hw is ProductionHardwareService production)
                production.DeferNvidiaTelemetry = ShouldDeferBackgroundNvidiaAccessDuringGameExit;
            _lightingWorker = new(ApplyLightingRequest,
                MergeLightingRequests);
            _selectedThemeIndex = Controls.ThemeChoices.IndexOfApplicationTheme(ThemeManager.CurrentTheme);
            AttachSessionLifecycleHooks();

            _dispatcher = Dispatcher.CurrentDispatcher;
            LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
            TemperatureDisplay.PreferenceChanged += OnTemperaturePreferenceChanged;
            _hw.PowerModeChanged += OnPowerModeChanged;
            SystemEvents.DisplaySettingsChanged += OnDisplaySettingsChanged;
            _turboKeyWatcher = new TurboKeyWatcher();
            _turboKeyWatcher.TurboKeyPressed += OnTurboKeyPressed;
            _turboKeyWatcher.PowerSourceReceived += OnAcerPowerSourceReceived;
            _turboKeyWatcher.BatteryCalibrationEventReceived += OnBatteryCalibrationEventReceived;
            if (_hw is not MockHardwareService)
            {
                _turboKeyWatcher.Start();
                // Acquire sleep protection as early as possible, but await reconciliation before
                // any saved battery charge-limit settings are restored.
                _startupBatteryCalibrationReconciliation =
                    ReconcileBatteryCalibrationBeforeRestoreAsync(refreshSleepGuard: false);
            }
            // Firmware changes illumination; mirror Fn steps into the editor and saved profile.
            _hidModeKeyWatcher = new HidModeKeyWatcher(HandleModeKeyPressed,
                delta => HandleFnBrightness(delta, "HID"));

            UpdateFanDemand();

            _ = RefreshStartupPreferenceAsync();

            PreySense.Core.Configuration.PreySenseConfig? initialConfig = null;
            try
            {
                initialConfig = PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent();
                var cfg = initialConfig;
                TemperatureDisplay.SetPreference(cfg.General.TemperatureUnit);
                _isHardwareTuningEnabled = HasCompleteFactoryDefaults(cfg.Tuning);
            }
            catch
            {
                IsHardwareTuningEnabled = false;
            }

            ActiveGpuMuxMode = -1;
            GpuMuxModeName = GetGpuModeName(ActiveGpuMuxMode);

            LoadCoverLightingSettings(initialConfig);
            LoadRgbSettings(initialConfig);
            LoadTuningProfilesFromJson(initialConfig);
            LoadFanPreferences(initialConfig);
            LoadSessionPreferences(initialConfig);
            if (initialConfig != null)
            {
                _gpuBasePowerWatts = initialConfig.Tuning.HasFactoryGpuProfiles
                    ? GpuPowerBaseline.VerifiedSavedWatts(initialConfig.Tuning.GpuBasePowerWatts)
                    : null;
            }
            CpuBoostMode = CpuBoostModeForMode(ActivePowerMode);
            CpuBoostModeName = GetCpuBoostModeName(CpuBoostMode);
            UpdateModeName(ActivePowerMode);

            NotifyModeSelectionsChanged();
            NotifyGpuSelectionsChanged();
            NotifyRefreshRateChanged();
            // Lighting is loaded from JSON and applied once at session start — do not rewrite it here.
            QueuePersistSessionSettings(includeLighting: false);

            int startupPl1 = ActivePowerMode switch
            {
                0x05 => CustomTurboPl1,
                0x04 => CustomPerfPl1,
                0x01 => CustomBalancedPl1,
                0x06 => CustomEcoPl1,
                _ => CustomQuietPl1
            };
            int startupPl2 = ActivePowerMode switch
            {
                0x05 => CustomTurboPl2,
                0x04 => CustomPerfPl2,
                0x01 => CustomBalancedPl2,
                0x06 => CustomEcoPl2,
                _ => CustomQuietPl2
            };
            Pl1Watts = startupPl1;
            Pl2Watts = startupPl2;
            TauSeconds = TauForMode(ActivePowerMode);

            var tuningStartupTask = InitializeTuningAndSessionAsync();
            _ = ApplyStartupCpuProcessorPolicyAfterSessionAsync(tuningStartupTask);
            InitializeGameMode();
            if (_hw is MockHardwareService)
            {
                _ = InitializeLcdOverdriveAsync();
                InitializeMockHardwareDiscovery();
            }
            else
                _ = InitializeHardwareDiscoveryAsync();
        }

        private void InitializeMockHardwareDiscovery()
        {
            try
            {
                var state = ReadGpuDisplayState(passive: true);
                ApplyGpuDisplayState(state.biosDiscrete, state.dds, state.nvidiaDisabled);
            }
            catch { }
            InitializeRefreshRates();
        }

        private async Task InitializeHardwareDiscoveryAsync()
        {
            int expectedSnapshotGen = System.Threading.Volatile.Read(ref _expectedDisplaySnapshotGeneration);
            int displayGeneration = System.Threading.Volatile.Read(ref _displayReadGeneration);
            var gpuTask = InitializeGpuCapabilitiesAsync();
            var refreshTask = Task.Run(() =>
            {
                System.Collections.Generic.List<int>? rates = null;
                int refreshRate = 0;
                try
                {
                    rates = _hw.GetSupportedRefreshRates();
                    refreshRate = _hw.GetDisplayRefreshRate();
                }
                catch { }
                string? panelGpu = _hw is PreySense.Frontend.Services.ProductionHardwareService
                    ? PreySense.Helpers.DisplayManager.GetInternalDisplayGpuName()
                    : null;
                return (rates, refreshRate, targets: ReadDashboardDisplayTargets(), panelGpu);
            });
            var refresh = await refreshTask.ConfigureAwait(false);
            if (!_disposed && !_dispatcher.HasShutdownStarted)
            {
                await _dispatcher.InvokeAsync(() =>
                {
                    if (!_disposed && displayGeneration == System.Threading.Volatile.Read(ref _displayReadGeneration))
                    {
                        _displayTargets = refresh.targets;
                        _authoritativePanelGpu = refresh.panelGpu;
                        System.Threading.Volatile.Write(ref _committedDisplaySnapshotGeneration, expectedSnapshotGen);
                        ApplyRefreshRateOptions(refresh.rates, refresh.refreshRate);
                    }
                });
            }
            await gpuTask.ConfigureAwait(false);
        }

        private async Task InitializeGpuCapabilitiesAsync()
        {
            await RefreshGpuCapabilitiesAsync().ConfigureAwait(false);
            if (_disposed || _dispatcher.HasShutdownStarted) return;

            if (ActiveGpuMuxMode < 0 && !IsBiosDiscreteGpuActive && !IsGpuIgpuOnlyActive &&
                !(_isBiosMuxSupported == false && IsDdsUnsupported(_lastDdsStatus)))
            {
                _ = RecoverBootGpuDiscoveryAsync();
            }

            // Qualify PCF Bank 5 after DDS discovery, independently of opening Tuning or Games.
            // Subsequent qualified SET/CLEAR operations can run while NVIDIA is asleep.
            await _dispatcher.InvokeAsync<Task>(async () =>
            {
                if (_disposed || IsGpuIgpuOnlyActive ||
                    (!Volatile.Read(ref _nvidiaAdapterPresent) && !IsBiosDiscreteGpuActive))
                    return;

                // Session restoration may already have established the current qualification.
                if (GpuPowerCapState is not null &&
                    Volatile.Read(ref _qualifiedGpuDisplayRevision) == Volatile.Read(ref _gpuDisplayRevision) &&
                    GetGpuPowerCapController().QualifiedContext is not null)
                    return;

                await RefreshGpuPowerCapAsync(allowWake: true);
            }).Task.Unwrap();
        }

        private bool _startupProcessorPolicyApplied;

        private async Task ApplyStartupCpuProcessorPolicyAfterSessionAsync(Task tuningStartupTask)
        {
            try
            {
                await tuningStartupTask;
                if (_disposed || _startupProcessorPolicyApplied || (_hw is MockHardwareService && ProcessorSchemeStore is null))
                    return;
                _startupProcessorPolicyApplied = true;
                await ApplyStartupCpuProcessorPolicyIfCurrentAsync(ActivePowerMode);
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Startup processor policy apply skipped: {ex.Message}");
            }
        }

        private void OnPowerModeChanged(object? sender, byte mode)
        {
            var dispatcher = _dispatcher ?? App.Current?.Dispatcher;
            if (dispatcher is null) return;
            _ = ReconcilePowerModeOnDispatcherAsync(dispatcher, mode);
        }

        private async Task ReconcilePowerModeOnDispatcherAsync(System.Windows.Threading.Dispatcher dispatcher, byte mode)
        {
            try
            {
                await await dispatcher.InvokeAsync(() => ReconcilePowerModeChangeAsync(mode));
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Power mode reconciliation failed: {ex.Message}");
            }
        }

        private bool ShouldIgnorePowerModeChange(byte mode) =>
            _disposed || IsBusy || _isRestoringSession || _modeSwitchGate.CurrentCount == 0
            || IsModeSelectionPending()
            || (DateTime.UtcNow - _lastPhysicalModeKeyUtc).TotalMilliseconds < AcerOperatingModeTiming.TransitionMilliseconds
            || ActivePowerMode == mode;

        internal async Task ReconcilePowerModeChangeAsync(byte mode)
        {
            // Ignore local-switch echoes before scheduling another native ACPI read.
            if (ShouldIgnorePowerModeChange(mode)) return;
            bool confirmed = await Task.Run(() => _hw.TryGetPowerMode(out byte actual) && actual == mode);
            // A local selection or shutdown can happen while native readback is in flight.
            if (!confirmed || ShouldIgnorePowerModeChange(mode) || _exclusiveGameSession?.IsActive == true) return;
            if (IsHardwareTuningEnabled)
            {
                // ApplyModeSwitchCoreAsync already calls RestoreFanMode after the switch.
                await ApplyModeSwitchAsync(mode);
                return;
            }
            NotifyConfirmedPowerMode(mode);
            await ApplyWindowsPowerPolicyAsync(mode);
            await Task.Run(_hw.ReconcileCpuThermalLimit);
            if (CpuBoostWriter is not null)
                await ApplyCpuBoostForModeAsync(mode);
            await ApplyCpuProcessorPolicyForModeAsync(mode);
            await Task.Run(RestoreFanMode);
            QueuePersistSessionSettings();
        }

        private void OnTurboKeyPressed(object? sender, HotKeyEventArgs e) => HandleModeKeyPressed();

        public void HandleModeKeyPressed()
        {
            _ = HandleModeKeyPressedAsync();
        }

        private async Task HandleModeKeyPressedAsync()
        {
            try
            {
                await await _dispatcher.InvokeAsync(async () =>
                {
                    // An exclusive game session owns the mode; ignore the key before changing toggle history.
                    if (_disposed || _exclusiveGameSession?.IsActive == true) return;
                    if ((DateTime.UtcNow - _lastPhysicalModeKeyUtc).TotalMilliseconds < 80)
                        return;
                    _lastPhysicalModeKeyUtc = DateTime.UtcNow;
                    byte current = PeekPendingOrActiveMode();
                    var behavior = Core.Configuration.ConfigurationService.Instance.GetCurrent().General.ModeKeyBehavior;
                    if (behavior != _lastModeKeyBehavior)
                    {
                        _lastModeKeyBehavior = behavior;
                        _modeBeforeModeKey = null;
                    }
                    byte next = ProfileManager.ResolveModeKeyTarget(current, GetAvailablePowerModes(), behavior, ref _modeBeforeModeKey);
                    if (next == current) return;
                    AppLogger.Log($"TurboKey: mode 0x{next:X2} (was 0x{current:X2}); applying.");
                    await SetModeAsync(next);
                });
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Mode key press handling failed: {ex.Message}");
            }
        }

        public void Dispose()
        {
            if (_disposed) return;
            // Save before the disposed guard suppresses persistence; lighting is drained below.
            StopGameMode();
            PersistFinalSessionSettings();
            SetMainWindowTelemetryVisible(false);
            SetRefreshRateUiActive(false);
            // Capture the last edit, including a mode still waiting on the trailing apply.
            // Only explicit shutdown waits: the worker never awaits the dispatcher.
            _lightingDebouncer.Cancel();
            _ = QueueLighting(LightingWork.Save);
            _lightingWorker.StopAsync(drainPending: true).GetAwaiter().GetResult();
            StopExtendedLightingAsync().GetAwaiter().GetResult();
            try { PreySense.Core.Configuration.ConfigurationService.Instance.Flush(); }
            catch (Exception ex) { AppLogger.Error($"Configuration flush on shutdown failed: {ex}"); }
            _disposed = true;
            if (_hw is ProductionHardwareService production)
                production.DeferNvidiaTelemetry = null;
            CancelDeferredGpuPowerCap();
            // Stop mode-switch work before tearing down hardware / the gate itself.
            DrainAndDisposeModeSwitchGate();
            _applicationReady.TrySetResult();
            DisposeFanTelemetry();
            InvalidateAdapterPowerLimitProbe();
            RestoreFansOnShutdown();
            PreySense.Core.Hardware.CpuDriverRuntime.Dispose();
            DetachSessionLifecycleHooks();
            _hw.PowerModeChanged -= OnPowerModeChanged;
            if (_lightingCapabilitiesHooked)
            {
                _hw.CapabilitiesChanged -= OnHardwareCapabilitiesChanged;
                _lightingCapabilitiesHooked = false;
            }
            SystemEvents.DisplaySettingsChanged -= OnDisplaySettingsChanged;
            DisposeDisplaySettingsWatcher();
            _turboKeyWatcher.TurboKeyPressed -= OnTurboKeyPressed;
            _turboKeyWatcher.PowerSourceReceived -= OnAcerPowerSourceReceived;
            _turboKeyWatcher.BatteryCalibrationEventReceived -= OnBatteryCalibrationEventReceived;
            _turboKeyWatcher.Dispose();
            PreySense.Battery.BatteryCalibrationService.ReleaseSleepGuard();
            LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
            TemperatureDisplay.PreferenceChanged -= OnTemperaturePreferenceChanged;
            _hidModeKeyWatcher.Dispose();
            _lightingDebouncer.Dispose();
            if (_hw is IDisposable disposableHardware)
                disposableHardware.Dispose();
            GC.SuppressFinalize(this);
        }

        private string GetModeTitle(byte mode) => mode switch
        {
            0x00 => LocalizationService.Get("Quiet"),
            0x01 => LocalizationService.Get("Balanced"),
            0x04 => LocalizationService.Get("Performance"),
            0x05 => LocalizationService.Get("Turbo"),
            0x06 => LocalizationService.Get("Eco"),
            _ => "—"
        };
    }
}
