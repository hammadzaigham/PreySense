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
    private readonly List<int> _visibleStageIndices = new();
    private int[] _graphValues = Array.Empty<int>();
    private int[] _graphBoosts = Array.Empty<int>();
    private int[] _temperatureLabels = Array.Empty<int>();
    private int _leadInValue;
    private byte _mode = 1;
    private bool _gpu, _loading, _applying;
    private FanCurveProfile _profile = new();
    private MainViewModel? _subscribedVm;
    private System.Threading.CancellationTokenSource? _calibrationCts;
    private MainViewModel? Vm => DataContext as MainViewModel;

    public FanCurveWindow()
    {
        InitializeComponent();
        NativeFilterSwitch.InnerSwitch.Click += NativeFilterSwitch_Changed;
        NativeImmediateSwitch.InnerSwitch.Click += NativeImmediateSwitch_Changed;
        NativeGlobalImmediateSwitch.InnerSwitch.Click += NativeGlobalImmediateSwitch_Changed;
        NativeGlobalFilterSwitch.InnerSwitch.Click += NativeGlobalFilterSwitch_Changed;
        NativeUnifiedCurve.Edited += (_, _) => OnNativeUnifiedCurveEdited();
        NativeUnifiedCurve.SelectionChanged += (_, _) => SyncNativeUnifiedSelection();
        NativeUnifiedCurve.PointAddRequested += (_, pt) => AddNativeUnifiedPoint(pt.TempC, pt.Value);
        NativeUnifiedCurve.PointRemoveRequested += (_, index) => RemoveNativeUnifiedPoint(index);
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
                _drafts.Clear();
                _loading = true;
                _mode = ResolveTargetMode(Vm.ActivePowerMode);
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
                if (!Dispatcher.HasShutdownStarted) { UpdateRpmEstimate(); }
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
        UpdateEditor();
        Loaded += async (_, _) =>
        {
            if (Vm == null) return;
            _loading = true;
            // Unknown hardware mode still opens an explicitly labelled Balanced editor.
            _mode = ResolveTargetMode(Vm.ActivePowerMode);
            ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
            _loading = false;
            LoadProfile();
            if (!Dispatcher.HasShutdownStarted) { UpdateRpmEstimate(); }

            await Vm.EnsureFanCapabilitiesProbedAsync();
            if (IsLoaded && Vm is { } vm)
            {
                CoolBoostSwitch.Visibility = vm.IsCoolBoostSupported ? Visibility.Visible : Visibility.Collapsed;
                SyncCurve();
                UpdateManualSliderLabels(Math.Clamp((int)Math.Round(ManualDutySlider?.Value ?? 0), 0, 100));
            }
        };
        ProfileRow.AddHandler(ComboBox.SelectionChangedEvent, new SelectionChangedEventHandler(Profile_Changed));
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
    }

    private void SaveDraft()
    {
        _profile.ControlMode = MaxOption.IsChecked == true ? FanControlMode.Max
            : CustomOption.IsChecked == true ? FanControlMode.Custom : FanControlMode.Auto;
        _profile.UseSlider = Vm?.FanCustomUseSlider ?? _profile.UseSlider;
        _drafts[_mode] = _profile;
    }

    private void LoadProfile()
    {
        _loading = true;
        _profile = _drafts.TryGetValue(_mode, out var draft) ? draft : Vm?.LoadFanProfile(_mode) ?? FanCurveProfile.CreateDefault(_mode, ActiveFactoryTable);
        AutoOption.IsChecked = _profile.ControlMode == FanControlMode.Auto;
        MaxOption.IsChecked = _profile.ControlMode == FanControlMode.Max;
        CustomOption.IsChecked = _profile.ControlMode == FanControlMode.Custom;
        bool nativeSupported = Vm?.IsNativeFanTableSupported == true;
        bool isNative = nativeSupported && _profile.CustomMethod == CustomFanControlMethod.NativeEc;
        if (SoftwareMethodOption is not null) SoftwareMethodOption.IsChecked = !isNative;
        if (NativeEcMethodOption is not null) NativeEcMethodOption.IsChecked = isNative;
        _profile.NativeStages ??= FanCurveProfile.CreateDefaultNativeStages(ActiveFactoryTable);
        _profile.UnifiedNativePoints ??= FanCurveProfile.CreateDefaultUnifiedNativePoints(ActiveFactoryTable);
        Curve.SelectedIndex = _profile.GetPoints(_gpu).Count > 0 ? 0 : -1;
        NativeUnifiedCurve.SelectedIndex = _profile.UnifiedNativePoints.Count > 0 ? 0 : -1;
        SyncManualSlider();
        SyncSoftwareCurveSettings();
        SyncNativeUnifiedEditor();
        SyncNativeStageEditor();
        _loading = false;
        UpdateEditor();
        SyncCurve();
    }

    private void SyncSoftwareCurveSettings()
    {
        if (InterpolationCombo is not null)
            InterpolationCombo.SelectedIndex = _profile.InterpolationMode == FanCurveInterpolationMode.Stepped ? 1 : 0;
        if (HysteresisSlider is not null)
        {
            int hyst = Math.Clamp(_profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
            HysteresisSlider.Value = hyst;
            if (HysteresisValueText is not null)
                HysteresisValueText.Text = $"{hyst}°C";
        }
        if (DecreaseDelaySlider is not null)
        {
            int delay = Math.Clamp(_profile.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
            DecreaseDelaySlider.Value = delay;
            if (DecreaseDelayValueText is not null)
                DecreaseDelayValueText.Text = delay == 0 ? LocalizationService.Get("Off") : $"{delay}s";
        }
    }

    private FactoryFanTable? ActiveFactoryTable =>
        Vm?.TryGetFactoryFanTable(_mode);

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

    private void RebuildVisibleStages()
    {
        var points = _profile.GetPoints(_gpu);
        _visibleStageIndices.Clear();
        _temperatureLabels = new int[points.Count];
        _graphBoosts = new int[points.Count];
        for (int i = 0; i < points.Count; i++)
        {
            _visibleStageIndices.Add(i);
            _temperatureLabels[i] = Math.Clamp(points[i].TempC, WpfFanCurveControl.MinCelsius, WpfFanCurveControl.MaxCelsius);
            _graphBoosts[i] = Math.Clamp(points[i].BoostPercent, 0, 100);
        }

        if (ActiveFactoryTable is { } table)
        {
            _graphValues = new int[points.Count];
            for (int i = 0; i < points.Count; i++)
                _graphValues[i] = table.EstimateTargetRpmAtTemperature(_temperatureLabels[i], _graphBoosts[i], _gpu);
            _leadInValue = table.FactoryTargetRpm(0, _gpu);
        }
        else
        {
            _graphValues = (int[])_graphBoosts.Clone();
            _leadInValue = 0;
        }
    }

    private void SyncCurve()
    {
        int previousIndex = Curve.SelectedIndex;
        RebuildVisibleStages();
        var table = ActiveFactoryTable;
        bool useRpm = table is not null;
        Curve.UseRpmMode = useRpm;
        Curve.IsLinearCurve = _profile.InterpolationMode == FanCurveInterpolationMode.Linear;
        if (CurveLegendRow is not null)
            CurveLegendRow.Visibility = useRpm ? Visibility.Visible : Visibility.Collapsed;

        if (table is not null)
        {
            Curve.MaximumRpm = table.MaxRpm(_gpu);
            int lastFactory = table.LastNormalStageIndex();
            var fTemps = new List<int>();
            var fRpms = new List<int>();
            for (int i = 1; i <= lastFactory; i++)
            {
                int rise = _gpu ? table.Stages[i - 1].GpuRiseC : table.Stages[i - 1].CpuRiseC;
                if (rise >= FactoryFanReference.DisabledTransitionCelsius) break;
                fTemps.Add(Math.Clamp(rise, WpfFanCurveControl.MinCelsius, WpfFanCurveControl.MaxCelsius));
                fRpms.Add(table.FactoryTargetRpm(i, _gpu));
            }
            Curve.LeadInFactoryRpm = table.FactoryTargetRpm(0, _gpu);
            Curve.FactoryTemperatures = fTemps.ToArray();
            Curve.FactoryRpms = fRpms.ToArray();
            var profileSnapshot = _profile;
            bool isGpu = _gpu;
            Curve.RpmEvaluator = t => FanCurveFollower.EvaluateTargetRpmAtTemperature(profileSnapshot, t, isGpu, table);
        }
        else
        {
            Curve.FactoryTemperatures = Array.Empty<int>();
            Curve.FactoryRpms = Array.Empty<int>();
            Curve.LeadInFactoryRpm = null;
            Curve.RpmEvaluator = null;
        }

        Curve.Temperatures = _temperatureLabels;
        Curve.Values = _graphValues;
        Curve.BoostValues = _graphBoosts;
        Curve.LeadInDuty = _leadInValue;
        Curve.SelectedIndex = previousIndex >= 0 && previousIndex < _temperatureLabels.Length
            ? previousIndex
            : (_temperatureLabels.Length > 0 ? 0 : -1);
        Curve.InvalidateVisual();
        SyncSelectedStage();
    }

    private void OnCurveEdited()
    {
        if (_loading || CustomOption.IsChecked != true || Curve.SelectedIndex < 0) return;
        int visible = Curve.SelectedIndex;
        if (visible < 0 || visible >= _temperatureLabels.Length) return;

        WpfFanCurveControl.SetTemperature(_temperatureLabels, visible, _temperatureLabels[visible]);
        ApplyGraphValuesToPoints();
        SyncSelectedStage();
        SaveDraft();
    }

    private void ApplyGraphValuesToPoints()
    {
        int[] boosts = new int[_graphValues.Length];
        if (ActiveFactoryTable is { } table)
        {
            for (int i = 0; i < _graphValues.Length && i < _temperatureLabels.Length; i++)
                boosts[i] = table.EstimateBoostPercentAtTemperature(_temperatureLabels[i], _graphValues[i], _gpu);
        }
        else
        {
            for (int i = 0; i < _graphValues.Length; i++)
                boosts[i] = Math.Clamp(_graphValues[i], 0, 100);
        }

        _graphBoosts = boosts;
        Curve.BoostValues = _graphBoosts;
        var updated = new List<FanControlPoint>(_temperatureLabels.Length);
        for (int i = 0; i < _temperatureLabels.Length && i < boosts.Length; i++)
            updated.Add(new FanControlPoint { TempC = _temperatureLabels[i], BoostPercent = boosts[i] });
        _profile.SetPoints(_gpu, updated);
    }

    private void AddControlPoint(int requestedTempC, int requestedValue)
    {
        if (_loading || _applying || CustomOption.IsChecked != true) return;
        var current = _profile.GetPoints(_gpu).ToList();
        if (current.Count >= FanCurveProfile.MaxControlPointsPerFan) return;

        int tempC = Math.Clamp(requestedTempC, WpfFanCurveControl.MinCelsius, WpfFanCurveControl.MaxCelsius);
        if (current.Any(p => p.TempC == tempC))
        {
            int? free = Enumerable.Range(1, 10)
                .SelectMany(offset => new[] { tempC + offset, tempC - offset })
                .FirstOrDefault(t => t >= WpfFanCurveControl.MinCelsius && t <= WpfFanCurveControl.MaxCelsius && current.All(p => p.TempC != t));
            if (free is null or 0) return;
            tempC = free.Value;
        }

        int boost = ActiveFactoryTable is { } table
            ? table.EstimateBoostPercentAtTemperature(tempC, requestedValue, _gpu)
            : Math.Clamp(requestedValue, 0, 100);

        current.Add(new FanControlPoint { TempC = tempC, BoostPercent = boost });
        _profile.SetPoints(_gpu, current);
        int newIndex = _profile.GetPoints(_gpu).ToList().FindIndex(p => p.TempC == tempC);
        Curve.SelectedIndex = newIndex;
        SyncCurve();
        SaveDraft();
    }

    private void RemoveControlPoint(int index)
    {
        if (_loading || _applying || CustomOption.IsChecked != true) return;
        var current = _profile.GetPoints(_gpu).ToList();
        if (current.Count <= 1 || index < 0 || index >= current.Count) return;

        current.RemoveAt(index);
        _profile.SetPoints(_gpu, current);
        Curve.SelectedIndex = Math.Min(index, current.Count - 1);
        SyncCurve();
        SaveDraft();
    }

    private void RemovePoint_Click(object sender, RoutedEventArgs e)
    {
        RemoveControlPoint(Curve.SelectedIndex);
    }

    private void SyncSelectedStage()
    {
        var table = ActiveFactoryTable;
        var points = _profile.GetPoints(_gpu);
        int visible = Curve.SelectedIndex;
        bool hasSelection = visible >= 0 && visible < points.Count;
        if (RemovePointButton is not null)
            RemovePointButton.IsEnabled = CustomOption.IsChecked == true && hasSelection && points.Count > 1 && !_applying;

        if (!hasSelection)
        {
            _loading = true;
            RowTemp.IsEnabled = false;
            RowDuty.IsEnabled = false;
            RowTemp.Title = Services.LocalizationService.Get("Temp");
            RowDuty.Title = table is not null
                ? LocalizationService.Get("Target_RPM")
                : LocalizationService.Format("N_0_Fan_Boost", _gpu ? "GPU" : "CPU");
            RowDuty.Unit = table is not null ? "RPM" : "%";
            if (points.Count > 0)
            {
                int firstTemp = _temperatureLabels.Length > 0 ? _temperatureLabels[0] : points[0].TempC;
                RowTemp.Minimum = firstTemp;
                RowTemp.Maximum = firstTemp;
                RowTemp.Value = firstTemp;
                if (table is not null)
                {
                    var (fRpm, mRpm) = table.GetSelectableRpmRange(firstTemp, _gpu);
                    int tRpm = _graphValues.Length > 0 ? _graphValues[0] : table.EstimateTargetRpmAtTemperature(firstTemp, points[0].BoostPercent, _gpu);
                    RowDuty.Minimum = fRpm;
                    RowDuty.Maximum = mRpm;
                    RowDuty.Value = Math.Clamp(tRpm, fRpm, mRpm);
                }
                else
                {
                    RowDuty.Minimum = 0;
                    RowDuty.Maximum = 100;
                    RowDuty.Value = points[0].BoostPercent;
                }
            }
            UpdateRpmEstimate();
            _loading = false;
            return;
        }

        var point = points[visible];
        bool isCustom = CustomOption.IsChecked == true;
        _loading = true;
        RowTemp.IsEnabled = isCustom;
        RowDuty.IsEnabled = isCustom;
        string fan = _gpu ? "GPU" : "CPU";
        int celsius = visible < _temperatureLabels.Length
            ? _temperatureLabels[visible]
            : point.TempC;
        RowTemp.Title = $"{fan} Temp";
        var (minTemp, maxTemp) = WpfFanCurveControl.TemperatureBounds(_temperatureLabels, visible);
        RowTemp.Minimum = minTemp;
        RowTemp.Maximum = maxTemp;
        RowTemp.Value = celsius;

        if (table is not null)
        {
            var (factoryRpm, maxRpm) = table.GetSelectableRpmRange(celsius, _gpu);
            int targetRpm = visible < _graphValues.Length
                ? _graphValues[visible]
                : table.EstimateTargetRpmAtTemperature(celsius, point.BoostPercent, _gpu);
            RowDuty.Title = LocalizationService.Get("Target_RPM");
            RowDuty.Unit = "RPM";
            RowDuty.Minimum = factoryRpm;
            RowDuty.Maximum = maxRpm;
            RowDuty.Value = Math.Clamp(targetRpm, factoryRpm, maxRpm);
        }
        else
        {
            RowDuty.Title = LocalizationService.Format("N_0_Fan_Boost", _gpu ? "GPU" : "CPU");
            RowDuty.Unit = "%";
            RowDuty.Minimum = 0;
            RowDuty.Maximum = 100;
            RowDuty.Value = point.BoostPercent;
        }

        UpdateRpmEstimate();
        _loading = false;
        UpdateEditor();
    }

    private void OnVmPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MainViewModel.FanCustomUseSlider))
        {
            UpdateEditor();
        }
        else if (e.PropertyName is nameof(MainViewModel.ActivePowerMode) or nameof(MainViewModel.SupportedPowerModes) && IsLoaded && Vm is { } vm)
        {
            byte targetMode = ResolveTargetMode(vm.ActivePowerMode);
            if (targetMode != _mode)
            {
                _loading = true;
                _mode = targetMode;
                ProfileRow.SelectedItem = ProfileManager.ModeToProfileName(_mode);
                _loading = false;
                LoadProfile();
                if (!Dispatcher.HasShutdownStarted) { UpdateRpmEstimate(); }
            }
        }
    }

    private void UpdateRpmEstimate()
    {
        if (EstimatedRpmRow is null || EstimatedRpmLabel is null)
            return;

        if (ActiveFactoryTable is not { } table)
        {
            EstimatedRpmRow.Visibility = Visibility.Collapsed;
            EstimatedRpmReading.Text = "—";
            return;
        }

        EstimatedRpmRow.Visibility = Visibility.Visible;
        int visible = Curve.SelectedIndex;
        if (!SupportedModes.Contains(_mode) || visible < 0 || visible >= _temperatureLabels.Length)
        {
            EstimatedRpmLabel.Text = LocalizationService.Get("Estimated_RPM");
            EstimatedRpmReading.Text = "—";
            return;
        }

        int celsius = _temperatureLabels[visible];
        var (factoryRpm, _) = table.GetSelectableRpmRange(celsius, _gpu);
        EstimatedRpmLabel.Text = LocalizationService.Format("Factory_Reference_At_N_0", celsius);
        EstimatedRpmReading.Text = $"{factoryRpm:N0}";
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
        int visible = Curve.SelectedIndex;
        if (visible < 0 || visible >= _temperatureLabels.Length) return;

        if (ReferenceEquals(sender, RowTemp))
        {
            WpfFanCurveControl.SetTemperature(_temperatureLabels, visible, (int)Math.Round(RowTemp.Value));
            ApplyGraphValuesToPoints();
        }
        else if (ReferenceEquals(sender, RowDuty))
        {
            Curve.SetPointValue(visible, (int)Math.Round(RowDuty.Value));
            ApplyGraphValuesToPoints();
        }
        SyncCurve();
        SaveDraft();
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
        bool isNative = isCustom && nativeSupported && _profile.CustomMethod == CustomFanControlMethod.NativeEc;
        bool useSlider = !isNative && (Vm?.FanCustomUseSlider ?? _profile.UseSlider);
        if (CustomContent != null)
            CustomContent.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;
        if (CustomMethodTabs != null)
            CustomMethodTabs.Visibility = isCustom && nativeSupported ? Visibility.Visible : Visibility.Collapsed;
        if (FanTabs != null)
            FanTabs.Visibility = isCustom && !isNative ? Visibility.Visible : Visibility.Collapsed;
        if (CustomFanModeRow != null)
            CustomFanModeRow.Visibility = isNative ? Visibility.Collapsed : Visibility.Visible;
        if (SliderEditor != null)
        {
            SliderEditor.Visibility = isCustom && !isNative && useSlider ? Visibility.Visible : Visibility.Collapsed;
            SliderEditor.IsEnabled = isCustom && !isNative && useSlider && !_applying;
        }
        CurveEditor.Visibility = isCustom && !isNative && !useSlider ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.IsEnabled = isCustom && !isNative && !useSlider && !_applying;
        if (NativeEcEditor != null)
        {
            NativeEcEditor.Visibility = isNative ? Visibility.Visible : Visibility.Collapsed;
            NativeEcEditor.IsEnabled = isNative && !_applying;
        }
        if (SoftwareCurveSettingsPanel != null)
        {
            SoftwareCurveSettingsPanel.Visibility = isCustom && !isNative && !useSlider ? Visibility.Visible : Visibility.Collapsed;
            SoftwareCurveSettingsPanel.IsEnabled = isCustom && !isNative && !useSlider && !_applying;
        }
        if (RemovePointButton != null)
            RemovePointButton.IsEnabled = isCustom && !isNative && !useSlider && !_applying && Curve.SelectedIndex >= 0 && _profile.GetPoints(_gpu).Count > 1;
        if (MeasureFanRpmGrid != null)
        {
            bool hasVerified = Vm?.GetFanReferenceResolution().HasVerifiedReference == true;
            MeasureFanRpmGrid.Visibility = hasVerified ? Visibility.Collapsed : Visibility.Visible;
        }
        bool showFooter = isCustom && (isNative || !useSlider);
        if (FooterSurface != null)
            FooterSurface.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
        if (FooterPanel != null)
            FooterPanel.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;
    }

    private void SyncManualSlider()
    {
        if (ManualDutySlider == null) return;
        int boost = Math.Clamp(_gpu ? _profile.ManualGpuBoostPercent : _profile.ManualCpuBoostPercent, 0, 100);
        ManualDutySlider.Value = boost;
        UpdateManualSliderLabels(boost);
    }

    private void UpdateManualSliderLabels(int boost)
    {
        if (ManualSliderPercentText != null)
            ManualSliderPercentText.Text = $"{boost}%";
        if (ManualEstimatedRpmRow != null && ManualEstimatedRpmReading != null)
        {
            var resolved = Vm?.GetFanReferenceResolution();
            if (resolved?.HasVerifiedReference == true)
            {
                ManualEstimatedRpmRow.Visibility = Visibility.Visible;
                var est = resolved.EstimateRange(_mode, boost, _gpu);
                ManualEstimatedRpmReading.Text = est.MinimumRpm == est.MaximumRpm
                    ? $"{est.MinimumRpm:N0}"
                    : $"{est.MinimumRpm:N0}–{est.MaximumRpm:N0}";
            }
            else
            {
                ManualEstimatedRpmRow.Visibility = Visibility.Collapsed;
                ManualEstimatedRpmReading.Text = "—";
            }
        }
    }

    private void ManualSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int boost = Math.Clamp((int)Math.Round(e.NewValue), 0, 100);
        UpdateManualSliderLabels(boost);
    }

    private async void ManualSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int boost = Math.Clamp((int)Math.Round(e.NewValue), 0, 100);
        UpdateManualSliderLabels(boost);
        if (_loading || _applying || CustomOption.IsChecked != true || Vm?.FanCustomUseSlider != true) return;
        if (_gpu) _profile.ManualGpuBoostPercent = boost;
        else _profile.ManualCpuBoostPercent = boost;
        SaveDraft();
        byte mode = _mode;
        var draft = _profile;
        var snapshot = draft.Copy();
        try
        {
            await Vm.ApplyManualFanDutyAsync(mode, snapshot);
            if (_drafts.TryGetValue(mode, out var current) && ReferenceEquals(current, draft)
                && current.ControlMode == snapshot.ControlMode && current.UseSlider == snapshot.UseSlider
                && current.ManualCpuBoostPercent == snapshot.ManualCpuBoostPercent
                && current.ManualGpuBoostPercent == snapshot.ManualGpuBoostPercent)
                _drafts.Remove(mode);
        }
        catch (Exception ex) { ReportFailure(ex); }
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
        Curve.SelectedIndex = _profile.GetPoints(_gpu).Count > 0 ? 0 : -1;
        _loading = true;
        SyncManualSlider();
        _loading = false;
        SyncCurve();
        if (_profile.NativeStages is { } stages)
            UpdateNativePreviewGraph(stages);
        Motion.PlayReveal(Curve);
    }

    private void InterpolationCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || _applying || InterpolationCombo is null) return;
        _profile.InterpolationMode = InterpolationCombo.SelectedIndex == 1
            ? FanCurveInterpolationMode.Stepped
            : FanCurveInterpolationMode.Linear;
        Curve.IsLinearCurve = _profile.InterpolationMode == FanCurveInterpolationMode.Linear;
        Curve.InvalidateVisual();
        SaveDraft();
    }

    private void HysteresisSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int hyst = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxHysteresisCelsius);
        if (HysteresisValueText is not null)
            HysteresisValueText.Text = $"{hyst}°C";
        if (_loading || _applying) return;
        _profile.HysteresisCelsius = hyst;
        SaveDraft();
    }

    private void DecreaseDelaySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int delay = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxDecreaseDelaySeconds);
        if (DecreaseDelayValueText is not null)
            DecreaseDelayValueText.Text = delay == 0 ? LocalizationService.Get("Off") : $"{delay}s";
        if (_loading || _applying) return;
        _profile.DecreaseDelaySeconds = delay;
        SaveDraft();
    }

    private async void Reset_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        var factory = ActiveFactoryTable;
        var defaultProfile = FanCurveProfile.CreateDefault(_mode, factory);
        defaultProfile.ControlMode = _profile.ControlMode;
        defaultProfile.CustomMethod = _profile.CustomMethod;
        if (defaultProfile.CustomMethod == CustomFanControlMethod.NativeEc)
        {
            defaultProfile.UnifiedNativePoints = FanCurveProfile.CreateDefaultUnifiedNativePoints(factory);
            defaultProfile.NativeLeadInPercent = 0;
            defaultProfile.NativeHysteresisCelsius = FanCurveProfile.DefaultHysteresisCelsius;
            defaultProfile.NativeTransitionCounter = 0xFF;
            defaultProfile.NativeFilterEnabled = true;
            defaultProfile.NativeStages = factory is null
                ? FanCurveProfile.CreateDefaultNativeStages(null)
                : NativeEcFanTableController.CompileUnifiedCurve(
                    defaultProfile.UnifiedNativePoints,
                    defaultProfile.NativeLeadInPercent,
                    defaultProfile.NativeHysteresisCelsius,
                    defaultProfile.NativeTransitionCounter,
                    defaultProfile.NativeFilterEnabled,
                    factory);
        }
        _drafts[_mode] = defaultProfile;
        LoadProfile();
        SetApplying(true);
        try
        {
            var snapshot = defaultProfile.Copy();
            if (Vm is { } vm)
            {
                await System.Threading.Tasks.Task.Run(() => vm.SaveFanProfile(_mode, snapshot));
                if (_mode == vm.ActivePowerMode) await vm.ApplyFanProfileAsync();
            }
        }
        catch (Exception ex) { ReportFailure(ex); }
        finally { SetApplying(false); }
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
        RowTemp.CommitText();
        RowDuty.CommitText();
        NativeCpuRiseRow?.CommitText();
        NativeCpuFallRow?.CommitText();
        NativeGpuRiseRow?.CommitText();
        NativeGpuFallRow?.CommitText();
        NativeCpuRpmRow?.CommitText();
        NativeGpuRpmRow?.CommitText();
        NativeTransitionRow?.CommitText();
        NativeUnifiedTempRow?.CommitText();
        NativeUnifiedPercentRow?.CommitText();
        NativeGlobalTransitionRow?.CommitText();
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
            _profile.UnifiedNativePoints ??= FanCurveProfile.CreateDefaultUnifiedNativePoints(ActiveFactoryTable);
            if (_profile.NativeStages is null || _profile.NativeStages.Count == 0)
                RecompileUnifiedToNativeStages();
            else
                SyncNativeStageEditor();
            SyncNativeUnifiedEditor();
        }
        SaveDraft();
        UpdateEditor();
    }

    private void SyncNativeUnifiedEditor()
    {
        if (NativeUnifiedCurve is null) return;
        var pts = _profile.UnifiedNativePoints ??= FanCurveProfile.CreateDefaultUnifiedNativePoints(ActiveFactoryTable);
        bool wasLoading = _loading;
        _loading = true;
        NativeUnifiedCurve.Temperatures = pts.Select(p => p.TempC).ToArray();
        NativeUnifiedCurve.Values = pts.Select(p => p.BoostPercent).ToArray();
        NativeUnifiedCurve.LeadInDuty = _profile.NativeLeadInPercent;
        ApplyNativeFactoryReferenceOverlay();
        if (NativeUnifiedCurve.SelectedIndex < 0 || NativeUnifiedCurve.SelectedIndex >= pts.Count)
            NativeUnifiedCurve.SelectedIndex = pts.Count > 0 ? 0 : -1;
        NativeUnifiedCurve.InvalidateVisual();

        int hyst = Math.Clamp(_profile.NativeHysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        NativeGlobalHystSlider.Value = hyst;
        NativeGlobalHystText.Text = $"{hyst}°C";
        bool immediate = _profile.NativeTransitionCounter >= 0xFF;
        NativeGlobalImmediateSwitch.IsChecked = immediate;
        NativeGlobalTransitionRow.IsEnabled = !immediate;
        NativeGlobalTransitionRow.Value = immediate ? 1 : Math.Clamp(_profile.NativeTransitionCounter, 1, 254);
        NativeGlobalFilterSwitch.IsChecked = _profile.NativeFilterEnabled;
        SyncNativeUnifiedSelection();
        _loading = wasLoading;
    }

    private void ApplyNativeFactoryReferenceOverlay()
    {
        if (NativeUnifiedCurve is null) return;
        var factory = ActiveFactoryTable;
        if (factory is null || factory.MaxCpuRpm <= 0)
        {
            NativeUnifiedCurve.FactoryTemperatures = Array.Empty<int>();
            NativeUnifiedCurve.FactoryRpms = Array.Empty<int>();
            NativeUnifiedCurve.LeadInFactoryRpm = null;
            return;
        }

        var fTemps = new List<int>();
        var fPercents = new List<int>();
        int leadPct = Math.Clamp((int)Math.Round(factory.Stages[0].CpuTargetRpm * 100.0 / factory.MaxCpuRpm), 0, 100);
        for (int i = 0; i < factory.Stages.Count - 1; i++)
        {
            int rise = factory.Stages[i].CpuRiseC;
            if (rise >= FactoryFanReference.DisabledTransitionCelsius) break;
            int nextRpm = factory.Stages[i + 1].CpuTargetRpm;
            int pct = Math.Clamp((int)Math.Round(nextRpm * 100.0 / factory.MaxCpuRpm), 0, 100);
            fTemps.Add(Math.Clamp(rise, WpfFanCurveControl.MinCelsius, WpfFanCurveControl.MaxCelsius));
            fPercents.Add(pct);
        }
        NativeUnifiedCurve.LeadInFactoryRpm = leadPct;
        NativeUnifiedCurve.FactoryTemperatures = fTemps.ToArray();
        NativeUnifiedCurve.FactoryRpms = fPercents.ToArray();
    }

    private void SyncNativeUnifiedSelection()
    {
        if (NativeUnifiedCurve is null || _profile.UnifiedNativePoints is not { } pts) return;
        int idx = NativeUnifiedCurve.SelectedIndex;
        bool hasSel = idx >= 0 && idx < pts.Count;
        RemoveNativePointButton.IsEnabled = hasSel && pts.Count > 1;
        bool wasLoading = _loading;
        _loading = true;
        if (hasSel)
        {
            var pt = pts[idx];
            NativeUnifiedTempRow.IsEnabled = true;
            NativeUnifiedPercentRow.IsEnabled = true;
            NativeUnifiedTempRow.Value = pt.TempC;
            NativeUnifiedPercentRow.Value = pt.BoostPercent;
            UpdateNativeUnifiedRpmReadout(pt.BoostPercent);
        }
        else if (pts.Count > 0)
        {
            NativeUnifiedTempRow.IsEnabled = false;
            NativeUnifiedPercentRow.IsEnabled = false;
            NativeUnifiedTempRow.Value = pts[0].TempC;
            NativeUnifiedPercentRow.Value = pts[0].BoostPercent;
            UpdateNativeUnifiedRpmReadout(pts[0].BoostPercent);
        }
        _loading = wasLoading;
    }

    private void UpdateNativeUnifiedRpmReadout(int percent)
    {
        var factory = ActiveFactoryTable;
        int maxCpu = factory?.MaxCpuRpm ?? 6800;
        int maxGpu = factory?.MaxGpuRpm ?? 6400;
        int cpuRpm = (int)Math.Round(maxCpu * (Math.Clamp(percent, 0, 100) / 100.0));
        int gpuRpm = (int)Math.Round(maxGpu * (Math.Clamp(percent, 0, 100) / 100.0));
        TextNativeCpuTargetRpm.Text = $"{cpuRpm:N0} RPM";
        TextNativeGpuTargetRpm.Text = $"{gpuRpm:N0} RPM";
    }

    private void RecompileUnifiedToNativeStages()
    {
        var factory = ActiveFactoryTable;
        if (factory is null || _profile.UnifiedNativePoints is null) return;
        _profile.NativeStages = NativeEcFanTableController.CompileUnifiedCurve(
            _profile.UnifiedNativePoints,
            _profile.NativeLeadInPercent,
            _profile.NativeHysteresisCelsius,
            _profile.NativeTransitionCounter,
            _profile.NativeFilterEnabled,
            factory);
        SyncNativeStageEditor();
        SaveDraft();
    }

    private void OnNativeUnifiedCurveEdited()
    {
        if (_loading || _profile.UnifiedNativePoints is null) return;
        int idx = NativeUnifiedCurve.SelectedIndex;
        if (idx >= 0 && idx < _profile.UnifiedNativePoints.Count)
        {
            _profile.UnifiedNativePoints[idx].TempC = NativeUnifiedCurve.Temperatures[idx];
            _profile.UnifiedNativePoints[idx].BoostPercent = NativeUnifiedCurve.Values[idx];
        }
        SyncNativeUnifiedSelection();
        RecompileUnifiedToNativeStages();
    }

    private void AddNativeUnifiedPoint(int tempC, int percent)
    {
        if (_loading || _profile.UnifiedNativePoints is not { } pts || pts.Count >= 10) return;
        pts.Add(new FanControlPoint { TempC = Math.Clamp(tempC, 30, 105), BoostPercent = Math.Clamp(percent, 0, 100) });
        pts.Sort((a, b) => a.TempC.CompareTo(b.TempC));
        NativeUnifiedCurve.SelectedIndex = pts.FindIndex(p => p.TempC == Math.Clamp(tempC, 30, 105));
        SyncNativeUnifiedEditor();
        RecompileUnifiedToNativeStages();
    }

    private void RemoveNativePoint_Click(object sender, RoutedEventArgs e) =>
        RemoveNativeUnifiedPoint(NativeUnifiedCurve.SelectedIndex);

    private void RemoveNativeUnifiedPoint(int index)
    {
        if (_loading || _profile.UnifiedNativePoints is not { } pts || pts.Count <= 1 || index < 0 || index >= pts.Count) return;
        pts.RemoveAt(index);
        NativeUnifiedCurve.SelectedIndex = Math.Min(index, pts.Count - 1);
        SyncNativeUnifiedEditor();
        RecompileUnifiedToNativeStages();
    }

    private void NativeUnifiedField_Committed(object? sender, EventArgs e)
    {
        if (_loading || _profile.UnifiedNativePoints is not { } pts) return;
        int idx = NativeUnifiedCurve.SelectedIndex;
        if (idx < 0 || idx >= pts.Count) return;
        pts[idx].TempC = Math.Clamp((int)Math.Round(NativeUnifiedTempRow.Value), 30, 105);
        pts[idx].BoostPercent = Math.Clamp((int)Math.Round(NativeUnifiedPercentRow.Value), 0, 100);
        pts.Sort((a, b) => a.TempC.CompareTo(b.TempC));
        SyncNativeUnifiedEditor();
        RecompileUnifiedToNativeStages();
    }

    private void NativeGlobalHystSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int hyst = Math.Clamp((int)Math.Round(e.NewValue), 0, FanCurveProfile.MaxHysteresisCelsius);
        if (NativeGlobalHystText is not null) NativeGlobalHystText.Text = $"{hyst}°C";
        if (_loading || _applying) return;
        _profile.NativeHysteresisCelsius = hyst;
        RecompileUnifiedToNativeStages();
    }

    private void NativeGlobalImmediateSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying) return;
        bool immediate = NativeGlobalImmediateSwitch.IsChecked == true;
        _profile.NativeTransitionCounter = immediate ? 0xFF : Math.Clamp((int)Math.Round(NativeGlobalTransitionRow.Value), 1, 254);
        SyncNativeUnifiedEditor();
        RecompileUnifiedToNativeStages();
    }

    private void NativeGlobalTransitionRow_Committed(object? sender, EventArgs e)
    {
        if (_loading || _applying) return;
        _profile.NativeTransitionCounter = Math.Clamp((int)Math.Round(NativeGlobalTransitionRow.Value), 1, 254);
        RecompileUnifiedToNativeStages();
    }

    private void NativeGlobalFilterSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying) return;
        _profile.NativeFilterEnabled = NativeGlobalFilterSwitch.IsChecked == true;
        RecompileUnifiedToNativeStages();
    }

    private sealed record NativeStageRowItem(
        string StageLabel,
        string CpuThresholds,
        string GpuThresholds,
        string CpuRpmText,
        string GpuRpmText);

    private static string FmtEcTemp(int tempC) =>
        tempC >= FactoryFanReference.DisabledTransitionCelsius ? LocalizationService.Get("Off") : $"{tempC}°";

    private void SyncNativeStageEditor()
    {
        if (NativeStageList is null) return;
        var stages = _profile.NativeStages ??= FanCurveProfile.CreateDefaultNativeStages(ActiveFactoryTable);
        int selected = Math.Clamp(NativeStageList.SelectedIndex, 0, Math.Max(0, stages.Count - 1));
        bool wasLoading = _loading;
        _loading = true;
        NativeStageList.ItemsSource = stages.Select((s, idx) => new NativeStageRowItem(
            LocalizationService.Format("Native_Stage_Row_Format", idx),
            $"{FmtEcTemp(s.CpuRiseC)} / {FmtEcTemp(s.CpuFallC)}",
            $"{FmtEcTemp(s.GpuRiseC)} / {FmtEcTemp(s.GpuFallC)}",
            $"{s.CpuTargetRpm:N0} RPM",
            $"{s.GpuTargetRpm:N0} RPM")).ToArray();
        NativeStageList.SelectedIndex = selected;
        if (TextNativeActiveStage is not null)
        {
            int? activeStage = Vm?.GetFanControlDiagnostics().CpuStage;
            TextNativeActiveStage.Text = activeStage is int st
                ? LocalizationService.Format("Native_Active_Stage", st)
                : LocalizationService.Format("Native_Active_Stage", "—");
        }
        PopulateNativeStageFields(selected);
        UpdateNativePreviewGraph(stages);
        _loading = wasLoading;
    }

    private void PopulateNativeStageFields(int index)
    {
        var stages = _profile.NativeStages;
        if (stages is null || index < 0 || index >= stages.Count) return;
        var s = stages[index];
        var factory = ActiveFactoryTable;
        int maxCpu = factory?.MaxCpuRpm ?? 6800;
        int maxGpu = factory?.MaxGpuRpm ?? 6400;
        NativeCpuRiseRow.Value = Math.Clamp(s.CpuRiseC, 0, 127);
        NativeCpuFallRow.Value = Math.Clamp(s.CpuFallC, 0, 127);
        NativeGpuRiseRow.Value = Math.Clamp(s.GpuRiseC, 0, 127);
        NativeGpuFallRow.Value = Math.Clamp(s.GpuFallC, 0, 127);
        NativeCpuRpmRow.Maximum = maxCpu;
        NativeCpuRpmRow.Value = Math.Clamp(s.CpuTargetRpm, 0, maxCpu);
        NativeGpuRpmRow.Maximum = maxGpu;
        NativeGpuRpmRow.Value = Math.Clamp(s.GpuTargetRpm, 0, maxGpu);
        bool immediate = s.TransitionCounter >= 0xFF;
        NativeImmediateSwitch.IsChecked = immediate;
        NativeTransitionRow.IsEnabled = !immediate;
        NativeTransitionRow.Value = immediate ? 1 : Math.Clamp(s.TransitionCounter, 1, 254);
        NativeFilterSwitch.IsChecked = s.FilterEnabled;
    }

    private void UpdateNativePreviewGraph(IReadOnlyList<NativeEcStageConfig> stages)
    {
        if (NativeCurvePreview is null || stages.Count == 0) return;
        var factory = ActiveFactoryTable;
        NativeCurvePreview.MaximumRpm = _gpu ? (factory?.MaxGpuRpm ?? 6400) : (factory?.MaxCpuRpm ?? 6800);
        var temps = new List<int>();
        var rpms = new List<int>();
        for (int i = 0; i < stages.Count - 1; i++)
        {
            int rise = _gpu ? stages[i].GpuRiseC : stages[i].CpuRiseC;
            if (rise >= FactoryFanReference.DisabledTransitionCelsius) break;
            temps.Add(Math.Clamp(rise, WpfFanCurveControl.MinCelsius, WpfFanCurveControl.MaxCelsius));
            rpms.Add(_gpu ? stages[i + 1].GpuTargetRpm : stages[i + 1].CpuTargetRpm);
        }
        NativeCurvePreview.LeadInDuty = _gpu ? stages[0].GpuTargetRpm : stages[0].CpuTargetRpm;
        NativeCurvePreview.Temperatures = temps.ToArray();
        NativeCurvePreview.Values = rpms.ToArray();
        NativeCurvePreview.SelectedIndex = Math.Clamp((NativeStageList?.SelectedIndex ?? 1) - 1, -1, temps.Count - 1);
        NativeCurvePreview.InvalidateVisual();
    }

    private void NativeStageList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || NativeStageList is null || NativeStageList.SelectedIndex < 0) return;
        bool wasLoading = _loading;
        _loading = true;
        PopulateNativeStageFields(NativeStageList.SelectedIndex);
        if (_profile.NativeStages is { } stages)
            UpdateNativePreviewGraph(stages);
        _loading = wasLoading;
    }

    private void NativeStageField_Committed(object? sender, EventArgs e)
    {
        if (_loading || _profile.NativeStages is null || NativeStageList is null) return;
        int idx = NativeStageList.SelectedIndex;
        if (idx < 0 || idx >= _profile.NativeStages.Count) return;
        var s = _profile.NativeStages[idx];
        s.CpuRiseC = Math.Clamp((int)Math.Round(NativeCpuRiseRow.Value), 0, 127);
        s.CpuFallC = Math.Clamp((int)Math.Round(NativeCpuFallRow.Value), 0, 127);
        s.GpuRiseC = Math.Clamp((int)Math.Round(NativeGpuRiseRow.Value), 0, 127);
        s.GpuFallC = Math.Clamp((int)Math.Round(NativeGpuFallRow.Value), 0, 127);
        s.CpuTargetRpm = (int)Math.Round(NativeCpuRpmRow.Value);
        s.GpuTargetRpm = (int)Math.Round(NativeGpuRpmRow.Value);
        s.TransitionCounter = NativeImmediateSwitch.IsChecked == true
            ? 0xFF
            : Math.Clamp((int)Math.Round(NativeTransitionRow.Value), 1, 254);
        SyncNativeStageEditor();
        SaveDraft();
    }

    private void NativeImmediateSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _profile.NativeStages is null || NativeStageList is null) return;
        int idx = NativeStageList.SelectedIndex;
        if (idx < 0 || idx >= _profile.NativeStages.Count) return;
        bool immediate = NativeImmediateSwitch.IsChecked == true;
        _profile.NativeStages[idx].TransitionCounter = immediate
            ? 0xFF
            : Math.Clamp((int)Math.Round(NativeTransitionRow.Value), 1, 254);
        SyncNativeStageEditor();
        SaveDraft();
    }

    private void NativeFilterSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading || _profile.NativeStages is null || NativeStageList is null) return;
        int idx = NativeStageList.SelectedIndex;
        if (idx < 0 || idx >= _profile.NativeStages.Count) return;
        _profile.NativeStages[idx].FilterEnabled = NativeFilterSwitch.IsChecked == true;
        SaveDraft();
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
