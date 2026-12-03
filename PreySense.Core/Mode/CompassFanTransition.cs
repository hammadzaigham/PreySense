namespace PreySense.Mode;

/// <summary>Offline model of the normal ZGRJ dual-temperature transition branch.
/// Inputs are the effective EC temperatures and counters at a single evaluation.
/// </summary>
internal static class CompassFanTransition
{
    internal readonly record struct FanState(int Stage, byte RiseCount, byte FallCount);
    internal readonly record struct CoolingTargets(int CpuStage, int GpuStage, int CpuRpm, int GpuRpm);

    // The two fan paths evaluate the same temperatures against their own current records.
    // Counters are supplied per evaluation. This models the normal branch, independent of host commands.
    internal static CoolingTargets Evaluate(IReadOnlyList<CompassFanStage> table, FanState cpu, FanState gpu,
        byte cpuTemperature, byte gpuTemperature)
    {
        if (table.Count != CompassFanReference.StageCount)
            throw new ArgumentException("Expected eleven ZGRJ stages.", nameof(table));
        ArgumentOutOfRangeException.ThrowIfGreaterThanOrEqual((uint)cpu.Stage, (uint)table.Count);
        ArgumentOutOfRangeException.ThrowIfGreaterThanOrEqual((uint)gpu.Stage, (uint)table.Count);
        int cpuStage = EvaluateStage(table[cpu.Stage], cpuTemperature, gpuTemperature, cpu.RiseCount, cpu.FallCount);
        int gpuStage = EvaluateStage(table[gpu.Stage], cpuTemperature, gpuTemperature, gpu.RiseCount, gpu.FallCount);
        return new(cpuStage, gpuStage, table[cpuStage].CpuTargetRpm, table[gpuStage].GpuTargetRpm);
    }

    internal static int EvaluateStage(
        CompassFanStage stage, byte cpuTemperature, byte gpuTemperature,
        byte riseCount, byte fallCount)
    {
        if (cpuTemperature >= stage.CpuRise || gpuTemperature >= stage.GpuRise)
            return IsReady(stage, riseCount)
                ? Math.Min(stage.Index + 1, CompassFanReference.StageCount - 1) : stage.Index;

        if (cpuTemperature <= stage.CpuFall && gpuTemperature <= stage.GpuFall)
            return IsReady(stage, fallCount) ? Math.Max(stage.Index - 1, 0) : stage.Index;

        return stage.Index;
    }

    private static bool IsReady(CompassFanStage stage, byte elapsed) =>
        stage.TransitionCounter == 0xFF || elapsed >= stage.TransitionCounter;
}
