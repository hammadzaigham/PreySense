using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;
using PreySense.Core.Services;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views;

public partial class FanCurveWindow : Window
{
    private readonly FanWindowTelemetry _fanTelemetry = new();
    private int _fanTelemetryRevision;
    private static readonly byte[] AllModes = [6, 0, 1, 4, 5];
    private IReadOnlyList<byte> SupportedModes
    {
        get
        {
            if (Vm is { SupportedPowerModes.Count: > 0 } vm)
            {
                var filtered = AllModes.Where(vm.SupportedPowerModes.Contains).ToArray();
                if (filtered.Length > 0)
                    return filtered;
            }
            return AllModes;
        }
    }

    private byte ResolveTargetMode(byte requestedMode)
    {
        var supported = SupportedModes;
        if (supported.Contains(requestedMode))
            return requestedMode;
        return supported.Contains((byte)1) ? (byte)1 : supported[0];
    }
    private readonly Dictionary<byte, FanCurveProfile> _drafts = new();
    private int[] _graphValues = Array.Empty<int>();
    private int[] _temperatureLabels = Array.Empty<int>();
    private List<SoftwareCoolingPoint> _softwarePoints = [];
    private byte _mode = 1;
    private bool _gpu, _loading, _applying;
    private FanCurveProfile _profile = new();
    private FanReferenceResolution? _readOnlyReferenceResolution;
    private MainViewModel? _subscribedVm;
    private MainViewModel? Vm => DataContext as MainViewModel;

    public FanCurveWindow()
    {
        _loading = true;
        try { InitializeComponent(); }
        finally { _loading = false; }
        HysteresisSlider.Maximum = FanCurveProfile.MaxSoftwareHysteresisCelsius;
        NativeStageGraph.StageSelected += SelectNativeStage;
        NativeStageGraph.StageAdded += AddNativeStage;
        NativeStageGraph.StageRemoved += RemoveNativeStage;
        NativeStageGraph.StageDragged += DragNativeStage;
        _fanTelemetry.SnapshotAvailable += OnFanWindowSnapshot;
        DataContextChanged += (_, _) =>
        {
            if (_subscribedVm != null) _subscribedVm.PropertyChanged -= OnVmPropertyChanged;
            _subscribedVm = Vm;
            if (_subscribedVm != null) _subscribedVm.PropertyChanged += OnVmPropertyChanged;
            UpdateSupportedModeItems();
        };
        IsVisibleChanged += (_, _) => UpdateFanTelemetryVisibility(reloadOnShow: true);
        StateChanged += (_, _) => UpdateFanTelemetryVisibility(reloadOnShow: false);
        Closing += (_, _) =>
        {
        };
        Closed += (_, _) =>
        {
            _fanTelemetryRevision++;
            _fanTelemetry.Dispose();
            _fanTelemetry.SnapshotAvailable -= OnFanWindowSnapshot;
            if (_subscribedVm != null)
            {
                _subscribedVm.PropertyChanged -= OnVmPropertyChanged;
                _subscribedVm = null;
            }
            DataContext = null;
        };
        Curve.Edited += (_, _) => OnCurveEdited();
        Curve.SelectionChanged += (_, _) => UpdateEditor();
        Curve.PointAddRequested += (_, pt) => AddControlPoint(pt.TempC, pt.Value);
        Curve.PointRemoveRequested += (_, index) => RemoveControlPoint(index);
        CompassTableRow.ComboBox.SelectionChanged += CompassReference_Changed;
        UpdateEditor();
        Loaded += async (_, _) =>
        {
            if (Vm is not { } vm) return;
            SetApplying(true);
            UpdateSupportedModeItems();
            _mode = ResolveTargetMode(vm.ActivePowerMode);
            ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
            try
            {
                await vm.EnsureFanCapabilitiesProbedAsync();
                if (!IsLoaded || !ReferenceEquals(Vm, vm)) return;

                _loading = true;
                UpdateSupportedModeItems();
                // Unknown hardware mode still opens an explicitly labelled Balanced editor.
                _mode = ResolveTargetMode(vm.ActivePowerMode);
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
                CoolBoostSwitch.Visibility = vm.IsCoolBoostSupported ? Visibility.Visible : Visibility.Collapsed;
                UpdateFanSettingsVisibility();
                bool hasCompassPreview = UpdateReadOnlyReference(vm.GetFanReferenceResolution());
                if (ActiveFactoryTable is null && !hasCompassPreview && _profile.RomCurve is null && !vm.UsesFanSliders(_mode))
                    ShowFactoryCurveUnavailable();
            }
            finally { SetApplying(false); }
        };
        ProfileRow.AddHandler(ComboBox.SelectionChangedEvent, new SelectionChangedEventHandler(Profile_Changed));
    }

    internal bool UpdateCompassReference(FanReferenceIdentity? identity) =>
        UpdateReadOnlyReference(identity is null ? null : FanReferenceResolver.Resolve(identity));

    internal bool UpdateReadOnlyReference(FanReferenceResolution? resolution)
    {
        bool supported = resolution is { HasReadOnlyPreview: true };
        _readOnlyReferenceResolution = supported ? resolution : null;
        CompassReferenceCard.Visibility = supported ? Visibility.Visible : Visibility.Collapsed;
        if (!supported || resolution is null)
            return false;

        int defaultIndex = ProfileManager.SourceProfileIndex(0x01);
        if (resolution.TryGetReadOnlyPreview(0x01) is not { IsModeMappingVerified: true })
        {
            for (int i = 0; i < ProfileManager.SourceProfileNames.Length; i++)
            {
                byte mode = ProfileManager.SourceProfileMode(i);
                if (resolution.TryGetReadOnlyPreview(mode) is { IsModeMappingVerified: true })
                {
                    defaultIndex = i;
                    break;
                }
            }
        }

        if (CompassTableRow.ItemsSource is null)
        {
            CompassTableRow.ItemsSource = ProfileManager.SourceProfileNames.Select(LocalizationService.Get).ToArray();
            CompassTableRow.SelectedIndex = defaultIndex;
        }
        else if (CompassTableRow.SelectedIndex != defaultIndex)
        {
            CompassTableRow.SelectedIndex = defaultIndex;
        }

        RefreshCompassReferenceCurve();
        return true;
    }

    private void CompassReference_Changed(object sender, RoutedEventArgs e) =>
        RefreshCompassReferenceCurve();

    private void RefreshCompassReferenceCurve()
    {
        if (CompassReferenceCurve is null || CompassTableRow?.SelectedIndex is not >= 0 || _readOnlyReferenceResolution is null)
            return;

        byte mode = ProfileManager.SourceProfileMode(CompassTableRow.SelectedIndex);
        bool gpu = CompassFanTabs.SelectedIndex == 1;

        var preview = _readOnlyReferenceResolution.TryGetReadOnlyPreview(mode);
        if (preview is { IsModeMappingVerified: true })
        {
            int[] temperatures = gpu ? preview.GpuTemperatures : preview.CpuTemperatures;
            int[] targets = gpu ? preview.GpuTargets : preview.CpuTargets;
            int leadIn = gpu ? preview.GpuLeadInRpm : preview.CpuLeadInRpm;
            int maxRpm = targets.Prepend(leadIn)
                .Concat([preview.TerminalCpuRpm ?? 0, preview.TerminalGpuRpm ?? 0])
                .Max();
            CompassReferenceCurve.FactoryTemperatures = temperatures;
            CompassReferenceCurve.FactoryRpms = targets;
            CompassReferenceCurve.LeadInFactoryRpm = leadIn;
            CompassReferenceCurve.MaximumRpm = Math.Max(1, maxRpm);
            CompassReferenceCurve.Visibility = Visibility.Visible;
            string projectionNote = LocalizationService.Get("Fan_Compass_Projection");
            CompassReferenceNote.Text = string.IsNullOrWhiteSpace(preview.StatusLabel)
                ? projectionNote
                : $"{preview.StatusLabel} {projectionNote}";
        }
        else
        {
            CompassReferenceCurve.FactoryTemperatures = Array.Empty<int>();
            CompassReferenceCurve.FactoryRpms = Array.Empty<int>();
            CompassReferenceCurve.LeadInFactoryRpm = null;
            CompassReferenceCurve.MaximumRpm = Math.Max(1, Math.Max(preview?.TerminalCpuRpm ?? 6000, preview?.TerminalGpuRpm ?? 6100));
            CompassReferenceCurve.Visibility = Visibility.Collapsed;
            CompassReferenceNote.Text = preview?.StatusLabel ?? LocalizationService.Get("Fan_Factory_Curve_Unavailable");
        }
    }

    private void OnFanWindowSnapshot(TelemetrySnapshot snapshot)
    {
        if (Dispatcher.HasShutdownStarted) return;
        int revision = _fanTelemetryRevision;
        Dispatcher.BeginInvoke(() =>
        {
            if (IsVisible && revision == _fanTelemetryRevision) ApplyFanReadings(snapshot);
        });
    }

    private void ApplyFanReadings(TelemetrySnapshot snapshot)
    {
        var readings = FanWindowTelemetry.Format(snapshot);
        CpuTemperatureReading.Text = readings.CpuTemperature;
        CpuFanReading.Text = readings.CpuFan;
        GpuTemperatureReading.Text = readings.GpuTemperature;
        GpuFanReading.Text = readings.GpuFan;
        NativeStageGraph.SetActiveStage(snapshot.NativeFanStage);
    }

    private void SaveDraft()
    {
        _profile.ControlMode = MaxOption.IsChecked == true ? FanControlMode.Max
            : CustomOption.IsChecked == true ? FanControlMode.Custom : FanControlMode.Auto;
        if (_profile.ControlMode == FanControlMode.Custom && Vm?.UsesFanSliders(_mode) == true)
        {
            // SettingSliderRow updates Value during drag, even if Save precedes debounce.
            _profile.WmiCpuBoostPercent = (int)Math.Round(CpuBoost.Value);
            _profile.WmiGpuBoostPercent = (int)Math.Round(GpuBoost.Value);
        }
        _drafts[_mode] = _profile;
    }

    private void ManualBoost_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!_loading && !_applying && CustomOption.IsChecked == true && Vm?.UsesFanSliders(_mode) == true)
            SaveDraft();
    }

    private void ApplyGlobalFanSettingsToDrafts()
    {
        foreach (var draft in _drafts.Values)
        {
            draft.CustomMethod = _profile.CustomMethod;
            draft.InterpolationMode = _profile.InterpolationMode;
            draft.HysteresisCelsius = _profile.HysteresisCelsius;
            draft.SoftwareResponseMode = _profile.SoftwareResponseMode;
        }
        if (_profile.ControlMode != FanControlMode.Custom)
        {
            var method = _profile.CustomMethod;
            var interp = _profile.InterpolationMode;
            int hyst = _profile.HysteresisCelsius;
            int responseMode = (int)_profile.SoftwareResponseMode;
            _ = System.Threading.Tasks.Task.Run(() =>
            {
                try
                {
                    PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
                    {
                        cfg.Fans.CustomMethod = (int)method;
                        cfg.Fans.InterpolationMode = (int)interp;
                        cfg.Fans.HysteresisCelsius = hyst;
                        cfg.Fans.DecreaseDelaySeconds = 0;
                        cfg.Fans.SoftwareResponseMode = responseMode;
                    });
                }
                catch (Exception ex) { AppLogger.Log($"Global fan preferences save failed: {ex.Message}"); }
            });
        }
    }

    private void LoadProfile()
    {
        _loading = true;
        bool fromDraft = _drafts.TryGetValue(_mode, out var draft);
        var previousGlobal = _drafts.Count > 0 ? _profile : null;
        _profile = fromDraft ? draft! : Vm?.LoadFanProfile(_mode) ?? FanCurveProfile.CreateDefault(_mode, ActiveFactoryTable, VerifiedFanCapabilities);
        if (!fromDraft && previousGlobal is not null)
        {
            _profile.CustomMethod = previousGlobal.CustomMethod;
            _profile.InterpolationMode = previousGlobal.InterpolationMode;
            _profile.HysteresisCelsius = previousGlobal.HysteresisCelsius;
            _profile.SoftwareResponseMode = previousGlobal.SoftwareResponseMode;
        }
        CpuBoost.Value = Math.Clamp(_profile.WmiCpuBoostPercent ?? 0, 0, 100);
        GpuBoost.Value = Math.Clamp(_profile.WmiGpuBoostPercent ?? 0, 0, 100);
        AutoOption.IsChecked = _profile.ControlMode == FanControlMode.Auto;
        MaxOption.IsChecked = _profile.ControlMode == FanControlMode.Max;
        bool customAvailable = Vm is null || Vm.SupportsCustomFanModeFor(_mode, _profile);
        CustomOption.IsChecked = customAvailable && _profile.ControlMode == FanControlMode.Custom;
        if (!customAvailable && _profile.ControlMode == FanControlMode.Custom)
            AutoOption.IsChecked = true;
        bool nativeSupported = Vm?.SupportsFirmwareFanCurve(_mode) == true;
        bool isNative = nativeSupported && _profile.CustomMethod == CustomFanControlMethod.NativeEc;
        if (SoftwareMethodOption is not null) SoftwareMethodOption.IsChecked = !isNative;
        if (NativeEcMethodOption is not null) NativeEcMethodOption.IsChecked = isNative;
        EnsureNativeAuthoritativeTable();
        Curve.SelectedIndex = 0;
        _selectedNativeStage = 1;
        SyncSoftwareCurveSettings();
        SyncNativeStageEditor();
        _loading = false;
        UpdateEditor();
        SyncCurve();
    }

    private void SyncSoftwareCurveSettings()
    {
        if (HysteresisSlider is not null)
        {
            int hyst = Math.Clamp(_profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
            HysteresisSlider.Value = Math.Clamp(hyst, 0, FanCurveProfile.MaxSoftwareHysteresisCelsius);
            if (HysteresisValueText is not null)
                HysteresisValueText.Text = TemperatureDisplay.Current.FormatDifference(hyst);
        }
        if (FanResponseSlider is not null)
        {
            var mode = Enum.IsDefined(_profile.SoftwareResponseMode)
                ? _profile.SoftwareResponseMode
                : SoftwareFanResponseMode.Balanced;
            FanResponseSlider.Value = (int)mode;
            if (FanResponseValueText is not null)
                FanResponseValueText.Text = FormatFanResponseMode(mode);
        }
    }

    private static string FormatFanResponseMode(SoftwareFanResponseMode mode) => mode switch
    {
        SoftwareFanResponseMode.Fast => LocalizationService.Get("Fan_Response_Fast"),
        SoftwareFanResponseMode.Smooth => LocalizationService.Get("Fan_Response_Smooth"),
        _ => LocalizationService.Get("Balanced"),
    };

    private FactoryFanTable? ActiveFactoryTable =>
        Vm?.TryGetFactoryFanTable(_mode);

    private FactoryFanTable? SoftwareFactoryTable => ActiveFactoryTable;

    private FanHardwareCapabilities? VerifiedFanCapabilities => Vm?.GetVerifiedFanHardwareCapabilities();

    private FanControlAuthority VerifiedFanAuthority =>
        FanControlAuthority.FromCapabilities(VerifiedFanCapabilities);

    private bool UseAbsoluteSoftwareRpm =>
        _profile.CustomMethod != CustomFanControlMethod.NativeEc
        && (Vm?.IsSoftwareHybridAbsoluteSupported == true || Vm?.IsNativeTableSoftwareSupported == true ||
            Vm?.SupportsZpcNativeSoftwareCurve(_mode, _profile) == true ||
            Vm?.SupportsDiscoveryNativeSoftwareCurve(_mode, _profile) == true);

    internal static (int[] StageIndices, int[] Temperatures, int[] BoostPercents, int LeadInBoost)
        BuildGraph(FanStage[] stages, bool gpu)
    {
        // Reachable via this fan's rise. Disabled (127) rise stops the chain.
        var candidates = new List<(int Stage, int EntryC, int Boost)>();
        var reachable = new List<int>();
        for (int i = 0; i < stages.Length; i++)
        {
            if (i > 0 && !stages[i - 1].HasActiveRise(gpu))
                break;
            reachable.Add(i);
        }

        int leadInBoost = reachable.Count > 0 ? stages[0].BoostPercent(gpu) : 0;
        for (int v = 0; v < reachable.Count; v++)
        {
            int stageIndex = reachable[v];
            if (stageIndex == 0)
                continue;

            var stage = stages[stageIndex];
            int boost = stage.BoostPercent(gpu);
            if (!stages[stageIndex - 1].HasActiveRise(gpu))
                continue;
            int entryC = Math.Clamp(
                stages[stageIndex - 1].RiseCelsius(gpu),
                WpfFanCurveControl.MinCelsius,
                WpfFanCurveControl.MaxCelsius);

            // Unique X: bump past a colliding previous entry instead of overlaying.
            if (candidates.Count > 0 && entryC <= candidates[^1].EntryC)
                entryC = Math.Min(WpfFanCurveControl.MaxCelsius, candidates[^1].EntryC + 1);
            if (entryC > WpfFanCurveControl.MaxCelsius)
                continue;
            candidates.Add((stageIndex, entryC, boost));
        }

        return (candidates.Select(point => point.Stage).ToArray(),
            candidates.Select(point => point.EntryC).ToArray(),
            candidates.Select(point => point.Boost).ToArray(), leadInBoost);
    }

    private static int SoftwareTemperature(SoftwareCoolingPoint point, bool gpu) =>
        gpu ? point.GpuTempC : point.CpuTempC;

    private static void SetSoftwareTemperature(SoftwareCoolingPoint point, bool gpu, int temperature)
    {
        if (gpu) point.GpuTempC = temperature;
        else point.CpuTempC = temperature;
    }

    private int SoftwareGraphTarget(FactoryFanTable? table, int temperature, int cooling, bool gpu)
    {
        if (table is null) return _profile.RomCurve?.EstimateTargetRpmAtTemperature(temperature, cooling, gpu) ?? cooling;
        if (!UseAbsoluteSoftwareRpm)
            return table.EstimateTargetRpmAtTemperature(temperature, cooling, gpu);
        var authority = VerifiedFanAuthority;
        int maxRpm = authority.SelectableMaxRpm(gpu) > 0 ? authority.SelectableMaxRpm(gpu) : table.MaxRpm(gpu);
        int minRpm = authority.SelectableMinRpm(gpu);
        return Math.Clamp((int)Math.Round(maxRpm * cooling / 100.0, MidpointRounding.AwayFromZero), minRpm, maxRpm);
    }

    private int SoftwareLevelFromGraph(FactoryFanTable? table, int temperature, int target)
    {
        if (table is null) return _profile.RomCurve?.EstimateBoostPercentAtTemperature(temperature, target, _gpu) ?? Math.Clamp(target, 0, 100);
        if (!UseAbsoluteSoftwareRpm)
            return table.EstimateBoostPercentAtTemperature(temperature, target, _gpu);
        var authority = VerifiedFanAuthority;
        int maxRpm = authority.SelectableMaxRpm(_gpu) > 0 ? authority.SelectableMaxRpm(_gpu) : table.MaxRpm(_gpu);
        return NativeLevelForTarget(target, maxRpm);
    }

    private int BoundSoftwareRpm(FactoryFanTable table, int rpm, bool gpu)
    {
        var authority = VerifiedFanAuthority;
        int maxRpm = authority.SelectableMaxRpm(gpu) > 0 ? authority.SelectableMaxRpm(gpu) : table.MaxRpm(gpu);
        return Math.Clamp(rpm, authority.SelectableMinRpm(gpu), maxRpm);
    }

    private int SoftwarePointTarget(SoftwareCoolingPoint point, FactoryFanTable? table, bool gpu) =>
        UseAbsoluteSoftwareRpm && table is not null && point.TargetRpm(gpu) is int rpm
            ? BoundSoftwareRpm(table, rpm, gpu)
            : SoftwareGraphTarget(table, point.Temperature(gpu), point.Demand(gpu), gpu);

    private void SyncCurve()
    {
        int previousIndex = Curve.SelectedIndex;
        var table = SoftwareFactoryTable;
        bool absolute = UseAbsoluteSoftwareRpm;
        var authority = VerifiedFanAuthority;
        _softwarePoints = _profile.SoftwareCoolingPoints is { Count: > 0 } existing
            ? existing
            : FanCurveProfile.CreateDefaultSoftwareCoolingPoints(table, VerifiedFanCapabilities);
        _temperatureLabels = _softwarePoints.Select(point => SoftwareTemperature(point, _gpu)).ToArray();
        _graphValues = _softwarePoints.Select(point => SoftwarePointTarget(point, table, _gpu)).ToArray();
        IFanBoostReference? reference = (IFanBoostReference?)table ?? _profile.RomCurve;
        Curve.UseRpmMode = reference is not null;
        Curve.RenderAbsoluteRpm = absolute;
        Curve.RestrictBelowFactory = reference is not null && !absolute;
        Curve.MinYValue = absolute ? authority.SelectableMinRpm(_gpu) : 0;
        Curve.IsLinearCurve = true;
        if (table is not null)
        {
            int maxRpm = absolute && authority.SelectableMaxRpm(_gpu) > 0
                ? authority.SelectableMaxRpm(_gpu)
                : table.MaxRpm(_gpu);
            var factoryTemperatures = new List<int>();
            var factoryTargets = new List<int>();
            for (int i = 1; i <= table.LastNormalStageIndex(); i++)
            {
                int rise = _gpu ? table.Stages[i - 1].GpuRiseC : table.Stages[i - 1].CpuRiseC;
                if (rise >= FactoryFanReference.DisabledTransitionCelsius) break;
                factoryTemperatures.Add(rise);
                factoryTargets.Add(table.FactoryTargetRpm(i, _gpu));
            }
            Curve.MaximumRpm = maxRpm;
            Curve.MaxEditableYValue = maxRpm;
            Curve.LeadInFactoryRpm = table.FactoryTargetRpm(0, _gpu);
            Curve.FactoryTemperatures = factoryTemperatures.ToArray();
            Curve.FactoryRpms = factoryTargets.ToArray();
        }
        else if (_profile.RomCurve is { } rom)
        {
            Curve.MaximumRpm = Curve.MaxEditableYValue = rom.MaxRpm(_gpu);
            Curve.LeadInFactoryRpm = 0;
            Curve.FactoryTemperatures = rom.Temperatures(_gpu);
            Curve.FactoryRpms = rom.Targets(_gpu);
        }
        else
        {
            Curve.FactoryTemperatures = [];
            Curve.FactoryRpms = [];
            Curve.LeadInFactoryRpm = null;
            Curve.MaxEditableYValue = 0;
        }
        Curve.RpmEvaluator = reference is not null && !absolute
            ? temperature => FanCurveFollower.FactoryCurveTarget(_softwarePoints, reference, temperature, _gpu)
            : null;
        Curve.Temperatures = _temperatureLabels;
        Curve.Values = _graphValues;
        Curve.BoostValues = _softwarePoints.Select(point => point.Demand(_gpu)).ToArray();
        Curve.LeadInDuty = _graphValues.Length > 0 ? _graphValues[0] : (int?)null;
        Curve.SelectedIndex = previousIndex >= 0 && previousIndex < _softwarePoints.Count
            ? previousIndex : (_softwarePoints.Count > 0 ? 0 : -1);
        Curve.InvalidateVisual();
        UpdateEditor();
    }

    private void OnCurveEdited()
    {
        int index = Curve.SelectedIndex;
        if (_loading || _applying || CustomOption.IsChecked != true || index < 0 || index >= _softwarePoints.Count) return;
        var point = _softwarePoints[index];
        int previousTemperature = SoftwareTemperature(point, _gpu);
        int temperature = _temperatureLabels[index];
        var table = SoftwareFactoryTable;
        int previousTarget = SoftwarePointTarget(point, table, _gpu);
        if (UseAbsoluteSoftwareRpm && table is not null && point.TargetRpm(_gpu).HasValue)
        {
            int target = BoundSoftwareRpm(table, _graphValues[index], _gpu);
            if (temperature == previousTemperature && target == previousTarget) return;
            SetSoftwareTemperature(point, _gpu, temperature);
            if (target != previousTarget)
            {
                if (_gpu) point.GpuTargetRpm = target;
                else point.CpuTargetRpm = target;
            }
            FinishSoftwareEdit();
            return;
        }
        int nextLevel = _graphValues[index] != previousTarget
            ? SoftwareLevelFromGraph(table, temperature, _graphValues[index]) : point.Demand(_gpu);
        if (temperature == previousTemperature && nextLevel == point.Demand(_gpu))
        {
            // The requested RPM may quantize to the same EC step. Keep the handle on its line.
            _graphValues[index] = previousTarget;
            return;
        }
        SetSoftwareTemperature(point, _gpu, temperature);
        if (nextLevel != point.Demand(_gpu))
            point.SetDemand(_gpu, nextLevel);
        FinishSoftwareEdit();
    }

    private void AddControlPoint(int requestedTempC, int requestedValue)
    {
        if (_loading || _applying || CustomOption.IsChecked != true ||
            _softwarePoints.Count == 0)
            return;
        int temperature = Math.Clamp(requestedTempC, WpfFanCurveControl.MinEditableCelsius, WpfFanCurveControl.MaxEditableCelsius);
        int index = _softwarePoints.FindIndex(point => SoftwareTemperature(point, _gpu) >= temperature);
        if (index >= 0 && SoftwareTemperature(_softwarePoints[index], _gpu) == temperature) return;
        if (index < 0) index = _softwarePoints.Count;
        var before = index > 0 ? _softwarePoints[index - 1] : null;
        var after = index < _softwarePoints.Count ? _softwarePoints[index] : null;
        int otherLeft = before is null ? WpfFanCurveControl.MinEditableCelsius - 1 : SoftwareTemperature(before, !_gpu);
        int otherRight = after is null ? WpfFanCurveControl.MaxEditableCelsius + 1 : SoftwareTemperature(after, !_gpu);
        int otherMinimum = Math.Max(WpfFanCurveControl.MinEditableCelsius, otherLeft + 1);
        int otherMaximum = Math.Min(WpfFanCurveControl.MaxEditableCelsius, otherRight - 1);
        if (otherMaximum < otherMinimum) return;
        int left = before is null ? WpfFanCurveControl.MinEditableCelsius : SoftwareTemperature(before, _gpu);
        int right = after is null ? WpfFanCurveControl.MaxEditableCelsius + 1 : SoftwareTemperature(after, _gpu);
        double frac = right == left ? 0.0 : (temperature - left) / (double)(right - left);
        int other = Math.Clamp(Interpolate(otherMinimum, otherRight, frac), otherMinimum, otherMaximum);
        var table = SoftwareFactoryTable;
        var point = new SoftwareCoolingPoint
        {
            CpuTempC = _gpu ? other : temperature,
            GpuTempC = _gpu ? temperature : other
        };
        if (_softwarePoints[0].CpuTargetRpm.HasValue)
        {
            var preceding = before ?? after!;
            var following = after ?? before!;
            double otherFraction = before is null || after is null ? 0
                : (other - before.Temperature(!_gpu)) / (double)(after.Temperature(!_gpu) - before.Temperature(!_gpu));
            int otherTarget = Interpolate(preceding.TargetRpm(!_gpu)!.Value, following.TargetRpm(!_gpu)!.Value, otherFraction);
            int target = UseAbsoluteSoftwareRpm && table is not null
                ? BoundSoftwareRpm(table, requestedValue, _gpu)
                : preceding.TargetRpm(_gpu)!.Value;
            point.CpuTargetRpm = _gpu ? otherTarget : target;
            point.GpuTargetRpm = _gpu ? target : otherTarget;
        }
        if (!UseAbsoluteSoftwareRpm || !point.CpuTargetRpm.HasValue)
        {
            IFanBoostReference? reference = (IFanBoostReference?)table ?? _profile.RomCurve;
            point.CoolingPercent = reference is not null && !UseAbsoluteSoftwareRpm
                ? reference.EstimateBoostPercentAtTemperature(other,
                    FanCurveFollower.FactoryCurveTarget(_softwarePoints, reference, other, !_gpu), !_gpu)
                : FanCurveFollower.EvaluateCoolingDemandAtTemperature(_softwarePoints, other, !_gpu);
            point.SetDemand(_gpu, SoftwareLevelFromGraph(table, temperature, requestedValue));
        }
        _softwarePoints.Insert(index, point);
        FinishSoftwareEdit();
        Curve.SelectedIndex = index;
    }

    private void RemoveControlPoint(int index)
    {
        if (_loading || _applying || CustomOption.IsChecked != true || _softwarePoints.Count <= 1 || index < 0 || index >= _softwarePoints.Count) return;
        _softwarePoints.RemoveAt(index);
        FinishSoftwareEdit();
        Curve.SelectedIndex = Math.Min(index, _softwarePoints.Count - 1);
    }

    private void FinishSoftwareEdit()
    {
        _profile.SoftwareCoolingPoints = _softwarePoints;
        SyncCurve();
        SaveDraft();
    }


    private void OnVmPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is not (nameof(MainViewModel.ActivePowerMode) or nameof(MainViewModel.SupportedPowerModes)))
            return;
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(() => OnVmPropertyChanged(sender, e));
            return;
        }

        if (!_applying && IsLoaded && Vm is { } vm && ReferenceEquals(sender, vm))
        {
            if (e.PropertyName == nameof(MainViewModel.SupportedPowerModes))
                UpdateSupportedModeItems();
            byte targetMode = ResolveTargetMode(vm.ActivePowerMode);
            if (targetMode != _mode)
            {
                _loading = true;
                _mode = targetMode;
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
            }
        }
    }

    internal static void ApplyGraphDuties(FanStage[] stages, IReadOnlyList<int> stageIndices, int[] values, bool gpu)
    {
        for (int i = 0; i < stageIndices.Count && i < values.Length; i++)
        {
            var stage = stages[stageIndices[i]];
            stage.SetBoostPercent(gpu, values[i]);
            stage.Normalize();
        }
    }

    private async void FanMode_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying) return;
        SaveDraft();
        UpdateEditor();
        if (_profile.ControlMode == FanControlMode.Custom || Vm is not { } vm) return;

        byte mode = _mode;
        var snapshot = _profile.Copy();
        SetApplying(true);
        try
        {
            await System.Threading.Tasks.Task.Run(() => vm.SaveFanProfile(mode, snapshot));
            _drafts.Remove(mode);
            if (mode == vm.ActivePowerMode) await vm.ApplyFanProfileAsync();
        }
        catch (Exception ex) { ReportFailure(ex); }
        finally { SetApplying(false); }
    }

    private void UpdateEditor()
    {
        if (CurveEditor == null) return;
        bool isCustom = CustomOption.IsChecked == true;
        bool nativeSupported = Vm?.SupportsFirmwareFanCurve(_mode) == true;
        bool curves = (nativeSupported || Curve.UseRpmMode) && (Vm is null || Vm.SupportsFanCurvesFor(_mode, _profile));
        bool sliders = !curves && Vm?.UsesFanSliders(_mode) == true;
        CustomOption.Visibility = curves || sliders ? Visibility.Visible : Visibility.Collapsed;
        ManualBoostEditor.Visibility = isCustom && sliders ? Visibility.Visible : Visibility.Collapsed;
        ManualBoostEditor.IsEnabled = sliders && !_applying;
        bool isNative = nativeSupported && _profile.CustomMethod == CustomFanControlMethod.NativeEc;
        if (CustomContent != null)
            CustomContent.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;
        if (CustomMethodRow != null)
            CustomMethodRow.Visibility = nativeSupported ? Visibility.Visible : Visibility.Collapsed;
        if (FanTabs != null)
            FanTabs.Visibility = isCustom && curves && !isNative ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.Visibility = isCustom && curves && !isNative ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.IsEnabled = isCustom && curves && !isNative && !_applying;
        if (NativeEcEditor != null)
        {
            NativeEcEditor.Visibility = isCustom && isNative ? Visibility.Visible : Visibility.Collapsed;
            NativeEcEditor.IsEnabled = isCustom && isNative && !_applying;
        }
        if (SoftwareCurveSettingsPanel != null)
        {
            SoftwareCurveSettingsPanel.Visibility = curves && !isNative ? Visibility.Visible : Visibility.Collapsed;
            SoftwareCurveSettingsPanel.IsEnabled = curves && !isNative && !_applying;
        }
        bool showFooter = isCustom;
        if (FooterSurface != null)
            FooterSurface.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
        if (FooterPanel != null)
            FooterPanel.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
        UpdateFanSettingsVisibility();
    }

    private void UpdateSupportedModeItems()
    {
        if (ProfileRow == null)
            return;

        string[] items = SupportedModes.Select(ProfileManager.ModeToProfileName).ToArray();
        if (ProfileRow.ItemsSource is string[] current && current.SequenceEqual(items))
            return;

        bool wasLoading = _loading;
        _loading = true;
        try
        {
            ProfileRow.ItemsSource = items;
        }
        finally
        {
            _loading = wasLoading;
        }
    }

    private void UpdateFanSettingsVisibility()
    {
        if (FanSettingsCard == null)
            return;

        bool hasVisibleSettings = CustomMethodRow?.Visibility == Visibility.Visible
            || SoftwareCurveSettingsPanel?.Visibility == Visibility.Visible
            || CoolBoostSwitch?.Visibility == Visibility.Visible;
        FanSettingsCard.Visibility = hasVisibleSettings ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void Profile_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || _applying || !IsLoaded || Vm == null) return;
        if (ProfileRow.SelectedItem is not string selectedName) return;
        byte selectedMode = SupportedModes.FirstOrDefault(m =>
            string.Equals(ProfileManager.ModeToProfileName(m), selectedName, StringComparison.Ordinal));
        if (!SupportedModes.Contains(selectedMode) || selectedMode == _mode) return;
        SaveDraft();
        _mode = selectedMode;
        LoadProfile();
        if (_mode != Vm.PeekPendingOrActiveMode())
        {
            try { await Vm.SetModeCommand.ExecuteAsync(_mode); }
            catch (Exception ex) { AppLogger.Error($"Profile_Changed: {ex}"); }
        }
    }

    private void FanTab_Changed(object sender, RoutedEventArgs e)
    {
        if (Curve == null) return;
        _gpu = FanTabs.SelectedIndex == 1;
        SyncCurve();
        Motion.PlayReveal(Curve);
    }

    private void HysteresisSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        int hyst = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxSoftwareHysteresisCelsius);
        if (HysteresisValueText is not null)
            HysteresisValueText.Text = TemperatureDisplay.Current.FormatDifference(hyst);
    }

    private void HysteresisSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        HysteresisSlider_DraftValueChanged(sender, e);
        int hyst = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxSoftwareHysteresisCelsius);
        _profile.HysteresisCelsius = hyst;
        ApplyGlobalFanSettingsToDrafts();
        SaveDraft();
    }

    private static SoftwareFanResponseMode ClampFanResponseMode(double value)
    {
        int index = Math.Clamp((int)Math.Round(value), 0, 2);
        return (SoftwareFanResponseMode)index;
    }

    private void FanResponseSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        var mode = ClampFanResponseMode(e.NewValue);
        if (FanResponseValueText is not null)
            FanResponseValueText.Text = FormatFanResponseMode(mode);
    }

    private void FanResponseSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        FanResponseSlider_DraftValueChanged(sender, e);
        _profile.SoftwareResponseMode = ClampFanResponseMode(e.NewValue);
        ApplyGlobalFanSettingsToDrafts();
        SaveDraft();
    }

    private async void Reset_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        var factory = ActiveFactoryTable;
        bool sliders = Vm?.UsesFanSliders(_mode) == true;
        if (!sliders && factory is null && _profile.RomCurve is null)
        {
            ShowFactoryCurveUnavailable();
            return;
        }
        // Reset restores Acer factory EC curves for the active power profile / cooling variant,
        // preserving the inactive backend's configuration independently.
        var defaultProfile = FanCurveProfile.CreateDefault(_mode, factory, VerifiedFanCapabilities);
        var updated = _profile.Copy();
        updated.ControlMode = _profile.ControlMode;
        updated.CustomMethod = _profile.CustomMethod;
        if (sliders)
        {
            updated.WmiCpuBoostPercent = updated.WmiGpuBoostPercent = 0;
        }
        else if (updated.CustomMethod == CustomFanControlMethod.NativeEc)
        {
            updated.NativeStages = defaultProfile.NativeStages;
            updated.UnifiedNativePoints = defaultProfile.UnifiedNativePoints;
            updated.NativeLeadInPercent = defaultProfile.NativeLeadInPercent;
            updated.NativeHysteresisCelsius = defaultProfile.NativeHysteresisCelsius;
            updated.NativeTransitionCounter = defaultProfile.NativeTransitionCounter;
            updated.NativeFilterEnabled = defaultProfile.NativeFilterEnabled;
            updated.NativeCustomCpuCeilingRpm = null;
            updated.NativeCustomGpuCeilingRpm = null;
        }
        else
        {
            updated.SoftwareCoolingPoints = updated.RomCurve?.CreateDefaultPoints() ?? defaultProfile.SoftwareCoolingPoints;
            updated.InterpolationMode = defaultProfile.InterpolationMode;
            updated.HysteresisCelsius = defaultProfile.HysteresisCelsius;
            updated.DecreaseDelaySeconds = 0;
            updated.SoftwareResponseMode = defaultProfile.SoftwareResponseMode;
        }
        _drafts[_mode] = updated;
        LoadProfile();
        SetApplying(true);
        try
        {
            var snapshot = updated.Copy();
            if (Vm is { } vm)
            {
                await System.Threading.Tasks.Task.Run(() => vm.SaveFanProfile(_mode, snapshot));
                if (_mode == vm.ActivePowerMode) await vm.ApplyFanProfileAsync();
            }
        }
        catch (Exception ex) { ReportFailure(ex); }
        finally { SetApplying(false); }
    }

    private void ShowFactoryCurveUnavailable()
    {
        OperationError.Text = LocalizationService.Get("Fan_Factory_Curve_Unavailable");
        OperationError.Visibility = Visibility.Visible;
    }

    private void ReportFailure(Exception error)
    {
        AppLogger.Error($"Fan operation failed: {error}");
        OperationError.Text = $"Fan operation failed: {error.Message}";
        OperationError.Visibility = Visibility.Visible;
    }

    private void SetApplying(bool applying)
    {
        if (applying) OperationError.Visibility = Visibility.Collapsed;
        _applying = applying;
        ProfileRow.IsEnabled = AutoOption.IsEnabled = MaxOption.IsEnabled = CustomOption.IsEnabled = !applying;
        FooterPanel.IsEnabled = !applying;
        UpdateEditor();
    }

    private async System.Threading.Tasks.Task SaveAllAsync()
    {
        if (Vm is not { } vm) return;
        SaveDraft();
        var snapshots = _drafts.Select(entry => (entry.Key, Profile: entry.Value.Copy())).ToArray();
        foreach (var (mode, profile) in snapshots)
        {
            if (vm.SupportsFirmwareFanCurve(mode) && profile.ControlMode == FanControlMode.Custom &&
                profile.CustomMethod == CustomFanControlMethod.NativeEc &&
                vm.TryGetFactoryFanTable(mode) is { } factory)
            {
                if (!MainViewModel.TryEncodeFirmwareProfile(profile, factory, out _, out string? validationError))
                    throw new InvalidOperationException($"Firmware fan table validation failed: {validationError}");
            }
        }
        var saveItems = new List<(byte Mode, FanCurveProfile Profile, FactoryFanTable? Factory)>();
        foreach (var entry in snapshots)
            saveItems.Add((entry.Key, entry.Profile, vm.TryGetFactoryFanTable(entry.Key)));
        await System.Threading.Tasks.Task.Run(() =>
        {
                foreach (var (mode, profile, factory) in saveItems)
                    FanCurveStorage.Save(mode, profile, factory);
        });
        _drafts.Clear();
        if (snapshots.Any(entry => entry.Key == vm.ActivePowerMode))
            await vm.ApplyFanProfileAsync();
    }

    private async void Save_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        SetApplying(true);
        try { await SaveAllAsync(); }
        catch (Exception ex) { ReportFailure(ex); }
        finally { SetApplying(false); }
    }

    private void CustomMethod_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying) return;
        _profile.CustomMethod = NativeEcMethodOption?.IsChecked == true
            ? CustomFanControlMethod.NativeEc
            : CustomFanControlMethod.Software;
        if (_profile.CustomMethod == CustomFanControlMethod.NativeEc)
        {
            EnsureNativeAuthoritativeTable();
            SyncNativeStageEditor();
        }
        else
        {
            SyncCurve();
        }
        ApplyGlobalFanSettingsToDrafts();
        SaveDraft();
        UpdateEditor();
    }

    private void UpdateFanTelemetryVisibility(bool reloadOnShow)
    {
        bool active = IsVisible && WindowState != WindowState.Minimized;
        _fanTelemetryRevision++;
        ApplyFanReadings(TelemetrySnapshot.Empty);
        _fanTelemetry.SetVisible(active);
        if (reloadOnShow && active && IsLoaded && Vm != null && !_applying)
        {
            _loading = true;
            UpdateSupportedModeItems();
            _mode = ResolveTargetMode(Vm.ActivePowerMode);
            ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
            _loading = false;
            LoadProfile();
        }
    }

}
