using System.Windows;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class FanCurveWindow
{
    private const int DisabledTrigger = FactoryFanReference.DisabledTransitionCelsius;
    private int _selectedNativeStage = 1;

    private void EnsureNativeAuthoritativeTable()
    {
        if (ActiveFactoryTable is { } factory)
            _profile.NativeStages = _profile.ResolveNativeStages(factory);
    }

    private static int NativePointCountFor(IReadOnlyList<NativeEcStageConfig> stages, FactoryFanTable factory)
    {
        int count = 0;
        while (count < Math.Min(stages.Count - 1, factory.EditablePointCapacity) &&
               (stages[count].CpuRiseC < DisabledTrigger || stages[count].GpuRiseC < DisabledTrigger))
            count++;
        return count;
    }

    private static int Trigger(NativeEcStageConfig stage, bool gpu) => gpu ? stage.GpuRiseC : stage.CpuRiseC;

    internal static List<NativeFanPlotPoint> NativePlot(
        IReadOnlyList<NativeEcStageConfig> stages, FactoryFanTable factory)
    {
        // Stage 0 lead-in + normal stages 1..EditablePointCapacity only. Stage 11 stays in Advanced Stage Editor.
        int maxPlotStage = Math.Min(stages.Count - 1, factory.EditablePointCapacity);
        List<NativeFanPlotPoint> points = [new(0, -1, stages[0].CpuTargetRpm, stages[0].GpuTargetRpm)];
        for (int index = 1; index <= maxPlotStage; index++)
        {
            int cpuTrigger = Trigger(stages[index - 1], false);
            int gpuTrigger = Trigger(stages[index - 1], true);
            if (cpuTrigger >= DisabledTrigger && gpuTrigger >= DisabledTrigger) break;
            int cpuTemp = cpuTrigger < DisabledTrigger ? cpuTrigger : -1;
            int gpuTemp = gpuTrigger < DisabledTrigger ? gpuTrigger : -1;
            points.Add(new(index, cpuTemp, stages[index].CpuTargetRpm, stages[index].GpuTargetRpm, gpuTemp));
        }
        return points;
    }

    private void NativeFanTab_Changed(object sender, RoutedEventArgs e)
    {
        if (NativeStageGraph is null) return;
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
        int count = canEdit ? NativePointCountFor(stages!, factory!) : 0;
        _selectedNativeStage = count == 0 ? 0 : Math.Clamp(_selectedNativeStage, 0, count);
        bool structuralEditing = canEdit && factory!.Layout != NativeFanTableLayout.Emira;
        NativeStageGraph.CanAdd = structuralEditing && count < factory!.EditablePointCapacity && count + 1 < stages!.Count;
        NativeStageGraph.CanRemove = structuralEditing;
        NativeStageGraph.Update(
            canEdit ? NativePlot(stages!, factory!) : [],
            canEdit ? NativePlot(FanCurveProfile.CreateDefaultNativeStages(factory), factory!) : [],
            factory is null ? 1 : gpu ? authorityMaxGpu : authorityMaxCpu,
            _selectedNativeStage);
        NativeStageGraph.IsEnabled = canEdit;
    }

    private void SelectNativeStage(int stage)
    {
        _selectedNativeStage = stage;
        SyncNativeStageEditor();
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

    internal static void ClampDiscoveryFallToRise(NativeEcStageConfig stage, bool gpu)
    {
        if (gpu) stage.GpuFallC = Math.Min(stage.GpuFallC, stage.GpuRiseC);
        else stage.CpuFallC = Math.Min(stage.CpuFallC, stage.CpuRiseC);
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
        if (!factory.Layout.HasTerminalCustomCeiling)
        {
            return (authority.SelectableMaxCpuRpm > 0 ? authority.SelectableMaxCpuRpm : factory.MaxCpuRpm,
                authority.SelectableMaxGpuRpm > 0 ? authority.SelectableMaxGpuRpm : factory.MaxGpuRpm);
        }
        int maxCpu = authority.SelectableMaxCpuRpm > 0 ? Math.Min(authority.SelectableMaxCpuRpm, factory.MaxCpuRpm) : factory.MaxCpuRpm;
        int maxGpu = authority.SelectableMaxGpuRpm > 0 ? Math.Min(authority.SelectableMaxGpuRpm, factory.MaxGpuRpm) : factory.MaxGpuRpm;
        if (_profile.NativeCustomCpuCeilingRpm is int cpuCeiling)
            maxCpu = Math.Clamp(cpuCeiling, 0, maxCpu);
        if (_profile.NativeCustomGpuCeilingRpm is int gpuCeiling)
            maxGpu = Math.Clamp(gpuCeiling, 0, maxGpu);
        return (maxCpu, maxGpu);
    }

    private static int NativeLevelForTarget(int rpm, int maximum) =>
        maximum > 0 ? Math.Clamp((int)Math.Round(rpm * 100.0 / maximum), 0, 100) : 0;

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
        if (authority.BelowFactorySupported)
            return (authority.SelectableNativeMinRpm(gpu: false), authority.SelectableNativeMinRpm(gpu: true));
        return (factory.FactoryTargetRpm(factory.FindRisingStage(entry.CpuRiseC)),
            factory.FactoryTargetRpm(factory.FindRisingStage(entry.GpuRiseC, true), true));
    }

    internal void DragNativeStage(int index, int temperature, bool gpu, int startCpu, int startGpu, int delta)
    {
        if (_applying || ActiveFactoryTable is not { } factory || _profile.NativeStages is not { } stages
            || index < 0 || index >= stages.Count || index >= factory.Layout.WritableRecordCount) return;
        if (factory.Layout == NativeFanTableLayout.Emira)
        {
            EditZpcGraphPoint(stages, index, temperature, gpu, gpu ? startGpu : startCpu, delta, factory);
            FinishNativeStageEdit();
            return;
        }
        if (index == 0)
        {
            if (delta == 0)
            {
                stages[0].CpuTargetRpm = startCpu;
                stages[0].GpuTargetRpm = startGpu;
            }
            else
            {
                var (maxCpu, maxGpu) = NativeMaximumTargets(factory);
                int level = NativeLevelForTarget((gpu ? startGpu : startCpu) + delta, gpu ? maxGpu : maxCpu);
                ApplyNativeCoolingLevel(factory, stages[0], stages[0], level);
            }
            FinishNativeStageEdit();
            return;
        }
        SetNativeTrigger(stages, index, gpu, temperature);
        if (factory.Layout == NativeFanTableLayout.Discovery)
            ClampDiscoveryFallToRise(stages[index - 1], gpu);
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

    internal static void EditZpcGraphPoint(IReadOnlyList<NativeEcStageConfig> stages,
        int index, int temperature, bool gpu, int startRpm, int delta, FactoryFanTable factory)
    {
        var layout = factory.Layout;
        if (layout != NativeFanTableLayout.Emira || index < 0 ||
            index >= Math.Min(layout.WritableRecordCount, stages.Count)) return;

        if (index > 0 && temperature >= 0)
        {
            var previous = layout.GetStagePermissions(index - 1);
            var current = layout.GetStagePermissions(index);
            if ((gpu ? previous.GpuRise : previous.CpuRise) == NativeFieldAccess.Editable &&
                (gpu ? current.GpuFall : current.CpuFall) == NativeFieldAccess.Editable)
                SetNativeTrigger(stages, index, gpu, temperature);
        }

        var stage = stages[index];
        var permissions = layout.GetStagePermissions(index);
        if (gpu && permissions.GpuTargetRpm == NativeFieldAccess.Editable)
            stage.GpuTargetRpm = Math.Clamp(startRpm + delta, 0, factory.MaxGpuRpm);
        else if (!gpu && permissions.CpuTargetRpm == NativeFieldAccess.Editable)
            stage.CpuTargetRpm = Math.Clamp(startRpm + delta, 0, factory.MaxCpuRpm);
    }

    private void AddNativeStage(int temperature)
    {
        if (_applying || ActiveFactoryTable is not { } factory || factory.Layout == NativeFanTableLayout.Emira ||
            _profile.NativeStages is not { } stages) return;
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
        int count = NativePointCountFor(stages, factory);
        if (count >= Math.Min(stages.Count - 1, factory.EditablePointCapacity)) return -1;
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
            if (factory.Layout == NativeFanTableLayout.Discovery)
            {
                ClampDiscoveryFallToRise(previous, false);
                ClampDiscoveryFallToRise(previous, true);
            }
            stages.RemoveAt(spare);
            stages.Insert(next, inserted);
            return next;
        }
        return -1;
    }

    private static int Interpolate(int start, int end, double fraction) =>
        (int)Math.Round(start + (end - start) * fraction, MidpointRounding.AwayFromZero);


    private void RemoveNativeStage(int index)
    {
        if (_applying || ActiveFactoryTable is not { } factory || factory.Layout == NativeFanTableLayout.Emira ||
            _profile.NativeStages is not { } stages
            || index <= 0 || index > NativePointCountFor(stages, factory)) return;
        var removed = stages[index];
        stages[index - 1].CpuRiseC = removed.CpuRiseC;
        stages[index - 1].GpuRiseC = removed.GpuRiseC;
        if (factory.Layout == NativeFanTableLayout.Discovery)
        {
            ClampDiscoveryFallToRise(stages[index - 1], false);
            ClampDiscoveryFallToRise(stages[index - 1], true);
        }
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
        EnsureNativeAuthoritativeTable();
        var layout = factory.Layout;
        var editor = new NativeEcStageEditorWindow(
            _profile.NativeStages!,
            factory,
            () => Vm?.GetFanControlDiagnostics().CpuStage,
            layout,
            _profile.NativeCustomCpuCeilingRpm,
            _profile.NativeCustomGpuCeilingRpm,
            VerifiedFanAuthority)
        {
            Owner = this,
            DataContext = DataContext
        };
        if (editor.ShowDialog() == true && editor.SavedStages is { } saved)
        {
            _profile.NativeStages = saved.Select(stage => stage.Copy()).ToList();
            _profile.NativeCustomCpuCeilingRpm = editor.SavedCustomCpuCeilingRpm;
            _profile.NativeCustomGpuCeilingRpm = editor.SavedCustomGpuCeilingRpm;
            FinishNativeStageEdit();
        }
    }
}
