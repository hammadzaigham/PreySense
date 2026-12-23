using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using System.Windows;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private readonly object _adapterPowerLimitGate = new();
    private AdapterPowerLimitProfile? _adapterPowerLimitProfile;
    private IReadOnlyList<AdapterPowerPreset> _adapterPowerLimitPresets = AdapterPowerLimitService.SupportedPresets;
    private int _adapterPowerLimitFactoryDefaultWatts = AdapterPowerLimitService.FactoryDefaultWatts;
    private int _adapterPowerLimitPresetIndex = 1;
    private int? _adapterPowerLimitRequestedWatts;
    private int? _adapterPowerLimitReadbackWatts;
    private byte? _adapterPowerLimitReadbackCode;
    private bool _isAdapterPowerLimitAvailable;
    private bool _adapterPowerLimitProbed;
    private Task? _adapterPowerLimitProbe;
    private bool _adapterPowerLimitBusy;
    private int _confirmedAdapterCapacityWatts;
    private string _adapterPowerLimitStatus = string.Empty;
    private bool _barrelAdapterPresetCanApply;
    private string _barrelAdapterPresetStatus = string.Empty;
    private PowerInletKind _barrelAdapterPresetInlet = PowerInletKind.Unknown;
    private EcPowerInletTelemetry? _currentPowerInlet;

    internal Func<AdapterPowerLimitService>? AdapterPowerLimitServiceFactory { get; set; }

    private AdapterPowerLimitService CreateAdapterPowerLimitService() =>
        AdapterPowerLimitServiceFactory?.Invoke() ?? new AdapterPowerLimitService(() => _cachedFanIdentity ?? _hw?.GetFanReferenceIdentity());

    public int AdapterPowerLimitPresetIndex => _adapterPowerLimitPresetIndex;
    public int AdapterPowerLimitMaxIndex => Math.Max(0, _adapterPowerLimitPresets.Count - 1);
    public int? AdapterPowerLimitRequestedWatts => _adapterPowerLimitRequestedWatts;
    public int? AdapterPowerLimitReadbackWatts => _adapterPowerLimitReadbackWatts;
    public byte? AdapterPowerLimitReadbackCode => _adapterPowerLimitReadbackCode;
    public bool IsAdapterPowerLimitAvailable => _isAdapterPowerLimitAvailable;
    /// <summary>
    /// True after a settled ACTP probe: register access succeeded, or the model has no qualified profile.
    /// Transient access failures do not set this, so Diagnostics can retry without opening Tuning.
    /// </summary>
    public bool HasProbedAdapterPowerLimitCapability
    {
        get { lock (_adapterPowerLimitGate) return _adapterPowerLimitProbed; }
    }
    /// <summary>Null until probed; otherwise mirrors <see cref="IsAdapterPowerLimitAvailable"/>.</summary>
    public bool? AdapterPowerLimitCapabilityState =>
        HasProbedAdapterPowerLimitCapability ? _isAdapterPowerLimitAvailable : null;

    /// <summary>
    /// Unified runtime capability descriptor separating hardware support, runtime accessibility,
    /// and write qualification for ACTP/ProjectHook adapter power limits.
    /// </summary>
    public RuntimeCapabilityDescriptor AdapterPowerLimitCapability
    {
        get
        {
            bool probing = false;
            bool probed;
            lock (_adapterPowerLimitGate)
            {
                probed = _adapterPowerLimitProbed;
                probing = _adapterPowerLimitProbe is { IsCompleted: false };
            }

            if (!probed)
            {
                bool knownProfile = _adapterPowerLimitProfile is not null;
                return RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                    isSupportedHardware: knownProfile,
                    isWriteQualified: knownProfile,
                    reason: string.IsNullOrEmpty(_adapterPowerLimitStatus)
                        ? (probing ? "Probing ACTP capability..." : "ACTP capability has not been probed.")
                        : _adapterPowerLimitStatus,
                    isDetecting: probing);
            }

            if (_isAdapterPowerLimitAvailable)
            {
                return _barrelAdapterPresetCanApply
                    ? RuntimeCapabilityDescriptor.Available(isWriteQualified: true)
                    : RuntimeCapabilityDescriptor.TemporarilyInaccessible(
                        isSupportedHardware: true,
                        isWriteQualified: true,
                        reason: string.IsNullOrEmpty(_barrelAdapterPresetStatus)
                            ? "Barrel adapter preset writes are currently restricted."
                            : _barrelAdapterPresetStatus);
            }

            return RuntimeCapabilityDescriptor.Unavailable(
                isSupportedHardware: false,
                isWriteQualified: false,
                reason: string.IsNullOrEmpty(_adapterPowerLimitStatus)
                    ? "No qualified ACTP profile."
                    : _adapterPowerLimitStatus);
        }
    }
    /// <summary>True when hardware capability and current inlet applicability allow ACTP writes.</summary>
    public bool CanChangeAdapterPowerLimit =>
        _isAdapterPowerLimitAvailable && _barrelAdapterPresetCanApply && !_adapterPowerLimitBusy;
    public bool IsBarrelAdapterPresetWritable => _barrelAdapterPresetCanApply;
    public PowerInletKind ActivePowerInletKind => _barrelAdapterPresetInlet;
    public string BarrelAdapterPresetStatus => _barrelAdapterPresetStatus;
    public bool IsUsbCPowerDeliveryActive => _currentPowerInlet is { Supported: true, Inlet: PowerInletKind.UsbCPd };
    public string UsbCPowerDeliveryTitle => LocalizationService.Get("UsbC_Power_Delivery");
    public string UsbCPowerDeliveryValueText =>
        _currentPowerInlet is { Supported: true, Inlet: PowerInletKind.UsbCPd, Contract: { IsValid: true, NegotiatedWatts: int w and > 0 } }
            ? $"{w} W"
            : "—";
    public string UsbCPowerDeliverySubtext =>
        _currentPowerInlet is { Supported: true, Inlet: PowerInletKind.UsbCPd, Contract: { IsValid: true, VoltageVolts: double v, CurrentAmps: double a } }
            ? LocalizationService.Format("UsbC_Contract_Details", $"{v:0.##}", $"{a:0.###}")
            : LocalizationService.Get("UsbC_Contract_Unavailable");
    public bool IsAdapterPowerLimit330WSelected => SelectedAdapterPreset.IsExperimental;
    public string AdapterPowerLimitStatus => string.IsNullOrEmpty(_adapterPowerLimitStatus)
        ? string.Empty
        : LocalizationService.Get(_adapterPowerLimitStatus);

    public string AdapterPowerLimitTitle => LocalizationService.Get("AC_Adapter_Power_Limit");

    private AdapterPowerPreset SelectedAdapterPreset
    {
        get
        {
            int idx = Math.Clamp(_adapterPowerLimitPresetIndex, 0, AdapterPowerLimitMaxIndex);
            return _adapterPowerLimitPresets[idx];
        }
    }

    public string AdapterPowerLimitValueText => $"{SelectedAdapterPreset.Watts} W";

    public string AdapterPowerLimitReadbackText
    {
        get
        {
            string readback = _adapterPowerLimitReadbackWatts.HasValue && _adapterPowerLimitReadbackCode.HasValue
                ? $"{_adapterPowerLimitReadbackWatts.Value} W (0x{_adapterPowerLimitReadbackCode.Value:X2})"
                : _adapterPowerLimitReadbackCode.HasValue
                    ? $"0x{_adapterPowerLimitReadbackCode.Value:X2}"
                    : "—";

            string requested = _adapterPowerLimitRequestedWatts.HasValue
                ? $"{_adapterPowerLimitRequestedWatts.Value} W"
                : $"Default ({_adapterPowerLimitFactoryDefaultWatts} W)";

            return $"Applied / Readback: {readback} • Requested: {requested}";
        }
    }

    public string AdapterPowerLimitWarningText
    {
        get
        {
            var preset = SelectedAdapterPreset;
            if (_adapterPowerLimitProfile is { } profile)
                return profile.FormatExperimentalWarning(preset.Watts);

            return $"Experimental: Selected {preset.Watts} W preset exceeds the factory power supply rating and has not been validated under sustained load.";
        }
    }

    private void SyncProfileFromService(AdapterPowerLimitService service)
    {
        _adapterPowerLimitProfile = service.CurrentProfile;
        _adapterPowerLimitPresets = service.GetSupportedPresets();
        _adapterPowerLimitFactoryDefaultWatts = service.GetFactoryDefaultWatts();
    }

    private int ResolvePresetIndexOrDefault(int? watts)
    {
        if (watts is int w && AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, w))
            return AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, w);

        if (AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, _adapterPowerLimitFactoryDefaultWatts))
            return AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, _adapterPowerLimitFactoryDefaultWatts);

        return 0;
    }

    internal void LoadAdapterPowerLimitFromConfig(int? watts)
    {
        SyncProfileFromService(CreateAdapterPowerLimitService());
        _adapterPowerLimitRequestedWatts = watts is int w && AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, w)
            ? w
            : null;
        int effectiveWatts = _adapterPowerLimitRequestedWatts ?? _adapterPowerLimitFactoryDefaultWatts;
        SetAdapterPowerLimitPresetIndexCore(ResolvePresetIndexOrDefault(effectiveWatts));
        RaiseAdapterPowerLimitProperties();
    }

    /// <summary>
    /// Reconciles the persisted EC adapter preset on startup and resume.
    /// Confirms register readback only — not electrical draw or PSYS/CPU/GPU limit changes.
    /// Does not clear <c>Tuning.AdapterPowerLimitWatts</c> when applicability defers a write.
    /// </summary>
    internal void ApplyPersistedAdapterPowerLimit()
    {
        try
        {
            var tuning = TuningStore.GetTuningSettings();
            int? watts = tuning.AdapterPowerLimitWatts;
            if (watts is not int target)
                return;

            var service = CreateAdapterPowerLimitService();
            SyncProfileFromService(service);
            if (!AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, target))
                return;
            bool available = service.CheckCapability(out string capStatus);
            _isAdapterPowerLimitAvailable = available;
            // Cache success or unknown models only. Identity-gated candidates that are not ready yet
            // (and runtime access failures) must remain retryable — do not treat CurrentProfile==null
            // as definitive unsupported when the product name still matches a known ACTP family.
            if (available || !service.IsKnownActpModelCandidate)
                MarkAdapterPowerLimitProbed();
            else
                ClearTransientAdapterPowerLimitProbe();
            if (!available)
            {
                _adapterPowerLimitStatus = capStatus;
                RaiseAdapterPowerLimitProperties();
                AppLogger.Log($"Adapter power limit restore skipped: {capStatus}");
                return;
            }

            var applicability = service.GetBarrelPresetApplicability();
            UpdateBarrelApplicability(applicability);

            // Configs from AdapterPowerPresetVersion >= 1 already had legacy unconfirmed 330 W cleared,
            // so a saved higher preset reflects prior user confirmation alongside explicit ConfirmedWatts.
            bool ratedConfirmed = tuning.AdapterPowerLimitConfirmedWatts >= target
                || (tuning.AdapterPowerPresetVersion >= 1 && tuning.AdapterPowerLimitConfirmedWatts is null);
            var result = service.TryReconcileConfiguredBarrelPreset(target, ratedConfirmed);
            if (result.Success)
            {
                _adapterPowerLimitRequestedWatts = target;
                _adapterPowerLimitReadbackCode = result.ReadbackCode;
                _adapterPowerLimitReadbackWatts = result.ReadbackWatts;
                if (ratedConfirmed && _barrelAdapterPresetInlet == PowerInletKind.Barrel)
                    _confirmedAdapterCapacityWatts = Math.Max(_confirmedAdapterCapacityWatts, target);
                AppLogger.Log($"Adapter power limit restored to {target} W (EC register readback only).");
            }
            else
            {
                AppLogger.Log($"Adapter power limit restore deferred/failed: {result.Status}");
            }

            RaiseAdapterPowerLimitProperties();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not apply persisted adapter power limit: {ex.Message}");
        }
    }

    internal void UpdatePowerInletState(EcPowerInletTelemetry? inlet)
    {
        var previous = _currentPowerInlet;
        _currentPowerInlet = inlet;
        if (Equals(previous, inlet))
            return;

        if (previous?.Inlet != inlet?.Inlet || inlet?.SourceMirrorMatches != true)
            _confirmedAdapterCapacityWatts = 0;

        UpdateBarrelApplicability(AdapterPowerLimitService.EvaluateBarrelPresetApplicability(_adapterPowerLimitProfile, inlet));

        OnPropertyChanged(nameof(IsUsbCPowerDeliveryActive));
        OnPropertyChanged(nameof(UsbCPowerDeliveryTitle));
        OnPropertyChanged(nameof(UsbCPowerDeliveryValueText));
        OnPropertyChanged(nameof(UsbCPowerDeliverySubtext));
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));
        OnPropertyChanged(nameof(IsBarrelAdapterPresetWritable));
        OnPropertyChanged(nameof(ActivePowerInletKind));
        OnPropertyChanged(nameof(BarrelAdapterPresetStatus));
    }

    private void UpdateBarrelApplicability(BarrelAdapterPresetApplicability applicability)
    {
        _barrelAdapterPresetCanApply = applicability.CanApply;
        _barrelAdapterPresetInlet = applicability.Inlet;
        _barrelAdapterPresetStatus = applicability.Reason ?? string.Empty;
    }

    public void PreviewAdapterPowerLimitPresetIndex(int index)
    {
        int clamped = Math.Clamp(index, 0, AdapterPowerLimitMaxIndex);
        if (clamped == _adapterPowerLimitPresetIndex) return;
        SetAdapterPowerLimitPresetIndexCore(clamped);
    }

    /// <summary>
    /// Ensures a settled read-only ACTP capability probe for this session (success or unsupported model).
    /// Transient access failures do not settle the probe, so Diagnostics can retry without opening Tuning.
    /// Diagnostics must call this before building <see cref="PreySense.Core.Diagnostics.DiagnosticHardwareContext"/>.
    /// Does not apply configured presets or perform ACTP writes.
    /// </summary>
    public Task EnsureAdapterPowerLimitProbedAsync()
    {
        if (_disposed)
            return Task.CompletedTask;

        lock (_adapterPowerLimitGate)
        {
            if (_adapterPowerLimitProbed)
                return _adapterPowerLimitProbe ?? Task.CompletedTask;

            if (_adapterPowerLimitProbe is { IsCompleted: false })
                return _adapterPowerLimitProbe;

            _adapterPowerLimitProbe = RefreshAdapterPowerLimitAsync();
            return _adapterPowerLimitProbe;
        }
    }

    /// <summary>
    /// Clears cached ACTP probe state so the next Ensure/Refresh re-queries hardware.
    /// Used after resume and on disposal; does not write ACTP registers.
    /// </summary>
    internal void InvalidateAdapterPowerLimitProbe()
    {
        lock (_adapterPowerLimitGate)
        {
            _adapterPowerLimitProbed = false;
            _adapterPowerLimitProbe = null;
        }
    }

    public async Task RefreshAdapterPowerLimitAsync()
    {
        if (_disposed) return;
        _adapterPowerLimitBusy = true;
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));

        try
        {
            var result = await Task.Run(() =>
            {
                var service = CreateAdapterPowerLimitService();
                var profile = service.CurrentProfile;
                var presets = service.GetSupportedPresets();
                int defaultWatts = service.GetFactoryDefaultWatts();
                bool available = service.CheckCapability(out string capStatus);
                var applicability = service.GetBarrelPresetApplicability();
                var inlet = PowerInletReader is not null
                    ? PowerInletReader()
                    : (_hw as ProductionHardwareService)?.ReadPowerInletTelemetry();
                var read = available
                    ? service.ReadPreset()
                    : new AdapterPowerLimitReadResult(false, null, null, capStatus);
                bool modelCandidate = service.IsKnownActpModelCandidate;
                return (profile, presets, defaultWatts, available, capStatus, read, applicability, inlet, modelCandidate);
            });

            if (_disposed) return;

            _adapterPowerLimitProfile = result.profile;
            _adapterPowerLimitPresets = result.presets;
            _adapterPowerLimitFactoryDefaultWatts = result.defaultWatts;
            _isAdapterPowerLimitAvailable = result.available;
            _currentPowerInlet = result.inlet;
            UpdateBarrelApplicability(result.applicability);
            _adapterPowerLimitReadbackCode = result.read.RawCode;
            _adapterPowerLimitReadbackWatts = result.read.Watts;
            _adapterPowerLimitStatus = result.read.Success
                ? (result.profile is { IsLiveTested: false }
                    ? $"{result.profile.ModelId} ({result.profile.PlatformName}): statically matched, awaiting live hardware confirmation."
                    : string.Empty)
                : result.read.Status;

            if (_adapterPowerLimitRequestedWatts is int req &&
                !AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, req))
            {
                _adapterPowerLimitRequestedWatts = null;
            }

            // Prefer the configured ACTP preference for the slider when live writes are deferred.
            if (!result.applicability.CanApply &&
                TuningStore.GetTuningSettings().AdapterPowerLimitWatts is int configured &&
                AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, configured))
            {
                _adapterPowerLimitRequestedWatts = configured;
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, configured));
            }
            else if (result.read.Watts is int readWatts &&
                AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, readWatts))
            {
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, readWatts));
            }
            else if (_adapterPowerLimitRequestedWatts is int reqWatts)
            {
                SetAdapterPowerLimitPresetIndexCore(ResolvePresetIndexOrDefault(reqWatts));
            }
            else
            {
                SetAdapterPowerLimitPresetIndexCore(ResolvePresetIndexOrDefault(_adapterPowerLimitFactoryDefaultWatts));
            }

            // Cache success or unknown models. Known ACTP families that failed access/identity stay retryable.
            if (result.available || !result.modelCandidate)
                MarkAdapterPowerLimitProbed();
            else
                ClearTransientAdapterPowerLimitProbe();
        }
        catch (Exception ex)
        {
            if (_disposed) return;
            _isAdapterPowerLimitAvailable = false;
            _adapterPowerLimitStatus = ex.Message;
            ClearTransientAdapterPowerLimitProbe();
        }
        finally
        {
            _adapterPowerLimitBusy = false;
            RaiseAdapterPowerLimitProperties();
        }
    }

    private void MarkAdapterPowerLimitProbed()
    {
        lock (_adapterPowerLimitGate)
            _adapterPowerLimitProbed = true;
    }

    /// <summary>Drops a completed soft-fail probe so the next Ensure can retry runtime access.</summary>
    private void ClearTransientAdapterPowerLimitProbe()
    {
        lock (_adapterPowerLimitGate)
        {
            _adapterPowerLimitProbed = false;
            if (_adapterPowerLimitProbe is { IsCompleted: true })
                _adapterPowerLimitProbe = null;
        }
    }

    public Task SetAdapterPowerLimitPresetIndexAsync(int index, Window? owner = null)
    {
        int clamped = Math.Clamp(index, 0, AdapterPowerLimitMaxIndex);
        int watts = AdapterPowerLimitService.PresetIndexToWatts(_adapterPowerLimitPresets, clamped);
        return SetAdapterPowerLimitWattsAsync(watts, owner);
    }

    public async Task SetAdapterPowerLimitWattsAsync(int watts, Window? owner = null)
    {
        if (_disposed || _adapterPowerLimitBusy || !AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, watts))
            return;

        _adapterPowerLimitBusy = true;
        SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, watts));
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));
        OnPropertyChanged(nameof(AdapterPowerLimitRequestedWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackText));

        int persistedConfirmed = TuningStore.GetTuningSettings().AdapterPowerLimitConfirmedWatts ?? 0;
        bool capacityEstablished = watts <= Math.Max(_confirmedAdapterCapacityWatts, persistedConfirmed) &&
            _barrelAdapterPresetInlet == PowerInletKind.Barrel;
        try
        {
            var result = await Task.Run(() => Apply(capacityEstablished ? PowerInletKind.Barrel : null));
            if (_disposed) return;

            if (result.Result.RequiresRatedAdapterConfirmation && owner is { IsVisible: true } &&
                Application.Current is App app && ReferenceEquals(_dispatcher, app.Dispatcher) &&
                new Views.CustomModalDialog
                {
                    Owner = owner,
                    Title = AdapterPowerLimitTitle,
                    Message = LocalizationService.Format("AdapterPreset_ConfirmRatedAdapter", watts),
                    ConfirmText = LocalizationService.Get("Apply")
                }.ShowDialog() == true)
            {
                PowerInletKind confirmedInlet = result.Applicability.Inlet;
                result = await Task.Run(() => Apply(confirmedInlet));
                if (_disposed) return;
                if (result.Result.Success && result.Applicability.Inlet == PowerInletKind.Barrel)
                    _confirmedAdapterCapacityWatts = Math.Max(_confirmedAdapterCapacityWatts, watts);
            }

            UpdateBarrelApplicability(result.Applicability);
            var applied = result.Result;
            if (applied.Success)
                _adapterPowerLimitRequestedWatts = watts;
            _adapterPowerLimitReadbackCode = applied.ReadbackCode;
            _adapterPowerLimitReadbackWatts = applied.ReadbackWatts;
            _adapterPowerLimitStatus = applied.Success ? string.Empty : applied.Status;

            if (applied.Success && applied.ReadbackWatts is int readWatts &&
                AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, readWatts))
            {
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(_adapterPowerLimitPresets, readWatts));
                DiagnosticMessage = applied.Status;
            }
            else
            {
                int fallbackWatts = _adapterPowerLimitReadbackWatts is int rb &&
                                    AdapterPowerLimitService.IsSupportedWatts(_adapterPowerLimitPresets, rb)
                    ? rb
                    : _adapterPowerLimitFactoryDefaultWatts;
                SetAdapterPowerLimitPresetIndexCore(ResolvePresetIndexOrDefault(fallbackWatts));
                DiagnosticMessage = applied.Status;
            }
        }
        catch (Exception ex)
        {
            if (_disposed) return;
            _adapterPowerLimitStatus = ex.Message;
            DiagnosticMessage = $"Adapter power limit update failed: {ex.Message}";
        }
        finally
        {
            _adapterPowerLimitBusy = false;
            RaiseAdapterPowerLimitProperties();
        }

        (AdapterPowerLimitApplyResult Result, BarrelAdapterPresetApplicability Applicability) Apply(PowerInletKind? confirmedInlet)
        {
            var service = CreateAdapterPowerLimitService();
            var applicability = service.GetBarrelPresetApplicability();
            bool confirmed = confirmedInlet.HasValue && confirmedInlet == applicability.Inlet;
            var apply = service.ApplyPreset(watts, confirmed);
            if (apply.Success)
            {
                TuningStore.Update(cfg =>
                {
                    cfg.Tuning.AdapterPowerLimitWatts = watts;
                    if (confirmed)
                    {
                        cfg.Tuning.AdapterPowerPresetVersion = Math.Max(1, cfg.Tuning.AdapterPowerPresetVersion);
                        cfg.Tuning.AdapterPowerLimitConfirmedWatts = Math.Max(
                            cfg.Tuning.AdapterPowerLimitConfirmedWatts ?? 0, watts);
                    }
                });
            }
            return (apply, service.GetBarrelPresetApplicability());
        }
    }

    private void SetAdapterPowerLimitPresetIndexCore(int index)
    {
        _adapterPowerLimitPresetIndex = Math.Clamp(index, 0, AdapterPowerLimitMaxIndex);
        OnPropertyChanged(nameof(AdapterPowerLimitPresetIndex));
        OnPropertyChanged(nameof(AdapterPowerLimitValueText));
        OnPropertyChanged(nameof(AdapterPowerLimitWarningText));
        OnPropertyChanged(nameof(IsAdapterPowerLimit330WSelected));
    }

    private void RaiseAdapterPowerLimitProperties()
    {
        OnPropertyChanged(nameof(IsAdapterPowerLimitAvailable));
        OnPropertyChanged(nameof(HasProbedAdapterPowerLimitCapability));
        OnPropertyChanged(nameof(AdapterPowerLimitCapabilityState));
        OnPropertyChanged(nameof(AdapterPowerLimitCapability));
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));
        OnPropertyChanged(nameof(IsBarrelAdapterPresetWritable));
        OnPropertyChanged(nameof(ActivePowerInletKind));
        OnPropertyChanged(nameof(BarrelAdapterPresetStatus));
        OnPropertyChanged(nameof(IsUsbCPowerDeliveryActive));
        OnPropertyChanged(nameof(UsbCPowerDeliveryTitle));
        OnPropertyChanged(nameof(UsbCPowerDeliveryValueText));
        OnPropertyChanged(nameof(UsbCPowerDeliverySubtext));
        OnPropertyChanged(nameof(AdapterPowerLimitTitle));
        OnPropertyChanged(nameof(AdapterPowerLimitMaxIndex));
        OnPropertyChanged(nameof(AdapterPowerLimitPresetIndex));
        OnPropertyChanged(nameof(AdapterPowerLimitValueText));
        OnPropertyChanged(nameof(AdapterPowerLimitRequestedWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackCode));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackText));
        OnPropertyChanged(nameof(AdapterPowerLimitWarningText));
        OnPropertyChanged(nameof(IsAdapterPowerLimit330WSelected));
        OnPropertyChanged(nameof(AdapterPowerLimitStatus));
    }
}
