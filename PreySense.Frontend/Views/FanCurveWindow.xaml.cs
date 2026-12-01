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
        _profile = _drafts.TryGetValue(_mode, out var draft) ? draft : Vm?.LoadFanProfile(_mode) ?? FanCurveProfile.CreateDefault(_mode);
        AutoOption.IsChecked = _profile.ControlMode == FanControlMode.Auto;
        MaxOption.IsChecked = _profile.ControlMode == FanControlMode.Max;
        CustomOption.IsChecked = _profile.ControlMode == FanControlMode.Custom;
        Curve.SelectedIndex = -1;
        SyncManualSlider();
        _loading = false;
        UpdateEditor();
        SyncCurve();
    }

    private FactoryFanTable? ActiveFactoryTable =>
        Vm?.GetFanReferenceResolution().TryGetTable(_mode);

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
        var graph = BuildGraph(_profile.Stages, _gpu);
        _visibleStageIndices.Clear();
        _visibleStageIndices.AddRange(graph.StageIndices);
        _temperatureLabels = graph.Temperatures;
        _graphBoosts = graph.BoostPercents;

        if (ActiveFactoryTable is { } table)
        {
            _graphValues = new int[graph.BoostPercents.Length];
            for (int i = 0; i < graph.BoostPercents.Length; i++)
                _graphValues[i] = table.EstimateTargetRpmAtTemperature(_temperatureLabels[i], graph.BoostPercents[i], _gpu);
            _leadInValue = table.EstimateCustomTargetRpm(0, graph.LeadInBoost, _gpu);
        }
        else
        {
            _graphValues = graph.BoostPercents;
            _leadInValue = graph.LeadInBoost;
        }
    }

    private void SyncCurve()
    {
        int previousStage = SelectedStageIndex;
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
        }
        else
        {
            Curve.FactoryTemperatures = Array.Empty<int>();
            Curve.FactoryRpms = Array.Empty<int>();
            Curve.LeadInFactoryRpm = null;
        }

        Curve.Temperatures = _temperatureLabels;
        Curve.Values = _graphValues;
        Curve.BoostValues = _graphBoosts;
        Curve.LeadInDuty = _leadInValue;
        int visible = previousStage < 0 ? -1 : _visibleStageIndices.IndexOf(previousStage);
        Curve.SelectedIndex = visible;
        Curve.InvalidateVisual();
        SyncSelectedStage();
    }

    private int SelectedStageIndex
    {
        get
        {
            int visible = Curve.SelectedIndex;
            return visible >= 0 && visible < _visibleStageIndices.Count
                ? _visibleStageIndices[visible]
                : -1;
        }
    }

    private void OnCurveEdited()
    {
        if (_loading || CustomOption.IsChecked != true || Curve.SelectedIndex < 0) return;
        int stageIndex = SelectedStageIndex;
        if (stageIndex < 0) return;

        int visible = Curve.SelectedIndex;
        if (visible < _temperatureLabels.Length)
        {
            WpfFanCurveControl.SetTemperature(_temperatureLabels, visible, _temperatureLabels[visible]);
            FanStage.ApplyEntryTemperatures(_profile.Stages, _visibleStageIndices, _temperatureLabels, _gpu);
        }

        ApplyGraphValuesToStages();
        SyncSelectedStage();
        SaveDraft();
    }

    private void ApplyGraphValuesToStages()
    {
        if (ActiveFactoryTable is { } table)
        {
            int[] boosts = new int[_graphValues.Length];
            for (int i = 0; i < _graphValues.Length && i < _temperatureLabels.Length; i++)
                boosts[i] = table.EstimateBoostPercentAtTemperature(_temperatureLabels[i], _graphValues[i], _gpu);
            _graphBoosts = boosts;
            Curve.BoostValues = _graphBoosts;
            ApplyGraphDuties(_profile.Stages, _visibleStageIndices, boosts, _gpu);
        }
        else
        {
            _graphBoosts = _graphValues;
            Curve.BoostValues = _graphBoosts;
            ApplyGraphDuties(_profile.Stages, _visibleStageIndices, _graphValues, _gpu);
        }
    }

    private FanStage? SelectedStage
    {
        get
        {
            int index = SelectedStageIndex;
            return index >= 0 ? _profile.Stages[index] : null;
        }
    }

    private void SyncSelectedStage()
    {
        var table = ActiveFactoryTable;
        if (SelectedStage is not FanStage stage)
        {
            RowTemp.IsEnabled = false;
            RowDuty.IsEnabled = false;
            RowTemp.Title = Services.LocalizationService.Get("Temp");
            RowDuty.Title = table is not null
                ? LocalizationService.Get("Target_RPM")
                : LocalizationService.Format("N_0_Fan_Boost", _gpu ? "GPU" : "CPU");
            RowDuty.Unit = table is not null ? "RPM" : "%";
            UpdateRpmEstimate();
            return;
        }

        bool isCustom = CustomOption.IsChecked == true;
        _loading = true;
        RowTemp.IsEnabled = isCustom;
        RowDuty.IsEnabled = isCustom;
        string fan = _gpu ? "GPU" : "CPU";
        int visible = Curve.SelectedIndex;
        int celsius = visible >= 0 && visible < _temperatureLabels.Length
            ? _temperatureLabels[visible]
            : WpfFanCurveControl.MinCelsius;
        RowTemp.Title = $"{fan} Temp";
        var (minTemp, maxTemp) = WpfFanCurveControl.TemperatureBounds(_temperatureLabels, visible);
        RowTemp.Minimum = minTemp;
        RowTemp.Maximum = maxTemp;
        RowTemp.Value = celsius;

        if (table is not null)
        {
            var (factoryRpm, maxRpm) = table.GetSelectableRpmRange(celsius, _gpu);
            int targetRpm = visible >= 0 && visible < _graphValues.Length
                ? _graphValues[visible]
                : table.EstimateTargetRpmAtTemperature(celsius, stage.BoostPercent(_gpu), _gpu);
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
            RowDuty.Value = stage.BoostPercent(_gpu);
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
        if (!SupportedModes.Contains(_mode) || SelectedStage is null)
        {
            EstimatedRpmLabel.Text = LocalizationService.Get("Estimated_RPM");
            EstimatedRpmReading.Text = "—";
            return;
        }

        int visible = Curve.SelectedIndex;
        int celsius = visible >= 0 && visible < _temperatureLabels.Length
            ? _temperatureLabels[visible]
            : WpfFanCurveControl.MinCelsius;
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
        if (_loading || CustomOption.IsChecked != true || SelectedStage is not FanStage stage) return;
        int visible = Curve.SelectedIndex;
        int stageIndex = SelectedStageIndex;
        if (visible < 0 || stageIndex < 0) return;

        if (ReferenceEquals(sender, RowTemp))
        {
            WpfFanCurveControl.SetTemperature(_temperatureLabels, visible, (int)Math.Round(RowTemp.Value));
            FanStage.ApplyEntryTemperatures(_profile.Stages, _visibleStageIndices, _temperatureLabels, _gpu);
        }
        else if (ReferenceEquals(sender, RowDuty))
        {
            Curve.SetPointValue(visible, (int)Math.Round(RowDuty.Value));
            ApplyGraphValuesToStages();
        }
        stage.Normalize();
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
        bool useSlider = Vm?.FanCustomUseSlider ?? _profile.UseSlider;
        if (CustomContent != null)
            CustomContent.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;
        if (SliderEditor != null)
        {
            SliderEditor.Visibility = isCustom && useSlider ? Visibility.Visible : Visibility.Collapsed;
            SliderEditor.IsEnabled = isCustom && useSlider && !_applying;
        }
        CurveEditor.Visibility = isCustom && !useSlider ? Visibility.Visible : Visibility.Collapsed;
        CurveEditor.IsEnabled = isCustom && !useSlider && !_applying;
        bool showFooter = isCustom && !useSlider;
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
        Curve.SelectedIndex = -1;
        _gpu = FanTabs.SelectedIndex == 1;
        _loading = true;
        SyncManualSlider();
        _loading = false;
        SyncCurve();
        Motion.PlayReveal(Curve);
    }

    private async void Reset_Click(object sender, RoutedEventArgs e)
    {
        if (_applying) return;
        var defaultProfile = FanCurveProfile.CreateDefault(_mode);
        defaultProfile.ControlMode = _profile.ControlMode;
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
            PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
            {
                foreach (var (mode, profile) in snapshots)
                {
                    var saved = profile.Copy();
                    saved.Normalize(mode);
                    var fanMode = mode switch
                    {
                        0 => cfg.Fans.Quiet,
                        6 => cfg.Fans.Eco,
                        4 => cfg.Fans.Performance,
                        5 => cfg.Fans.Turbo,
                        _ => cfg.Fans.Balanced
                    };
                    fanMode.ControlMode = (int)saved.ControlMode;
                    fanMode.Stages = saved.Stages.Select(stage =>
                        new PreySense.Core.Configuration.FanStageConfig(stage)).ToArray();
                }
            });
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
        SetApplying(true);
        try { await SaveAllAsync(); }
        catch (Exception ex) { ReportFailure(ex); }
        finally { SetApplying(false); }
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
