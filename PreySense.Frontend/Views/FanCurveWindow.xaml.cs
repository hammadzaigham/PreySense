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
    private MainViewModel? _subscribedVm;
    private System.Threading.CancellationTokenSource? _calibrationCts;
    private MainViewModel? Vm => DataContext as MainViewModel;

    public FanCurveWindow()
    {
        InitializeComponent();
        HysteresisSlider.Maximum = FanCurveProfile.MaxSoftwareHysteresisCelsius;
        DecreaseDelaySlider.Maximum = FanCurveProfile.MaxSoftwareDecreaseDelaySeconds;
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
        };
        IsVisibleChanged += (_, _) =>
        {
            _fanTelemetryRevision++;
            ApplyFanReadings(TelemetrySnapshot.Empty);
            _fanTelemetry.SetVisible(IsVisible);
            if (IsVisible && IsLoaded && Vm != null && !_applying)
            {
                _loading = true;
                _mode = ResolveTargetMode(Vm.ActivePowerMode);
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
            }
        };
        Closing += (_, _) =>
        {
            _calibrationCts?.Cancel();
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
        };
        Curve.Edited += (_, _) => OnCurveEdited();
        Curve.SelectionChanged += (_, _) => SyncSelectedStage();
        Curve.PointAddRequested += (_, pt) => AddControlPoint(pt.TempC, pt.Value);
        Curve.PointRemoveRequested += (_, index) => RemoveControlPoint(index);
        CompassTableRow.ComboBox.SelectionChanged += CompassReference_Changed;
        UpdateEditor();
        Loaded += async (_, _) =>
        {
            if (Vm is not { } vm) return;
            SetApplying(true);
            _mode = ResolveTargetMode(vm.ActivePowerMode);
            ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
            try
            {
                await vm.EnsureFanCapabilitiesProbedAsync();
                if (!IsLoaded || !ReferenceEquals(Vm, vm)) return;

                _loading = true;
                // Unknown hardware mode still opens an explicitly labelled Balanced editor.
                _mode = ResolveTargetMode(vm.ActivePowerMode);
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
                CoolBoostSwitch.Visibility = vm.IsCoolBoostSupported ? Visibility.Visible : Visibility.Collapsed;
                bool hasCompassPreview = UpdateCompassReference(vm.GetFanReferenceResolution().Identity);
                if (ActiveFactoryTable is null && !hasCompassPreview)
                    ShowFactoryCurveUnavailable();
            }
            finally { SetApplying(false); }
        };
        ProfileRow.AddHandler(ComboBox.SelectionChangedEvent, new SelectionChangedEventHandler(Profile_Changed));
    }

    internal bool UpdateCompassReference(FanReferenceIdentity? identity)
    {
        bool supported = CompassFanReference.Matches(identity);
        CompassReferenceCard.Visibility = supported ? Visibility.Visible : Visibility.Collapsed;
        if (supported && CompassTableRow.ItemsSource is null)
        {
            CompassTableRow.ItemsSource = Enumerable.Range(0, CompassFanReference.Tables.Count).ToArray();
            CompassTableRow.SelectedIndex = 0;
        }
        return supported;
    }

    private void CompassReference_Changed(object sender, RoutedEventArgs e)
    {
        if (CompassReferenceCurve is null || CompassTableRow?.SelectedIndex is not >= 0)
            return;

        var (temperatures, targets, leadIn) = CompassFanReference.GetRisingCurve(
            CompassTableRow.SelectedIndex, gpu: CompassFanTabs.SelectedIndex == 1);
        CompassReferenceCurve.FactoryTemperatures = temperatures;
        CompassReferenceCurve.FactoryRpms = targets;
        CompassReferenceCurve.LeadInFactoryRpm = leadIn;
        CompassReferenceCurve.MaximumRpm = targets.Prepend(leadIn).Max();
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
        NativeActiveStageText.Text = snapshot.NativeFanStage is int stage
            ? LocalizationService.Format("Native_Active_Stage", stage)
            : string.Empty;
    }

    private void SaveDraft()
    {
        _profile.ControlMode = MaxOption.IsChecked == true ? FanControlMode.Max
            : CustomOption.IsChecked == true ? FanControlMode.Custom : FanControlMode.Auto;
        _drafts[_mode] = _profile;
    }

    private void ApplyGlobalFanSettingsToDrafts()
    {
        foreach (var draft in _drafts.Values)
        {
            draft.CustomMethod = _profile.CustomMethod;
            draft.InterpolationMode = _profile.InterpolationMode;
            draft.HysteresisCelsius = _profile.HysteresisCelsius;
            draft.DecreaseDelaySeconds = _profile.DecreaseDelaySeconds;
        }
        if (_profile.ControlMode != FanControlMode.Custom)
        {
            var method = _profile.CustomMethod;
            var interp = _profile.InterpolationMode;
            int hyst = _profile.HysteresisCelsius;
            int delay = _profile.DecreaseDelaySeconds;
            _ = System.Threading.Tasks.Task.Run(() =>
            {
                try
                {
                    PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
                    {
                        cfg.Fans.CustomMethod = (int)method;
                        cfg.Fans.InterpolationMode = (int)interp;
                        cfg.Fans.HysteresisCelsius = hyst;
                        cfg.Fans.DecreaseDelaySeconds = delay;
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
        _profile = fromDraft ? draft! : Vm?.LoadFanProfile(_mode) ?? FanCurveProfile.CreateDefault(_mode, ActiveFactoryTable);
        if (!fromDraft && previousGlobal is not null)
        {
            _profile.CustomMethod = previousGlobal.CustomMethod;
            _profile.InterpolationMode = previousGlobal.InterpolationMode;
            _profile.HysteresisCelsius = previousGlobal.HysteresisCelsius;
            _profile.DecreaseDelaySeconds = previousGlobal.DecreaseDelaySeconds;
        }
        AutoOption.IsChecked = _profile.ControlMode == FanControlMode.Auto;
        MaxOption.IsChecked = _profile.ControlMode == FanControlMode.Max;
        CustomOption.IsChecked = _profile.ControlMode == FanControlMode.Custom;
        bool nativeSupported = Vm?.IsNativeFanTableSupported == true;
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
                HysteresisValueText.Text = $"{hyst}°C";
        }
        if (DecreaseDelaySlider is not null)
        {
            int delay = Math.Clamp(_profile.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
            DecreaseDelaySlider.Value = Math.Clamp(delay, 0, FanCurveProfile.MaxSoftwareDecreaseDelaySeconds);
            if (DecreaseDelayValueText is not null)
                DecreaseDelayValueText.Text = delay == 0 ? LocalizationService.Get("Off") : $"{delay}s";
        }
    }

    private FactoryFanTable? ActiveFactoryTable =>
        Vm?.TryGetFactoryFanTable(_mode);

    private FanHardwareCapabilities? VerifiedFanCapabilities => Vm?.GetVerifiedFanHardwareCapabilities();

    private FanControlAuthority VerifiedFanAuthority =>
        FanControlAuthority.FromCapabilities(VerifiedFanCapabilities);

    private bool UseSoftwareHybridAbsolute =>
        _profile.CustomMethod != CustomFanControlMethod.NativeEc
        && Vm?.IsSoftwareHybridAbsoluteSupported == true;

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

    private int SoftwareGraphTarget(FactoryFanTable? table, int temperature, int cooling, bool gpu) =>
        table is null ? cooling : UseSoftwareHybridAbsolute
            ? table.EstimateAbsoluteTargetRpm(cooling, gpu)
            : table.EstimateTargetRpmAtTemperature(temperature, cooling, gpu);

    private int SoftwareLevelFromGraph(FactoryFanTable? table, int temperature, int target) =>
        table is null ? Math.Clamp(target, 0, 100) : UseSoftwareHybridAbsolute
            ? NativeLevelForTarget(target, table.MaxRpm(_gpu))
            : table.EstimateBoostPercentAtTemperature(temperature, target, _gpu);

    private void SyncCurve()
    {
        int previousIndex = Curve.SelectedIndex;
        var table = ActiveFactoryTable;
        _softwarePoints = _profile.SoftwareCoolingPoints ?? _profile.CreateSoftwareCoolingDraft(table, UseSoftwareHybridAbsolute);
        _temperatureLabels = _softwarePoints.Select(point => SoftwareTemperature(point, _gpu)).ToArray();
        _graphValues = _softwarePoints.Select((point, index) =>
            SoftwareGraphTarget(table, _temperatureLabels[index], point.CoolingPercent, _gpu)).ToArray();
        Curve.UseRpmMode = table is not null;
        Curve.RestrictBelowFactory = false;
        Curve.MinYValue = 0;
        Curve.IsLinearCurve = true;
        if (table is not null)
        {
            int maxRpm = table.MaxRpm(_gpu);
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
        else
        {
            Curve.FactoryTemperatures = [];
            Curve.FactoryRpms = [];
            Curve.LeadInFactoryRpm = null;
            Curve.MaxEditableYValue = 0;
        }
        Curve.RpmEvaluator = table is not null && !UseSoftwareHybridAbsolute
            ? temperature => table.EstimateTargetRpmAtTemperature(temperature,
                FanCurveFollower.EvaluateCoolingDemandAtTemperature(_softwarePoints, temperature, _gpu), _gpu)
            : null;
        CurveLegendRow.Visibility = table is not null ? Visibility.Visible : Visibility.Collapsed;
        LegacyCoolingNote.Visibility = _profile.SoftwareCoolingPoints is null ? Visibility.Visible : Visibility.Collapsed;
        Curve.Temperatures = _temperatureLabels;
        Curve.Values = _graphValues;
        Curve.BoostValues = _softwarePoints.Select(point => point.CoolingPercent).ToArray();
        Curve.LeadInDuty = table is not null && !UseSoftwareHybridAbsolute
            ? table.FactoryTargetRpm(0, _gpu)
            : 0;
        Curve.SelectedIndex = previousIndex >= 0 && previousIndex < _softwarePoints.Count
            ? previousIndex : (_softwarePoints.Count > 0 ? 0 : -1);
        Curve.InvalidateVisual();
        SyncSelectedStage();
    }

    private void OnCurveEdited()
    {
        int index = Curve.SelectedIndex;
        if (_loading || _applying || CustomOption.IsChecked != true || index < 0 || index >= _softwarePoints.Count) return;
        var point = _softwarePoints[index];
        int previousTemperature = SoftwareTemperature(point, _gpu);
        int temperature = _temperatureLabels[index];
        var table = ActiveFactoryTable;
        int previousTarget = SoftwareGraphTarget(table, previousTemperature, point.CoolingPercent, _gpu);
        int nextLevel = index > 0 && _graphValues[index] != previousTarget
            ? SoftwareLevelFromGraph(table, temperature, _graphValues[index]) : point.CoolingPercent;
        if (temperature == previousTemperature && nextLevel == point.CoolingPercent) return;
        SetSoftwareTemperature(point, _gpu, temperature);
        point.CoolingPercent = nextLevel;
        FinishSoftwareEdit();
    }

    private void AddControlPoint(int requestedTempC, int requestedValue)
    {
        if (_loading || _applying || CustomOption.IsChecked != true ||
            _softwarePoints.Count == 0 || _softwarePoints.Count >= FanCurveProfile.MaxSoftwareControlPointsPerFan)
            return;
        int temperature = Math.Clamp(requestedTempC, WpfFanCurveControl.MinEditableCelsius, WpfFanCurveControl.MaxEditableCelsius);
        int index = _softwarePoints.FindIndex(point => SoftwareTemperature(point, _gpu) >= temperature);
        if (index == 0 || index >= 0 && SoftwareTemperature(_softwarePoints[index], _gpu) == temperature) return;
        if (index < 0) index = _softwarePoints.Count;
        var before = _softwarePoints[index - 1];
        var after = index < _softwarePoints.Count ? _softwarePoints[index] : null;
        int otherLeft = SoftwareTemperature(before, !_gpu);
        int otherRight = after is null ? WpfFanCurveControl.MaxEditableCelsius + 1 : SoftwareTemperature(after, !_gpu);
        int otherMaximum = Math.Min(WpfFanCurveControl.MaxEditableCelsius, otherRight - 1);
        if (otherMaximum <= otherLeft) return;
        int left = SoftwareTemperature(before, _gpu);
        int right = after is null ? WpfFanCurveControl.MaxEditableCelsius + 1 : SoftwareTemperature(after, _gpu);
        int other = Math.Clamp(Interpolate(otherLeft, otherRight, (temperature - left) / (double)(right - left)),
            otherLeft + 1, otherMaximum);
        _softwarePoints.Insert(index, new SoftwareCoolingPoint
        {
            CpuTempC = _gpu ? other : temperature,
            GpuTempC = _gpu ? temperature : other,
            CoolingPercent = SoftwareLevelFromGraph(ActiveFactoryTable, temperature, requestedValue)
        });
        FinishSoftwareEdit();
        Curve.SelectedIndex = index;
    }

    private void RemoveControlPoint(int index)
    {
        if (_loading || _applying || CustomOption.IsChecked != true || index <= 0 || index >= _softwarePoints.Count) return;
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

    private void RemovePoint_Click(object sender, RoutedEventArgs e) => RemoveControlPoint(Curve.SelectedIndex);

    private void SyncSelectedStage()
    {
        if (_loading || Curve.SelectedIndex < 0 || Curve.SelectedIndex >= _softwarePoints.Count)
        {
            UpdateEditor();
            return;
        }
        int index = Curve.SelectedIndex;
        var point = _softwarePoints[index];
        _loading = true;
        SetSoftwareTriggerField(RowTemp, false);
        SetSoftwareTriggerField(SoftwareGpuTemperatureRow, true);
        RowDuty.IsValueEnabled = index > 0;
        RowDuty.Value = point.CoolingPercent;
        RowDuty.Title = LocalizationService.Get(UseSoftwareHybridAbsolute ? "Cooling_Level" : "Cooling_Boost");
        var table = ActiveFactoryTable;
        SoftwareTargetReadings.Text = table is null ? string.Empty : LocalizationService.Format(
            UseSoftwareHybridAbsolute ? "Fan_Targets_Format" : "Fan_Estimated_Targets_Format",
            SoftwareGraphTarget(table, point.CpuTempC, point.CoolingPercent, false),
            SoftwareGraphTarget(table, point.GpuTempC, point.CoolingPercent, true));
        _loading = false;
        UpdateEditor();

        void SetSoftwareTriggerField(SettingValueRow row, bool gpu)
        {
            var temperatures = _softwarePoints.Select(item => SoftwareTemperature(item, gpu)).ToArray();
            (row.Minimum, row.Maximum) = WpfFanCurveControl.TemperatureBounds(temperatures, index);
            row.Value = temperatures[index];
        }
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

    private void StageField_Committed(object? sender, EventArgs e)
    {
        if (_loading || CustomOption.IsChecked != true) return;
        int index = Curve.SelectedIndex;
        if (index < 0 || index >= _softwarePoints.Count) return;
        var point = _softwarePoints[index];
        if (sender is SettingValueRow row && (ReferenceEquals(row, RowTemp) || ReferenceEquals(row, SoftwareGpuTemperatureRow)))
        {
            bool gpu = ReferenceEquals(row, SoftwareGpuTemperatureRow);
            int temperature = (int)Math.Round(row.Value);
            if (temperature == SoftwareTemperature(point, gpu)) return;
            SetSoftwareTemperature(point, gpu, temperature);
        }
        else if (ReferenceEquals(sender, RowDuty) && index > 0)
        {
            int level = (int)Math.Round(RowDuty.Value);
            if (level == point.CoolingPercent) return;
            point.CoolingPercent = level;
        }
        else return;
        FinishSoftwareEdit();
    }

    private async void FanMode_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying) return;
        SaveDraft();
        UpdateEditor();
        SyncSelectedStage();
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
        bool nativeSupported = Vm?.IsNativeFanTableSupported == true;
        bool isNative = nativeSupported && _profile.CustomMethod == CustomFanControlMethod.NativeEc;
        if (CustomContent != null)
            CustomContent.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;
        if (CustomMethodRow != null)
            CustomMethodRow.Visibility = nativeSupported ? Visibility.Visible : Visibility.Collapsed;
        if (FanTabs != null)
            FanTabs.Visibility = isCustom && !isNative ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.Visibility = isCustom && !isNative ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.IsEnabled = isCustom && !isNative && !_applying;
        if (NativeEcEditor != null)
        {
            NativeEcEditor.Visibility = isCustom && isNative ? Visibility.Visible : Visibility.Collapsed;
            NativeEcEditor.IsEnabled = isCustom && isNative && !_applying;
        }
        if (SoftwareCurveSettingsPanel != null)
        {
            SoftwareCurveSettingsPanel.Visibility = !isNative ? Visibility.Visible : Visibility.Collapsed;
            SoftwareCurveSettingsPanel.IsEnabled = !isNative && !_applying;
        }
        if (RemovePointButton != null)
            RemovePointButton.IsEnabled = isCustom && !isNative && !_applying && Curve.SelectedIndex > 0 && _softwarePoints.Count > 1;
        if (MeasureFanRpmGrid != null)
        {
            bool hasVerified = Vm?.GetFanReferenceResolution().HasVerifiedReference == true;
            MeasureFanRpmGrid.Visibility = hasVerified ? Visibility.Collapsed : Visibility.Visible;
        }
        bool showFooter = isCustom;
        if (FooterSurface != null)
            FooterSurface.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
        if (FooterPanel != null)
            FooterPanel.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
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
            HysteresisValueText.Text = $"{hyst}°C";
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

    private void DecreaseDelaySlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        int delay = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxSoftwareDecreaseDelaySeconds);
        if (DecreaseDelayValueText is not null)
            DecreaseDelayValueText.Text = delay == 0 ? LocalizationService.Get("Off") : $"{delay}s";
    }

    private void DecreaseDelaySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying) return;
        DecreaseDelaySlider_DraftValueChanged(sender, e);
        int delay = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxSoftwareDecreaseDelaySeconds);
        _profile.DecreaseDelaySeconds = delay;
        ApplyGlobalFanSettingsToDrafts();
        SaveDraft();
    }

    private async void Reset_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        if (ActiveFactoryTable is not { } factory)
        {
            ShowFactoryCurveUnavailable();
            return;
        }
        // Reset restores Acer factory EC curves for the active power profile / cooling variant,
        // preserving the inactive backend's configuration independently.
        var defaultProfile = FanCurveProfile.CreateDefault(_mode, factory);
        var updated = _profile.Copy();
        updated.ControlMode = _profile.ControlMode;
        updated.CustomMethod = _profile.CustomMethod;
        if (updated.CustomMethod == CustomFanControlMethod.NativeEc)
        {
            updated.NativeStages = defaultProfile.NativeStages;
            updated.UnifiedNativePoints = defaultProfile.UnifiedNativePoints;
            updated.NativeLeadInPercent = defaultProfile.NativeLeadInPercent;
            updated.NativeHysteresisCelsius = defaultProfile.NativeHysteresisCelsius;
            updated.NativeTransitionCounter = defaultProfile.NativeTransitionCounter;
            updated.NativeFilterEnabled = defaultProfile.NativeFilterEnabled;
        }
        else
        {
            updated.SoftwareCoolingPoints = defaultProfile.SoftwareCoolingPoints;
            updated.CpuPoints = defaultProfile.CpuPoints;
            updated.GpuPoints = defaultProfile.GpuPoints;
            updated.LeadInCpuBoostPercent = defaultProfile.LeadInCpuBoostPercent;
            updated.LeadInGpuBoostPercent = defaultProfile.LeadInGpuBoostPercent;
            updated.InterpolationMode = defaultProfile.InterpolationMode;
            updated.HysteresisCelsius = defaultProfile.HysteresisCelsius;
            updated.DecreaseDelaySeconds = defaultProfile.DecreaseDelaySeconds;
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
            if (profile.ControlMode == FanControlMode.Custom &&
                profile.CustomMethod == CustomFanControlMethod.NativeEc &&
                vm.TryGetFactoryFanTable(mode) is { } factory &&
                !NativeEcFanTableController.TryEncodeNativeStages(profile.NativeStages, factory, out _, out string? validationError))
            {
                throw new InvalidOperationException($"Firmware fan table validation failed: {validationError}");
            }
        }
        await System.Threading.Tasks.Task.Run(() =>
        {
                foreach (var (mode, profile) in snapshots)
                    FanCurveStorage.Save(mode, profile);
        });
        _drafts.Clear();
        if (snapshots.Any(entry => entry.Key == vm.ActivePowerMode))
            await vm.ApplyFanProfileAsync();
    }

    private async void Save_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        if (_profile.CustomMethod == CustomFanControlMethod.NativeEc)
            CommitNativeFields();
        else
        {
            RowTemp.CommitText();
            SoftwareGpuTemperatureRow.CommitText();
            RowDuty.CommitText();
        }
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

    private async void MeasureFanRpm_Click(object sender, RoutedEventArgs e)
    {
        if (Vm is not { } vm) return;
        if (_calibrationCts is not null)
        {
            _calibrationCts.Cancel();
            return;
        }

        _calibrationCts = new System.Threading.CancellationTokenSource();
        MeasureFanRpmButton.Content = LocalizationService.Get("Cancel");
        try
        {
            var result = await vm.MeasureFanMaxRpmAsync(_calibrationCts.Token);
            if (result.Success)
                SyncCurve();
        }
        finally
        {
            _calibrationCts.Dispose();
            _calibrationCts = null;
            MeasureFanRpmButton.Content = LocalizationService.Get("Measure_Fan_RPM");
        }
    }

}
