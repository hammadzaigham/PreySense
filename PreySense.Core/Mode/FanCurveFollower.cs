using System.Collections.Generic;

namespace PreySense.Mode;

/// <summary>Immediate boost increases with 3°C cooling hysteresis on decreases; no timer or keepalive.</summary>
public sealed class FanCurveFollower
{
    public const int CoolingHysteresisCelsius = 3;
    private int _cpuStage, _gpuStage;
    private int? _cpuEffectiveTemp, _gpuEffectiveTemp;

    public int CpuStage => _cpuStage;
    public int GpuStage => _gpuStage;
    public int? CpuPendingStage => null;
    public int? GpuPendingStage => null;

    // Discrete stepped evaluation (preserved for migrated legacy curves).
    public (int CpuPercent, int GpuPercent, int Stage) Evaluate(
        int cpuTemp, int gpuTemp, FanStage[] stages, int delaySeconds = 0, long nowMs = 0)
    {
        if (stages == null || stages.Length == 0) return (0, 0, 0);
        _cpuStage = Follow(cpuTemp, stages, false, _cpuStage);
        _gpuStage = Follow(gpuTemp is > 0 and <= 125 ? gpuTemp : cpuTemp, stages, true, _gpuStage);
        return (stages[_cpuStage].CpuBoostPercent, stages[_gpuStage].GpuBoostPercent, Math.Max(_cpuStage, _gpuStage));
    }

    /// <summary>
    /// Continuous piecewise-linear interpolation between user-defined curve points with 3°C cooling hysteresis.
    /// Zero-boost segments follow the stepped factory reference with 0% boost, and low-temperature lead-in
    /// respects stage 0. Hysteresis-adjusted <c>effectiveTemp</c> selects the custom target while
    /// <c>actualTemp</c> selects the current factory baseline for EC boost conversion.
    /// </summary>
    public (int CpuPercent, int GpuPercent, int Stage) EvaluateContinuous(
        int cpuTemp, int gpuTemp, FanStage[] stages, FactoryFanTable? factoryTable = null)
    {
        if (stages == null || stages.Length == 0) return (0, 0, 0);

        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        int effectiveCpu = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp);

        int actualGpu = Math.Clamp(gpuTemp is > 0 and <= 125 ? gpuTemp : cpuTemp, 0, 125);
        int effectiveGpu = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp);

        int cpuBoost = EvaluateSingleContinuous(effectiveCpu, actualCpu, stages, gpu: false, factoryTable, out int cpuStage);
        int gpuBoost = EvaluateSingleContinuous(effectiveGpu, actualGpu, stages, gpu: true, factoryTable, out int gpuStage);
        _cpuStage = cpuStage;
        _gpuStage = gpuStage;
        return (cpuBoost, gpuBoost, Math.Max(cpuStage, gpuStage));
    }

    private static int UpdateEffectiveTemp(int currentTemp, ref int? effectiveTemp)
    {
        if (!effectiveTemp.HasValue || currentTemp > effectiveTemp.Value)
            effectiveTemp = currentTemp;
        else if (currentTemp <= effectiveTemp.Value - CoolingHysteresisCelsius)
            effectiveTemp = currentTemp;
        return effectiveTemp.Value;
    }

    private static int EvaluateSingleContinuous(
        int effectiveTemp,
        int actualTemp,
        FanStage[] stages,
        bool gpu,
        FactoryFanTable? factoryTable,
        out int nearestStage)
    {
        var points = new List<(int TempC, int Boost, int StageIndex)>(stages.Length);
        for (int i = 0; i < stages.Length - 1; i++)
        {
            int rise = stages[i].RiseCelsius(gpu);
            if (rise >= FanStage.DisabledTripCelsius)
                break;
            int clampedTemp = Math.Clamp(rise, 1, FanStage.DisabledTripCelsius - 1);
            if (points.Count > 0 && clampedTemp <= points[^1].TempC)
                clampedTemp = Math.Min(FanStage.DisabledTripCelsius - 1, points[^1].TempC + 1);
            points.Add((clampedTemp, Math.Clamp(stages[i + 1].BoostPercent(gpu), 0, 100), i + 1));
        }

        int leadInBoost = Math.Clamp(stages[0].BoostPercent(gpu), 0, 100);
        if (points.Count == 0 || effectiveTemp < points[0].TempC)
        {
            nearestStage = 0;
            if (factoryTable is null || leadInBoost == 0)
                return leadInBoost;
            int leadInRpm = factoryTable.EstimateCustomTargetRpm(0, leadInBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(leadInRpm, floor), gpu);
        }

        nearestStage = 0;
        for (int i = 0; i < points.Count; i++)
        {
            if (effectiveTemp >= points[i].TempC)
                nearestStage = points[i].StageIndex;
            else
                break;
        }

        if (effectiveTemp >= points[^1].TempC)
        {
            int lastBoost = points[^1].Boost;
            if (factoryTable is null || lastBoost == 0)
                return lastBoost;
            int tailRpm = factoryTable.EstimateTargetRpmAtTemperature(points[^1].TempC, lastBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(tailRpm, floor), gpu);
        }

        for (int i = 1; i < points.Count; i++)
        {
            if (effectiveTemp > points[i].TempC) continue;
            int t0 = points[i - 1].TempC;
            int t1 = points[i].TempC;
            int b0 = points[i - 1].Boost;
            int b1 = points[i].Boost;

            if (b0 == 0 && b1 == 0)
                return 0;

            double fraction = t1 == t0 ? 0.0 : (effectiveTemp - t0) / (double)(t1 - t0);
            if (factoryTable is null)
                return Math.Clamp((int)Math.Round(b0 + (b1 - b0) * fraction, MidpointRounding.AwayFromZero), 0, 100);

            int r0 = factoryTable.EstimateTargetRpmAtTemperature(t0, b0, gpu);
            int r1 = factoryTable.EstimateTargetRpmAtTemperature(t1, b1, gpu);
            int requestedRpm = (int)Math.Round(r0 + (r1 - r0) * fraction, MidpointRounding.AwayFromZero);
            int factoryFloor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(requestedRpm, factoryFloor), gpu);
        }

        return 0;
    }

    private static bool Reached(int temperature, int rise) => rise < FanStage.DisabledTripCelsius && temperature >= rise;
    private static bool Cooled(int temperature, int rise) =>
        rise >= FanStage.DisabledTripCelsius || temperature <= rise - CoolingHysteresisCelsius;
    private static int Follow(int temperature, FanStage[] stages, bool gpu, int current)
    {
        int stage = Math.Clamp(current, 0, stages.Length - 1);
        int Rise(int index) => stages[index].RiseCelsius(gpu);
        while (stage < stages.Length - 1 && Reached(temperature, Rise(stage))) stage++;
        while (stage > 0 && Cooled(temperature, Rise(stage - 1))) stage--;
        return stage;
    }

    public void Reset()
    {
        _cpuStage = _gpuStage = 0;
        _cpuEffectiveTemp = _gpuEffectiveTemp = null;
    }
}
