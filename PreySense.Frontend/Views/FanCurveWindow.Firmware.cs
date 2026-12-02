using System.Windows;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class FanCurveWindow
{
    private const int NativePointCapacity = FanCurveProfile.MaxFirmwareUserStages;
    private const int DisabledTrigger = FactoryFanReference.DisabledTransitionCelsius;
    private int _selectedNativeStage = 1;

    private void EnsureNativeAuthoritativeTable()
    {
        if (_profile.NativeStages is null && ActiveFactoryTable is { } factory)
            _profile.NativeStages = FanCurveProfile.CreateDefaultNativeStages(factory);
    }

    private static int NativePointCountFor(IReadOnlyList<NativeEcStageConfig> stages)
    {
        int count = 0;
        while (count < Math.Min(NativePointCapacity, stages.Count - 1) &&
               (stages[count].CpuRiseC < DisabledTrigger || stages[count].GpuRiseC < DisabledTrigger))
            count++;
        return count;
    }

    private static int Trigger(NativeEcStageConfig stage, bool gpu) => gpu ? stage.GpuRiseC : stage.CpuRiseC;

    internal static List<NativeFanPlotPoint> NativePlot(
        IReadOnlyList<NativeEcStageConfig> stages, FactoryFanTable factory)
    {
        List<NativeFanPlotPoint> points = [new(-1, -1, stages[0].CpuTargetRpm, stages[0].GpuTargetRpm)];
        for (int index = 1; index <= stages.Count; index++)
        {
            int cpuTrigger = Trigger(stages[index - 1], false);
            int gpuTrigger = Trigger(stages[index - 1], true);
            if (cpuTrigger >= DisabledTrigger && gpuTrigger >= DisabledTrigger) break;
            int cpuTemp = cpuTrigger < DisabledTrigger ? cpuTrigger : -1;
            int gpuTemp = gpuTrigger < DisabledTrigger ? gpuTrigger : -1;
            if (index < stages.Count)
                points.Add(new(index, cpuTemp, stages[index].CpuTargetRpm, stages[index].GpuTargetRpm, gpuTemp));
            else if (index < factory.Stages.Count)
                points.Add(new(-1, cpuTemp, factory.Stages[index].CpuTargetRpm, factory.Stages[index].GpuTargetRpm, gpuTemp));
        }
        return points;
    }

    private void NativeFanTab_Changed(object sender, RoutedEventArgs e)
    {
        if (NativeStageGraph is null) return;
        CommitNativeFields();
        SyncNativeStageEditor();
    }

    private void SyncNativeStageEditor() => SyncNativeStageEditor(ActiveFactoryTable);

    private void SyncNativeStageEditor(FactoryFanTable? factory)
    {
        if (NativeStageGraph is null) return;
        bool gpu = NativeFanTabs.SelectedIndex == 1;
        NativeStageGraph.IsGpu = gpu;
        var stages = _profile.NativeStages;
        var authority = VerifiedFanAuthority;
        int authorityMaxCpu = authority.SelectableMaxCpuRpm > 0 ? authority.SelectableMaxCpuRpm : factory?.MaxCpuRpm ?? 0;
        int authorityMaxGpu = authority.SelectableMaxGpuRpm > 0 ? authority.SelectableMaxGpuRpm : factory?.MaxGpuRpm ?? 0;
        bool canEdit = factory is not null && stages is { Count: > 0 };
        int count = canEdit ? NativePointCountFor(stages!) : 0;
        _selectedNativeStage = count == 0 ? 0 : Math.Clamp(_selectedNativeStage, 1, count);
        NativeStageGraph.CanAdd = canEdit && count < NativePointCapacity && count + 1 < stages!.Count;
        NativeStageGraph.Update(
            canEdit ? NativePlot(stages!, factory!) : [],
            canEdit ? NativePlot(FanCurveProfile.CreateDefaultNativeStages(factory), factory!) : [],
            factory is null ? 1 : gpu ? authorityMaxGpu : authorityMaxCpu,
            _selectedNativeStage);
        NativeStageGraph.IsEnabled = canEdit;
        NativeSelectedStageText.Text = _selectedNativeStage > 0 ? LocalizationService.Format("Native_Stage_Row_Format", _selectedNativeStage) : string.Empty;

        bool wasLoading = _loading;
        _loading = true;
        bool selected = canEdit && count > 0;
        NativeCpuTemperatureRow.IsEnabled = NativeGpuTemperatureRow.IsEnabled = selected;
        NativeCoolingLevelRow.IsEnabled = selected;
        RemoveNativePointButton.IsEnabled = selected;
        if (selected)
        {
            var before = stages![_selectedNativeStage - 1];
            var stage = stages[_selectedNativeStage];
            NativeCpuTemperatureRow.Value = before.CpuRiseC;
            NativeGpuTemperatureRow.Value = before.GpuRiseC;
            var level = ExactNativeCoolingLevel(factory!, before, stage);
            NativeCoolingLevelRow.Value = level ?? double.NaN;
            NativeCoolingLevelRow.ToolTip = level is null ? LocalizationService.Get("Fan_Custom_Level") : null;
            NativeTargetReadings.Text = LocalizationService.Format("Fan_Targets_Format", stage.CpuTargetRpm, stage.GpuTargetRpm);
        }
        else
        {
            NativeCoolingLevelRow.Value = double.NaN;
            NativeCoolingLevelRow.ToolTip = null;
            NativeTargetReadings.Text = string.Empty;
        }
        _loading = wasLoading;
    }

    private void SelectNativeStage(int stage)
    {
        CommitNativeFields();
        _selectedNativeStage = stage;
        SyncNativeStageEditor();
    }

    private void CommitNativeFields()
    {
        NativeCpuTemperatureRow?.CommitText();
        NativeGpuTemperatureRow?.CommitText();
        NativeCoolingLevelRow?.CommitText();
    }

    private static void SetNativeTrigger(IReadOnlyList<NativeEcStageConfig> stages, int index, bool gpu, int requested)
    {
        var before = stages[index - 1];
        var stage = stages[index];
        int current = Trigger(before, gpu);
        int minimum = index == 1 ? 0 : Trigger(stages[index - 2], gpu) + 1;
        int maximum = Math.Min(WpfFanCurveControl.MaxEditableCelsius, Trigger(stage, gpu) - 1);
        if (current == requested || minimum > maximum) return;
        int next = Math.Clamp(requested, minimum, maximum);
        if (gpu)
        {
            before.GpuRiseC = next;
            stage.GpuFallC = Math.Clamp(stage.GpuFallC + next - current, 0, next);
        }
        else
        {
            before.CpuRiseC = next;
            stage.CpuFallC = Math.Clamp(stage.CpuFallC + next - current, 0, next);
        }
    }

    internal static (int Cpu, int Gpu) NativeTargetsForLevel(
        int level, int maxCpu, int maxGpu, int minCpu = 0, int minGpu = 0)
    {
        level = Math.Clamp(level, 0, 100);
        return (Math.Clamp(Interpolate(0, maxCpu, level / 100.0), minCpu, maxCpu),
            Math.Clamp(Interpolate(0, maxGpu, level / 100.0), minGpu, maxGpu));
    }

    private (int Cpu, int Gpu) NativeMaximumTargets(FactoryFanTable factory)
    {
        var authority = VerifiedFanAuthority;
        return (authority.SelectableMaxCpuRpm > 0 ? Math.Min(authority.SelectableMaxCpuRpm, factory.MaxCpuRpm) : factory.MaxCpuRpm,
            authority.SelectableMaxGpuRpm > 0 ? Math.Min(authority.SelectableMaxGpuRpm, factory.MaxGpuRpm) : factory.MaxGpuRpm);
    }

    private static int NativeLevelForTarget(int rpm, int maximum) =>
        maximum > 0 ? Math.Clamp((int)Math.Round(rpm * 100.0 / maximum), 0, 100) : 0;

    private int? ExactNativeCoolingLevel(FactoryFanTable factory, NativeEcStageConfig entry, NativeEcStageConfig stage)
    {
        var (maxCpu, maxGpu) = NativeMaximumTargets(factory);
        var (minCpu, minGpu) = NativeMinimumTargets(factory, entry);
        int level = Math.Min(NativeLevelForTarget(stage.CpuTargetRpm, maxCpu), NativeLevelForTarget(stage.GpuTargetRpm, maxGpu));
        var expected = NativeTargetsForLevel(level, maxCpu, maxGpu, Math.Min(minCpu, maxCpu), Math.Min(minGpu, maxGpu));
        return expected == (stage.CpuTargetRpm, stage.GpuTargetRpm) ? level : null;
    }

    private void ApplyNativeCoolingLevel(FactoryFanTable factory, NativeEcStageConfig entry, NativeEcStageConfig stage, int level)
    {
        var (maxCpu, maxGpu) = NativeMaximumTargets(factory);
        var (minCpu, minGpu) = NativeMinimumTargets(factory, entry);
        (stage.CpuTargetRpm, stage.GpuTargetRpm) =
            NativeTargetsForLevel(level, maxCpu, maxGpu, Math.Min(minCpu, maxCpu), Math.Min(minGpu, maxGpu));
    }

    private (int Cpu, int Gpu) NativeMinimumTargets(FactoryFanTable factory, NativeEcStageConfig entry)
    {
        var authority = VerifiedFanAuthority;
        if (authority.HasCompleteControl && authority.ZeroRpmSupported)
            return (0, 0);
        if (authority.BelowFactorySupported)
            return (authority.SelectableMinCpuRpm, authority.SelectableMinGpuRpm);
        return (factory.FactoryTargetRpm(factory.FindRisingStage(entry.CpuRiseC)),
            factory.FactoryTargetRpm(factory.FindRisingStage(entry.GpuRiseC, true), true));
    }

    private void NativeStageField_Committed(object? sender, EventArgs e)
    {
        if (_loading || _applying || ActiveFactoryTable is not { } factory ||
            _profile.NativeStages is not { } stages || _selectedNativeStage <= 0 || _selectedNativeStage >= stages.Count)
            return;

        var stage = stages[_selectedNativeStage];
        if (ReferenceEquals(sender, NativeCpuTemperatureRow))
            SetNativeTrigger(stages, _selectedNativeStage, false, (int)NativeCpuTemperatureRow.Value);
        else if (ReferenceEquals(sender, NativeGpuTemperatureRow))
            SetNativeTrigger(stages, _selectedNativeStage, true, (int)NativeGpuTemperatureRow.Value);
        else if (ReferenceEquals(sender, NativeCoolingLevelRow) && double.IsFinite(NativeCoolingLevelRow.Value))
        {
            int level = (int)Math.Round(NativeCoolingLevelRow.Value);
            if (ExactNativeCoolingLevel(factory, stages[_selectedNativeStage - 1], stage) == level) return;
            ApplyNativeCoolingLevel(factory, stages[_selectedNativeStage - 1], stage, level);
        }
        else return;
        FinishNativeStageEdit();
    }

    internal void DragNativeStage(int index, int temperature, bool gpu, int startCpu, int startGpu, int delta)
    {
        if (_applying || ActiveFactoryTable is not { } factory || _profile.NativeStages is not { } stages
            || index <= 0 || index >= stages.Count) return;
        SetNativeTrigger(stages, index, gpu, temperature);
        if (delta == 0)
        {
            stages[index].CpuTargetRpm = startCpu;
            stages[index].GpuTargetRpm = startGpu;
        }
        else
        {
            var (maxCpu, maxGpu) = NativeMaximumTargets(factory);
            int level = NativeLevelForTarget((gpu ? startGpu : startCpu) + delta, gpu ? maxGpu : maxCpu);
            ApplyNativeCoolingLevel(factory, stages[index - 1], stages[index], level);
        }
        FinishNativeStageEdit();
    }

    private void AddNativeStage(int temperature)
    {
        if (_applying || ActiveFactoryTable is not { } factory || _profile.NativeStages is not { } stages) return;
        int inserted = InsertNativeStage(stages, factory, NativeStageGraph.IsGpu, temperature,
            _profile.NativeHysteresisCelsius, _profile.NativeTransitionCounter);
        if (inserted < 0) return;
        _selectedNativeStage = inserted;
        FinishNativeStageEdit();
    }

    internal static int InsertNativeStage(List<NativeEcStageConfig> stages, FactoryFanTable factory, bool gpu,
        int temperature, int hysteresis, int counter)
    {
        if (temperature is < 0 or > WpfFanCurveControl.MaxEditableCelsius) return -1;
        int count = NativePointCountFor(stages);
        if (count >= NativePointCapacity || count >= stages.Count - 1) return -1;
        // Reuse a disabled slot only. Advanced edits may occupy otherwise unreachable slots.
        int spare = stages.FindIndex(count + 1, stage => stage.CpuRiseC >= DisabledTrigger && stage.GpuRiseC >= DisabledTrigger);
        if (spare < 0) return -1;
        for (int next = 1; next <= count + 1; next++)
        {
            var previous = stages[next - 1];
            var nextStage = next <= count ? stages[next] : previous;
            var previousEntry = next > 1 ? stages[next - 2] : null;
            int left = previousEntry is null ? -1 : Trigger(previousEntry, gpu);
            int right = next <= count ? Trigger(previous, gpu) : DisabledTrigger;
            int otherLeft = previousEntry is null ? -1 : Trigger(previousEntry, !gpu);
            int otherRight = next <= count ? Trigger(previous, !gpu) : DisabledTrigger;
            int otherMaximum = Math.Min(WpfFanCurveControl.MaxEditableCelsius, otherRight - 1);
            if (temperature <= left || temperature >= right || (next <= count && (right >= DisabledTrigger || otherRight >= DisabledTrigger))
                || otherMaximum <= otherLeft) continue;
            double fraction = (temperature - left) / (double)(right - left);
            int other = Math.Clamp(Interpolate(otherLeft, otherRight, fraction), otherLeft + 1, otherMaximum);
            int cpuTrigger = gpu ? other : temperature;
            int gpuTrigger = gpu ? temperature : other;
            var inserted = previous.Copy();
            inserted.CpuFallC = Math.Max(0, cpuTrigger - hysteresis);
            inserted.GpuFallC = Math.Max(0, gpuTrigger - hysteresis);
            inserted.CpuTargetRpm = Interpolate(previous.CpuTargetRpm, nextStage.CpuTargetRpm, fraction);
            inserted.GpuTargetRpm = Interpolate(previous.GpuTargetRpm, nextStage.GpuTargetRpm, fraction);
            inserted.TransitionCounter = counter;
            inserted.FilterEnabled = NativeEcFanTableController.ResolveFactoryAlignedFilter(factory, next, inserted.CpuRiseC);
            previous.CpuRiseC = cpuTrigger;
            previous.GpuRiseC = gpuTrigger;
            stages.RemoveAt(spare);
            stages.Insert(next, inserted);
            return next;
        }
        return -1;
    }

    private static int Interpolate(int start, int end, double fraction) =>
        (int)Math.Round(start + (end - start) * fraction, MidpointRounding.AwayFromZero);

    private void RemoveNativePoint_Click(object sender, RoutedEventArgs e) => RemoveNativeStage(_selectedNativeStage);

    private void RemoveNativeStage(int index)
    {
        if (_applying || _profile.NativeStages is not { } stages || index <= 0 || index > NativePointCountFor(stages)) return;
        var removed = stages[index];
        stages[index - 1].CpuRiseC = removed.CpuRiseC;
        stages[index - 1].GpuRiseC = removed.GpuRiseC;
        stages.RemoveAt(index);
        var unused = stages[^1].Copy();
        unused.CpuRiseC = unused.GpuRiseC = DisabledTrigger;
        stages.Add(unused);
        _selectedNativeStage = index;
        FinishNativeStageEdit();
    }

    private void FinishNativeStageEdit()
    {
        SyncNativeStageEditor();
        SaveDraft();
    }

    private void OpenNativeAdvanced_Click(object sender, RoutedEventArgs e)
    {
        if (_loading || _applying || ActiveFactoryTable is not { } factory) return;
        CommitNativeFields();
        EnsureNativeAuthoritativeTable();
        var editor = new NativeEcStageEditorWindow(_profile.NativeStages!, factory, () => Vm?.GetFanControlDiagnostics().CpuStage)
        {
            Owner = this,
            DataContext = DataContext
        };
        if (editor.ShowDialog() == true && editor.SavedStages is { } saved)
        {
            _profile.NativeStages = saved.Select(stage => stage.Copy()).ToList();
            FinishNativeStageEdit();
        }
    }
}
