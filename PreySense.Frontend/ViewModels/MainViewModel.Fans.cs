using System;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public string[] FanCurveModeNames { get; } = { "Eco", "Quiet", "Balanced", "Performance", "Turbo" };

    private readonly object _fanControlGate = new();
    private readonly FanCurveFollower _fanFollower = new();
    private FanCurveProfile? _runningFanProfile;
    private byte _runningFanProfileMode = 0xFF;
    private int? _sentCpuFan, _sentGpuFan;
    private bool _sentMaxFanMode, _fanOverrideActive, _autoFanModeApplied, _fanWriteFailed;
    private long _fanModeSettlesAt;
    private bool _fanSnapshotsSubscribed;
    private FanControllerState _fanControllerState;

    private FanReferenceResolution? _fanReferenceResolution;
    private FanReferenceIdentity? _cachedFanIdentity;
    private readonly System.Collections.Concurrent.ConcurrentDictionary<byte, FactoryFanTable> _liveEcTables = new();
    private int _fanCapabilitiesProbeStarted;
    private bool _fanCapabilitiesProbed;
    private bool _coolBoostSupported;
    private bool _coolBoostEnabled;
    private bool _isCalibratingFans;
    private string _fanCalibrationStatusText = string.Empty;

    public FanReferenceResolution GetFanReferenceResolution() =>
        _fanReferenceResolution ?? FanReferenceResolver.Unsupported(_cachedFanIdentity);

    internal FactoryFanTable? GetVerifiedLiveFanTable(byte mode) => _liveEcTables.GetValueOrDefault(mode);

    public FactoryFanTable? TryGetFactoryFanTable(byte mode)
    {
        if (_liveEcTables is not null && _liveEcTables.TryGetValue(mode, out var live))
            return live;
        return GetFanReferenceResolution().TryGetTable(mode);
    }

    public PreySense.Core.Configuration.FanCalibrationConfig? GetValidFanCalibration(FanReferenceIdentity? identity = null)
    {
        try
        {
            var cal = PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent().Fans.Calibration;
            identity ??= _cachedFanIdentity;
            if (cal is not null && identity is not null && cal.IsCompatibleWith(identity))
                return cal;
        }
        catch { }
        return null;
    }

    public Task EnsureFanCapabilitiesProbedAsync()
    {
        if (_fanCapabilitiesProbed || System.Threading.Interlocked.Exchange(ref _fanCapabilitiesProbeStarted, 1) != 0)
            return Task.CompletedTask;

        return Task.Run(() =>
        {
            try
            {
                var identity = _hw.GetFanReferenceIdentity();
                _cachedFanIdentity = identity;
                var calibration = GetValidFanCalibration(identity);
                int? directVariant = null;
                string? directDetail = null;
                if (FanReferenceResolver.Resolve(identity).HasVerifiedReference &&
                    _hw.TryReadEcFanTableVariant(out int ecBit, out string? ecDetail))
                {
                    directVariant = ecBit;
                    directDetail = ecDetail;
                }
                var resolved = FanReferenceResolver.Resolve(
                    identity,
                    calibration?.CpuMeasuredMaxRpm,
                    calibration?.GpuMeasuredMaxRpm,
                    directVariant,
                    directDetail);
                bool coolSupported = _hw.IsCoolBoostSupported;
                bool coolEnabled = coolSupported
                    ? (_hw.GetCoolBoostEnabled()
                        ?? (PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent().Fans.CoolBoostEnabled ?? false))
                    : false;

                _fanReferenceResolution = resolved;
                if (resolved.HasVerifiedReference &&
                    _hw.TryGetPowerMode(out byte activeMode) &&
                    _hw.TryReadLiveEcFanTable(activeMode, resolved.VariantBit, out var liveTable, out string? liveDetail) &&
                    liveTable is not null)
                {
                    var factoryRef = FactoryFanReference.GetTable(activeMode, resolved.VariantBit);
                    byte[] liveBytes = NativeEcFanTableController.EncodeFactoryTable(liveTable);
                    byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factoryRef);
                    bool matchesFactory = liveBytes.AsSpan().SequenceEqual(factoryBytes);
                    _liveTableMatchesFactory = matchesFactory;
                    if (matchesFactory)
                    {
                        _liveEcTables[activeMode] = liveTable;
                    }
                    else
                    {
                        // Detect a previously applied custom native table after restart; keep factory reference separate.
                        lock (_fanControlGate)
                        {
                            _nativeEcTableApplied = true;
                            _nativeEcTableMode = activeMode;
                        }
                    }
                    AppLogger.Info($"Live EC fan table verified for mode 0x{activeMode:X2} (matchesFactory={matchesFactory}): {liveDetail}.");
                }
                _coolBoostSupported = coolSupported;
                _coolBoostEnabled = coolEnabled;
                _fanCapabilitiesProbed = true;

                AppLogger.Info(
                    $"Fan reference resolved: model='{identity.Model ?? "Unknown"}', bios='{identity.BiosVersion ?? "Unknown"}', " +
                    $"ec='{identity.EcVersion ?? "Unknown"}', source='{resolved.ReferenceSource}', variant={resolved.VariantBit} ({resolved.VariantSource}).");

                _dispatcher.InvokeAsync(() =>
                {
                    OnPropertyChanged(nameof(IsCoolBoostSupported));
                    OnPropertyChanged(nameof(CoolBoostEnabled));
                });
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Fan capability probe failed: {ex.Message}");
            }
        });
    }

    public bool IsCoolBoostSupported => _coolBoostSupported;

    public bool CoolBoostEnabled
    {
        get => _coolBoostEnabled;
        set
        {
            if (!_coolBoostSupported || _coolBoostEnabled == value)
                return;
            _ = SetCoolBoostEnabledAsync(value);
        }
    }

    public async Task<bool> SetCoolBoostEnabledAsync(bool enabled)
    {
        if (!_fanCapabilitiesProbed)
            await EnsureFanCapabilitiesProbedAsync();
        if (!_coolBoostSupported)
            return false;

        bool ok = await Task.Run(() => _hw.SetCoolBoostEnabled(enabled));
        if (!ok)
        {
            AppLogger.Error($"Failed to set CoolBoost={enabled}.");
            OnPropertyChanged(nameof(CoolBoostEnabled));
            return false;
        }

        _coolBoostEnabled = enabled;
        OnPropertyChanged(nameof(CoolBoostEnabled));
        AppLogger.Info($"CoolBoost set to {(enabled ? "Enabled" : "Disabled")}.");
        _ = Task.Run(() =>
        {
            try { PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg => cfg.Fans.CoolBoostEnabled = enabled); }
            catch (Exception ex) { AppLogger.Error($"CoolBoost preference save failed: {ex.Message}"); }
        });
        return true;
    }

    public bool IsCalibratingFans
    {
        get => _isCalibratingFans;
        private set
        {
            if (_isCalibratingFans == value) return;
            _isCalibratingFans = value;
            OnPropertyChanged();
        }
    }

    public string FanCalibrationStatusText
    {
        get => _fanCalibrationStatusText;
        private set
        {
            if (_fanCalibrationStatusText == value) return;
            _fanCalibrationStatusText = value;
            OnPropertyChanged();
        }
    }

    public async Task<(bool Success, int? CpuMaxRpm, int? GpuMaxRpm, string Message)> MeasureFanMaxRpmAsync(
        CancellationToken cancellationToken = default)
    {
        if (IsCalibratingFans)
            return (false, null, null, "Fan measurement already in progress.");

        IsCalibratingFans = true;
        FanCalibrationStatusText = "Spinning fans to maximum...";
        var cpuSamples = new System.Collections.Generic.List<int>();
        var gpuSamples = new System.Collections.Generic.List<int>();
        long lastTimestampTicks = -1;
        bool sampling = false;
        void OnCalibrationSnapshot(TelemetrySnapshot s)
        {
            if (!sampling || !s.IsValid) return;
            lock (cpuSamples)
            {
                if (s.TimestampTicks > 0 && s.TimestampTicks <= lastTimestampTicks)
                    return;
                if (s.TimestampTicks > 0)
                    lastTimestampTicks = s.TimestampTicks;
                if (s.CpuRpm is > 0 and int cpu) cpuSamples.Add(cpu);
                if (s.GpuRpm is > 0 and int gpu) gpuSamples.Add(gpu);
            }
        }
        TelemetryCoordinator.SnapshotAvailable += OnCalibrationSnapshot;
        TelemetryCoordinator.SetDemand(TelemetryDemand.FanWindow, true);
        int cpuPeak = 0;
        int gpuPeak = 0;

        try
        {
            bool maxEntered = await Task.Run(() =>
            {
                lock (_fanControlGate)
                {
                    _hw.InvalidateFanTargets();
                    return _hw.SetFanMode(1, 1);
                }
            }, cancellationToken);

            if (!maxEntered)
            {
                FanCalibrationStatusText = "Could not switch fans to Max mode.";
                AppLogger.Error("Fan calibration failed: could not enter Max mode.");
                return (false, null, null, FanCalibrationStatusText);
            }

            // Allow fans to spin up (~4.5s) then sample over ~2.5s
            await Task.Delay(4500, cancellationToken);
            FanCalibrationStatusText = "Measuring stabilized RPM...";
            sampling = true;

            for (int i = 0; i < 6; i++)
            {
                cancellationToken.ThrowIfCancellationRequested();
                var snap = TelemetryCoordinator.CurrentSnapshot;
                if (snap.IsValid)
                    OnCalibrationSnapshot(snap);
                if (i < 5)
                    await Task.Delay(450, cancellationToken);
            }
            sampling = false;

            lock (cpuSamples)
            {
                cpuPeak = cpuSamples.Count > 0 ? cpuSamples.Max() : 0;
                gpuPeak = gpuSamples.Count > 0 ? gpuSamples.Max() : 0;
            }

            if (cpuPeak <= 0 && gpuPeak <= 0)
            {
                FanCalibrationStatusText = "No valid RPM readings detected.";
                AppLogger.Error("Fan calibration failed: no valid RPM readings.");
                return (false, null, null, FanCalibrationStatusText);
            }

            var identity = _hw.GetFanReferenceIdentity();
            var calibration = new PreySense.Core.Configuration.FanCalibrationConfig
            {
                CpuMeasuredMaxRpm = cpuPeak > 0 ? cpuPeak : null,
                GpuMeasuredMaxRpm = gpuPeak > 0 ? gpuPeak : null,
                Model = identity.Model,
                BiosVersion = identity.BiosVersion,
                EcVersion = identity.EcVersion,
                MeasuredAtUtc = DateTimeOffset.UtcNow
            };

            await Task.Run(() =>
            {
                PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg => cfg.Fans.Calibration = calibration);
            }, CancellationToken.None);

            _cachedFanIdentity = identity;
            int? directVariant = null;
            string? directDetail = null;
            if (FanReferenceResolver.Resolve(identity).HasVerifiedReference &&
                _hw.TryReadEcFanTableVariant(out int ecBit, out string? ecDetail))
            {
                directVariant = ecBit;
                directDetail = ecDetail;
            }
            _fanReferenceResolution = FanReferenceResolver.Resolve(
                identity,
                calibration.CpuMeasuredMaxRpm,
                calibration.GpuMeasuredMaxRpm,
                directVariant,
                directDetail);
            var resolved = GetFanReferenceResolution();
            string summary = $"Measured CPU {calibration.CpuMeasuredMaxRpm?.ToString() ?? "—"} / GPU {calibration.GpuMeasuredMaxRpm?.ToString() ?? "—"} RPM (variant {resolved.VariantBit}).";
            FanCalibrationStatusText = summary;
            AppLogger.Info($"Fan calibration complete: {summary}");
            return (true, calibration.CpuMeasuredMaxRpm, calibration.GpuMeasuredMaxRpm, summary);
        }
        catch (OperationCanceledException)
        {
            FanCalibrationStatusText = "Measurement cancelled.";
            AppLogger.Info("Fan calibration cancelled.");
            return (false, null, null, FanCalibrationStatusText);
        }
        catch (Exception ex)
        {
            FanCalibrationStatusText = $"Measurement failed: {ex.Message}";
            AppLogger.Error($"Fan calibration failed: {ex.Message}");
            return (false, null, null, FanCalibrationStatusText);
        }
        finally
        {
            TelemetryCoordinator.SnapshotAvailable -= OnCalibrationSnapshot;
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanWindow, false);
            IsCalibratingFans = false;
            await Task.Run(RestoreFanMode);
        }
    }

    /// <summary>Returns cached software diagnostics and resolved fan capabilities without blocking hardware writes.</summary>
    public FanControlDiagnostics GetFanControlDiagnostics()
    {
        var resolved = GetFanReferenceResolution();
        var identity = resolved.Identity ?? _cachedFanIdentity ?? new FanReferenceIdentity(null, null, null);
        var cal = GetValidFanCalibration(identity);
        // Software diagnostics report the configured software backend; live Native EC ownership is applied below.
        var backend = resolved.HasVerifiedReference
            ? FanControlBackend.FactoryReferenceHeadroom
            : FanControlBackend.PercentageBoost;

        var caps = FanHardwareCapabilities.TryGetVerified(identity);
        var mechanisms = new System.Collections.Generic.List<string>();
        if (_hw.IsDirectEcBoostSupported) mechanisms.Add("Direct EC Boost (ERAM)");
        if (_hw.IsNativeFanTableSupported) mechanisms.Add("Firmware Table");
        if (caps?.HybridAbsoluteSoftwareSupported == true) mechanisms.Add("Hybrid Absolute Software");
        if (resolved.HasVerifiedReference) mechanisms.Add("Factory Reference (display)");
        mechanisms.Add("Percentage Boost");
        if (_coolBoostSupported) mechanisms.Add("CoolBoost");

        string variantDesc = !resolved.HasVerifiedReference
            ? "N/A"
            : resolved.VariantSource switch
            {
                FanVariantSource.DirectEcXramSelector =>
                    $"Variant {resolved.VariantBit} (direct EC XRAM 0x054E bit 0{(string.IsNullOrWhiteSpace(resolved.VariantDetail) ? "" : $"; {resolved.VariantDetail}")})",
                FanVariantSource.InferredFromMeasuredMaxRpm =>
                    $"Variant {resolved.VariantBit} (inferred from measured Max RPM)",
                _ => $"Variant {resolved.VariantBit} (assumed; unmeasured)"
            };

        string calStatus = cal is not null
            ? $"Measured ({cal.MeasuredAtUtc?.ToLocalTime().ToString("yyyy-MM-dd HH:mm") ?? "saved"})"
            : "Not measured";

        lock (_fanControlGate)
        {
            bool custom = _runningFanProfile?.ControlMode == FanControlMode.Custom;
            bool isFirmwareActive = _nativeEcTableApplied && custom && _runningFanProfile?.CustomMethod == CustomFanControlMethod.NativeEc;
            bool hybridActive = _hybridAbsoluteBaselineActive && custom && _runningFanProfile?.CustomMethod == CustomFanControlMethod.Software;
            var activeBackend = isFirmwareActive ? FanControlBackend.NativeFanTable : backend;
            string transport = isFirmwareActive
                ? "Firmware Table"
                : (hybridActive ? "Hybrid Absolute + " + _hw.ActiveFanBoostTransport : _hw.ActiveFanBoostTransport);
            string restoreStatus = _nativeEcTableApplied
                ? (_hybridAbsoluteBaselineActive ? "Hybrid absolute baseline active" : "Modified live table active")
                : _lastNativeRestoreStatus;
            return new(_fanControllerState,
                _runningFanProfile == null ? null : _runningFanProfileMode,
                AppliedCpuFanPercent, AppliedGpuFanPercent,
                custom ? _fanFollower.CpuStage : null,
                custom ? _fanFollower.GpuStage : null,
                custom ? _fanFollower.CpuPendingStage : null,
                custom ? _fanFollower.GpuPendingStage : null)
            {
                Backend = activeBackend,
                SupportedMechanisms = string.Join(", ", mechanisms),
                FactoryReferenceSource = resolved.ReferenceSource,
                DetectedModel = identity.Model ?? "Unknown",
                DetectedBiosVersion = identity.BiosVersion ?? "Unknown",
                DetectedEcVersion = identity.EcVersion ?? "Unknown",
                TableVariant = variantDesc,
                FirmwareMaxCpuRpm = resolved.FirmwareMaxCpuRpm ?? caps?.MaxCpuRpm,
                FirmwareMaxGpuRpm = resolved.FirmwareMaxGpuRpm ?? caps?.MaxGpuRpm,
                MeasuredMaxCpuRpm = cal?.CpuMeasuredMaxRpm,
                MeasuredMaxGpuRpm = cal?.GpuMeasuredMaxRpm,
                CalibrationStatus = calStatus,
                RpmEditorAvailable = resolved.HasVerifiedReference,
                CoolBoostSupported = _coolBoostSupported,
                CoolBoostEnabled = _coolBoostSupported ? _coolBoostEnabled : null,
                NativeFanTableSupported = _hw.IsNativeFanTableSupported,
                ZeroRpmSupported = caps?.ZeroRpmSupported == true,
                BelowFactorySupported = caps?.BelowFactorySupported == true,
                AbsoluteRpmSupported = caps?.AbsoluteRpmSupported == true,
                HybridAbsoluteSoftwareSupported = caps?.HybridAbsoluteSoftwareSupported == true && IsSoftwareHybridAbsoluteSupported,
                MinContinuousCpuRpm = caps?.MinContinuousCpuRpm,
                MinContinuousGpuRpm = caps?.MinContinuousGpuRpm,
                SelectableMinCpuRpm = caps?.SelectableMinRpm(gpu: false) ?? 0,
                SelectableMinGpuRpm = caps?.SelectableMinRpm(gpu: true) ?? 0,
                ActiveBoostTransport = transport,
                LiveTableMatchesFactory = _liveTableMatchesFactory,
                NativeRestorationStatus = restoreStatus,
                FirmwareCapabilityNotes = caps?.Notes ?? ""
            };
        }
    }

    public FanHardwareCapabilities? GetVerifiedFanHardwareCapabilities() =>
        FanHardwareCapabilities.TryGetVerified(_cachedFanIdentity ?? GetFanReferenceResolution().Identity);

    private bool _nativeEcTableApplied;
    private bool _hybridAbsoluteBaselineActive;
    private byte _nativeEcTableMode = 0xFF;
    private bool _liveTableMatchesFactory = true;
    private string _lastNativeRestoreStatus = "Factory default";

    private bool TryRestoreFactoryFanTableIfOwned(byte mode)
    {
        if (!_nativeEcTableApplied)
            return true;
        if (_nativeEcTableMode != 0xFF && _nativeEcTableMode != mode)
        {
            // Mode already switched in firmware; EC reloaded the new mode's ROM table.
            _nativeEcTableApplied = false;
            _hybridAbsoluteBaselineActive = false;
            _nativeEcTableMode = 0xFF;
            _liveTableMatchesFactory = true;
            _lastNativeRestoreStatus = "Mode switched (EC reloaded ROM)";
            return true;
        }
        // Leave Custom boost (Software hybrid) so FANM returns to Auto before factory table restore.
        _ = _hw.SetFanMode(0, 0);
        if (_hw.TryRestoreNativeEcFactoryTable(mode, GetFanReferenceResolution().VariantBit, out string detail))
        {
            _nativeEcTableApplied = false;
            _hybridAbsoluteBaselineActive = false;
            _nativeEcTableMode = 0xFF;
            _liveTableMatchesFactory = true;
            _lastNativeRestoreStatus = "Restored to factory";
            return true;
        }
        _lastNativeRestoreStatus = $"Restore failed: {detail}";
        AppLogger.Error($"Native EC factory restoration failed: {detail}");
        return false;
    }

    private bool RequiresFanTemperatures
    {
        get
        {
            lock (_fanControlGate)
            {
                return !_fanWriteFailed
                    && _runningFanProfile?.ControlMode == FanControlMode.Custom
                    && !_runningFanProfile.UseSlider
                    && !(_runningFanProfile.CustomMethod == CustomFanControlMethod.NativeEc && _hw.IsNativeFanTableSupported);
            }
        }
    }

    private bool _fanPreferencesLoaded;
    private bool _fanCustomUseSlider;

    private void LoadFanPreferences(PreySense.Core.Configuration.PreySenseConfig? initialConfig = null)
    {
        try
        {
            var fans = (initialConfig ?? PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent()).Fans;
            _fanCustomUseSlider = fans.UseSlider;
        }
        catch { }
        _fanPreferencesLoaded = true;
    }

    private void EnsureFanPreferencesLoaded()
    {
        if (!_fanPreferencesLoaded)
            LoadFanPreferences();
    }

    public bool FanCustomUseSlider
    {
        get
        {
            EnsureFanPreferencesLoaded();
            return _fanCustomUseSlider;
        }
        set
        {
            EnsureFanPreferencesLoaded();
            if (_fanCustomUseSlider == value) return;
            _fanCustomUseSlider = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(FanCustomUseCurve));
            _ = Task.Run(() =>
            {
                try { PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg => cfg.Fans.UseSlider = value); }
                catch (Exception ex) { AppLogger.Log($"Fan slider preference save failed: {ex.Message}"); }
            });
            if (_runningFanProfile?.ControlMode == FanControlMode.Custom)
                _ = ApplyFanProfileAsync();
        }
    }

    public bool FanCustomUseCurve
    {
        get => !FanCustomUseSlider;
        set => FanCustomUseSlider = !value;
    }

    private void UpdateFanDemand()
    {
        lock (_fanControlGate)
        {
            bool required = !_disposed && RequiresFanTemperatures;
            if (required != _fanSnapshotsSubscribed)
            {
                if (required) TelemetryCoordinator.SnapshotAvailable += OnFanSnapshot;
                else TelemetryCoordinator.SnapshotAvailable -= OnFanSnapshot;
                _fanSnapshotsSubscribed = required;
            }
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, required);
        }
    }

    private void OnFanSnapshot(TelemetrySnapshot snapshot)
    {
        if (!_disposed && _fanSnapshotsSubscribed)
            ProcessFanCurves(snapshot.ToHardwareTelemetry());
    }

    private void DisposeFanTelemetry()
    {
        lock (_fanControlGate)
        {
            TelemetryCoordinator.SnapshotAvailable -= OnFanSnapshot;
            _fanSnapshotsSubscribed = false;
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, false);
        }
    }

    public int? AppliedCpuFanPercent
    {
        get { lock (_fanControlGate) return !_fanOverrideActive ? null : _sentMaxFanMode ? 100 : _sentCpuFan; }
    }
    public int? AppliedGpuFanPercent
    {
        get { lock (_fanControlGate) return !_fanOverrideActive ? null : _sentMaxFanMode ? 100 : _sentGpuFan; }
    }
    public bool IsNativeFanTableSupported => _hw.IsNativeFanTableSupported;
    public bool IsDirectEcBoostSupported => _hw.IsDirectEcBoostSupported;
    /// <summary>Software Custom can use a zero-RPM EC baseline + Direct EC Boost for absolute 0..Max RPM curves.</summary>
    public bool IsSoftwareHybridAbsoluteSupported =>
        _hw.IsDirectEcBoostSupported && _hw.IsNativeFanTableSupported;

    public FanCurveProfile LoadFanProfile(byte mode) =>
        FanCurveStorage.Load(mode, TryGetFactoryFanTable(mode));
    public void SaveFanProfile(byte mode, FanCurveProfile profile)
    {
        FanCurveStorage.Save(mode, profile);
        DiagnosticMessage = $"{ProfileManager.ModeToProfileName(mode)} fan settings saved.";
    }
    private void ResetFanFollower()
    {
        _fanFollower.Reset();
        _runningFanProfile = null;
        _runningFanProfileMode = 0xFF;
        _sentCpuFan = _sentGpuFan = null;
        _sentMaxFanMode = false;
        _fanWriteFailed = false;
        _autoFanModeApplied = false;
        _fanControllerState = FanControllerState.Inactive;
        // Preserve native table ownership across follower resets so mode/AC transitions can restore correctly.
        // Keep override ownership until hardware successfully returns to Auto.
    }
    private void ProcessFanCurves(HardwareTelemetry telemetry)
    {
        if (_disposed) return;
        lock (_fanControlGate)
        {
            if (_disposed || _fanWriteFailed) return;
            // Mode changes already invalidate this profile through the mode event/apply paths.
            // Avoid another ACPI query on every telemetry sample.
            byte mode = _runningFanProfileMode;
            if (_runningFanProfile == null && !_hw.TryGetPowerMode(out mode)) return;
            if (_runningFanProfileMode != mode || _runningFanProfile == null)
            {
                ResetFanFollower();
                _runningFanProfile = FanCurveStorage.Load(mode, TryGetFactoryFanTable(mode));
                _runningFanProfile.UseSlider = FanCustomUseSlider;
                _runningFanProfileMode = mode;
                _hw.InvalidateFanTargets();
                _fanModeSettlesAt = Environment.TickCount64 + 3000;
            }
            if (_runningFanProfile.ControlMode == FanControlMode.Auto)
            {
                if (!TryRestoreFactoryFanTableIfOwned(mode)) { FanWriteFailed(); return; }
                if (!_autoFanModeApplied)
                {
                    // Auto hands control back to firmware; one failure pauses (no OEM reclaim retries).
                    if (!_hw.SetFanMode(0, 0)) { FanWriteFailed(); return; }
                    _fanOverrideActive = false;
                    _autoFanModeApplied = true;
                    _fanControllerState = FanControllerState.FirmwareAuto;
                    _sentCpuFan = _sentGpuFan = null;
                    UpdateFanDemand();
                }
                return;
            }
            if (_runningFanProfile.ControlMode == FanControlMode.Max)
            {
                if (!TryRestoreFactoryFanTableIfOwned(mode)) { FanWriteFailed(); return; }
                if (!_sentMaxFanMode)
                {
                    _fanOverrideActive = true;
                    if (_hw.SetFanMode(1, 1))
                    {
                        _sentMaxFanMode = _fanOverrideActive = true;
                        _fanControllerState = FanControllerState.HardwareMax;
                        _autoFanModeApplied = false;
                        _sentCpuFan = _sentGpuFan = null;
                        UpdateFanDemand();
                    }
                    else FanWriteFailed();
                }
                return;
            }
            if (_runningFanProfile.ControlMode == FanControlMode.Custom &&
                _runningFanProfile.CustomMethod == CustomFanControlMethod.NativeEc &&
                _hw.IsNativeFanTableSupported)
            {
                if (!_nativeEcTableApplied || _nativeEcTableMode != mode)
                {
                    if (!_hw.SetFanMode(0, 0)) { FanWriteFailed(); return; }
                    var factory = TryGetFactoryFanTable(mode);
                    if (!NativeEcFanTableController.TryEncodeNativeStages(_runningFanProfile.NativeStages, factory, out byte[] table132)
                        || !_hw.TryApplyNativeEcFanTable(mode, table132, out _))
                    {
                        FanWriteFailed();
                        return;
                    }
                    _nativeEcTableApplied = true;
                    _hybridAbsoluteBaselineActive = false;
                    _nativeEcTableMode = mode;
                    _liveTableMatchesFactory = false;
                    _lastNativeRestoreStatus = "Modified live table active";
                    _fanOverrideActive = false;
                    _sentMaxFanMode = false;
                    _autoFanModeApplied = true;
                    _sentCpuFan = _sentGpuFan = null;
                    _fanControllerState = FanControllerState.FirmwareAuto;
                    UpdateFanDemand();
                }
                return;
            }
            bool softwareHybridAbsolute =
                _runningFanProfile.ControlMode == FanControlMode.Custom &&
                !_runningFanProfile.UseSlider &&
                IsSoftwareHybridAbsoluteSupported;

            if (softwareHybridAbsolute)
            {
                if (!_nativeEcTableApplied || !_hybridAbsoluteBaselineActive || _nativeEcTableMode != mode)
                {
                    var factoryForBaseline = TryGetFactoryFanTable(mode);
                    if (factoryForBaseline is null)
                    {
                        FanWriteFailed();
                        return;
                    }
                    // Ensure Auto FANM for table write, then Custom boost owns absolute RPM via Direct EC.
                    if (!_hw.SetFanMode(0, 0))
                    {
                        FanWriteFailed();
                        return;
                    }
                    byte[] hybrid = NativeEcFanTableController.BuildAbsoluteHybridBaseline(factoryForBaseline);
                    if (!_hw.TryApplyNativeEcFanTable(mode, hybrid, out _))
                    {
                        FanWriteFailed();
                        return;
                    }
                    _nativeEcTableApplied = true;
                    _hybridAbsoluteBaselineActive = true;
                    _nativeEcTableMode = mode;
                    _liveTableMatchesFactory = false;
                    _lastNativeRestoreStatus = "Hybrid absolute baseline active";
                    _sentCpuFan = _sentGpuFan = null;
                }
            }
            else if (!TryRestoreFactoryFanTableIfOwned(mode))
            {
                FanWriteFailed();
                return;
            }

            if (_runningFanProfile.ControlMode == FanControlMode.Custom && _runningFanProfile.UseSlider)
            {
                int manualCpu = Math.Clamp(_runningFanProfile.ManualCpuBoostPercent, 0, 100);
                int manualGpu = Math.Clamp(_runningFanProfile.ManualGpuBoostPercent, 0, 100);
                _fanControllerState = FanControllerState.ManualDuty;
                if (_sentCpuFan == manualCpu && _sentGpuFan == manualGpu) return;
                _fanOverrideActive = true;
                if (_hw.SetFanSpeeds((byte)manualCpu, (byte)manualGpu))
                {
                    _sentCpuFan = manualCpu; _sentGpuFan = manualGpu;
                    _fanOverrideActive = true;
                    _autoFanModeApplied = _sentMaxFanMode = false;
                }
                else FanWriteFailed();
                return;
            }
            bool valid = FanCurveProfile.ValidTemperatures(telemetry.CpuTemp, telemetry.GpuTemp);
            if (Environment.TickCount64 < _fanModeSettlesAt)
            {
                _fanControllerState = FanControllerState.Settling;
                return;
            }
            if (!valid)
            {
                _fanControllerState = FanControllerState.WaitingForCpuTemperature;
                return;
            }
            int gpuTemp = telemetry.GpuTemp is > 0 and <= 125 ? telemetry.GpuTemp : 0;
            var factoryTable = TryGetFactoryFanTable(_runningFanProfileMode);
            var (cpu, gpu, _) = _fanFollower.EvaluateProfile(
                telemetry.CpuTemp,
                gpuTemp,
                _runningFanProfile,
                factoryTable,
                Environment.TickCount64,
                absoluteOfMaxRpm: softwareHybridAbsolute);
            _fanControllerState = FanControllerState.Following;
            if (_sentCpuFan == cpu && _sentGpuFan == gpu) return;
            _fanOverrideActive = true;
            if (_hw.SetFanSpeeds((byte)cpu, (byte)gpu))
            {
                _sentCpuFan = cpu; _sentGpuFan = gpu;
                _fanOverrideActive = true;
                _autoFanModeApplied = _sentMaxFanMode = false;
            }
            else FanWriteFailed();
        }
    }
    private void FanWriteFailed()
    {
        _fanWriteFailed = true;
        _fanControllerState = FanControllerState.WriteFailed;
        UpdateFanDemand();
        _sentCpuFan = _sentGpuFan = null;
        _sentMaxFanMode = false;
        _dispatcher.InvokeAsync(() => DiagnosticMessage = "Fan update failed. Apply fan settings again to resume.");
    }
    private void RestoreFanMode()
    {
        lock (_fanControlGate)
        {
            ResetFanFollower();
            if (!_hw.TryGetPowerMode(out byte mode))
            {
                _fanWriteFailed = true;
                _fanControllerState = FanControllerState.WriteFailed;
                UpdateFanDemand();
                return;
            }
            var resolved = GetFanReferenceResolution();
            if (resolved.HasVerifiedReference &&
                _liveEcTables?.ContainsKey(mode) != true &&
                _hw.TryReadLiveEcFanTable(mode, resolved.VariantBit, out var liveTable, out _) &&
                liveTable is not null &&
                _liveEcTables is not null)
            {
                _liveEcTables[mode] = liveTable;
            }
            var profile = FanCurveStorage.Load(mode, TryGetFactoryFanTable(mode));
            profile.UseSlider = FanCustomUseSlider;
            var (gameActive, applyOverride, overrideMode) = GetActiveGameFanOverride();
            if (gameActive && applyOverride)
                profile.ControlMode = overrideMode;
            ApplyRunningFanProfile(mode, profile);
        }
    }

    private void ApplyRunningFanProfile(byte mode, FanCurveProfile profile)
    {
        ResetFanFollower();
        _runningFanProfile = profile;
        _runningFanProfileMode = mode;
        _hw.InvalidateFanTargets();
        _fanModeSettlesAt = Environment.TickCount64 + 3000;
        if (RequiresFanTemperatures)
            _fanControllerState = FanControllerState.Settling;
        UpdateFanDemand();
        if (!RequiresFanTemperatures)
            ProcessFanCurves(default);
    }

    private void ReleaseCustomFans()
    {
        lock (_fanControlGate)
        {
            if (!_fanOverrideActive) return;
            try
            {
                _autoFanModeApplied = _hw.SetFanMode(0, 0);
                if (_autoFanModeApplied)
                {
                    _fanOverrideActive = _sentMaxFanMode = false;
                    _sentCpuFan = _sentGpuFan = null;
                    _fanControllerState = FanControllerState.FirmwareAuto;
                }
            }
            catch (Exception ex) { AppLogger.Log($"Could not return fans to Auto: {ex.Message}"); }
        }
    }
    public async Task ApplyFanProfileAsync()
    {
        await Task.Run(RestoreFanMode);
        lock (_fanControlGate)
        {
            if (_runningFanProfile == null || _fanWriteFailed)
                throw new InvalidOperationException("Fan settings could not be applied.");
        }
        DiagnosticMessage = "Fan settings saved; following the selected mode.";
    }

    public async Task ApplyManualFanDutyAsync(byte mode, FanCurveProfile snapshot)
    {
        int cpu = Math.Clamp(snapshot.ManualCpuBoostPercent, 0, 100);
        int gpu = Math.Clamp(snapshot.ManualGpuBoostPercent, 0, 100);
        if (!await TryEnterModeSwitchGateAsync()) return;
        try
        {
            bool applied = await Task.Run(() =>
            {
                FanCurveStorage.Save(mode, snapshot);
                if (mode != ActivePowerMode || !_hw.TryGetPowerMode(out byte actual) || actual != mode)
                    return false;

                lock (_fanControlGate)
                {
                    _runningFanProfile = snapshot.Copy();
                    _runningFanProfileMode = mode;
                    _fanOverrideActive = true;
                    _fanControllerState = FanControllerState.ManualDuty;
                    if (_sentCpuFan != cpu || _sentGpuFan != gpu || _fanWriteFailed)
                    {
                        if (!_hw.SetFanSpeeds((byte)cpu, (byte)gpu))
                        {
                            FanWriteFailed();
                            throw new InvalidOperationException("Could not apply manual fan speeds.");
                        }

                        _sentCpuFan = cpu;
                        _sentGpuFan = gpu;
                        _autoFanModeApplied = _sentMaxFanMode = _fanWriteFailed = false;
                    }
                    UpdateFanDemand();
                    return true;
                }
            });
            string name = ProfileManager.ModeToProfileName(mode);
            DiagnosticMessage = applied ? $"{name} fan speed set ({cpu}% / {gpu}%)." : $"{name} fan speeds saved.";
        }
        finally { ExitModeSwitchGate(); }
    }
}
