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
    private readonly FanControlAuthority? _authority;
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
        int? customGpuCeilingRpm = null,
        FanControlAuthority? authority = null)
    {
        InitializeComponent();
        _factory = factory;
        _layout = layout ?? factory?.Layout ?? NativeFanTableLayout.Neo16S;
        _authority = authority;
        _activeStageProvider = activeStageProvider ?? (() => null);
        _stages = stages.Select(s => s.Copy()).ToList();
        // Include all hardware stages from the supplied factory table (e.g., Stage 11 Custom boost
        // ceiling on PHN16S-71) whether the caller passed only writable stages (0..10) or all 12.
        if (factory is not null)
        {
            if (_stages.Count > factory.Stages.Count)
                _stages.RemoveRange(factory.Stages.Count, _stages.Count - factory.Stages.Count);

            for (int i = _stages.Count; i < factory.Stages.Count; i++)
            {
                var fs = factory.Stages[i];
                _stages.Add(new NativeEcStageConfig
                {
                    CpuRiseC = fs.CpuRiseC,
                    CpuFallC = fs.CpuFallC,
                    GpuRiseC = fs.GpuRiseC,
                    GpuFallC = fs.GpuFallC,
                    CpuTargetRpm = fs.CpuTargetRpm,
                    GpuTargetRpm = fs.GpuTargetRpm,
                    TransitionCounter = fs.TransitionCounterRaw,
                    FilterEnabled = fs.FilterFlagRaw != 0
                });
            }

            bool hasTerminalCeilingStage = factory.Stages.Count > 1 && _layout.HasTerminalCustomCeiling;
            if (hasTerminalCeilingStage)
            {
                var terminal = _stages[^1];
                terminal.CpuTargetRpm = Math.Clamp(
                    customCpuCeilingRpm ?? terminal.CpuTargetRpm,
                    NativeEcFanTableController.MinSafeCustomCeilingRpm,
                    factory.MaxCpuRpm);
                terminal.GpuTargetRpm = Math.Clamp(
                    customGpuCeilingRpm ?? terminal.GpuTargetRpm,
                    NativeEcFanTableController.MinSafeCustomCeilingRpm,
                    factory.MaxGpuRpm);
                _editableStageCount = factory.Stages.Count - 1;
            }
            else
            {
                _editableStageCount = _stages.Count;
            }
        }
        else
        {
            _editableStageCount = _stages.Count;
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

    private (int MaxCpu, int MaxGpu) GetNormalStageCeilings()
    {
        int baseMaxCpu = _factory?.MaxCpuRpm ?? 6800;
        int baseMaxGpu = _factory?.MaxGpuRpm ?? 6400;
        if (_layout.HasTerminalCustomCeiling && _stages.Count > _editableStageCount)
        {
            var terminal = _stages[_editableStageCount];
            return (Math.Clamp(terminal.CpuTargetRpm, 0, baseMaxCpu),
                Math.Clamp(terminal.GpuTargetRpm, 0, baseMaxGpu));
        }
        return (_authority is { SelectableMaxCpuRpm: > 0 } cpu ? cpu.SelectableMaxCpuRpm : baseMaxCpu,
            _authority is { SelectableMaxGpuRpm: > 0 } gpu ? gpu.SelectableMaxGpuRpm : baseMaxGpu);
    }

    private int NormalStageMinimumRpm(int index, bool gpu)
    {
        if (_layout == NativeFanTableLayout.Emira && _factory is not null)
        {
            if (index == 0 || index >= ZpcFanTableCompiler.WritableStageCount)
                return _factory.FactoryTargetRpm(index, gpu);
            var (cpuRpm, gpuRpm) = ZpcFanTableCompiler.GetMinimumFactoryNormalRpm(
                ZpcFanReference.GetFactoryTable((byte)_factory.EcModeCode, _factory.VariantBit));
            return gpu ? gpuRpm : cpuRpm;
        }
        if (!ReferenceEquals(_layout, NativeFanTableLayout.Compass))
            return _authority?.SelectableNativeMinRpm(gpu) ?? 0;
        var capabilities = FanHardwareCapabilities.Phn1671Ec105;
        return index == 0 && capabilities.HasFactoryLeadInZero(gpu)
            ? 0
            : capabilities.SelectableNativeMinRpm(gpu);
    }

    private void ClampNormalStagesToTerminalCeiling()
    {
        if (!_layout.HasTerminalCustomCeiling || _stages.Count <= _editableStageCount) return;
        var (maxCpu, maxGpu) = GetNormalStageCeilings();
        for (int i = 0; i < _editableStageCount; i++)
        {
            if (_stages[i].CpuTargetRpm > maxCpu) _stages[i].CpuTargetRpm = maxCpu;
            if (_stages[i].GpuTargetRpm > maxGpu) _stages[i].GpuTargetRpm = maxGpu;
        }
    }

    private void PopulateFields(int index)
    {
        if (index < 0 || index >= _stages.Count) return;
        var s = _stages[index];
        var permissions = GetPermissions(index);
        int baseMaxCpu = _factory?.MaxCpuRpm ?? 6800;
        int baseMaxGpu = _factory?.MaxGpuRpm ?? 6400;
        var (normalMaxCpu, normalMaxGpu) = GetNormalStageCeilings();
        int maxCpu = permissions.IsTerminalCustomCeiling ? baseMaxCpu : normalMaxCpu;
        int maxGpu = permissions.IsTerminalCustomCeiling ? baseMaxGpu : normalMaxGpu;
        if (_layout == NativeFanTableLayout.Emira && _factory is not null)
        {
            maxCpu = Math.Min(maxCpu, _factory.FactoryTargetRpm(index, false) + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
            maxGpu = Math.Min(maxGpu, _factory.FactoryTargetRpm(index, true) + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
        }
        int minCpuRpm = permissions.IsTerminalCustomCeiling && IsEditable(permissions.CpuTargetRpm)
            ? NativeEcFanTableController.MinSafeCustomCeilingRpm
            : NormalStageMinimumRpm(index, gpu: false);
        int minGpuRpm = permissions.IsTerminalCustomCeiling && IsEditable(permissions.GpuTargetRpm)
            ? NativeEcFanTableController.MinSafeCustomCeilingRpm
            : NormalStageMinimumRpm(index, gpu: true);
        NativeCpuRiseRow.Value = Math.Clamp(s.CpuRiseC, 0, 127);
        NativeCpuFallRow.Value = Math.Clamp(s.CpuFallC, 0, 127);
        NativeGpuRiseRow.Value = Math.Clamp(s.GpuRiseC, 0, 127);
        NativeGpuFallRow.Value = Math.Clamp(s.GpuFallC, 0, 127);
        NativeCpuRpmRow.Minimum = minCpuRpm;
        NativeCpuRpmRow.Maximum = maxCpu;
        NativeCpuRpmRow.Value = Math.Clamp(s.CpuTargetRpm, minCpuRpm, maxCpu);
        NativeGpuRpmRow.Minimum = minGpuRpm;
        NativeGpuRpmRow.Maximum = maxGpu;
        NativeGpuRpmRow.Value = Math.Clamp(s.GpuTargetRpm, minGpuRpm, maxGpu);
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
        {
            int rpm = (int)Math.Round(NativeCpuRpmRow.Value);
            if (ReferenceEquals(_layout, NativeFanTableLayout.Compass) && rpm > 0)
                rpm = Math.Max(rpm, FanHardwareCapabilities.Phn1671Ec105.QualifiedNonZeroFloorRpm(gpu: false));
            s.CpuTargetRpm = permissions.IsTerminalCustomCeiling && _factory is not null
                ? Math.Clamp(rpm, NativeEcFanTableController.MinSafeCustomCeilingRpm, _factory.MaxCpuRpm)
                : Math.Clamp(rpm, NormalStageMinimumRpm(idx, gpu: false), (int)NativeCpuRpmRow.Maximum);
        }
        if (IsEditable(permissions.GpuTargetRpm))
        {
            int rpm = (int)Math.Round(NativeGpuRpmRow.Value);
            s.GpuTargetRpm = permissions.IsTerminalCustomCeiling && _factory is not null
                ? Math.Clamp(rpm, NativeEcFanTableController.MinSafeCustomCeilingRpm, _factory.MaxGpuRpm)
                : Math.Clamp(rpm, NormalStageMinimumRpm(idx, gpu: true), (int)NativeGpuRpmRow.Maximum);
        }
        if (permissions.IsTerminalCustomCeiling)
            ClampNormalStagesToTerminalCeiling();
        if (IsEditable(permissions.TransitionCounter))
            s.TransitionCounter = EncodeDelayCounter((int)Math.Round(NativeTransitionDelaySlider.Value));
        if (s.CpuRiseC != previousCpuRise) AlignStageFilter(idx);
        RefreshStageList(idx);
    }

    private void NativeTransitionDelaySlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || NativeStageList is null || NativeStageList.SelectedIndex < 0) return;
        if (!IsEditable(GetPermissions(NativeStageList.SelectedIndex).TransitionCounter)) return;
        int seconds = Math.Clamp((int)Math.Round(e.NewValue), 0, 254);
        UpdateTransitionDelayPreview(seconds);
    }

    private void NativeTransitionDelaySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        int seconds = Math.Clamp((int)Math.Round(e.NewValue), 0, 254);
        if (_loading || NativeStageList is null || NativeStageList.SelectedIndex < 0)
        {
            UpdateTransitionDelayPreview(seconds);
            return;
        }
        int idx = NativeStageList.SelectedIndex;
        if (!IsEditable(GetPermissions(idx).TransitionCounter)) return;
        UpdateTransitionDelayPreview(seconds);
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
        if (_factory is { } factory && factory.Layout.HasStageFilter)
        {
            var stage = _stages[index];
            stage.FilterEnabled = NativeEcFanTableController.ResolveFactoryAlignedFilter(
                factory, index, stage.CpuRiseC);
        }
    }

    internal void CommitAndSave()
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
                ? Math.Clamp(terminal.CpuTargetRpm, NativeEcFanTableController.MinSafeCustomCeilingRpm, _factory.MaxCpuRpm)
                : null;
            SavedCustomGpuCeilingRpm = terminal.GpuTargetRpm != _factory.MaxGpuRpm
                ? Math.Clamp(terminal.GpuTargetRpm, NativeEcFanTableController.MinSafeCustomCeilingRpm, _factory.MaxGpuRpm)
                : null;
        }
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        CommitAndSave();
        DialogResult = true;
    }
}
