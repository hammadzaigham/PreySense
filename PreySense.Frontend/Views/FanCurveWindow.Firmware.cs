using System.Windows;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class FanCurveWindow
{
    private const int NativePointCapacity = FanCurveProfile.StageCount - 2;
    private const int DisabledTrigger = FactoryFanReference.DisabledTransitionCelsius;
    private int _selectedNativeStage = 1;
    private bool NativeGpuAxisSelected => NativeGpuAxis?.IsChecked == true;

    private void EnsureNativeAuthoritativeTable() =>
        _profile.NativeStages ??= FanCurveProfile.CreateDefaultNativeStages(ActiveFactoryTable);

    private static int NativePointCountFor(IReadOnlyList<NativeEcStageConfig> stages)
    {
        int count = 0;
        while (count < Math.Min(NativePointCapacity, stages.Count - 1) &&
               (stages[count].CpuRiseC < DisabledTrigger || stages[count].GpuRiseC < DisabledTrigger))
            count++;
        return count;
    }

    private static int Trigger(NativeEcStageConfig stage, bool gpu) => gpu ? stage.GpuRiseC : stage.CpuRiseC;

    private static List<NativeFanPlotPoint> NativePlot(
        IReadOnlyList<NativeEcStageConfig> stages, FactoryFanTable factory, bool gpu)
    {
        List<NativeFanPlotPoint> points = [new(-1, 30, stages[0].CpuTargetRpm, stages[0].GpuTargetRpm)];
        for (int index = 1; index <= stages.Count; index++)
        {
            int trigger = Trigger(stages[index - 1], gpu);
            if (trigger >= DisabledTrigger) break;
            if (index < stages.Count)
                points.Add(new(index, trigger, stages[index].CpuTargetRpm, stages[index].GpuTargetRpm));
            else if (index < factory.Stages.Count)
                points.Add(new(-1, trigger, factory.Stages[index].CpuTargetRpm, factory.Stages[index].GpuTargetRpm));
        }
        return points;
    }

    private void SyncNativeStageEditor() => SyncNativeStageEditor(ActiveFactoryTable);

    private void SyncNativeStageEditor(FactoryFanTable? factory)
    {
        if (NativeStageGraph is null || NativeTransitionDelaySlider is null) return;
        var stages = _profile.NativeStages;
        bool canEdit = factory is not null && stages is { Count: > 0 };
        int count = canEdit ? NativePointCountFor(stages!) : 0;
        _selectedNativeStage = count == 0 ? 0 : Math.Clamp(_selectedNativeStage, 1, count);
        NativeStageGraph.CanAdd = count < NativePointCapacity;
        NativeStageGraph.Update(
            canEdit ? NativePlot(stages!, factory!, NativeGpuAxisSelected) : [],
            canEdit ? NativePlot(FanCurveProfile.CreateDefaultNativeStages(factory), factory!, NativeGpuAxisSelected) : [],
            factory is null ? 1 : Math.Max(factory.MaxCpuRpm, factory.MaxGpuRpm),
            _selectedNativeStage);
        NativeStageGraph.IsEnabled = canEdit;
        NativePointCount.Text = LocalizationService.Format("Firmware_Point_Count", count, NativePointCapacity);

        bool wasLoading = _loading;
        _loading = true;
        bool selected = canEdit && count > 0;
        NativeCpuTemperatureRow.IsEnabled = NativeGpuTemperatureRow.IsEnabled = selected;
        NativeCpuTargetRow.IsEnabled = NativeGpuTargetRow.IsEnabled = selected;
        RemoveNativePointButton.IsEnabled = selected;
        if (selected)
        {
            var before = stages![_selectedNativeStage - 1];
            var stage = stages[_selectedNativeStage];
            NativeCpuTemperatureRow.Value = before.CpuRiseC;
            NativeGpuTemperatureRow.Value = before.GpuRiseC;
            NativeCpuTargetRow.Maximum = factory!.MaxCpuRpm;
            NativeGpuTargetRow.Maximum = factory.MaxGpuRpm;
            NativeCpuTargetRow.Value = stage.CpuTargetRpm;
            NativeGpuTargetRow.Value = stage.GpuTargetRpm;
        }
        int hysteresis = Math.Clamp(_profile.NativeHysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        NativeGlobalHystSlider.Value = hysteresis;
        NativeGlobalHystText.Text = $"{hysteresis}°C";
        int seconds = _profile.NativeTransitionCounter == 0xFF ? 0 : _profile.NativeTransitionCounter;
        NativeTransitionDelaySlider.Value = Math.Clamp(seconds, 0, FanCurveProfile.UiMaxNativeTransitionSeconds);
        NativeTransitionDelayText.Text = seconds == 0 ? LocalizationService.Get("Off") : $"{seconds}s";
        _loading = wasLoading;
    }

    private void NativeAxis_Changed(object sender, RoutedEventArgs e) => SyncNativeStageEditor();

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
        NativeCpuTargetRow?.CommitText();
        NativeGpuTargetRow?.CommitText();
    }

    private static void SetNativeTrigger(IReadOnlyList<NativeEcStageConfig> stages, int index, bool gpu, int requested)
    {
        var before = stages[index - 1];
        var stage = stages[index];
        int current = Trigger(before, gpu);
        int minimum = index == 1 ? 0 : Trigger(stages[index - 2], gpu) + 1;
        int maximum = Math.Min(DisabledTrigger - 1, Trigger(stage, gpu) - 1);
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

    internal static (int Cpu, int Gpu) NativeTargetsAfterDelta(
        int cpu, int gpu, bool editGpu, bool linked, int delta, int maxCpu, int maxGpu)
    {
        if (!linked)
            return editGpu ? (cpu, Math.Clamp(gpu + delta, 0, maxGpu)) : (Math.Clamp(cpu + delta, 0, maxCpu), gpu);
        int minimum = Math.Max(-cpu, -gpu);
        int maximum = Math.Min(maxCpu - cpu, maxGpu - gpu);
        int appliedDelta = minimum <= maximum ? Math.Clamp(delta, minimum, maximum) : 0;
        return (cpu + appliedDelta, gpu + appliedDelta);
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
        else
        {
            bool gpu = ReferenceEquals(sender, NativeGpuTargetRow);
            int delta = gpu ? (int)NativeGpuTargetRow.Value - stage.GpuTargetRpm : (int)NativeCpuTargetRow.Value - stage.CpuTargetRpm;
            (stage.CpuTargetRpm, stage.GpuTargetRpm) = NativeTargetsAfterDelta(stage.CpuTargetRpm, stage.GpuTargetRpm,
                gpu, NativeLinkedTargets.IsChecked == true, delta, factory.MaxCpuRpm, factory.MaxGpuRpm);
        }
        FinishNativeStageEdit();
    }

    private void DragNativeStage(int index, int temperature, bool gpu, int startCpu, int startGpu, int delta)
    {
        if (_applying || ActiveFactoryTable is not { } factory || _profile.NativeStages is not { } stages
            || index <= 0 || index >= stages.Count) return;
        SetNativeTrigger(stages, index, NativeGpuAxisSelected, temperature);
        (stages[index].CpuTargetRpm, stages[index].GpuTargetRpm) = NativeTargetsAfterDelta(startCpu, startGpu,
            gpu, NativeLinkedTargets.IsChecked == true, delta, factory.MaxCpuRpm, factory.MaxGpuRpm);
        FinishNativeStageEdit();
    }

    private void AddNativeStage(int temperature)
    {
        if (_applying || ActiveFactoryTable is not { } factory || _profile.NativeStages is not { } stages) return;
        int count = NativePointCountFor(stages);
        if (count >= NativePointCapacity || count >= stages.Count - 1) return;
        bool gpu = NativeGpuAxisSelected;
        for (int next = 2; next <= count; next++)
        {
            var previous = stages[next - 1];
            var nextStage = stages[next];
            var previousEntry = stages[next - 2];
            int left = Trigger(previousEntry, gpu), right = Trigger(previous, gpu);
            int otherLeft = Trigger(previousEntry, !gpu), otherRight = Trigger(previous, !gpu);
            if (temperature <= left || temperature >= right || right >= DisabledTrigger
                || otherRight >= DisabledTrigger || otherRight - otherLeft < 2) continue;
            double fraction = (temperature - left) / (double)(right - left);
            int other = Math.Clamp(Interpolate(otherLeft, otherRight, fraction), otherLeft + 1, otherRight - 1);
            int cpuTrigger = gpu ? other : temperature;
            int gpuTrigger = gpu ? temperature : other;
            var inserted = previous.Copy();
            inserted.CpuFallC = Math.Max(0, cpuTrigger - _profile.NativeHysteresisCelsius);
            inserted.GpuFallC = Math.Max(0, gpuTrigger - _profile.NativeHysteresisCelsius);
            inserted.CpuTargetRpm = Interpolate(previous.CpuTargetRpm, nextStage.CpuTargetRpm, fraction);
            inserted.GpuTargetRpm = Interpolate(previous.GpuTargetRpm, nextStage.GpuTargetRpm, fraction);
            inserted.TransitionCounter = _profile.NativeTransitionCounter;
            inserted.FilterEnabled = NativeEcFanTableController.ResolveFactoryAlignedFilter(factory, next, inserted.CpuRiseC);
            previous.CpuRiseC = cpuTrigger;
            previous.GpuRiseC = gpuTrigger;
            stages.RemoveAt(count + 1);
            stages.Insert(next, inserted);
            _selectedNativeStage = next;
            FinishNativeStageEdit();
            return;
        }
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

    private void NativeGlobalHystSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying || ActiveFactoryTable is null || _profile.NativeStages is not { } stages) return;
        int hysteresis = (int)Math.Round(e.NewValue);
        _profile.NativeHysteresisCelsius = hysteresis;
        for (int index = 1; index <= NativePointCountFor(stages); index++)
        {
            var before = stages[index - 1];
            if (before.CpuRiseC < DisabledTrigger) stages[index].CpuFallC = Math.Max(0, before.CpuRiseC - hysteresis);
            if (before.GpuRiseC < DisabledTrigger) stages[index].GpuFallC = Math.Max(0, before.GpuRiseC - hysteresis);
        }
        FinishNativeStageEdit();
    }

    private void NativeTransitionDelaySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_loading || _applying || ActiveFactoryTable is null || _profile.NativeStages is not { } stages) return;
        int seconds = (int)Math.Round(e.NewValue);
        _profile.NativeTransitionCounter = seconds == 0 ? 0xFF : seconds;
        int activeCount = NativePointCountFor(stages);
        for (int index = 0; index <= activeCount; index++)
            stages[index].TransitionCounter = _profile.NativeTransitionCounter;
        FinishNativeStageEdit();
    }
}
