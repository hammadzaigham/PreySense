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
    /// When <paramref name="factoryTable"/> is provided, interpolates target RPM, clamps to the stepped factory
    /// reference floor at the effective temperature, and converts to EC boost percentage.
    /// </summary>
    public (int CpuPercent, int GpuPercent, int Stage) EvaluateContinuous(
        int cpuTemp, int gpuTemp, FanStage[] stages, FactoryFanTable? factoryTable = null)
    {
        if (stages == null || stages.Length == 0) return (0, 0, 0);

        int effectiveCpu = UpdateEffectiveTemp(cpuTemp, ref _cpuEffectiveTemp);
        int rawGpu = gpuTemp is > 0 and <= 125 ? gpuTemp : cpuTemp;
        int effectiveGpu = UpdateEffectiveTemp(rawGpu, ref _gpuEffectiveTemp);

        int cpuBoost = EvaluateSingleContinuous(effectiveCpu, stages, gpu: false, factoryTable, out int cpuStage);
        int gpuBoost = EvaluateSingleContinuous(effectiveGpu, stages, gpu: true, factoryTable, out int gpuStage);
        _cpuStage = cpuStage;
        _gpuStage = gpuStage;
        return (cpuBoost, gpuBoost, Math.Max(cpuStage, gpuStage));
    }

    private static int UpdateEffectiveTemp(int currentTemp, ref int? effectiveTemp)
    {
        int clamped = Math.Clamp(currentTemp, 0, 125);
        if (!effectiveTemp.HasValue || clamped > effectiveTemp.Value)
            effectiveTemp = clamped;
        else if (clamped <= effectiveTemp.Value - CoolingHysteresisCelsius)
            effectiveTemp = clamped;
        return effectiveTemp.Value;
    }

    private static int EvaluateSingleContinuous(
        int effectiveTemp,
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

        if (points.Count == 0)
        {
            nearestStage = 0;
            return Math.Clamp(stages[0].BoostPercent(gpu), 0, 100);
        }

        nearestStage = 0;
        for (int i = 0; i < points.Count; i++)
        {
            if (effectiveTemp >= points[i].TempC)
                nearestStage = points[i].StageIndex;
            else
                break;
        }

        if (factoryTable is not null)
        {
            int pointRpmAt(int idx) =>
                factoryTable.EstimateTargetRpmAtTemperature(points[idx].TempC, points[idx].Boost, gpu);

            int requestedRpm;
            if (effectiveTemp <= points[0].TempC)
            {
                requestedRpm = pointRpmAt(0);
            }
            else if (effectiveTemp >= points[^1].TempC)
            {
                requestedRpm = pointRpmAt(points.Count - 1);
            }
            else
            {
                requestedRpm = pointRpmAt(points.Count - 1);
                for (int i = 1; i < points.Count; i++)
                {
                    if (effectiveTemp > points[i].TempC) continue;
                    int t0 = points[i - 1].TempC;
                    int t1 = points[i].TempC;
                    int r0 = pointRpmAt(i - 1);
                    int r1 = pointRpmAt(i);
                    double fraction = t1 == t0 ? 0.0 : (effectiveTemp - t0) / (double)(t1 - t0);
                    requestedRpm = (int)Math.Round(r0 + (r1 - r0) * fraction, MidpointRounding.AwayFromZero);
                    break;
                }
            }

            int factoryFloor = factoryTable.GetSelectableRpmRange(effectiveTemp, gpu).FactoryRpm;
            requestedRpm = Math.Max(requestedRpm, factoryFloor);
            return factoryTable.EstimateBoostPercentAtTemperature(effectiveTemp, requestedRpm, gpu);
        }

        if (effectiveTemp <= points[0].TempC)
            return points[0].Boost;
        if (effectiveTemp >= points[^1].TempC)
            return points[^1].Boost;

        for (int i = 1; i < points.Count; i++)
        {
            if (effectiveTemp > points[i].TempC) continue;
            int t0 = points[i - 1].TempC;
            int t1 = points[i].TempC;
            int b0 = points[i - 1].Boost;
            int b1 = points[i].Boost;
            double fraction = t1 == t0 ? 0.0 : (effectiveTemp - t0) / (double)(t1 - t0);
            return Math.Clamp((int)Math.Round(b0 + (b1 - b0) * fraction, MidpointRounding.AwayFromZero), 0, 100);
        }

        return points[^1].Boost;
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
