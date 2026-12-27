using System;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Helpers;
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
    private bool _fanSnapshotsSubscribed;
    private FanControllerState _fanControllerState;
    /// <summary>Matches TelemetryCoordinator thermal staleness (3 s) for last-valid Software demand.</summary>
    private const int SoftwareCpuTempGraceMilliseconds = 3000;
    private const int SoftwareGpuTempGraceMilliseconds = 5000;
    private const int SoftwareRecoveryRequiredSamples = 3;
    private const int SoftwareAutoRestoreRetryMilliseconds = 4000;
    private int? _lastValidSoftwareCpuTempC;
    private long _lastValidSoftwareCpuTempMs;
    private long _gpuActiveSensorFailureSinceMs;
    private bool _softwareAwaitingTelemetryRecovery;
    private bool _softwareAutoRestoreConfirmed;
    private long _softwareAutoRestoreRetryMs;
    private int _softwareRecoveryValidSamples;
    private int? _softwareGraceFloorCpuDemand;
    private int? _softwareGraceFloorGpuDemand;
    private int? _softwareGraceFloorFilteredCpuC;

    private FanReferenceResolution? _fanReferenceResolution;
    private FanReferenceIdentity? _cachedFanIdentity;
    private bool _romBoost;
    private bool _manualFanBoost;
    private FanReferenceResolution? _cachedHotPathResolution;
    private byte _cachedHotPathMode = 0xFF;
    private FactoryFanTable? _cachedHotPathFactoryTable;
    private bool _cachedHotPathHybridCapable;
    private readonly System.Collections.Concurrent.ConcurrentDictionary<byte, FactoryFanTable> _liveEcTables = new();
    private Task? _fanCapabilitiesProbe;
    private bool _fanCapabilitiesProbed;
    private bool _coolBoostSupported;
    private bool _coolBoostEnabled;

    public FanReferenceResolution GetFanReferenceResolution() =>
        _fanReferenceResolution ?? FanReferenceResolver.Unsupported(_cachedFanIdentity);

    private readonly System.Collections.Concurrent.ConcurrentDictionary<byte, FactoryFanTable> _zpcObservedFactoryTables = new();

    internal FactoryFanTable? GetVerifiedLiveFanTable(byte mode) => _liveEcTables?.GetValueOrDefault(mode);

    public FactoryFanTable? TryGetFactoryFanTable(byte mode)
    {
        var reference = GetFanReferenceResolution();
        return reference.TryGetTable(mode) ??
            (_hw.IsZpcFirmwareFanTableSupported
                ? _zpcObservedFactoryTables.GetValueOrDefault(mode) ?? reference.TryGetZpcFactoryTable(mode)
                : null);
    }

    private bool HasOwnedNativeTable => _hw.HasOwnedZpcFanTable || _hw.HasOwnedDiscoveryFanTable;

    internal bool SupportsFirmwareFanCurve(byte mode)
    {
        var reference = GetFanReferenceResolution();
        if (reference.RequiresAcForNativeFanEdits && !IsAcConnected)
            return false;
        if (reference.Layout?.WriteCapability == NativeWriteCapability.FactoryQualifiedRpmTargets)
            return (_hw.IsNativeFanTableSupported || _hw.IsZpcFirmwareFanTableSupported) && TryGetFactoryFanTable(mode) is not null;
        return _hw.IsNativeFanTableSupported;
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
        lock (_fanControlGate)
            return _fanCapabilitiesProbe ??= Task.Run(ProbeFanCapabilities);
    }

    private void ProbeFanCapabilities()
    {
        try
        {
            var identity = _hw.GetFanReferenceIdentity();
            _cachedFanIdentity = identity;
            _romBoost = FanHardwareProfileRegistry.SupportsRomBoost(identity) && _hw.TryQualifyRomBoost();
            var calibration = GetValidFanCalibration(identity);
            int? directVariant = null;
            string? directDetail = null;
            if (FanReferenceResolver.Resolve(identity).SupportsDirectEcVariantSelector &&
                _hw.TryReadEcFanTableVariant(out int ecBit, out string? ecDetail))
            {
                directVariant = ecBit;
                directDetail = ecDetail;
            }
            FactoryFanTable? observedFactoryTable = null;
            if (_hw.IsZpcFirmwareFanTableSupported &&
                _hw.TryGetPowerMode(out byte previewMode) &&
                _hw.TryReadLiveEcFanTable(previewMode, directVariant ?? 0, out var previewTable, out string? previewDetail))
            {
                observedFactoryTable = previewTable;
                directDetail = previewDetail;
            }

            var resolved = FanReferenceResolver.Resolve(
                identity,
                calibration?.CpuMeasuredMaxRpm,
                calibration?.GpuMeasuredMaxRpm,
                directVariant,
                directDetail,
                observedFactoryTable);
            bool coolSupported = _hw.IsCoolBoostSupported;
            bool coolEnabled = coolSupported
                ? (_hw.GetCoolBoostEnabled()
                    ?? (PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent().Fans.CoolBoostEnabled ?? false))
                : false;

            _fanReferenceResolution = resolved;
            // Probe WMI metadata once off the UI thread. A driver failure on a known
            // controller must never turn a saved curve into a WMI speed request.
            _manualFanBoost = !_romBoost && !resolved.HasVerifiedReference &&
                FanHardwareProfileRegistry.TryResolve(identity) is null &&
                !FanHardwareProfileRegistry.SupportsRomBoost(identity) &&
                !_hw.IsNativeFanTableSupported && !_hw.IsDirectEcBoostSupported &&
                _hw.SupportsManualFanBoost;
            if (resolved.HasVerifiedReference && resolved.Layout?.UsesFactoryBoost != true &&
                _hw.TryGetPowerMode(out byte activeMode) &&
                _hw.TryReadLiveEcFanTable(activeMode, resolved.VariantBit, out var liveTable, out string? liveDetail) &&
                liveTable is not null)
            {
                var factoryRef = resolved.GetTable(activeMode);
                bool matchesFactory;
                if (resolved.IsDiscovery)
                {
                    matchesFactory = !_hw.HasOwnedDiscoveryFanTable && liveTable.Layout == NativeFanTableLayout.Discovery;
                }
                else if (resolved.IsCompass)
                {
                    byte[] liveBytes = CompassFanTableCompiler.Compile(
                        liveTable.Stages.Select(s => new CompassFanStage(
                            s.Index, s.TransitionCounterRaw, s.CpuRiseC, s.CpuFallC, s.GpuRiseC, s.GpuFallC,
                            s.CpuTargetRpm, s.GpuTargetRpm)).ToArray());
                    byte[] factoryBytes = CompassFanTableCompiler.Compile(
                        CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(activeMode)]);
                    matchesFactory = liveBytes.AsSpan().SequenceEqual(factoryBytes);
                }
                else
                {
                    byte[] liveBytes = NativeEcFanTableController.EncodeFactoryTable(liveTable);
                    byte[] factoryBytes = NativeEcFanTableController.EncodeFactoryTable(factoryRef);
                    matchesFactory = liveBytes.AsSpan().SequenceEqual(factoryBytes);
                }
                _liveTableMatchesFactory = matchesFactory;
                if (matchesFactory)
                {
                    _liveEcTables[activeMode] = liveTable;
                }
                if (!matchesFactory)
                    AppLogger.Info($"Live EC fan table verified for mode 0x{activeMode:X2} (matchesFactory=False): {liveDetail}.");
                else if (AppLogger.IsDebugEnabled)
                    AppLogger.Debug($"Live EC fan table verified for mode 0x{activeMode:X2} (matchesFactory=True): {liveDetail}.");
            }
            _coolBoostSupported = coolSupported;
            _coolBoostEnabled = coolEnabled;
            _fanCapabilitiesProbed = true;

            string FormatReferenceResolution() =>
                $"Fan reference resolved: model='{identity.Model ?? "Unknown"}', bios='{identity.BiosVersion ?? "Unknown"}', " +
                $"ec='{identity.EcVersion ?? "Unknown"}', source='{resolved.ReferenceSource}', variant={resolved.VariantBit} ({resolved.VariantSource}).";
            if (!resolved.HasVerifiedReference)
                AppLogger.Info(FormatReferenceResolution());
            else if (AppLogger.IsDebugEnabled)
                AppLogger.Debug(FormatReferenceResolution());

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

    /// <summary>Returns cached software diagnostics and resolved fan capabilities without blocking hardware writes.</summary>
    public FanControlDiagnostics GetFanControlDiagnostics()
    {
        var resolved = GetFanReferenceResolution();
        var identity = resolved.Identity ?? _cachedFanIdentity ?? new FanReferenceIdentity(null, null, null);
        var cal = GetValidFanCalibration(identity);
        // Software diagnostics report the configured software backend; live Native EC ownership is applied below.
        var backend = resolved.HasVerifiedReference || _romBoost
            ? FanControlBackend.FactoryReferenceHeadroom
            : FanControlBackend.PercentageBoost;

        var caps = FanHardwareCapabilities.TryGetVerified(identity);
        bool firmwareTableSupported = SupportsFirmwareFanCurve(ActivePowerMode);
        var mechanisms = new System.Collections.Generic.List<string>();
        if (_hw.IsDirectEcBoostSupported) mechanisms.Add(_romBoost ? "Direct EC Boost (PECM)" : "Direct EC Boost (ERAM)");
        if (firmwareTableSupported) mechanisms.Add("Firmware Table");
        if (caps?.HybridAbsoluteSoftwareSupported == true) mechanisms.Add("Hybrid Absolute Software");
        if (resolved.HasVerifiedReference || resolved.HasReadOnlyPreview) mechanisms.Add("Factory Reference (display)");
        if (_manualFanBoost) mechanisms.Add("Manual WMI Boost");
        if (_coolBoostSupported) mechanisms.Add("CoolBoost");

        var rom = _romBoost ? _hw.GetRomFanCurve(ActivePowerMode) : null;
        string variantDesc = rom?.UsesCombinedEstimate == true ? "PHN16-72 selector unavailable (upper RPM estimate from both ROM profiles)"
            : MacanFanReference.Matches(identity) ? resolved.VariantDetail ?? "Cooling group unread"
            : !resolved.HasVerifiedReference
            ? "N/A"
            : resolved.VariantSource switch
            {
                FanVariantSource.DirectEcXramSelector =>
                    $"Variant {resolved.VariantBit} (direct EC XRAM 0x054E {(resolved.IsDiscovery ? "bits 1:0" : "bit 0")}{(string.IsNullOrWhiteSpace(resolved.VariantDetail) ? "" : $"; {resolved.VariantDetail}")})",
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
            bool isFirmwareActive = _nativeEcProfileApplied && custom && _runningFanProfile?.CustomMethod == CustomFanControlMethod.NativeEc;
            bool hybridActive = _hybridAbsoluteBaselineActive && custom && _runningFanProfile?.CustomMethod == CustomFanControlMethod.Software;
            var activeBackend = isFirmwareActive ? FanControlBackend.NativeFanTable : backend;
            string transport = isFirmwareActive
                ? "Firmware Table"
                : (hybridActive ? "Hybrid Absolute + " + _hw.ActiveFanBoostTransport : _hw.ActiveFanBoostTransport);
            string restoreStatus = _nativeEcTableApplied
                ? (_hybridAbsoluteBaselineActive ? "Hybrid absolute baseline active" : "Modified live table active")
                : _lastNativeRestoreStatus;
            int? activeCpuStage = isFirmwareActive
                ? (_hw.TryReadNativeFanStage(out int nativeStage) ? nativeStage : null)
                : (custom ? _fanFollower.CpuStage : null);
            int? activeGpuStage = isFirmwareActive
                ? activeCpuStage
                : (custom ? _fanFollower.GpuStage : null);
            return new(_fanControllerState,
                _runningFanProfile == null ? null : _runningFanProfileMode,
                AppliedCpuFanPercent, AppliedGpuFanPercent,
                activeCpuStage,
                activeGpuStage,
                !isFirmwareActive && custom ? _fanFollower.CpuPendingStage : null,
                !isFirmwareActive && custom ? _fanFollower.GpuPendingStage : null)
            {
                Backend = activeBackend,
                SupportedMechanisms = string.Join(", ", mechanisms),
                FactoryReferenceSource = resolved.ReferenceSource,
                DetectedModel = identity.Model ?? "Unknown",
                DetectedBiosVersion = identity.BiosVersion ?? "Unknown",
                DetectedEcVersion = identity.EcVersion ?? "Unknown",
                TableVariant = variantDesc,
                FirmwareMaxCpuRpm = resolved.FirmwareMaxCpuRpm,
                FirmwareMaxGpuRpm = resolved.FirmwareMaxGpuRpm,
                MeasuredMaxCpuRpm = cal?.CpuMeasuredMaxRpm,
                MeasuredMaxGpuRpm = cal?.GpuMeasuredMaxRpm,
                CalibrationStatus = calStatus,
                RpmEditorAvailable = resolved.HasVerifiedReference || rom is not null,
                CoolBoostSupported = _coolBoostSupported,
                CoolBoostEnabled = _coolBoostSupported ? _coolBoostEnabled : null,
                NativeFanTableSupported = firmwareTableSupported,
                FactoryCpuLeadInZero = caps?.FactoryCpuLeadInZero == true || resolved.Layout == NativeFanTableLayout.Emira,
                FactoryGpuLeadInZero = caps?.FactoryGpuLeadInZero == true || resolved.Layout == NativeFanTableLayout.Emira,
                BelowFactorySupported = caps?.BelowFactorySupported == true,
                AbsoluteRpmSupported = caps?.AbsoluteRpmSupported == true,
                HybridAbsoluteSoftwareSupported = caps?.HybridAbsoluteSoftwareSupported == true && IsSoftwareHybridAbsoluteSupported,
                NativeTableSoftwareSupported = caps?.NativeTableSoftwareSupported == true && IsNativeTableSoftwareSupported,
                SelectableMinCpuRpm = caps?.SelectableMinRpm(gpu: false) ?? 0,
                SelectableMinGpuRpm = caps?.SelectableMinRpm(gpu: true) ?? 0,
                ActiveBoostTransport = transport,
                LiveTableMatchesFactory = _liveTableMatchesFactory,
                NativeRestorationStatus = restoreStatus,
                FirmwareCapabilityNotes = caps?.Notes ?? ""
            };
        }
    }

    public FanHardwareCapabilities? GetVerifiedFanHardwareCapabilities()
    {
        var reference = GetFanReferenceResolution();
        var capabilities = FanHardwareCapabilities.TryGetVerified(reference.Identity);
        if (reference.Layout == NativeFanTableLayout.Emira)
            return TryGetFactoryFanTable(_runningFanProfileMode) is not null || SupportsFirmwareFanCurve(ActivePowerMode)
                ? capabilities : null;
        return reference.TryGetTable(1) is { } table ? capabilities?.ForFactoryTable(table) : null;
    }

    private bool _nativeEcTableApplied;
    private bool _nativeEcProfileApplied;
    private bool _hybridAbsoluteBaselineActive;
    private byte _nativeEcTableMode = 0xFF;
    private bool _liveTableMatchesFactory = true;
    private string _lastNativeRestoreStatus = "Factory default";
    private ZgrjSoftwareFanController? _zgrjSoftwareController;

    private ZgrjSoftwareFanController GetZgrjSoftwareController() =>
        _zgrjSoftwareController ??= new ZgrjSoftwareFanController(new HardwareZgrjTransport(_hw));

    private sealed class HardwareZgrjTransport(IHardwareService hw) : IZgrjFanTableTransport
    {
        public bool EnsureAutoFanMode() => hw.SetFanMode(0, 0);

        public bool TryApplyStageTargets(byte wmiMode, System.Collections.Generic.IReadOnlyList<CompassFanStage> stages, out string detail)
        {
            byte[] table110 = CompassFanTableCompiler.Compile(stages);
            return hw.TryApplyNativeEcFanTable(wmiMode, table110, out detail);
        }

        public bool TryRestoreFactoryTable(byte wmiMode, out string detail) =>
            hw.TryRestoreNativeEcFactoryTable(wmiMode, 0, out detail);
    }

    private bool TryRestoreFactoryFanTableIfOwned(byte mode)
    {
        if (_zgrjSoftwareController is { IsTableOwned: true } zgrj)
        {
            if (!zgrj.TryReleaseToAutoOrMax(mode, out string zgrjDetail))
            {
                _lastNativeRestoreStatus = $"Restore failed: {zgrjDetail}";
                AppLogger.Error($"ZGRJ Software Custom restoration failed: {zgrjDetail}");
                return false;
            }
            _nativeEcTableApplied = _nativeEcProfileApplied = false;
            _hybridAbsoluteBaselineActive = false;
            _nativeEcTableMode = 0xFF;
            _liveTableMatchesFactory = true;
            _lastNativeRestoreStatus = "Restored to factory";
            return true;
        }
        if (!_nativeEcTableApplied && !HasOwnedNativeTable)
            return true;
        byte restoreMode = mode;
        if (_resumeRequiresFanOwnershipProof)
        {
            if (!TryHasResumeFanOwnershipProof(mode, out byte provenMode))
            {
                _lastNativeRestoreStatus = "Could not establish fan table ownership after resume.";
                return false;
            }
            if (provenMode != 0xFF)
                restoreMode = provenMode;
            _resumeRequiresFanOwnershipProof = false;
        }
        // Restore against the verified live mode's factory reference when available. The hardware
        // service verifies FANM and the complete table, including when the EC has already reloaded ROM.
        // Leave Custom boost (Software hybrid) so FANM returns to Auto before factory table restore.
        _ = _hw.SetFanMode(0, 0);
        if (_hw.TryRestoreNativeEcFactoryTable(restoreMode, GetFanReferenceResolution().VariantBit, out string detail))
        {
            _nativeEcTableApplied = _nativeEcProfileApplied = false;
            _hybridAbsoluteBaselineActive = false;
            _nativeEcTableMode = 0xFF;
            _ownedNeo16sTable = null;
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
                return _fanRestoreRetries > 0 || !_fanWriteFailed
                    && SupportsFanCurvesFor(_runningFanProfileMode, _runningFanProfile)
                    && _runningFanProfile?.ControlMode == FanControlMode.Custom
                    && !(_runningFanProfile.CustomMethod == CustomFanControlMethod.NativeEc && SupportsFirmwareFanCurve(_runningFanProfileMode));
            }
        }
    }

    private void LoadFanPreferences(PreySense.Core.Configuration.PreySenseConfig? initialConfig = null)
    {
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
    public bool SupportsFanCurves => IsNativeFanTableSupported || IsDirectEcBoostSupported;
    internal bool SupportsManualFanBoost => _manualFanBoost;

    internal bool UsesFanSliders(byte mode) =>
        _manualFanBoost || (!_romBoost && _fanReferenceResolution is { HasVerifiedReference: false }
            && IsDirectEcBoostSupported && !SupportsFirmwareFanCurve(mode) && TryGetFactoryFanTable(mode) is null);

    internal bool SupportsZpcNativeSoftwareCurve(byte mode, FanCurveProfile? profile) =>
        _hw.IsZpcFirmwareFanTableSupported && _fanReferenceResolution?.Layout == NativeFanTableLayout.Emira &&
        profile?.CustomMethod != CustomFanControlMethod.NativeEc &&
        !(profile is { WmiCpuBoostPercent: not null, WmiGpuBoostPercent: not null } &&
            profile.SoftwareCoolingPoints is not { Count: > 0 }) &&
        SupportsFirmwareFanCurve(mode);

    internal bool SupportsDiscoveryNativeSoftwareCurve(byte mode, FanCurveProfile? profile) =>
        _fanReferenceResolution?.IsDiscovery == true &&
        profile?.CustomMethod != CustomFanControlMethod.NativeEc && SupportsFirmwareFanCurve(mode);

    internal bool SupportsFanCurvesFor(byte mode, FanCurveProfile? profile) =>
        SupportsDirectSoftwareCurve(mode, profile) ||
        (UseNativeCurve(profile) && SupportsFirmwareFanCurve(mode)) ||
        SupportsZpcNativeSoftwareCurve(mode, profile) || SupportsDiscoveryNativeSoftwareCurve(mode, profile);

    private bool SupportsDirectSoftwareCurve(byte mode, FanCurveProfile? profile) =>
        IsDirectEcBoostSupported && !UsesFanSliders(mode) && (!_romBoost || profile?.RomCurve is not null) &&
        (_fanReferenceResolution?.Layout?.UsesFactoryBoost != true ||
            (_fanReferenceResolution.HasVerifiedReference && mode is 0 or 1 or 4 or 5 or 6)) &&
        (_fanReferenceResolution?.Layout != NativeFanTableLayout.Emira ||
            (profile?.CustomMethod != CustomFanControlMethod.NativeEc &&
             profile?.SoftwareCoolingPoints is not [{ CpuTargetRpm: not null }, ..]));

    private bool UseNativeCurve(FanCurveProfile? profile) =>
        _fanReferenceResolution?.Layout != NativeFanTableLayout.Emira ||
        profile?.CustomMethod == CustomFanControlMethod.NativeEc;

    internal bool SupportsCustomFanModeFor(byte mode, FanCurveProfile? profile) =>
        SupportsFanCurvesFor(mode, profile) || UsesFanSliders(mode);
    public bool IsNativeFanTableSupported => _hw.IsNativeFanTableSupported;
    public bool IsDirectEcBoostSupported => _hw.IsDirectEcBoostSupported;
    /// <summary>Software Custom can use a zero-RPM EC baseline + Direct EC Boost for absolute 0..Max RPM curves.</summary>
    public bool IsSoftwareHybridAbsoluteSupported =>
        _hw.IsDirectEcBoostSupported && _hw.IsNativeFanTableSupported
        && GetVerifiedFanHardwareCapabilities() is { AbsoluteRpmSupported: true, HybridAbsoluteSoftwareSupported: true };

    /// <summary>Software Custom regulates absolute RPM via closed-loop ZGRJ native table writes in Auto mode.</summary>
    public bool IsNativeTableSoftwareSupported =>
        _hw.IsNativeFanTableSupported
        && GetVerifiedFanHardwareCapabilities() is { Model: FanHardwareCapabilities.Phn1671Model, AbsoluteRpmSupported: true, NativeTableSoftwareSupported: true };

    public FanCurveProfile LoadFanProfile(byte mode) =>
        FanCurveStorage.Load(mode, TryGetFactoryFanTable(mode), GetVerifiedFanHardwareCapabilities(),
            _romBoost ? _hw.GetRomFanCurve(mode) : null);

    public void SaveFanProfile(byte mode, FanCurveProfile profile)
    {
        FanCurveStorage.Save(mode, profile, TryGetFactoryFanTable(mode));
        DiagnosticMessage = $"{ProfileManager.ModeToProfileName(mode)} fan settings saved.";
    }
    private readonly SoftwareCpuTempFilter _softwareCpuTempFilter = new();
    private SoftwareGpuTempFilter? _softwareGpuTempFilter = new();

    /// <summary>
    /// Firmware can reload the EC fan table even on a same-mode switch. Invalidate
    /// every override, retaining only an already successful, unowned Auto handoff.
    /// </summary>
    internal void InvalidateFanOwnershipAfterFirmwareModeSwitch()
    {
        if (_fanControlGate is null)
        {
            _zgrjSoftwareController?.Invalidate();
            return;
        }
        lock (_fanControlGate)
        {
            _autoFanModeApplied = CanKeepFirmwareAuto;
            _zgrjSoftwareController?.Invalidate();
            _nativeEcProfileApplied = false;
            _hybridAbsoluteBaselineActive = false;
            _sentCpuFan = _sentGpuFan = null;
            _sentMaxFanMode = false;
            _hw?.InvalidateFanTargets();
        }
    }

    private bool CanKeepFirmwareAuto =>
        _autoFanModeApplied && _fanControllerState == FanControllerState.FirmwareAuto &&
        _runningFanProfile?.ControlMode == FanControlMode.Auto &&
        !_fanOverrideActive && !_sentMaxFanMode && !_fanWriteFailed &&
        !_resumeRequiresFanOwnershipProof && !_resumeFanRecoveryPending && _fanRestoreRetries == 0 &&
        !_nativeEcTableApplied && !_nativeEcProfileApplied && !_hybridAbsoluteBaselineActive &&
        _zgrjSoftwareController?.IsTableOwned != true && !HasOwnedNativeTable;

    private void ResetFanFollower()
    {
        _fanFollower.Reset();
        _softwareCpuTempFilter.Reset();
        _softwareGpuTempFilter?.Reset();
        _lastValidSoftwareCpuTempC = null;
        _lastValidSoftwareCpuTempMs = 0;
        _gpuActiveSensorFailureSinceMs = 0;
        _softwareAwaitingTelemetryRecovery = false;
        _softwareAutoRestoreConfirmed = false;
        _softwareAutoRestoreRetryMs = 0;
        _softwareRecoveryValidSamples = 0;
        _softwareGraceFloorCpuDemand = _softwareGraceFloorGpuDemand = null;
        _softwareGraceFloorFilteredCpuC = null;
        _runningFanProfile = null;
        _nativeEcProfileApplied = false;
        _runningFanProfileMode = 0xFF;
        _sentCpuFan = _sentGpuFan = null;
        _sentMaxFanMode = false;
        _fanWriteFailed = false;
        _hybridBaselineRetries = 0;
        _autoFanModeApplied = false;
        _fanControllerState = FanControllerState.Inactive;
        // Preserve native table ownership across follower resets so mode/AC transitions can restore correctly.
        // Keep override ownership until hardware successfully returns to Auto.
    }
    private void ProcessFanCurves(HardwareTelemetry telemetry)
    {
        if (_disposed || _fanShutdownInProgress) return;
        lock (_fanControlGate)
        {
            if (_disposed || _fanShutdownInProgress) return;
            if (_resumeFanRecoveryPending || _fanWriteFailed)
            {
                if (_fanRestoreRetries > 0)
                    RecoverFanActuatorFailure();
                return;
            }
            // Mode changes already invalidate this profile through the mode event/apply paths.
            // Avoid another ACPI query on every telemetry sample.
            byte mode = _runningFanProfileMode;
            if (_runningFanProfile == null && !_hw.TryGetPowerMode(out mode)) return;
            if (_runningFanProfileMode != mode || _runningFanProfile == null)
            {
                ResetFanFollower();
                _runningFanProfile = LoadFanProfile(mode);
                _runningFanProfileMode = mode;
                _hw.InvalidateFanTargets();
            }
            bool directEcSupported = SupportsDirectSoftwareCurve(mode, _runningFanProfile);
            bool nativeTableSupported = SupportsFirmwareFanCurve(mode);
            bool zpcSoftware = SupportsZpcNativeSoftwareCurve(mode, _runningFanProfile) || SupportsDiscoveryNativeSoftwareCurve(mode, _runningFanProfile);
            bool supportsCurves = (nativeTableSupported && UseNativeCurve(_runningFanProfile)) ||
                directEcSupported || zpcSoftware;
            if (_runningFanProfile.ControlMode == FanControlMode.Custom && !supportsCurves &&
                UsesFanSliders(mode) && _runningFanProfile.WmiCpuBoostPercent is int fixedCpu &&
                _runningFanProfile.WmiGpuBoostPercent is int fixedGpu)
            {
                ApplyFixedFanBoost(mode, (byte)Math.Clamp(fixedCpu, 0, 100), (byte)Math.Clamp(fixedGpu, 0, 100));
                return;
            }
            bool unavailableCurve = _runningFanProfile.ControlMode == FanControlMode.Custom && !supportsCurves;
            if (_runningFanProfile.ControlMode == FanControlMode.Auto || unavailableCurve)
            {
                if (!TryRestoreFactoryFanTableIfOwned(mode)) { FanWriteFailed(_lastNativeRestoreStatus ?? "Could not restore factory fan table for Auto mode."); return; }
                if (!_autoFanModeApplied)
                {
                    // Auto hands control back to firmware; one failure pauses (no OEM reclaim retries).
                    if (!_hw.SetFanMode(0, 0)) { FanWriteFailed("EC communication failed: could not switch fan control to Auto."); return; }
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
                if (!_sentMaxFanMode)
                {
                    // The qualified firmware uses the live terminal RPM fields in OEM Max.
                    // Check the table even when this process has not applied a custom profile.
                    var reference = GetFanReferenceResolution();
                    if (_nativeEcTableApplied || HasOwnedNativeTable)
                    {
                        if (!TryRestoreFactoryFanTableIfOwned(mode))
                        {
                            FanWriteFailed(_lastNativeRestoreStatus);
                            return;
                        }
                    }
                    else if (reference.OemMaxUsesLiveTerminalCeiling &&
                             !_hw.TryVerifyNativeEcFactoryTable(reference.VariantBit, out string detail))
                    {
                        FanWriteFailed(detail);
                        return;
                    }
                    _fanOverrideActive = true;
                    if (_hw.SetFanMode(1, 1))
                    {
                        _sentMaxFanMode = _fanOverrideActive = true;
                        _fanControllerState = FanControllerState.HardwareMax;
                        _autoFanModeApplied = false;
                        _sentCpuFan = _sentGpuFan = null;
                        UpdateFanDemand();
                    }
                    else FanWriteFailed("EC communication failed: could not switch fan control to Max.");
                }
                return;
            }
            if (_runningFanProfile.ControlMode == FanControlMode.Custom &&
                _runningFanProfile.CustomMethod == CustomFanControlMethod.NativeEc &&
                nativeTableSupported)
            {
                if (!_nativeEcProfileApplied || _nativeEcTableMode != mode)
                {
                    _zgrjSoftwareController?.OnEnteredFirmwareCustom();
                    var factory = TryGetFactoryFanTable(mode);
                    if (factory is null)
                    {
                        FanWriteFailed("Firmware fan reference table is unavailable for the active mode.");
                        return;
                    }
                    byte[] tableBytes;
                    string? encodeError;
                    bool encoded = TryEncodeFirmwareProfile(_runningFanProfile, factory, out tableBytes, out encodeError);
                    if (!encoded)
                    {
                        FanWriteFailed($"Firmware fan table validation failed: {encodeError}");
                        return;
                    }
                    if (!_hw.SetFanMode(0, 0))
                    {
                        FanWriteFailed("EC communication failed: could not switch fan control to Auto before applying firmware table.");
                        return;
                    }
                    if (!_hw.TryApplyNativeEcFanTable(mode, tableBytes, out string applyDetail))
                    {
                        if (HasOwnedNativeTable)
                            _nativeEcTableMode = mode;
                        FanWriteFailed($"Firmware fan table apply failed: {applyDetail}");
                        return;
                    }
                    _lastFanWriteError = null;
                    _nativeEcTableApplied = _nativeEcProfileApplied = true;
                    if (factory.Layout == NativeFanTableLayout.Neo16S || factory.Layout == NativeFanTableLayout.Macan)
                        _ownedNeo16sTable = tableBytes;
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

            long nowMs = Environment.TickCount64;
            if (!TryResolveSoftwareCpuTemperature(telemetry, nowMs, out int softwareCpuTemp, out bool usedTempGrace))
                return;
            int gpuTemp = telemetry.GpuTemp is > 0 and <= 125 ? telemetry.GpuTemp : 0;
            var gpuThermalPolicy = ResolveSoftwareGpuThermalPolicy(telemetry);
            if (!TryAdvanceSoftwareTelemetryRecovery(gpuThermalPolicy, usedTempGrace, nowMs))
                return;
            if (!TryHandleSoftwareGpuPolicy(telemetry, nowMs, ref gpuThermalPolicy))
                return;
            if (gpuThermalPolicy == SoftwareGpuThermalPolicy.UseMeasuredTemperature && gpuTemp > 0)
                gpuTemp = (_softwareGpuTempFilter ??= new()).Update(gpuTemp, nowMs);
            else if (_gpuActiveSensorFailureSinceMs == 0)
                _softwareGpuTempFilter?.Reset();
            _softwareCpuTempFilter.ResponseMode = _runningFanProfile.SoftwareResponseMode;
            int filteredCpuTemp = HoldSoftwareFilteredCpuDuringGrace(
                _softwareCpuTempFilter.Update(
                    softwareCpuTemp,
                    telemetry.CpuPkgPowerWatts,
                    nowMs,
                    BuildSoftwareCpuThermalHints(telemetry),
                    freezeFalling: usedTempGrace),
                usedTempGrace);
            bool preserveCoolingDemand = usedTempGrace || _gpuActiveSensorFailureSinceMs > 0;

            if (zpcSoftware && TryGetFactoryFanTable(mode) is { } zpcFactory)
            {
                ApplyZpcSoftwareTargets(mode, zpcFactory, filteredCpuTemp, gpuTemp, nowMs,
                    gpuThermalPolicy, preserveCoolingDemand, usedTempGrace);
                return;
            }

            if (IsNativeTableSoftwareSupported && GetVerifiedFanHardwareCapabilities() is { } zgrjCaps)
            {
                var zgrjResult = GetZgrjSoftwareController().ApplyCurveTick(
                    mode,
                    filteredCpuTemp,
                    gpuTemp,
                    _runningFanProfile,
                    _fanFollower,
                    zgrjCaps,
                    nowMs,
                    gpuThermalPolicy,
                    preserveCoolingDemand);
                if (!zgrjResult.Succeeded)
                {
                    FanWriteFailed(zgrjResult.Detail);
                    return;
                }
                _lastFanWriteError = null;
                _fanControllerState = usedTempGrace
                    ? FanControllerState.WaitingForCpuTemperature
                    : FanControllerState.Following;
                _fanOverrideActive = false;
                _autoFanModeApplied = true;
                _sentMaxFanMode = false;
                _sentCpuFan = _sentGpuFan = null;
                if (zgrjResult.WroteHardware)
                {
                    _nativeEcTableApplied = true;
                    _nativeEcTableMode = mode;
                    _liveTableMatchesFactory = false;
                    _lastNativeRestoreStatus = "Software closed-loop table active";
                }
                return;
            }

            var currentResolution = _fanReferenceResolution;
            if (!ReferenceEquals(_cachedHotPathResolution, currentResolution) || _cachedHotPathMode != _runningFanProfileMode)
            {
                _cachedHotPathResolution = currentResolution;
                _cachedHotPathMode = _runningFanProfileMode;
                _cachedHotPathFactoryTable = TryGetFactoryFanTable(_runningFanProfileMode);
                _cachedHotPathHybridCapable = GetVerifiedFanHardwareCapabilities() is { AbsoluteRpmSupported: true, HybridAbsoluteSoftwareSupported: true };
            }

            bool softwareHybridAbsolute =
                _runningFanProfile.ControlMode == FanControlMode.Custom
                && directEcSupported
                && nativeTableSupported
                && _cachedHotPathHybridCapable;

            if (softwareHybridAbsolute)
            {
                if (!_nativeEcTableApplied || !_hybridAbsoluteBaselineActive || _nativeEcTableMode != mode)
                {
                    var factoryForBaseline = _cachedHotPathFactoryTable;
                    if (factoryForBaseline is null)
                    {
                        FanWriteFailed("Factory fan reference table is unavailable for hybrid software control.");
                        return;
                    }
                    // Establish Auto for the table write unless the verified handoff already did so.
                    if (!_autoFanModeApplied && !_hw.SetFanMode(0, 0))
                    {
                        FanWriteFailed("EC communication failed: could not switch fan control to Auto for hybrid software control.");
                        return;
                    }
                    byte[] hybrid = NativeEcFanTableController.BuildAbsoluteHybridBaseline(factoryForBaseline);
                    if (!_hw.TryApplyNativeEcFanTable(mode, hybrid, out string hybridDetail))
                    {
                        if (++_hybridBaselineRetries < MaxHybridBaselineRetries)
                        {
                            _lastFanWriteError = $"Hybrid software fan table apply retry {_hybridBaselineRetries}/{MaxHybridBaselineRetries}: {hybridDetail}";
                            return;
                        }
                        _hybridBaselineRetries = 0;
                        FanWriteFailed($"Hybrid software fan table apply failed: {hybridDetail}");
                        return;
                    }
                    _hybridBaselineRetries = 0;
                    _nativeEcTableApplied = true;
                    _hybridAbsoluteBaselineActive = true;
                    _ownedNeo16sTable = hybrid;
                    _nativeEcTableMode = mode;
                    _liveTableMatchesFactory = false;
                    _lastNativeRestoreStatus = "Hybrid absolute baseline active";
                    _sentCpuFan = _sentGpuFan = null;
                }
            }
            else if (!TryRestoreFactoryFanTableIfOwned(mode))
            {
                FanWriteFailed(_lastNativeRestoreStatus ?? "Could not restore factory fan table before direct fan control.");
                return;
            }
            var (cpu, gpu, _) = _fanFollower.EvaluateProfile(
                filteredCpuTemp,
                gpuTemp,
                _runningFanProfile,
                _cachedHotPathFactoryTable,
                nowMs,
                absoluteOfMaxRpm: softwareHybridAbsolute,
                gpuThermalPolicy: gpuThermalPolicy);
            (cpu, gpu) = ApplySoftwareGraceDemandFloor(cpu, gpu, preserveCoolingDemand);
            _fanControllerState = usedTempGrace
                ? FanControllerState.WaitingForCpuTemperature
                : FanControllerState.Following;
            bool factoryBoost = _romBoost || _cachedHotPathFactoryTable?.Layout.UsesFactoryBoost == true;
            if (_romBoost)
            {
                // Compal consumes whole tens. Suppress requests within the same firmware step.
                cpu = cpu / 10 * 10;
                gpu = gpu / 10 * 10;
            }
            if (_sentCpuFan == cpu && _sentGpuFan == gpu &&
                (!factoryBoost || nowMs - _lastFactoryBoostCheckMs < 4000)) return;
            _fanOverrideActive = true;
            bool applied;
            try
            {
                if (factoryBoost)
                {
                    _lastFactoryBoostCheckMs = nowMs;
                    applied = _hw.TrySetFactoryBoost(mode, _cachedHotPathFactoryTable?.VariantBit ?? 0, (byte)cpu, (byte)gpu);
                }
                else applied = _hw.SetFanSpeeds((byte)cpu, (byte)gpu);
            }
            catch (Exception ex) when (_nativeEcTableApplied || factoryBoost)
            {
                AppLogger.Error($"Fan actuator failed: {ex.Message}");
                applied = false;
            }
            if (applied)
            {
                _sentCpuFan = cpu; _sentGpuFan = gpu;
                _fanOverrideActive = true;
                _autoFanModeApplied = _sentMaxFanMode = false;
            }
            else if (_nativeEcTableApplied || factoryBoost)
            {
                _fanRestoreRetries = 4;
                RecoverFanActuatorFailure();
            }
            else FanWriteFailed($"Direct fan speed update failed (CPU={cpu}%, GPU={gpu}%).");
        }
    }

    private void ApplyFixedFanBoost(byte mode, byte cpu, byte gpu)
    {
        if (!TryRestoreFactoryFanTableIfOwned(mode)) { FanWriteFailed(); return; }
        if (_sentCpuFan == cpu && _sentGpuFan == gpu) return;
        _fanOverrideActive = true;
        try
        {
            if (_manualFanBoost ? _hw.SetManualFanBoost(cpu, gpu) : _hw.SetFanSpeeds(cpu, gpu))
            {
                _autoFanModeApplied = _sentMaxFanMode = false;
                _sentCpuFan = cpu;
                _sentGpuFan = gpu;
                _fanControllerState = FanControllerState.FixedBoost;
                _lastFanWriteError = null;
                return;
            }
        }
        catch (Exception ex) { AppLogger.Error($"Manual fan boost failed: {ex.Message}"); }
        _fanRestoreRetries = 4;
        RecoverFanActuatorFailure();
    }

    private long _lastFactoryBoostCheckMs;
    private const long ZpcOwnershipCheckIntervalMs = 4000;
    private long _lastZpcOwnershipCheckMs;

    private void ApplyZpcSoftwareTargets(byte mode, FactoryFanTable factory, int cpuTemp, int gpuTemp,
        long nowMs, SoftwareGpuThermalPolicy gpuPolicy, bool preserveCoolingDemand, bool waitingForCpu)
    {
        bool discovery = factory.Layout == NativeFanTableLayout.Discovery;
        var (cpu, gpu, _) = _fanFollower.EvaluateAbsoluteRpmProfile(cpuTemp, gpuTemp, _runningFanProfile!,
            0, discovery ? DiscoveryFanReference.MaxCpuRpm : factory.MaxCpuRpm,
            0, discovery ? DiscoveryFanReference.MaxGpuRpm : factory.MaxGpuRpm, nowMs, gpuPolicy);
        (cpu, gpu) = ApplySoftwareGraceDemandFloor(cpu, gpu, preserveCoolingDemand);
        _fanControllerState = waitingForCpu ? FanControllerState.WaitingForCpuTemperature : FanControllerState.Following;
        if (_nativeEcTableApplied && _nativeEcTableMode == mode && _sentCpuFan == cpu && _sentGpuFan == gpu)
        {
            if (nowMs - _lastZpcOwnershipCheckMs < ZpcOwnershipCheckIntervalMs)
                return;

            _lastZpcOwnershipCheckMs = nowMs;
            if (discovery ? _hw.CheckDiscoverySoftwareTableOwnership() : _hw.CheckZpcSoftwareTableOwnership())
                return;

            // Reacquire through the normal factory and OEM Auto checks. A conflicting
            // fan owner or unrecognized table still refuses writes.
        }

        if (!_autoFanModeApplied && !_hw.SetFanMode(0, 0))
        {
            FanWriteFailed("Could not enter OEM Auto for native Software control.");
            return;
        }

        byte[] table = discovery ? DiscoveryFanReference.BuildSoftwareTargets(factory, cpu, gpu)
            : ZpcFanTableCompiler.BuildSoftwareTargets(factory, cpu, gpu);
        _nativeEcTableMode = mode;
        if (!_hw.TryApplyNativeEcFanTable(mode, table, out string detail))
        {
            FanWriteFailed($"Native Software target apply failed: {detail}");
            return;
        }

        _nativeEcTableApplied = true;
        _nativeEcProfileApplied = _hybridAbsoluteBaselineActive = false;
        _liveTableMatchesFactory = false;
        _lastNativeRestoreStatus = discovery ? "Discovery Software absolute targets active" : "ZPC Software absolute targets active";
        _lastZpcOwnershipCheckMs = nowMs;
        _lastFanWriteError = null;
        _fanOverrideActive = _sentMaxFanMode = false;
        _autoFanModeApplied = true;
        _sentCpuFan = cpu;
        _sentGpuFan = gpu;
    }

    internal static bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory,
        out byte[] bytes, out string? error)
    {
        IFanHardwareAdapter adapter = factory.Layout == NativeFanTableLayout.Discovery
            ? new DiscoveryFanAdapter(new DiscoveryFirmwareFanController(() => null, () => null, (out byte m) => { m = 0xFF; return false; }, () => false), () => (false, 0xFF))
            : factory.Layout == NativeFanTableLayout.Emira
                ? new ZpcFanAdapter(new ZpcFirmwareFanController(() => null, () => null, (out byte m) => { m = 0xFF; return false; }, () => false))
                : factory.Layout == NativeFanTableLayout.Compass
                    ? new CompassFanAdapter(() => null, () => null, () => (false, 0xFF))
                    : new Neo16SMacanFanAdapter(FanFamilyId.Neo16S, () => null, () => null, () => (false, 0xFF));
        return adapter.TryEncodeFirmwareProfile(profile, factory, out bytes, out error);
    }
    private const int MaxHybridBaselineRetries = 3;
    private string? _lastFanWriteError;
    private int _fanRestoreRetries;
    private int _hybridBaselineRetries;
    private bool _resumeFanRecoveryPending;
    private volatile bool _fanShutdownInProgress;

    private void RecoverFanActuatorFailure()
    {
        _fanRestoreRetries--;
        if (TryRestoreFactoryAuto(out string detail))
        {
            _fanRestoreRetries = 0;
            if (_resumeFanRecoveryPending)
            {
                // Resume reconciliation can fail while the EC is settling. Once factory
                // ownership and OEM Auto are confirmed, reload the active saved/game profile.
                _resumeFanRecoveryPending = false;
                _lastFanWriteError = null;
                _zgrjSoftwareController?.OnResume();
                _hw.InvalidateFanTargets();
                RestoreFanMode();
                return;
            }
            FanWriteFailed("Fan actuator failed. Factory table and OEM Auto restored.");
        }
        else
        {
            FanWriteFailed($"Fan actuator failed and OEM Auto restoration is unverified: {detail}");
        }
    }

    private void FanWriteFailed(string? reason = null)
    {
        _fanWriteFailed = true;
        _lastFanWriteError = reason;
        _fanControllerState = FanControllerState.WriteFailed;
        if (!string.IsNullOrWhiteSpace(reason))
            AppLogger.Log($"Fan write failed: {reason}");
        UpdateFanDemand();
        _sentCpuFan = _sentGpuFan = null;
        _sentMaxFanMode = false;
        _dispatcher.InvokeAsync(() => DiagnosticMessage = reason ?? "Fan update failed. Apply fan settings again to resume.");
    }

    private void RestoreFanModeAfterSwitch(byte confirmedMode)
    {
        if (_fanShutdownInProgress)
            return;
        lock (_fanControlGate)
        {
            // Reuse the switch readback only when no fan write or ownership change
            // is required. Custom, Max, recovery and game overrides use live mode.
            if (CanKeepFirmwareAuto && !GetActiveGameFanOverride().ApplyOverride)
            {
                var profile = LoadFanProfile(confirmedMode);
                if (profile.ControlMode == FanControlMode.Auto)
                {
                    PrepareFanProfileForMode(confirmedMode);
                    _runningFanProfile = profile;
                    _runningFanProfileMode = confirmedMode;
                    return;
                }
            }
            RestoreFanMode();
        }
    }

    private void RestoreFanMode()
    {
        lock (_fanControlGate)
        {
            if (_resumeRequiresFanOwnershipProof || _resumeFanRecoveryPending)
                return;
            ResetFanFollower();
            if (!_hw.TryGetPowerMode(out byte mode))
            {
                _fanWriteFailed = true;
                _fanControllerState = FanControllerState.WriteFailed;
                UpdateFanDemand();
                return;
            }
            PrepareFanProfileForMode(mode);

            var profile = LoadFanProfile(mode);
            var (gameActive, applyOverride, overrideMode) = GetActiveGameFanOverride();
            if (gameActive && applyOverride)
                profile.ControlMode = overrideMode;
            ApplyRunningFanProfile(mode, profile);
        }
    }

    // Called under _fanControlGate by both normal and temporary mode restoration.
    private void PrepareFanProfileForMode(byte mode)
    {
        _zgrjSoftwareController?.OnModeChanged(mode);
        if (_fanReferenceResolution?.IsDiscovery == true &&
            _hw.TryReadEcFanTableVariant(out int discoveryGroup, out string? discoveryDetail))
            _fanReferenceResolution = FanReferenceResolver.Resolve(_fanReferenceResolution.Identity,
                directEcVariantBit: discoveryGroup, directEcDetail: discoveryDetail);
        if (_hw.IsZpcFirmwareFanTableSupported &&
            _hw.TryReadLiveEcFanTable(mode, 0, out var zpcFactory, out _) &&
            zpcFactory?.Layout == NativeFanTableLayout.Emira)
            _zpcObservedFactoryTables[mode] = zpcFactory;
    }

    private void ApplyRunningFanProfile(byte mode, FanCurveProfile profile)
    {
        ResetFanFollower();
        _runningFanProfile = profile;
        _runningFanProfileMode = mode;
        _hw.InvalidateFanTargets();
        if (RequiresFanTemperatures)
            _fanControllerState = FanControllerState.WaitingForCpuTemperature;
        UpdateFanDemand();
        if (!RequiresFanTemperatures)
            ProcessFanCurves(default);
    }

    private void RestoreFansOnShutdown()
    {
        lock (_fanControlGate)
        {
            try
            {
                if (_nativeEcTableApplied || HasOwnedNativeTable)
                {
                    if (_hw.TryGetPowerMode(out byte mode))
                        TryRestoreFactoryFanTableIfOwned(mode);
                    else
                        AppLogger.Error("Native fan table restoration skipped on exit because the active mode could not be read.");
                }
            }
            catch (Exception ex) { AppLogger.Error($"Fan table restoration on exit failed: {ex.Message}"); }
            finally { ReleaseCustomFans(); }
        }
    }

    private void ReconcileFanOwnershipAfterResume()
    {
        for (int attempt = 0; attempt < 3; attempt++)
        {
            if (_disposed || _fanShutdownInProgress)
                return;

            bool needsSleep = false;
            lock (_fanControlGate)
            {
                if (_disposed || _fanShutdownInProgress)
                    return;

                if (attempt == 0)
                {
                    _hw.InvalidateFanTargets();
                    _sentCpuFan = _sentGpuFan = null;
                    _autoFanModeApplied = _sentMaxFanMode = false;
                }

                if (!(_nativeEcTableApplied || HasOwnedNativeTable || _zgrjSoftwareController?.IsTableOwned == true))
                {
                    _resumeFanRecoveryPending = false;
                    _fanRestoreRetries = 0;
                    _zgrjSoftwareController?.OnResume();
                    ResetFanFollower();
                    return;
                }

                var resumeLayout = GetFanReferenceResolution().Layout;
                _resumeRequiresFanOwnershipProof = _nativeEcTableApplied &&
                    (resumeLayout == NativeFanTableLayout.Neo16S || resumeLayout == NativeFanTableLayout.Macan);
                if (TryRestoreFactoryAuto(out string detail))
                {
                    _resumeRequiresFanOwnershipProof = false;
                    _resumeFanRecoveryPending = false;
                    _fanRestoreRetries = 0;
                    _zgrjSoftwareController?.OnResume();
                    ResetFanFollower();
                    return;
                }

                if (attempt < 2 && !_disposed && !_fanShutdownInProgress)
                {
                    needsSleep = true;
                }
                else
                {
                    _resumeFanRecoveryPending = true;
                    _fanRestoreRetries = 4;
                    FanWriteFailed($"Resume could not verify factory fan restoration: {detail}");
                    return;
                }
            }

            if (needsSleep)
                Thread.Sleep(200 * (attempt + 1));
        }
    }

    private byte[]? _ownedNeo16sTable;
    private bool _resumeRequiresFanOwnershipProof;

    private bool HasResumeFanOwnershipProof(byte mode) =>
        TryHasResumeFanOwnershipProof(mode, out _);

    private bool TryHasResumeFanOwnershipProof(byte mode, out byte provenMode)
    {
        provenMode = 0xFF;
        if (!_hw.TryGetPowerMode(out byte liveMode) || liveMode == 0xFF)
            return false;
        provenMode = liveMode;
        int variant = GetFanReferenceResolution().VariantBit;
        if (_hw.TryVerifyNativeEcFactoryTable(variant, out _))
            return true;
        return (liveMode == mode || liveMode == _nativeEcTableMode) && _ownedNeo16sTable is { } owned &&
            (_hw.VerifyOwnedNativeFanTableAfterResume(liveMode, variant, owned) ||
             (_hw.TryReadLiveEcFanTable(liveMode, variant, out var table, out _) &&
              table is { Layout: var layout } && (layout == NativeFanTableLayout.Neo16S || layout == NativeFanTableLayout.Macan) &&
              NativeEcFanTableController.EncodeFactoryTable(table).AsSpan().SequenceEqual(owned)));
    }

    private void ReleaseCustomFans()
    {
        lock (_fanControlGate)
            _ = TryRestoreFactoryAuto(out _);
    }

    /// <summary>
    /// Restores factory table ownership (when held) and Auto fan mode. Returns true only when
    /// the Auto handoff is confirmed — callers must not report FirmwareAuto on a failed attempt.
    /// </summary>
    private bool TryRestoreFactoryAuto(out string detail)
    {
        detail = string.Empty;
        bool tableOk = true;
        if (_zgrjSoftwareController is { IsTableOwned: true } zgrj && _nativeEcTableMode != 0xFF)
        {
            try
            {
                tableOk = zgrj.OnShutdown(_nativeEcTableMode, out detail);
                if (!tableOk)
                    AppLogger.Log($"ZGRJ factory fan table restore failed: {detail}");
            }
            catch (Exception ex)
            {
                tableOk = false;
                detail = ex.Message;
                AppLogger.Log($"Could not restore ZGRJ factory fan table on release: {ex.Message}");
            }
        }
        else if ((_nativeEcTableApplied || HasOwnedNativeTable) && _nativeEcTableMode != 0xFF)
        {
            try
            {
                tableOk = TryRestoreFactoryFanTableIfOwned(_nativeEcTableMode);
                if (!tableOk)
                    detail = _lastNativeRestoreStatus ?? "Native EC factory table restore failed.";
            }
            catch (Exception ex)
            {
                tableOk = false;
                detail = ex.Message;
                AppLogger.Log($"Could not restore native EC fan table on release: {ex.Message}");
            }
        }

        if (!_fanOverrideActive)
        {
            if (tableOk)
            {
                _autoFanModeApplied = true;
                _fanControllerState = FanControllerState.FirmwareAuto;
            }
            return tableOk;
        }

        try
        {
            bool autoOk = _hw.SetFanMode(0, 0);
            if (autoOk && tableOk)
            {
                _autoFanModeApplied = true;
                _fanOverrideActive = _sentMaxFanMode = false;
                _sentCpuFan = _sentGpuFan = null;
                _fanControllerState = FanControllerState.FirmwareAuto;
                return true;
            }

            detail = string.IsNullOrEmpty(detail)
                ? "Auto fan mode restoration was not confirmed."
                : detail;
            _autoFanModeApplied = false;
            return false;
        }
        catch (Exception ex)
        {
            detail = ex.Message;
            AppLogger.Log($"Could not return fans to Auto: {ex.Message}");
            return false;
        }
    }
    public async Task ApplyFanProfileAsync()
    {
        await EnsureFanCapabilitiesProbedAsync();
        await Task.Run(() =>
        {
            lock (_fanControlGate)
            {
                if (_resumeRequiresFanOwnershipProof || _resumeFanRecoveryPending)
                {
                    if (TryRestoreFactoryAuto(out string detail))
                    {
                        _resumeRequiresFanOwnershipProof = false;
                        _resumeFanRecoveryPending = false;
                        _fanRestoreRetries = 0;
                        _lastFanWriteError = null;
                    }
                    else
                    {
                        FanWriteFailed($"Could not verify factory fan restoration: {detail}");
                        return;
                    }
                }
                RestoreFanMode();
            }
        });
        lock (_fanControlGate)
        {
            if (_runningFanProfile == null || _fanWriteFailed)
                throw new InvalidOperationException(_lastFanWriteError ?? "Fan settings could not be applied.");
        }
        DiagnosticMessage = "Fan settings saved; following the selected mode.";
    }

    /// <summary>
    /// Uses NvidiaGpuControl sensor supply plus the existing passive Windows CM_POWER_DATA check.
    /// Does not query or wake the dGPU.
    /// </summary>
    private SoftwareGpuThermalPolicy ResolveSoftwareGpuThermalPolicy(HardwareTelemetry telemetry)
    {
        if (telemetry.GpuSensorSupply == PreySense.Gpu.GpuSensorSupply.EcTemperatureOnly)
            return SoftwareGpuThermalPolicyResolver.Resolve(telemetry.GpuTemp, null, telemetry.GpuSensorSupply);

        int? powerState = _hw.GetNvidiaDisplayPowerState();
        // Only D0 (1) is awake; D1–D3 (2–4) are asleep. Unspecified/null → unknown.
        bool? nvidiaDisplayInD0 = powerState is int state
            ? state == 1 ? true : state is >= 2 and <= 4 ? false : null
            : null;
        return SoftwareGpuThermalPolicyResolver.Resolve(
            telemetry.GpuTemp, nvidiaDisplayInD0, telemetry.GpuSensorSupply);
    }

    private SoftwareCpuThermalHints BuildSoftwareCpuThermalHints(HardwareTelemetry telemetry) =>
        new(
            ActiveThermalStatus: CpuTelemetryReader.HasActiveThermalStatus(telemetry.CpuThrottleReasons),
            EffectiveThermalLimitC: _hw.GetEffectiveCpuThermalLimitCelsius(telemetry.CpuEffectiveThermalLimitC));

    /// <summary>Invalidates cached MSR 0x1A2 PROCHOT/TjMax so the next telemetry cycle refreshes the limit.</summary>
    internal void InvalidateSoftwareCpuThermalLimitCache()
    {
        CpuDriverRuntime.InitializedTelemetry?.InvalidateTemperatureTargetCache();
    }

    /// <summary>
    /// Resolves the package temperature for Software demand. Uses a bounded last-valid grace
    /// window on temporary loss (without reducing cooling demand). Ownership reclaim is handled
    /// separately by <see cref="TryAdvanceSoftwareTelemetryRecovery"/> so GPU faults cannot flap.
    /// </summary>
    private bool TryResolveSoftwareCpuTemperature(
        HardwareTelemetry telemetry,
        long nowMs,
        out int cpuTempC,
        out bool usedLastValidGrace)
    {
        usedLastValidGrace = false;
        if (FanCurveProfile.ValidTemperatures(telemetry.CpuTemp, telemetry.GpuTemp))
        {
            _lastValidSoftwareCpuTempC = telemetry.CpuTemp;
            _lastValidSoftwareCpuTempMs = nowMs;
            cpuTempC = telemetry.CpuTemp;
            return true;
        }

        // Invalid CPU: drop mid-recovery progress so a later single tick cannot reclaim alone.
        _softwareRecoveryValidSamples = 0;

        if (_lastValidSoftwareCpuTempC is int lastValid
            && _lastValidSoftwareCpuTempMs > 0
            && nowMs - _lastValidSoftwareCpuTempMs <= SoftwareCpuTempGraceMilliseconds)
        {
            cpuTempC = lastValid;
            usedLastValidGrace = true;
            return true;
        }

        // Never established Software control: wait for the first valid sample (no 3-sample reclaim).
        bool hadSoftwareOwnership = _fanOverrideActive
            || _zgrjSoftwareController is { IsTableOwned: true }
            || _lastValidSoftwareCpuTempC is not null
            || _softwareAwaitingTelemetryRecovery;
        if (!hadSoftwareOwnership)
        {
            _fanControllerState = FanControllerState.WaitingForCpuTemperature;
            cpuTempC = 0;
            return false;
        }

        RelinquishSoftwareFansForMissingTelemetry("CPU temperature unavailable past grace", nowMs);
        cpuTempC = 0;
        return false;
    }

    /// <summary>
    /// Completes 3-sample Software reclaim only when CPU is fresh and GPU policy is not
    /// <see cref="SoftwareGpuThermalPolicy.ActiveSensorFailed"/> (checked before grace conversion).
    /// Also retries a failed Auto handoff on a bounded backoff.
    /// </summary>
    private bool TryAdvanceSoftwareTelemetryRecovery(
        SoftwareGpuThermalPolicy gpuPolicyBeforeGrace,
        bool usedCpuGrace,
        long nowMs)
    {
        if (!_softwareAwaitingTelemetryRecovery)
            return true;

        if (usedCpuGrace || gpuPolicyBeforeGrace == SoftwareGpuThermalPolicy.ActiveSensorFailed)
        {
            _softwareRecoveryValidSamples = 0;
            if (!_softwareAutoRestoreConfirmed)
                RelinquishSoftwareFansForMissingTelemetry("retry Auto restoration", nowMs);
            return false;
        }

        _softwareRecoveryValidSamples++;
        if (_softwareRecoveryValidSamples < SoftwareRecoveryRequiredSamples)
        {
            if (!_softwareAutoRestoreConfirmed)
                RelinquishSoftwareFansForMissingTelemetry("retry Auto restoration", nowMs);
            return false;
        }

        // Reclaim this tick — do not write Auto immediately before resuming Software control.
        _softwareCpuTempFilter.Reset();
        _softwareGpuTempFilter?.Reset();
        _fanFollower.Reset();
        _softwareAwaitingTelemetryRecovery = false;
        _softwareAutoRestoreConfirmed = false;
        _softwareRecoveryValidSamples = 0;
        _softwareGraceFloorCpuDemand = _softwareGraceFloorGpuDemand = null;
        _softwareGraceFloorFilteredCpuC = null;
        AppLogger.Log("Software fans: telemetry restored; resuming Software control.");
        return true;
    }

    /// <summary>
    /// Handles genuine active-GPU sensor failure with a 5 s grace (rechecking passive power state).
    /// Sleep / idle suppression are not failures.
    /// </summary>
    private bool TryHandleSoftwareGpuPolicy(
        HardwareTelemetry telemetry,
        long nowMs,
        ref SoftwareGpuThermalPolicy gpuPolicy)
    {
        if (gpuPolicy != SoftwareGpuThermalPolicy.ActiveSensorFailed)
        {
            _gpuActiveSensorFailureSinceMs = 0;
            return true;
        }

        // Recheck passive power before escalating — only D1–D3 count as confirmed sleep.
        int? powerState = _hw.GetNvidiaDisplayPowerState();
        if (powerState is >= 2 and <= 4)
        {
            gpuPolicy = SoftwareGpuThermalPolicy.ExcludeAsleep;
            _gpuActiveSensorFailureSinceMs = 0;
            return true;
        }

        if (_gpuActiveSensorFailureSinceMs <= 0)
            _gpuActiveSensorFailureSinceMs = nowMs;

        if (nowMs - _gpuActiveSensorFailureSinceMs <= SoftwareGpuTempGraceMilliseconds)
        {
            // Conservative demand during grace: CPU substitution for the GPU channel.
            gpuPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature;
            return true;
        }

        RelinquishSoftwareFansForMissingTelemetry("GPU temperature unavailable past grace", nowMs);
        return false;
    }

    private void RelinquishSoftwareFansForMissingTelemetry(string reason, long nowMs = 0)
    {
        if (nowMs <= 0)
            nowMs = Environment.TickCount64;

        if (_softwareAwaitingTelemetryRecovery && _softwareAutoRestoreConfirmed)
            return;

        if (_softwareAwaitingTelemetryRecovery
            && !_softwareAutoRestoreConfirmed
            && _softwareAutoRestoreRetryMs > 0
            && nowMs - _softwareAutoRestoreRetryMs < SoftwareAutoRestoreRetryMilliseconds)
            return;

        if (!_softwareAwaitingTelemetryRecovery)
        {
            AppLogger.Log($"Software fans: {reason}; restoring Auto.");
            _softwareCpuTempFilter.Reset();
            _softwareGpuTempFilter?.Reset();
            _lastValidSoftwareCpuTempC = null;
            _lastValidSoftwareCpuTempMs = 0;
            _gpuActiveSensorFailureSinceMs = 0;
            _softwareGraceFloorCpuDemand = _softwareGraceFloorGpuDemand = null;
            _softwareGraceFloorFilteredCpuC = null;
            _softwareRecoveryValidSamples = 0;
        }
        else
            AppLogger.Log($"Software fans: {reason}.");

        bool restored = TryRestoreFactoryAuto(out string detail);
        _softwareAutoRestoreRetryMs = nowMs;
        _softwareAwaitingTelemetryRecovery = true;
        _softwareAutoRestoreConfirmed = restored;
        if (restored)
            _fanControllerState = FanControllerState.FirmwareAuto;
        else
        {
            _fanControllerState = FanControllerState.WriteFailed;
            if (!string.IsNullOrWhiteSpace(detail))
                AppLogger.Log($"Software fans: Auto restoration not confirmed ({detail}).");
        }
        UpdateFanDemand();
    }

    private int HoldSoftwareFilteredCpuDuringGrace(int filteredCpuTempC, bool usedCpuGrace)
    {
        if (!usedCpuGrace)
        {
            _softwareGraceFloorFilteredCpuC = filteredCpuTempC;
            return filteredCpuTempC;
        }

        int floor = _softwareGraceFloorFilteredCpuC ?? filteredCpuTempC;
        return Math.Max(filteredCpuTempC, floor);
    }

    private (int Cpu, int Gpu) ApplySoftwareGraceDemandFloor(int cpu, int gpu, bool usedCpuGrace)
    {
        if (!usedCpuGrace)
        {
            _softwareGraceFloorCpuDemand = cpu;
            _softwareGraceFloorGpuDemand = gpu;
            return (cpu, gpu);
        }

        int floorCpu = _softwareGraceFloorCpuDemand ?? cpu;
        int floorGpu = _softwareGraceFloorGpuDemand ?? gpu;
        int heldCpu = Math.Max(cpu, floorCpu);
        int heldGpu = Math.Max(gpu, floorGpu);
        // GPU (or any channel) may still raise demand above the held floor.
        return (heldCpu, heldGpu);
    }
}
