using System;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        private bool _isRestoringSession;
        private readonly TaskCompletionSource _applicationReady = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal void NotifyApplicationReady() => _applicationReady.TrySetResult();

        private void LoadSessionPreferences(PreySense.Core.Configuration.PreySenseConfig? initialConfig = null)
        {
            try
            {
                var cfg = initialConfig ?? PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent();

                _suppressPowerProfile = true;
                IsAutoRefreshRateEnabled = cfg.Display.AutoRefreshRate;
                IsBatteryLimitEnabled = cfg.Battery.ChargeLimitEnabled;
                BatteryLimitPercent = IsBatteryLimitEnabled ? 80 : 100;
                _usbChargingCutoffPercent = cfg.Battery.UsbPowerOffChargingCutoffPercent;

                if (cfg.Session.AcPowerMode is 0 or 1 or 4 or 5 or 6)
                    AcPowerModeIndex = ProfileManager.SourceProfileIndex(cfg.Session.AcPowerMode);
                BatteryPowerModeIndex = cfg.Session.BatteryPowerMode is 0 or 1 or 4 or 5 or 6
                    ? ProfileManager.SourceProfileIndex(cfg.Session.BatteryPowerMode)
                    : ProfileManager.SourceProfileIndex(ProfileManager.DefaultBatterySourceMode);

                // Start from the current source preference, never the previous session's mode.
                try
                {
                    var source = _hw.GetPowerSource();
                    if (source != PowerSourceKind.Unknown)
                    {
                        UpdatePowerSourceState(source);
                        byte requested = source == PowerSourceKind.Battery
                            ? ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex)
                            : ProfileManager.SourceProfileMode(AcPowerModeIndex);
                        ActivePowerMode = ProfileManager.ResolveFallbackMode(requested, SupportedPowerModes, source);
                        UpdateModeName(ActivePowerMode);
                    }
                }
                catch (Exception ex) { AppLogger.Log($"Startup power source unavailable: {ex.Message}"); }

                _suppressPowerProfile = false;
            }
            catch (Exception ex)
            {
                _suppressPowerProfile = false;
                AppLogger.Log($"LoadSessionPreferences: {ex.Message}");
            }
        }

        private readonly object _sessionPersistGate = new();
        private Task _sessionPersistChain = Task.CompletedTask;
        private bool _sessionPersistenceClosed;

        public void PersistSessionSettings(bool includeLighting = false)
        {
            if (_disposed || _isRestoringSession)
                return;

            PersistSessionSettingsSnapshot(
                _exclusiveGameSession.CapturedGlobalConfig?.PowerMode ?? ActivePowerMode,
                IsAutoRefreshRateEnabled,
                IsBatteryLimitEnabled,
                ProfileManager.SourceProfileMode(AcPowerModeIndex),
                ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex));

            if (includeLighting)
                SaveLightingSettings();
        }

        internal void QueuePersistSessionSettings(bool includeLighting = false)
        {
            if (_disposed || _isRestoringSession)
                return;

            byte activeMode = _exclusiveGameSession.CapturedGlobalConfig?.PowerMode ?? ActivePowerMode;
            bool autoRefresh = IsAutoRefreshRateEnabled;
            bool batteryLimit = IsBatteryLimitEnabled;
            byte acMode = ProfileManager.SourceProfileMode(AcPowerModeIndex);
            byte batteryMode = ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex);

            lock (_sessionPersistGate)
            {
                if (_sessionPersistenceClosed)
                    return;
                _sessionPersistChain = _sessionPersistChain.ContinueWith(
                    _ => PersistSessionSettingsSnapshot(activeMode, autoRefresh, batteryLimit, acMode, batteryMode),
                    System.Threading.CancellationToken.None,
                    TaskContinuationOptions.None,
                    TaskScheduler.Default);
            }

            if (includeLighting)
                SaveLightingSettings();
        }

        internal void DrainSessionPersistence()
        {
            Task pending;
            lock (_sessionPersistGate)
                pending = _sessionPersistChain;
            try { pending.GetAwaiter().GetResult(); }
            catch { }
        }

        private void PersistFinalSessionSettings()
        {
            lock (_sessionPersistGate)
                _sessionPersistenceClosed = true;
            DrainSessionPersistence();
            PersistSessionSettings(includeLighting: false);
        }

        private static void PersistSessionSettingsSnapshot(
            byte activePowerMode,
            bool autoRefreshRate,
            bool batteryChargeLimitEnabled,
            byte acPowerMode,
            byte batteryPowerMode)
        {
            try
            {
                PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
                {
                    cfg.Session.ActivePowerMode = activePowerMode;
                    cfg.Display.AutoRefreshRate = autoRefreshRate;
                    cfg.Battery.ChargeLimitEnabled = batteryChargeLimitEnabled;
                    cfg.Session.AcPowerMode = acPowerMode;
                    cfg.Session.BatteryPowerMode = batteryPowerMode;
                });
            }
            catch (Exception ex)
            {
                AppLogger.Log($"PersistSessionSettings: {ex.Message}");
            }
        }


        private async Task InitializeSessionAsync()
        {
            await _applicationReady.Task;
            if (_disposed) return;
            await RestoreSessionSettingsAsync("startup");
            if (_disposed) return;
            _ = ApplyStartupLightingAsync();
            if (_disposed)
                return;
            int batteryLimit = IsBatteryLimitEnabled ? 1 : 0;

            await Task.Run(() =>
            {
                try { batteryLimit = _hw.GetBatteryChargeLimit(); } catch { }
            });

            if (_disposed)
                return;

            await _dispatcher.InvokeAsync(() =>
            {
                if (_disposed)
                    return;

                IsBatteryLimitEnabled = batteryLimit == 1;
            });
        }

        private async Task RestoreLightingAfterResumeAsync(int resumeUserLightingRevision, int sleepGeneration)
        {
            if (_disposed || sleepGeneration != Volatile.Read(ref _sleepGeneration))
                return;

            if (resumeUserLightingRevision != Volatile.Read(ref _userLightingEditRevision))
            {
                AppLogger.Info($"Resume lighting restore skipped (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                return;
            }

            ReassertResumeLightingTransportState();
            await ApplySavedLightingAsync().ConfigureAwait(false);
            if (_disposed || sleepGeneration != Volatile.Read(ref _sleepGeneration))
                return;

            if (resumeUserLightingRevision != Volatile.Read(ref _userLightingEditRevision))
            {
                AppLogger.Info($"Resume lighting recovery skipped (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                return;
            }

            VerifyResumeLightingOutcome(out string transport, out bool pseeSupported, out bool pseeVerified, out string pseeDetail, out string? error);
            string pseeLog = pseeSupported ? $"{(pseeVerified ? "Verified" : "Failed")} ({pseeDetail})" : "N/A";
            string resultSummary = error ?? "applied";
            string message = $"Resume lighting restore (PID {Environment.ProcessId}, phase=immediate, transport={transport}, effect={_lightingEffectTag}, enabled={IsKeyboardLightingEnabled}, psee={pseeLog}, result={resultSummary}).";
            if (error is not null || (pseeSupported && !pseeVerified))
                AppLogger.Warn(message);
            else
                AppLogger.Info(message);

            ScheduleHotkeyLightingRestoreAfterModeSwitch(
                reapplySavedLightingOnResume: true,
                expectedUserEditRevision: resumeUserLightingRevision);
        }

        public async Task RestoreSessionSettingsAsync(string reason)
        {
            if (_disposed)
                return;

            bool isResume = string.Equals(reason, "resume", StringComparison.OrdinalIgnoreCase);
            int sleepGeneration = Volatile.Read(ref _sleepGeneration);
            // Finish any hardware transaction already in progress, but don't begin
            // another restore step for a wake that a subsequent suspend superseded.
            bool Superseded() => _disposed || (isResume && sleepGeneration != Volatile.Read(ref _sleepGeneration));
            int resumeUserLightingRevision = isResume ? Volatile.Read(ref _userLightingEditRevision) : 0;
            bool resumeLightingRestored = false;
            try
            {
                if (_hw is ProductionHardwareService production)
                    await production.ReconcileAdvancedCpuTuningAsync();
                if (Superseded())
                    return;
                bool applyBatteryChargeLimit;
                if (_startupBatteryCalibrationReconciliation is { } startupReconciliation)
                {
                    bool startupChargeLimitSafe = await startupReconciliation;
                    _startupBatteryCalibrationReconciliation = null;
                    applyBatteryChargeLimit = isResume
                        ? await ReconcileBatteryCalibrationBeforeRestoreAsync(refreshSleepGuard: true)
                        : startupChargeLimitSafe;
                }
                else
                {
                    applyBatteryChargeLimit = await ReconcileBatteryCalibrationBeforeRestoreAsync(
                        refreshSleepGuard: isResume);
                }

                if (Superseded())
                    return;

                if (isResume)
                {
                    await Task.Run(ReconcileFanOwnershipAfterResume);
                    if (Superseded()) return;
                    try
                    {
                        var resumedSource = await Task.Run(_hw.GetPowerSource);
                        if (Superseded()) return;
                        UpdatePowerSourceState(resumedSource);
                    }
                    catch (Exception ex) { AppLogger.Error($"Could not read power source after resume: {ex.Message}"); }
                    RefreshSupportedPowerModes();
                    if (_gameLaunchWatcher is not null)
                        await _gameLaunchWatcher.RecheckForegroundAfterResumeAsync();
                    if (Superseded()) return;
                    if (_exclusiveGameSession?.IsActive == true)
                    {
                        await _exclusiveGameSession.ExecuteAsync(ReconcileActiveGameAfterResumeAsync);
                        if (Superseded()) return;
                        if (_exclusiveGameSession.IsActive)
                        {
                            if (OverlayBridge.ShouldRun)
                                await _dispatcher.InvokeAsync(OverlayBridge.StartIfNeeded);
                            await RestoreLightingAfterResumeAsync(resumeUserLightingRevision, sleepGeneration);
                            resumeLightingRestored = true;
                            return;
                        }
                    }
                }

                async Task<bool> ReconcileActiveGameAfterResumeAsync()
                {
                    if (Superseded() || !_exclusiveGameSession.IsActive)
                        return true;
                    if (_exclusiveGameSession.Phase == PreySense.Core.Games.GameSessionPhase.RecoveryRequired)
                        return await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None);
                    if (!IsModeAvailable(ActivePowerMode) || !await Task.Run(() =>
                        _hw.TryGetPowerMode(out byte live) && live == ActivePowerMode))
                        return await RestoreGlobalTuningSnapshotAsync(endSession: true, CancellationToken.None);
                    if (!await TryEnterModeSwitchGateAsync()) return false;
                    try
                    {
                        if (Superseded()) return false;
                        await Task.Run(_hw.ReconcileCpuThermalLimit);
                        var current = GetQuickTuningState(_exclusiveGameSession.Generation);
                        if (current is null)
                            return false;
                        var tuning = ReadTuningSettings();
                        var saved = ProfileForMode(tuning, current.PowerMode);
                        var request = GameResumePowerLimits(current, saved);
                        var result = await Task.Run(() => ExecuteRequestedTuning(request));
                        if (!result.Success)
                        {
                            GameModeStatus = result.Status;
                            return false;
                        }
                        bool policyVerified = await ApplyQuickTuningProcessorPolicyAsync(current, saved);
                        if (!policyVerified)
                            GameModeStatus = string.IsNullOrEmpty(DiagnosticMessage)
                                ? LocalizationService.Get("Could_not_apply") : DiagnosticMessage;
                        await ApplyTemporaryFanModeAsync(current.PowerMode, current.FanMode, CancellationToken.None);
                        return policyVerified;
                    }
                    finally { ExitModeSwitchGate(); }
                }

                bool gateHeld = false;
                try
                {
                    if (!await TryEnterModeSwitchGateAsync()) return;
                    gateHeld = true;
                    if (Superseded()) return;
                    _isRestoringSession = true;
                    AppLogger.Log($"Restoring PreySense session settings ({reason}).");
                    byte mode = ActivePowerMode;
                    PowerSourceKind source = PowerSourceKind.Unknown;
                    string restoreWarning = string.Empty;
                    await EnsureFanCapabilitiesProbedAsync();
                    if (Superseded()) return;
                    if (isResume)
                        InvalidateAdapterPowerLimitProbe();
                    await Task.Run(() =>
                    {
                        try
                        {
                            source = _hw.GetPowerSource();
                        }
                        catch
                        {
                        }

                        if (Superseded()) return;
                        if (source == PowerSourceKind.Unknown)
                        {
                            restoreWarning = "Power source: —. Source-specific settings were not applied.";
                            if (_hw.TryGetPowerMode(out byte currentMode)) mode = currentMode;
                            _hw.ReconcileCpuThermalLimit();
                            return;
                        }
                        byte requestedMode = source == PowerSourceKind.Battery
                            ? ProfileManager.BatterySourceProfileModeOrDefault(BatteryPowerModeIndex)
                            : ProfileManager.SourceProfileMode(AcPowerModeIndex);
                        mode = ProfileManager.ResolveFallbackMode(requestedMode, SupportedPowerModes, source);

                        bool isStartup = string.Equals(reason, "startup", StringComparison.OrdinalIgnoreCase);
                        restoreWarning = ApplyPersistedHardwareSettings(mode, applyKbdTimeout: isStartup,
                            restoreLcdOverdrive: !isStartup, applyBatteryChargeLimit: applyBatteryChargeLimit);
                        if (_hw.TryGetPowerMode(out byte confirmedMode)) mode = confirmedMode;
                    });
                    if (Superseded()) return;

                    if (string.Equals(reason, "startup", StringComparison.OrdinalIgnoreCase))
                    {
                        // Reconcile the panel once, under the session gate, after restoring the saved mode.
                        // This also discovers the panel when the startup power source is unknown.
                        if (!_disposed && _hw is not MockHardwareService)
                            await InitializeLcdOverdriveAsync(PreySense.Core.Configuration.ConfigurationService.Instance);
                    }
                    else
                    {
                        // The restored palette must resolve against the confirmed mode before any LED writes.
                        await _dispatcher.InvokeAsync(() =>
                        {
                            if (!Superseded()) ActivePowerMode = mode;
                        });
                        if (isResume)
                        {
                            await RestoreLightingAfterResumeAsync(resumeUserLightingRevision, sleepGeneration);
                            resumeLightingRestored = true;
                        }
                        else
                        {
                            if (_hw is ProductionHardwareService prodLighting)
                            {
                                prodLighting.Wmi.OemLighting.ReassertPlatformEnablement();
                                prodLighting.LightingEngine.InvalidateAllSinks();
                                PreySense.Helpers.KeyboardActivity.NoteActivity();
                                prodLighting.LightingEngine.WakeFromInput();
                            }
                            await ApplySavedLightingAsync();
                        }
                    }

                    if (Superseded()) return;
                    if (isResume && OverlayBridge.ShouldRun)
                        await _dispatcher.InvokeAsync(OverlayBridge.StartIfNeeded);

                    await _dispatcher.InvokeAsync(() =>
                    {
                        if (Superseded())
                            return;
                        UpdatePowerSourceState(source);
                        ActivePowerMode = mode;
                        UpdateModeName(mode);
                        NotifyModeSelectionsChanged();
                        if (source == PowerSourceKind.Unknown) { DiagnosticMessage = restoreWarning; return; }
                        _startupProcessorPolicyApplied = true;
                        _ = ApplyStartupCpuProcessorPolicyIfCurrentAsync(mode);
                        if (!isResume)
                            ScheduleHotkeyLightingRestoreAfterModeSwitch(reapplySavedLightingOnResume: false);
                        bool onAc = source == PowerSourceKind.Ac;
                        _lastAcState = onAc;
                        ApplyAutoRefreshForPower(onAc);
                        DiagnosticMessage = reason.Equals("startup", StringComparison.OrdinalIgnoreCase)
                            ? "Saved settings applied."
                            : "Saved settings reapplied after wake.";
                        if (!string.IsNullOrEmpty(restoreWarning))
                            DiagnosticMessage = "Some settings could not be restored: " + restoreWarning;
                    });
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"RestoreSessionSettingsAsync ({reason}): {ex.Message}");
                    await _dispatcher.InvokeAsync(() =>
                    {
                        if (!_disposed) DiagnosticMessage = $"Could not restore settings: {ex.Message}";
                    });
                }
                finally
                {
                    if (gateHeld)
                    {
                        _isRestoringSession = false;
                        ExitModeSwitchGate();
                    }
                }
                if (!Superseded() && isResume && _gameLaunchWatcher != null)
                    await _gameLaunchWatcher.RecheckForegroundAfterResumeAsync();
            }
            catch (Exception ex) when (isResume)
            {
                AppLogger.Error($"Resume session restoration failed (PID {Environment.ProcessId}): {ex.Message}");
            }
            finally
            {
                if (isResume && !resumeLightingRestored && !Superseded())
                {
                    try
                    {
                        await RestoreLightingAfterResumeAsync(resumeUserLightingRevision, sleepGeneration);
                    }
                    catch (Exception ex)
                    {
                        AppLogger.Error($"Resume lighting restoration fallback failed (PID {Environment.ProcessId}): {ex.Message}");
                    }
                }
            }
        }

        private string ApplyPersistedHardwareSettings(byte? modeOverride = null, bool applyKbdTimeout = true,
            bool restoreLcdOverdrive = true, bool applyBatteryChargeLimit = true)
        {
            byte mode = modeOverride ?? ActivePowerMode;
            var failures = new System.Collections.Generic.List<string>();
            var restored = RestoreSavedPowerMode(mode);
            _hw.ReconcileCpuThermalLimit();
            if (!restored.Success) failures.Add("Power profile: " + restored.Status);
            // The switch already confirmed the mode. Recheck after driver work or a failed request.
            if ((!restored.Success || restored.RecheckPowerMode) && _hw.TryGetPowerMode(out byte confirmedMode))
                mode = confirmedMode;
            int tau = TauForMode(mode);
            if (_dispatcher == null || _dispatcher.CheckAccess()) TauSeconds = tau;
            else _ = _dispatcher.BeginInvoke(() => TauSeconds = tau);
            if (!ApplyCpuBoostForMode(mode)) failures.Add("CPU boost could not be applied by Windows");
            if (restored.Success && !restored.RecheckPowerMode)
                RestoreFanModeAfterSwitch(mode);
            else
                RestoreFanMode();

            if (applyBatteryChargeLimit)
            {
                if (!_hw.SetBatteryChargeLimit(IsBatteryLimitEnabled ? 1 : 0))
                    failures.Add("Battery charge limit was not confirmed");
            }
            else
            {
                AppLogger.Log("Battery charge-limit restore skipped because firmware calibration is active or its state is unverified.");
            }
            try { ApplyUsbChargingCutoff(_usbChargingCutoffPercent); }
            catch (Exception ex) { failures.Add(ex.Message); }
            if (applyKbdTimeout)
                _hw.SetKbdBacklightTimeoutSeconds(KbdTimeoutSeconds);
            if (restoreLcdOverdrive)
                ApplyPersistedLcdOverdrive();
            ApplyPersistedAdapterPowerLimit();
            string warning = string.Join("; ", failures);
            if (failures.Count > 0) AppLogger.Log("Settings restore partial: " + warning);
            return warning;
        }

        private void CancelBatteryCalibrationBeforeSuspend()
        {
            if (_disposed)
                return;

            try
            {
                var (reading, _) = PreySense.Battery.BatteryCalibrationService.ReconcileLiveFirmwareState(
                    _hw.ReadBatteryHealthControlStatus);

                if (reading.State != PreySense.Battery.BatteryHealthControlState.Calibration)
                    return;

                // A system-required power request cannot prevent an explicit user sleep.
                // Stop the firmware cycle while Windows is still in the suspend notification.
                var result = _hw.StopBatteryCalibration();
                if (result.Started)
                {
                    AppLogger.Log("Battery calibration was cancelled before system suspend.");
                    _dispatcher.BeginInvoke(() =>
                    {
                        if (!_disposed)
                            BatteryCalibrationChanged?.Invoke(
                                this, PreySense.Battery.BatteryCalibrationEventOutcome.FailedOrInterrupted);
                    });
                    return;
                }

                AppLogger.Log($"Battery calibration could not be stopped before system suspend: {result.Message}");
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Battery calibration suspend handling failed: {ex.Message}");
            }
        }

        // The HWND delivers all transitions on the dispatcher, including while hidden.
        private enum SleepPhase { Initial, Suspended, DisplayReturned, BackgroundWake, Resumed }
        private volatile SleepPhase _sleepPhase;
        private int _sleepGeneration;
        private bool _displayOff;
        private bool _resumePending;
        internal Task SessionResumeTask { get; private set; } = Task.CompletedTask;

        // Return true only for a genuine wake so the window can renew Raw Input.
        internal bool OnSessionDisplayChanged(int state)
        {
            if (_disposed) return false;
            if (state == 0)
            {
                if (_displayOff) return false;
                _displayOff = true;
                if (_hw is ProductionHardwareService prod) prod.LightingEngine.SetDisplayOff(true);
                if (_hw.RequiresDisplayWakeLightingRecovery)
                    Interlocked.Increment(ref _modeLightingRestoreRevision);
                return false;
            }

            // Ignore initial On, dimming, and duplicate notifications. A normal resume owns recovery.
            if (state != 1 || !_displayOff) return false;
            _displayOff = false;
            if (_hw is ProductionHardwareService lighting) lighting.LightingEngine.SetDisplayOff(false);
            if (_sleepPhase == SleepPhase.BackgroundWake)
            {
                QueueSessionResume();
                return false; // Raw Input was already renewed on automatic resume.
            }
            // Keep keyboard recovery available even if a matching power broadcast never arrives.
            if (_sleepPhase == SleepPhase.Suspended) _sleepPhase = SleepPhase.DisplayReturned;
            if (!_hw.RequiresDisplayWakeLightingRecovery || !IsKeyboardLightingEnabled) return true;

            AppLogger.Info($"Session display woke (PID {Environment.ProcessId}). Scheduling EC keyboard lighting recovery.");
            ScheduleHotkeyLightingRestoreAfterModeSwitch(reapplySavedLightingOnResume: true);
            return true;
        }

        internal bool OnSessionPowerChanged(SessionPowerEvent power)
        {
            if (_disposed) return false;
            if (power == SessionPowerEvent.Suspend)
            {
                if (_sleepPhase == SleepPhase.Suspended) return false;
                _sleepPhase = SleepPhase.Suspended;
                if (_hw is ProductionHardwareService prod) prod.LightingEngine.SetDisplayOff(true);
                _resumePending = false;
                Interlocked.Increment(ref _sleepGeneration);
                Interlocked.Increment(ref _displayReadGeneration);
                CancelPendingDisplayRefresh();
                Interlocked.Increment(ref _modeLightingRestoreRevision);
                AppLogger.Info($"System power transition: Suspend (PID {Environment.ProcessId}).");
                CancelBatteryCalibrationBeforeSuspend();
                return false;
            }

            // Automatic and interactive notifications may be minutes apart. A new
            // suspend arms the next cycle without a debounce timer.
            if (_sleepPhase == SleepPhase.Resumed) return false;
            if (_sleepPhase == SleepPhase.BackgroundWake)
            {
                if (power != SessionPowerEvent.ResumeAutomatic) QueueSessionResume();
                return false;
            }

            bool renewInput = _sleepPhase != SleepPhase.DisplayReturned;
            Interlocked.Increment(ref _modeLightingRestoreRevision);
            AppLogger.Info($"System power transition: {power} (PID {Environment.ProcessId}).");
            PreySense.Core.Services.CpuUsageMonitor.InvalidateBaseline();
            PreySense.Core.Services.TelemetryCoordinator.InvalidateCurrentSnapshot();
            InvalidateSoftwareCpuThermalLimitCache();
            PreySense.Helpers.DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
            PreySense.Helpers.DeviceHelper.InvalidateDisplayDevicePowerStateCache();
            _liveEcTables?.Clear();

            // Unattended maintenance wakes should not wake the GPU or light the keyboard.
            if (power == SessionPowerEvent.ResumeAutomatic && _displayOff)
                _sleepPhase = SleepPhase.BackgroundWake;
            else
                QueueSessionResume();
            return renewInput;
        }

        private void QueueSessionResume()
        {
            _sleepPhase = SleepPhase.Resumed;
            _displayOff = false;
            if (_hw is ProductionHardwareService lighting) lighting.LightingEngine.SetDisplayOff(false);
            _resumePending = true;
            if (!SessionResumeTask.IsCompleted) return;

            SessionResumeTask = _dispatcher.InvokeAsync(async () =>
            {
                while (_resumePending && !_disposed)
                {
                    _resumePending = false;
                    TriggerDisplayStateRefresh();
                    await RestoreSessionSettingsAsync("resume");
                }
            }).Task.Unwrap();
        }

    }
}
