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
    private readonly NativeFanTableLayout _layout;
    private readonly Func<int?> _activeStageProvider;
    private readonly List<NativeEcStageConfig> _stages;
    private readonly int _editableStageCount;
    private readonly DispatcherTimer? _activeStageTimer;
    private int? _lastActiveStage;
    private bool _loading;

    public IReadOnlyList<NativeEcStageConfig>? SavedStages { get; private set; }
    public int? SavedCustomCpuCeilingRpm { get; private set; }
    public int? SavedCustomGpuCeilingRpm { get; private set; }

    public NativeEcStageEditorWindow(
        IEnumerable<NativeEcStageConfig> stages,
        FactoryFanTable? factory,
        Func<int?>? activeStageProvider = null,
        NativeFanTableLayout? layout = null,
        int? customCpuCeilingRpm = null,
        int? customGpuCeilingRpm = null)
    {
        InitializeComponent();
        _factory = factory;
        _layout = layout ?? NativeFanTableLayout.Neo16S;
        _activeStageProvider = activeStageProvider ?? (() => null);
        _stages = stages.Select(s => s.Copy()).ToList();
        _editableStageCount = _stages.Count;
        // Include the hardware terminal record (e.g., Stage 11 Custom boost ceiling)
        // even when _profile.NativeStages stores only the writable cooling stages (0..10).
        if (factory is not null && _stages.Count < factory.Stages.Count)
        {
            for (int i = _stages.Count; i < factory.Stages.Count; i++)
            {
                var fs = factory.Stages[i];
                bool isTerminal = i == factory.Stages.Count - 1;
                _stages.Add(new NativeEcStageConfig
                {
                    CpuRiseC = fs.CpuRiseC,
                    CpuFallC = fs.CpuFallC,
                    GpuRiseC = fs.GpuRiseC,
                    GpuFallC = fs.GpuFallC,
                    CpuTargetRpm = isTerminal && customCpuCeilingRpm is int cCeil
                        ? Math.Clamp(cCeil, NativeEcFanTableController.MinimumExperimentalCeilingRpm, factory.MaxCpuRpm)
                        : fs.CpuTargetRpm,
                    GpuTargetRpm = isTerminal && customGpuCeilingRpm is int gCeil
                        ? Math.Clamp(gCeil, NativeEcFanTableController.MinimumExperimentalCeilingRpm, factory.MaxGpuRpm)
                        : fs.GpuTargetRpm,
                    TransitionCounter = fs.TransitionCounterRaw,
                    FilterEnabled = fs.FilterFlagRaw != 0
                });
            }
        }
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

    private NativeStageFieldPermissions GetPermissions(int index)
    {
        if (index >= 0 && index < _layout.RecordCount)
            return _layout.GetStagePermissions(index);
        return _layout.TerminalPermissions;
    }

    private static bool IsEditable(NativeFieldAccess access) => access == NativeFieldAccess.Editable;

    private static void SetFieldEditable(Controls.SettingValueRow row, bool editable)
    {
        row.IsEnabled = editable;
        row.IsValueEnabled = editable;
    }

    private void PopulateFields(int index)
    {
        if (index < 0 || index >= _stages.Count) return;
        var s = _stages[index];
        var permissions = GetPermissions(index);
        int baseMaxCpu = _factory?.MaxCpuRpm ?? 6800;
        int baseMaxGpu = _factory?.MaxGpuRpm ?? 6400;
        int maxCpu = Math.Max(baseMaxCpu, s.CpuTargetRpm);
        int maxGpu = Math.Max(baseMaxGpu, s.GpuTargetRpm);
        int minRpm = permissions.IsTerminalCustomCeiling && IsEditable(permissions.CpuTargetRpm)
            ? NativeEcFanTableController.MinimumExperimentalCeilingRpm
            : 0;
        NativeCpuRiseRow.Value = Math.Clamp(s.CpuRiseC, 0, 127);
        NativeCpuFallRow.Value = Math.Clamp(s.CpuFallC, 0, 127);
        NativeGpuRiseRow.Value = Math.Clamp(s.GpuRiseC, 0, 127);
        NativeGpuFallRow.Value = Math.Clamp(s.GpuFallC, 0, 127);
        NativeCpuRpmRow.Minimum = minRpm;
        NativeCpuRpmRow.Maximum = maxCpu;
        NativeCpuRpmRow.Value = Math.Clamp(s.CpuTargetRpm, minRpm, maxCpu);
        NativeGpuRpmRow.Minimum = minRpm;
        NativeGpuRpmRow.Maximum = maxGpu;
        NativeGpuRpmRow.Value = Math.Clamp(s.GpuTargetRpm, minRpm, maxGpu);
        int delaySeconds = DecodeDelaySeconds(s.TransitionCounter);
        NativeTransitionDelaySlider.Value = delaySeconds;
        NativeTransitionDelayText.Text = FormatDelaySeconds(delaySeconds);

        SetFieldEditable(NativeCpuRiseRow, IsEditable(permissions.CpuRise));
        SetFieldEditable(NativeCpuFallRow, IsEditable(permissions.CpuFall));
        SetFieldEditable(NativeGpuRiseRow, IsEditable(permissions.GpuRise));
        SetFieldEditable(NativeGpuFallRow, IsEditable(permissions.GpuFall));
        SetFieldEditable(NativeCpuRpmRow, IsEditable(permissions.CpuTargetRpm));
        SetFieldEditable(NativeGpuRpmRow, IsEditable(permissions.GpuTargetRpm));
        NativeTransitionDelaySlider.IsEnabled = IsEditable(permissions.TransitionCounter);

        if (NativeStageRoleNote is not null)
        {
            var role = index >= 0 && index < _layout.RecordCount
                ? _layout.GetStageRole(index)
                : NativeStageRole.Terminal;
            string? note = role switch
            {
                NativeStageRole.LeadIn => LocalizationService.Get("Native_Stage_LeadIn_Note"),
                NativeStageRole.Terminal when IsEditable(permissions.CpuTargetRpm) =>
                    LocalizationService.Get("Native_Stage_Editable_Terminal_Note"),
                NativeStageRole.Terminal => LocalizationService.Get("Native_Stage_Terminal_Note"),
                _ => null
            };
            NativeStageRoleNote.Text = note ?? string.Empty;
            NativeStageRoleNote.Visibility = string.IsNullOrEmpty(note) ? Visibility.Collapsed : Visibility.Visible;
        }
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
        var permissions = GetPermissions(idx);
        int previousCpuRise = s.CpuRiseC;
        if (IsEditable(permissions.CpuRise))
            s.CpuRiseC = Math.Clamp((int)Math.Round(NativeCpuRiseRow.Value), 0, 127);
        if (IsEditable(permissions.CpuFall))
            s.CpuFallC = Math.Clamp((int)Math.Round(NativeCpuFallRow.Value), 0, 127);
        if (IsEditable(permissions.GpuRise))
            s.GpuRiseC = Math.Clamp((int)Math.Round(NativeGpuRiseRow.Value), 0, 127);
        if (IsEditable(permissions.GpuFall))
            s.GpuFallC = Math.Clamp((int)Math.Round(NativeGpuFallRow.Value), 0, 127);
        if (IsEditable(permissions.CpuTargetRpm))
            s.CpuTargetRpm = (int)Math.Round(NativeCpuRpmRow.Value);
        if (IsEditable(permissions.GpuTargetRpm))
            s.GpuTargetRpm = (int)Math.Round(NativeGpuRpmRow.Value);
        if (IsEditable(permissions.TransitionCounter))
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
        int idx = NativeStageList.SelectedIndex;
        if (!IsEditable(GetPermissions(idx).TransitionCounter)) return;
        _stages[idx].TransitionCounter = EncodeDelayCounter(seconds);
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
        if (_factory is { } factory)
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
        SavedStages = _stages.Take(_editableStageCount).Select(s => s.Copy()).ToList();
        if (_factory is not null && _stages.Count > _editableStageCount)
        {
            var terminal = _stages[^1];
            SavedCustomCpuCeilingRpm = terminal.CpuTargetRpm != _factory.MaxCpuRpm
                ? Math.Clamp(terminal.CpuTargetRpm, NativeEcFanTableController.MinimumExperimentalCeilingRpm, _factory.MaxCpuRpm)
                : null;
            SavedCustomGpuCeilingRpm = terminal.GpuTargetRpm != _factory.MaxGpuRpm
                ? Math.Clamp(terminal.GpuTargetRpm, NativeEcFanTableController.MinimumExperimentalCeilingRpm, _factory.MaxGpuRpm)
                : null;
        }
        DialogResult = true;
    }
}
