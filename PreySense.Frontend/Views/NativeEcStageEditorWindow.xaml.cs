using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class NativeEcStageEditorWindow : Window
{
    private readonly FactoryFanTable? _factory;
    private readonly FanControlAuthority? _authority;
    private readonly Func<int?> _activeStageProvider;
    private readonly List<NativeEcStageConfig> _stages;
    private readonly DispatcherTimer? _activeStageTimer;
    private int? _lastActiveStage;
    private bool _loading;

    public IReadOnlyList<NativeEcStageConfig>? SavedStages { get; private set; }

    public NativeEcStageEditorWindow(
        IEnumerable<NativeEcStageConfig> stages,
        FactoryFanTable? factory,
        Func<int?>? activeStageProvider = null,
        FanControlAuthority? authority = null)
    {
        InitializeComponent();
        _factory = factory;
        _authority = authority;
        _activeStageProvider = activeStageProvider ?? (() => null);
        _stages = stages.Select(s => s.Copy()).ToList();
        if (activeStageProvider is not null)
        {
            _activeStageTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
            _activeStageTimer.Tick += (_, _) => UpdateActiveStageIndicator();
            Closed += (_, _) => _activeStageTimer.Stop();
        }
        Loaded += (_, _) =>
        {
            RefreshStageList(selected: 0);
            _activeStageTimer?.Start();
        };
    }

    private sealed record NativeStageRowItem(
        string StageLabel,
        string CpuRiseText,
        string CpuFallText,
        string GpuRiseText,
        string GpuFallText,
        string CpuRpmText,
        string GpuRpmText,
        string CounterText,
        bool IsActive);

    private static string FmtEcTemp(int tempC) =>
        tempC >= FactoryFanReference.DisabledTransitionCelsius ? LocalizationService.Get("Off") : $"{tempC}°";

    private static string FmtCounter(int counter) =>
        counter <= 0 || counter >= 0xFF ? LocalizationService.Get("Off") : $"{counter}s";

    internal static int DecodeDelaySeconds(int counter) =>
        counter <= 0 || counter >= 0xFF ? 0 : Math.Clamp(counter, 1, 254);

    internal static int EncodeDelayCounter(int seconds) =>
        seconds <= 0 ? 0xFF : Math.Clamp(seconds, 1, 254);

    private void RefreshStageList(int selected)
    {
        _loading = true;
        selected = Math.Clamp(selected, 0, Math.Max(0, _stages.Count - 1));
        int? activeStage = _activeStageProvider();
        _lastActiveStage = activeStage;
        NativeStageList.ItemsSource = _stages.Select((s, idx) => new NativeStageRowItem(
            LocalizationService.Format("Native_Stage_Row_Format", idx),
            FmtEcTemp(s.CpuRiseC),
            FmtEcTemp(s.CpuFallC),
            FmtEcTemp(s.GpuRiseC),
            FmtEcTemp(s.GpuFallC),
            $"{s.CpuTargetRpm:N0}",
            $"{s.GpuTargetRpm:N0}",
            FmtCounter(s.TransitionCounter),
            idx == activeStage)).ToArray();
        NativeStageList.SelectedIndex = selected;
        PopulateFields(selected);
        _loading = false;
    }

    private void UpdateActiveStageIndicator()
    {
        if (_loading || NativeStageList.ItemsSource is not NativeStageRowItem[] rows) return;
        int? activeStage = _activeStageProvider();
        if (activeStage == _lastActiveStage) return;
        _lastActiveStage = activeStage;
        int selected = NativeStageList.SelectedIndex;
        _loading = true;
        NativeStageList.ItemsSource = rows.Select((row, idx) => row with { IsActive = idx == activeStage }).ToArray();
        NativeStageList.SelectedIndex = selected;
        _loading = false;
    }

    private void PopulateFields(int index)
    {
        if (index < 0 || index >= _stages.Count) return;
        var s = _stages[index];
        int baseMaxCpu = _authority is { SelectableMaxCpuRpm: > 0 } authCpu ? authCpu.SelectableMaxCpuRpm : _factory?.MaxCpuRpm ?? 6800;
        int baseMaxGpu = _authority is { SelectableMaxGpuRpm: > 0 } authGpu ? authGpu.SelectableMaxGpuRpm : _factory?.MaxGpuRpm ?? 6400;
        int maxCpu = Math.Max(baseMaxCpu, s.CpuTargetRpm);
        int maxGpu = Math.Max(baseMaxGpu, s.GpuTargetRpm);
        NativeCpuRiseRow.Value = Math.Clamp(s.CpuRiseC, 0, 127);
        NativeCpuFallRow.Value = Math.Clamp(s.CpuFallC, 0, 127);
        NativeGpuRiseRow.Value = Math.Clamp(s.GpuRiseC, 0, 127);
        NativeGpuFallRow.Value = Math.Clamp(s.GpuFallC, 0, 127);
        NativeCpuRpmRow.Maximum = maxCpu;
        NativeCpuRpmRow.Value = Math.Max(0, s.CpuTargetRpm);
        NativeGpuRpmRow.Maximum = maxGpu;
        NativeGpuRpmRow.Value = Math.Max(0, s.GpuTargetRpm);
        int delaySeconds = DecodeDelaySeconds(s.TransitionCounter);
        NativeTransitionDelaySlider.Value = delaySeconds;
        NativeTransitionDelayText.Text = FormatDelaySeconds(delaySeconds);
    }

    private static string FormatDelaySeconds(int seconds) =>
        seconds <= 0 ? LocalizationService.Get("Off") : $"{seconds}s";

    private void NativeStageList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || NativeStageList.SelectedIndex < 0) return;
        _loading = true;
        PopulateFields(NativeStageList.SelectedIndex);
        _loading = false;
    }

    private void NativeStageField_Committed(object? sender, EventArgs e)
    {
        if (_loading || NativeStageList.SelectedIndex < 0) return;
        int idx = NativeStageList.SelectedIndex;
        var s = _stages[idx];
        int previousCpuRise = s.CpuRiseC;
        s.CpuRiseC = Math.Clamp((int)Math.Round(NativeCpuRiseRow.Value), 0, 127);
        s.CpuFallC = Math.Clamp((int)Math.Round(NativeCpuFallRow.Value), 0, 127);
        s.GpuRiseC = Math.Clamp((int)Math.Round(NativeGpuRiseRow.Value), 0, 127);
        s.GpuFallC = Math.Clamp((int)Math.Round(NativeGpuFallRow.Value), 0, 127);
        s.CpuTargetRpm = (int)Math.Round(NativeCpuRpmRow.Value);
        s.GpuTargetRpm = (int)Math.Round(NativeGpuRpmRow.Value);
        s.TransitionCounter = EncodeDelayCounter((int)Math.Round(NativeTransitionDelaySlider.Value));
        if (s.CpuRiseC != previousCpuRise) AlignStageFilter(idx);
        RefreshStageList(idx);
    }

    private void NativeTransitionDelaySlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading) return;
        int seconds = Math.Clamp((int)Math.Round(e.NewValue), 0, 254);
        UpdateTransitionDelayPreview(seconds);
    }

    private void NativeTransitionDelaySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int seconds = Math.Clamp((int)Math.Round(e.NewValue), 0, 254);
        UpdateTransitionDelayPreview(seconds);
        if (_loading || NativeStageList is null || NativeStageList.SelectedIndex < 0) return;
        _stages[NativeStageList.SelectedIndex].TransitionCounter = EncodeDelayCounter(seconds);
    }

    private void UpdateTransitionDelayPreview(int seconds)
    {
        if (NativeTransitionDelayText is not null)
            NativeTransitionDelayText.Text = FormatDelaySeconds(seconds);
        if (_loading || NativeStageList is null || NativeStageList.SelectedIndex < 0) return;
        int idx = NativeStageList.SelectedIndex;
        if (NativeStageList.ItemsSource is NativeStageRowItem[] rows && idx < rows.Length)
        {
            rows[idx] = rows[idx] with { CounterText = FmtCounter(EncodeDelayCounter(seconds)) };
            _loading = true;
            NativeStageList.ItemsSource = rows.ToArray();
            NativeStageList.SelectedIndex = idx;
            _loading = false;
        }
    }

    private void AlignStageFilter(int index)
    {
        if (_factory is { } factory && factory.Layout.HasStageFilter)
        {
            var stage = _stages[index];
            stage.FilterEnabled = NativeEcFanTableController.ResolveFactoryAlignedFilter(
                factory, index, stage.CpuRiseC);
        }
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        NativeCpuRiseRow.CommitText();
        NativeCpuFallRow.CommitText();
        NativeGpuRiseRow.CommitText();
        NativeGpuFallRow.CommitText();
        NativeCpuRpmRow.CommitText();
        NativeGpuRpmRow.CommitText();
        SavedStages = _stages.Select(s => s.Copy()).ToList();
        DialogResult = true;
    }
}
