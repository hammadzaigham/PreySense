namespace PreySense.Mode;

/// <summary>Offline model of the normal ZGRJ dual-temperature transition branch.
/// Inputs are the effective EC temperatures and counters at a single evaluation.
/// </summary>
internal static class CompassFanTransition
{
    internal readonly record struct FanState(int Stage, byte RiseCount, byte FallCount);
    internal readonly record struct CoolingTargets(int CpuStage, int GpuStage, int CpuRpm, int GpuRpm);
    internal readonly record struct CoolingState(FanState Cpu, FanState Gpu);
    internal readonly record struct TickResult(CoolingState State, CoolingTargets Targets);

    // Replay one external evaluation tick. Consecutive qualifying ticks are a simulation
    // convention until firmware counter lifecycle and cadence are independently verified.
    internal static TickResult AdvanceTick(IReadOnlyList<CompassFanStage> table, CoolingState state,
        byte cpuTemperature, byte gpuTemperature)
    {
        ValidateState(table, state.Cpu, state.Gpu);
        FanState cpu = AdvanceFan(table[state.Cpu.Stage], state.Cpu, cpuTemperature, gpuTemperature);
        FanState gpu = AdvanceFan(table[state.Gpu.Stage], state.Gpu, cpuTemperature, gpuTemperature);
        return new(new(cpu, gpu), new(cpu.Stage, gpu.Stage,
            table[cpu.Stage].CpuTargetRpm, table[gpu.Stage].GpuTargetRpm));
    }

    // The two fan paths evaluate the same temperatures against their own current records.
    // Counters are supplied per evaluation. This models the normal branch, independent of host commands.
    internal static CoolingTargets Evaluate(IReadOnlyList<CompassFanStage> table, FanState cpu, FanState gpu,
        byte cpuTemperature, byte gpuTemperature)
    {
        ValidateState(table, cpu, gpu);
        int cpuStage = EvaluateStage(table[cpu.Stage], cpuTemperature, gpuTemperature, cpu.RiseCount, cpu.FallCount);
        int gpuStage = EvaluateStage(table[gpu.Stage], cpuTemperature, gpuTemperature, gpu.RiseCount, gpu.FallCount);
        return new(cpuStage, gpuStage, table[cpuStage].CpuTargetRpm, table[gpuStage].GpuTargetRpm);
    }

    internal static int EvaluateStage(
        CompassFanStage stage, byte cpuTemperature, byte gpuTemperature,
        byte riseCount, byte fallCount)
    {
        int direction = GetDirection(stage, cpuTemperature, gpuTemperature);
        if (direction > 0)
            return IsReady(stage, riseCount)
                ? Math.Min(stage.Index + 1, CompassFanReference.StageCount - 1) : stage.Index;

        if (direction < 0)
            return IsReady(stage, fallCount) ? Math.Max(stage.Index - 1, 0) : stage.Index;

        return stage.Index;
    }

    private static int GetDirection(CompassFanStage stage, byte cpuTemperature, byte gpuTemperature)
    {
        if (cpuTemperature >= stage.CpuRise || gpuTemperature >= stage.GpuRise)
            return 1;
        return cpuTemperature <= stage.CpuFall && gpuTemperature <= stage.GpuFall ? -1 : 0;
    }

    private static FanState AdvanceFan(CompassFanStage record, FanState state, byte cpuTemperature, byte gpuTemperature)
    {
        int direction = GetDirection(record, cpuTemperature, gpuTemperature);
        byte rise = direction > 0 ? (byte)Math.Min(byte.MaxValue, state.RiseCount + 1) : (byte)0;
        byte fall = direction < 0 ? (byte)Math.Min(byte.MaxValue, state.FallCount + 1) : (byte)0;
        int stage = EvaluateStage(record, cpuTemperature, gpuTemperature, rise, fall);
        return stage != state.Stage ? new(stage, 0, 0) : new(stage, rise, fall);
    }

    private static void ValidateState(IReadOnlyList<CompassFanStage> table, FanState cpu, FanState gpu)
    {
        if (table.Count != CompassFanReference.StageCount)
            throw new ArgumentException("Expected eleven ZGRJ stages.", nameof(table));
        ArgumentOutOfRangeException.ThrowIfGreaterThanOrEqual((uint)cpu.Stage, (uint)table.Count);
        ArgumentOutOfRangeException.ThrowIfGreaterThanOrEqual((uint)gpu.Stage, (uint)table.Count);
    }

    private static bool IsReady(CompassFanStage stage, byte elapsed) =>
        stage.TransitionCounter == 0xFF || elapsed >= stage.TransitionCounter;
}
