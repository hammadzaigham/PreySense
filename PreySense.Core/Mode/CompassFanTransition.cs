namespace PreySense.Mode;

/// <summary>Offline model of the normal ZGRJ dual-temperature transition branch.
/// Inputs are the effective EC temperatures and counters at a single evaluation.
/// </summary>
internal static class CompassFanTransition
{
    internal static int EvaluateStage(
        CompassFanStage stage, byte cpuTemperature, byte gpuTemperature,
        byte riseCount, byte fallCount)
    {
        if (cpuTemperature >= stage.CpuRise || gpuTemperature >= stage.GpuRise)
            return IsReady(stage, riseCount) ? Math.Min(stage.Index + 1, 10) : stage.Index;

        if (cpuTemperature <= stage.CpuFall && gpuTemperature <= stage.GpuFall)
            return IsReady(stage, fallCount) ? Math.Max(stage.Index - 1, 0) : stage.Index;

        return stage.Index;
    }

    private static bool IsReady(CompassFanStage stage, byte elapsed) =>
        stage.TransitionCounter == 0xFF || elapsed >= stage.TransitionCounter;
}
