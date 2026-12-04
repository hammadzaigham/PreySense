using System.Collections.Generic;

namespace PreySense.Mode;

/// <summary>
/// Optional live package thermal hints for Software demand smoothing only.
/// <see cref="EffectiveThermalLimitC"/> is verified PROCHOT/TCC activation (°C), not TjMax.
/// Never alters user RPM targets — only how quickly the curve sees package temperature.
/// </summary>
public readonly record struct SoftwareCpuThermalHints(
    bool ActiveThermalStatus = false,
    int? EffectiveThermalLimitC = null);

/// <summary>
/// Software-only CPU thermal-demand filter. Two-zone design: power-aware asymmetric EMA for
/// normal demand, and immediate upward raw tracking near a verified thermal limit or when
/// live internal package thermal/critical status is asserted. No intermediate acceleration band.
/// Displayed package temperature is never altered here.
/// </summary>
public sealed class SoftwareCpuTempFilter
{
    /// <summary>Conservative rising time constant when package power is unavailable or invalid.</summary>
    public const double DefaultTimeConstantSeconds = 3.0;

    /// <summary>
    /// Default immediate upward raw-tracking ceiling when no verified effective thermal limit is available.
    /// </summary>
    public const int DefaultImmediateRawTempC = 95;

    /// <summary>Backward-compatible alias for <see cref="DefaultImmediateRawTempC"/>.</summary>
    public const int DefaultSafetyOverrideTempC = DefaultImmediateRawTempC;

    public const double RisingQuietTauSeconds = 5.5;
    public const double RisingLoadedTauSeconds = 1.75;
    public const double FallingTauSeconds = 4.5;

    /// <summary>Universal Software rising-tau quiet RAPL breakpoint (calibrated on PHN16S-71; not a per-CPU optimum).</summary>
    public const float QuietPackagePowerWatts = 18f;

    /// <summary>Universal Software rising-tau loaded RAPL breakpoint (calibrated on PHN16S-71; not a per-CPU optimum).</summary>
    public const float LoadedPackagePowerWatts = 35f;

    private readonly int _defaultImmediateRawTempC;
    private double? _smoothedTempC;
    private long _lastTimestampMs;

    public SoftwareCpuTempFilter(
        double timeConstantSeconds = DefaultTimeConstantSeconds,
        int safetyOverrideTempC = DefaultImmediateRawTempC)
    {
        // timeConstantSeconds retained for call-site compatibility; production uses adaptive taus.
        _ = timeConstantSeconds;
        _defaultImmediateRawTempC = safetyOverrideTempC > 0 ? safetyOverrideTempC : DefaultImmediateRawTempC;
    }

    /// <summary>Current internal EMA state (°C), if seeded.</summary>
    public double? SmoothedTempC => _smoothedTempC;

    public void Reset()
    {
        _smoothedTempC = null;
        _lastTimestampMs = 0;
    }

    public int Update(int? rawCpuTempC, long nowMs) =>
        Update(rawCpuTempC, packagePowerWatts: null, nowMs, hints: default);

    public int Update(int? rawCpuTempC, float? packagePowerWatts, long nowMs) =>
        Update(rawCpuTempC, packagePowerWatts, nowMs, hints: default);

    public int Update(
        int? rawCpuTempC,
        float? packagePowerWatts,
        long nowMs,
        SoftwareCpuThermalHints hints,
        bool freezeFalling = false)
    {
        if (rawCpuTempC is not int raw || raw <= 0 || raw > 125)
            return _smoothedTempC.HasValue ? (int)Math.Round(_smoothedTempC.Value) : 0;

        int immediateRawTempC = IntelCpuTemperature.ResolveImmediateRawTempC(
            hints.EffectiveThermalLimitC, _defaultImmediateRawTempC);
        bool immediateZone = hints.ActiveThermalStatus || raw >= immediateRawTempC;

        if (!_smoothedTempC.HasValue || _lastTimestampMs <= 0)
        {
            _smoothedTempC = raw;
            _lastTimestampMs = nowMs;
            return raw;
        }

        // Duplicate / non-advancing timestamps must not reseeds the EMA to raw.
        if (nowMs <= _lastTimestampMs)
        {
            if (immediateZone && raw > _smoothedTempC.Value)
                _smoothedTempC = raw;
            return (int)Math.Round(_smoothedTempC.Value);
        }

        bool rising = raw > _smoothedTempC.Value;

        // Immediate zone: track upward raw instantly; never snap the EMA down — fall with 4.5 s.
        if (immediateZone && rising)
        {
            _smoothedTempC = raw;
            _lastTimestampMs = nowMs;
            return raw;
        }

        // CPU last-valid grace: hold smoothed demand (no falling decay); still allow rises.
        if (freezeFalling && !rising)
        {
            _lastTimestampMs = nowMs;
            return (int)Math.Round(_smoothedTempC.Value);
        }

        double dtSec = Math.Clamp((nowMs - _lastTimestampMs) / 1000.0, 0.0, 30.0);
        double tau = rising ? ResolveRisingTau(packagePowerWatts) : FallingTauSeconds;
        double alpha = 1.0 - Math.Exp(-dtSec / tau);
        _smoothedTempC = _smoothedTempC.Value + alpha * (raw - _smoothedTempC.Value);
        _lastTimestampMs = nowMs;

        return (int)Math.Round(_smoothedTempC.Value);
    }

    private static double ResolveRisingTau(float? packagePowerWatts)
    {
        if (packagePowerWatts is float power && float.IsFinite(power) && power > 0f)
        {
            double t = Math.Clamp(
                (power - QuietPackagePowerWatts) / (LoadedPackagePowerWatts - QuietPackagePowerWatts),
                0.0,
                1.0);
            return RisingQuietTauSeconds + (RisingLoadedTauSeconds - RisingQuietTauSeconds) * t;
        }

        // Missing/invalid RAPL: always the conservative 3 s rise (never quiet 5.5 s).
        return DefaultTimeConstantSeconds;
    }
}

/// <summary>Immediate boost increases with configurable cooling hysteresis and decrease delay; no timer or keepalive.</summary>
public sealed class FanCurveFollower
{
    public const int CoolingHysteresisCelsius = 3;
    private int _cpuStage, _gpuStage;
    private int? _cpuEffectiveTemp, _gpuEffectiveTemp;
    private int? _cpuLastAppliedBoost, _gpuLastAppliedBoost;
    private long? _cpuDecreasePendingSinceMs, _gpuDecreasePendingSinceMs;

    public int CpuStage => _cpuStage;
    public int GpuStage => _gpuStage;
    public int? CpuPendingStage => null;
    public int? GpuPendingStage => null;

    // Discrete stepped evaluation (preserved for migrated legacy curves).
    public (int CpuPercent, int GpuPercent, int Stage) Evaluate(
        int cpuTemp, int gpuTemp, FanStage[] stages, int delaySeconds = 0, long nowMs = 0,
        int hysteresisCelsius = CoolingHysteresisCelsius,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature)
    {
        if (stages == null || stages.Length == 0) return (0, 0, 0);
        int clampedHyst = Math.Clamp(hysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        long effectiveNow = nowMs > 0 ? nowMs : Environment.TickCount64;
        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        var (excludeGpu, actualGpu) = ResolveGpuChannel(actualCpu, gpuTemp, gpuThermalPolicy);
        _cpuStage = Follow(actualCpu, stages, false, _cpuStage, clampedHyst);
        if (excludeGpu)
        {
            // Both fans follow the CPU stage along the paired stage table.
            _gpuStage = _cpuStage;
            _gpuEffectiveTemp = null;
            int cpuBoostAsleep = ApplyDecreaseDelay(stages[_cpuStage].CpuBoostPercent, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
            int gpuBoostAsleep = ApplyDecreaseDelay(stages[_cpuStage].GpuBoostPercent, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
            return (cpuBoostAsleep, gpuBoostAsleep, _cpuStage);
        }

        _gpuStage = Follow(actualGpu, stages, true, _gpuStage, clampedHyst);
        int cpuBoost = ApplyDecreaseDelay(stages[_cpuStage].CpuBoostPercent, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
        int gpuBoost = ApplyDecreaseDelay(stages[_gpuStage].GpuBoostPercent, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
        return (cpuBoost, gpuBoost, Math.Max(_cpuStage, _gpuStage));
    }

    /// <summary>Evaluates boost percentage at a single steady temperature using the shared curve rules.</summary>
    public static int EvaluateBoostAtTemperature(
        FanCurveProfile profile,
        int temperatureC,
        bool gpu,
        FactoryFanTable? factoryTable,
        bool absoluteOfMaxRpm = false)
    {
        if (profile is null) return 0;
        int temp = Math.Clamp(temperatureC, 0, 125);
        if (profile.SoftwareCoolingPoints is { Count: > 0 } shared)
            return absoluteOfMaxRpm && factoryTable is not null && shared[0].CpuTargetRpm.HasValue
                ? factoryTable.EstimateAbsoluteBoostPercent(EvaluateTargetRpmAtTemperature(profile, temp, gpu, factoryTable, true), gpu)
                : EvaluateCoolingDemandAtTemperature(shared, temp, gpu);
        if (absoluteOfMaxRpm && factoryTable is not null)
            return factoryTable.EstimateAbsoluteBoostPercent(EvaluateAbsoluteRpm(profile, temp, gpu, factoryTable), gpu);
        var points = profile.GetPoints(gpu);
        int leadIn = gpu ? profile.LeadInGpuBoostPercent : profile.LeadInCpuBoostPercent;
        if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped)
        {
            int stage = 0;
            for (int i = 0; i < points.Count; i++)
            {
                if (temp >= points[i].TempC) stage = i + 1;
                else break;
            }
            return PointBoostForStage(points, stage, leadIn);
        }
        return EvaluateSingleContinuousPoints(temp, temp, points, leadIn, gpu, factoryTable, out _);
    }

    /// <summary>Evaluates the target RPM at a single steady temperature using the shared curve rules and factory-headroom formula.</summary>
    public static int EvaluateTargetRpmAtTemperature(
        FanCurveProfile profile,
        int temperatureC,
        bool gpu,
        FactoryFanTable factoryTable,
        bool absoluteOfMaxRpm = false)
    {
        if (profile.SoftwareCoolingPoints is { Count: > 0 } shared)
        {
            if (absoluteOfMaxRpm && shared[0].CpuTargetRpm.HasValue)
                return EvaluateSharedTargetRpm(shared, EvaluateCoolingPosition(shared, temperatureC, gpu, out _), gpu, factoryTable.MaxRpm(gpu));

            int demand = EvaluateCoolingDemandAtTemperature(shared, temperatureC, gpu);
            return absoluteOfMaxRpm
                ? factoryTable.EstimateAbsoluteTargetRpm(demand, gpu)
                : factoryTable.EstimateTargetRpmAtTemperature(temperatureC, demand, gpu);
        }
        if (absoluteOfMaxRpm)
            return EvaluateAbsoluteRpm(profile, Math.Clamp(temperatureC, 0, 125), gpu, factoryTable);
        int boost = EvaluateBoostAtTemperature(profile, temperatureC, gpu, factoryTable);
        return factoryTable.EstimateTargetRpmAtTemperature(temperatureC, boost, gpu);
    }

    /// <summary>
    /// Absolute Software target: explicit <see cref="FanControlPoint.TargetRpm"/> when set,
    /// otherwise <see cref="FactoryFanTable.EstimateAbsoluteTargetRpm"/> of BoostPercent (0..Max).
    /// Does not apply factory-curve floors.
    /// </summary>
    public static int GetAbsolutePointTarget(FanControlPoint point, bool gpu, FactoryFanTable factory) =>
        Math.Clamp(
            point.TargetRpm ?? factory.EstimateAbsoluteTargetRpm(point.BoostPercent, gpu),
            0,
            factory.MaxRpm(gpu));

    /// <summary>
    /// Absolute lead-in RPM as percent of Max (0..Max). Factory stage-0 RPM is not a floor.
    /// </summary>
    public static int GetAbsoluteLeadIn(FanCurveProfile profile, bool gpu, FactoryFanTable factory) =>
        factory.EstimateAbsoluteTargetRpm(gpu ? profile.LeadInGpuBoostPercent : profile.LeadInCpuBoostPercent, gpu);

    private static int EvaluateAbsoluteRpm(FanCurveProfile profile, int temperature, bool gpu, FactoryFanTable factory, int? heldStage = null)
    {
        var points = profile.GetPoints(gpu);
        if (points.Count == 0)
            return GetAbsoluteLeadIn(profile, gpu, factory);
        int stage = heldStage ?? FollowPoints(temperature, points, -1, 0);
        if (stage <= 0)
            return GetAbsolutePointTarget(points[0], gpu, factory);
        var left = points[Math.Min(stage, points.Count) - 1];
        int rpm = GetAbsolutePointTarget(left, gpu, factory);
        if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped || stage >= points.Count || heldStage is not null && temperature < left.TempC)
            return rpm;
        var right = points[stage];
        double fraction = (temperature - left.TempC) / (double)(right.TempC - left.TempC);
        return (int)Math.Round(rpm + (GetAbsolutePointTarget(right, gpu, factory) - rpm) * fraction);
    }

    /// <summary>
    /// Evaluates a Software Custom curve directly in absolute RPM without 0..100 integer percent quantization.
    /// Used by closed-loop native-table Software Custom controllers (e.g. PHN16-71 ZGRJ).
    /// </summary>
    public (int CpuRpm, int GpuRpm, int Stage) EvaluateAbsoluteRpmProfile(
        int cpuTemp,
        int gpuTemp,
        FanCurveProfile profile,
        int minCpuRpm,
        int maxCpuRpm,
        int minGpuRpm,
        int maxGpuRpm,
        long nowMs = 0,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature)
    {
        if (profile is null) return (minCpuRpm, minGpuRpm, 0);
        int clampedHyst = Math.Clamp(profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        int delaySeconds = Math.Clamp(profile.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
        long effectiveNow = nowMs > 0 ? nowMs : Environment.TickCount64;

        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        var (excludeGpu, actualGpu) = ResolveGpuChannel(actualCpu, gpuTemp, gpuThermalPolicy);

        int safeMinCpu = Math.Max(0, minCpuRpm);
        int safeMaxCpu = Math.Max(safeMinCpu, maxCpuRpm);
        int safeMinGpu = Math.Max(0, minGpuRpm);
        int safeMaxGpu = Math.Max(safeMinGpu, maxGpuRpm);

        if (profile.SoftwareCoolingPoints is { Count: > 0 } shared)
        {
            int cpuTempWithHysteresis = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
            int rawCpu, rawGpu, stage;
            if (excludeGpu)
            {
                _gpuEffectiveTemp = null;
                if (shared[0].CpuTargetRpm.HasValue)
                {
                    double position = EvaluateCoolingPosition(shared, cpuTempWithHysteresis, false, out stage);
                    rawCpu = EvaluateSharedTargetRpm(shared, position, false, safeMaxCpu, safeMinCpu);
                    rawGpu = EvaluateSharedTargetRpm(shared, position, true, safeMaxGpu, safeMinGpu);
                }
                else
                {
                    int demand = EvaluateCoolingDemandAtTemperature(shared, cpuTempWithHysteresis, false, out stage);
                    rawCpu = Math.Clamp((int)Math.Round(safeMaxCpu * demand / 100.0, MidpointRounding.AwayFromZero), safeMinCpu, safeMaxCpu);
                    rawGpu = Math.Clamp((int)Math.Round(safeMaxGpu * demand / 100.0, MidpointRounding.AwayFromZero), safeMinGpu, safeMaxGpu);
                }
            }
            else
            {
                int gpuTempWithHysteresis = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
                if (shared[0].CpuTargetRpm.HasValue)
                {
                    double position = SharedCoolingPosition(shared, cpuTempWithHysteresis, gpuTempWithHysteresis, out stage);
                    rawCpu = EvaluateSharedTargetRpm(shared, position, false, safeMaxCpu, safeMinCpu);
                    rawGpu = EvaluateSharedTargetRpm(shared, position, true, safeMaxGpu, safeMinGpu);
                }
                else
                {
                    int cpuDemand = EvaluateCoolingDemandAtTemperature(shared, cpuTempWithHysteresis, false, out int cpuPoint);
                    int gpuDemand = EvaluateCoolingDemandAtTemperature(shared, gpuTempWithHysteresis, true, out int gpuPoint);
                    int demand = Math.Max(cpuDemand, gpuDemand);
                    rawCpu = Math.Clamp((int)Math.Round(safeMaxCpu * demand / 100.0, MidpointRounding.AwayFromZero), safeMinCpu, safeMaxCpu);
                    rawGpu = Math.Clamp((int)Math.Round(safeMaxGpu * demand / 100.0, MidpointRounding.AwayFromZero), safeMinGpu, safeMaxGpu);
                    stage = cpuDemand == gpuDemand ? Math.Max(cpuPoint, gpuPoint) : cpuDemand > gpuDemand ? cpuPoint : gpuPoint;
                }
            }
            int cpuRpm = ApplyDecreaseDelay(rawCpu, safeMinCpu, safeMaxCpu, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
            int gpuRpm = ApplyDecreaseDelay(rawGpu, safeMinGpu, safeMaxGpu, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
            _cpuStage = _gpuStage = stage;
            return (cpuRpm, gpuRpm, stage);
        }

        int rawCpuRpm;
        int rawGpuRpm;
        int cpuStage;
        int gpuStage;

        if (excludeGpu)
        {
            // Independent curves: evaluate each fan's curve at the CPU temperature (CPU position).
            if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped)
            {
                cpuStage = FollowPoints(actualCpu, profile.CpuPoints, _cpuStage, clampedHyst);
                gpuStage = FollowPoints(actualCpu, profile.GpuPoints, _gpuStage, clampedHyst);
                rawCpuRpm = EvaluateAbsoluteRpmBounded(profile, actualCpu, false, safeMinCpu, safeMaxCpu, cpuStage);
                rawGpuRpm = EvaluateAbsoluteRpmBounded(profile, actualCpu, true, safeMinGpu, safeMaxGpu, gpuStage);
            }
            else
            {
                int effectiveCpu = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
                _gpuEffectiveTemp = null;
                cpuStage = FollowPoints(effectiveCpu, profile.CpuPoints, 0, 0);
                gpuStage = FollowPoints(effectiveCpu, profile.GpuPoints, 0, 0);
                rawCpuRpm = EvaluateAbsoluteRpmBounded(profile, effectiveCpu, false, safeMinCpu, safeMaxCpu, cpuStage);
                rawGpuRpm = EvaluateAbsoluteRpmBounded(profile, effectiveCpu, true, safeMinGpu, safeMaxGpu, gpuStage);
            }
        }
        else if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped)
        {
            cpuStage = FollowPoints(actualCpu, profile.CpuPoints, _cpuStage, clampedHyst);
            gpuStage = FollowPoints(actualGpu, profile.GpuPoints, _gpuStage, clampedHyst);
            rawCpuRpm = EvaluateAbsoluteRpmBounded(profile, actualCpu, false, safeMinCpu, safeMaxCpu, cpuStage);
            rawGpuRpm = EvaluateAbsoluteRpmBounded(profile, actualGpu, true, safeMinGpu, safeMaxGpu, gpuStage);
        }
        else
        {
            int effectiveCpu = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
            int effectiveGpu = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
            cpuStage = FollowPoints(effectiveCpu, profile.CpuPoints, 0, 0);
            gpuStage = FollowPoints(effectiveGpu, profile.GpuPoints, 0, 0);
            rawCpuRpm = EvaluateAbsoluteRpmBounded(profile, effectiveCpu, false, safeMinCpu, safeMaxCpu, cpuStage);
            rawGpuRpm = EvaluateAbsoluteRpmBounded(profile, effectiveGpu, true, safeMinGpu, safeMaxGpu, gpuStage);
        }

        _cpuStage = cpuStage;
        _gpuStage = gpuStage;
        int appliedCpu = ApplyDecreaseDelay(rawCpuRpm, safeMinCpu, safeMaxCpu, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
        int appliedGpu = ApplyDecreaseDelay(rawGpuRpm, safeMinGpu, safeMaxGpu, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
        return (appliedCpu, appliedGpu, Math.Max(cpuStage, gpuStage));
    }

    private static int EvaluateAbsoluteRpmBounded(
        FanCurveProfile profile,
        int temperature,
        bool gpu,
        int minRpm,
        int maxRpm,
        int? heldStage = null)
    {
        var points = profile.GetPoints(gpu);
        int stage = heldStage ?? FollowPoints(temperature, points, -1, 0);
        if (stage <= 0 || points.Count == 0)
        {
            int leadPct = Math.Clamp(gpu ? profile.LeadInGpuBoostPercent : profile.LeadInCpuBoostPercent, 0, 100);
            int leadRpm = (int)Math.Round(maxRpm * leadPct / 100.0, MidpointRounding.AwayFromZero);
            return Math.Clamp(leadRpm, minRpm, maxRpm);
        }

        int PointRpm(FanControlPoint pt)
        {
            int raw = pt.TargetRpm ?? (int)Math.Round(maxRpm * Math.Clamp(pt.BoostPercent, 0, 100) / 100.0, MidpointRounding.AwayFromZero);
            return Math.Clamp(raw, minRpm, maxRpm);
        }

        var left = points[Math.Min(stage, points.Count) - 1];
        int rpm = PointRpm(left);
        if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped || stage >= points.Count || (heldStage is not null && temperature < left.TempC))
            return rpm;
        var right = points[stage];
        double fraction = (temperature - left.TempC) / (double)(right.TempC - left.TempC);
        return Math.Clamp((int)Math.Round(rpm + (PointRpm(right) - rpm) * fraction, MidpointRounding.AwayFromZero), minRpm, maxRpm);
    }

    /// <summary>Evaluates shared Software cooling, with independent control retained for saved legacy profiles.</summary>
    public (int CpuPercent, int GpuPercent, int Stage) EvaluateProfile(
        int cpuTemp,
        int gpuTemp,
        FanCurveProfile profile,
        FactoryFanTable? factoryTable = null,
        long nowMs = 0,
        bool absoluteOfMaxRpm = false,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature)
    {
        if (profile is null) return (0, 0, 0);
        int clampedHyst = Math.Clamp(profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        int delaySeconds = Math.Clamp(profile.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
        long effectiveNow = nowMs > 0 ? nowMs : Environment.TickCount64;

        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        var (excludeGpu, actualGpu) = ResolveGpuChannel(actualCpu, gpuTemp, gpuThermalPolicy);

        if (profile.SoftwareCoolingPoints is { Count: > 0 } shared)
        {
            int cpuTempWithHysteresis = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
            if (absoluteOfMaxRpm && factoryTable is not null && shared[0].CpuTargetRpm.HasValue)
            {
                double position;
                int sharedStage;
                if (excludeGpu)
                {
                    _gpuEffectiveTemp = null;
                    position = EvaluateCoolingPosition(shared, cpuTempWithHysteresis, false, out sharedStage);
                }
                else
                {
                    int gpuTempWithHysteresis = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
                    position = SharedCoolingPosition(shared, cpuTempWithHysteresis, gpuTempWithHysteresis, out sharedStage);
                }
                _cpuStage = _gpuStage = sharedStage;
                int cpuRequest = factoryTable.EstimateAbsoluteBoostPercent(EvaluateSharedTargetRpm(shared, position, false, factoryTable.MaxRpm(false)));
                int gpuRequest = factoryTable.EstimateAbsoluteBoostPercent(EvaluateSharedTargetRpm(shared, position, true, factoryTable.MaxRpm(true)), true);
                return (
                    ApplyDecreaseDelay(cpuRequest, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs),
                    ApplyDecreaseDelay(gpuRequest, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs),
                    sharedStage);
            }

            int cpuDemand = EvaluateCoolingDemandAtTemperature(shared, cpuTempWithHysteresis, false, out int cpuPoint);
            int demand;
            int stage;
            if (excludeGpu)
            {
                _gpuEffectiveTemp = null;
                demand = cpuDemand;
                stage = cpuPoint;
            }
            else
            {
                int gpuTempWithHysteresis = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
                int gpuDemand = EvaluateCoolingDemandAtTemperature(shared, gpuTempWithHysteresis, true, out int gpuPoint);
                demand = Math.Max(cpuDemand, gpuDemand);
                stage = cpuDemand == gpuDemand ? Math.Max(cpuPoint, gpuPoint) : cpuDemand > gpuDemand ? cpuPoint : gpuPoint;
            }
            int boost = ApplyDecreaseDelay(demand, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
            _gpuLastAppliedBoost = boost;
            _gpuDecreasePendingSinceMs = null;
            _cpuStage = _gpuStage = stage;
            // Both current transports take percentages. The hybrid baseline scales each request
            // against its fan maximum, while the OEM path applies it to available headroom.
            return (boost, boost, stage);
        }

        int rawCpuBoost;
        int rawGpuBoost;
        int cpuStage;
        int gpuStage;

        var absoluteTable = absoluteOfMaxRpm ? factoryTable : null;
        int curveGpuTemp = excludeGpu ? actualCpu : actualGpu;
        if (excludeGpu)
            _gpuEffectiveTemp = null;

        if (profile.InterpolationMode == FanCurveInterpolationMode.Stepped)
        {
            cpuStage = FollowPoints(actualCpu, profile.CpuPoints, _cpuStage, clampedHyst);
            gpuStage = FollowPoints(curveGpuTemp, profile.GpuPoints, _gpuStage, clampedHyst);
            rawCpuBoost = absoluteTable is null
                ? PointBoostForStage(profile.CpuPoints, cpuStage, profile.LeadInCpuBoostPercent)
                : absoluteTable.EstimateAbsoluteBoostPercent(EvaluateAbsoluteRpm(profile, actualCpu, false, absoluteTable, cpuStage), false);
            rawGpuBoost = absoluteTable is null
                ? PointBoostForStage(profile.GpuPoints, gpuStage, profile.LeadInGpuBoostPercent)
                : absoluteTable.EstimateAbsoluteBoostPercent(EvaluateAbsoluteRpm(profile, curveGpuTemp, true, absoluteTable, gpuStage), true);
        }
        else
        {
            int effectiveCpu = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
            int effectiveGpu = excludeGpu
                ? effectiveCpu
                : UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
            if (absoluteTable is null)
            {
                rawCpuBoost = EvaluateSingleContinuousPoints(effectiveCpu, actualCpu, profile.CpuPoints, profile.LeadInCpuBoostPercent, gpu: false, factoryTable, out cpuStage);
                rawGpuBoost = EvaluateSingleContinuousPoints(effectiveGpu, curveGpuTemp, profile.GpuPoints, profile.LeadInGpuBoostPercent, gpu: true, factoryTable, out gpuStage);
            }
            else
            {
                cpuStage = FollowPoints(effectiveCpu, profile.CpuPoints, 0, 0);
                gpuStage = FollowPoints(effectiveGpu, profile.GpuPoints, 0, 0);
                rawCpuBoost = absoluteTable.EstimateAbsoluteBoostPercent(EvaluateAbsoluteRpm(profile, effectiveCpu, false, absoluteTable, cpuStage), false);
                rawGpuBoost = absoluteTable.EstimateAbsoluteBoostPercent(EvaluateAbsoluteRpm(profile, effectiveGpu, true, absoluteTable, gpuStage), true);
            }
        }

        _cpuStage = cpuStage;
        _gpuStage = gpuStage;
        int cpuBoost = ApplyDecreaseDelay(rawCpuBoost, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
        int gpuBoost = ApplyDecreaseDelay(rawGpuBoost, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
        return (cpuBoost, gpuBoost, Math.Max(cpuStage, gpuStage));
    }

    private static int EvaluateSharedTargetRpm(IReadOnlyList<SoftwareCoolingPoint> points,
        double position, bool gpu, int max, int min = 0)
    {
        int left = (int)position;
        int right = Math.Min(left + 1, points.Count - 1);
        int start = Math.Clamp(points[left].TargetRpm(gpu)!.Value, min, max);
        int end = Math.Clamp(points[right].TargetRpm(gpu)!.Value, min, max);
        return (int)Math.Round(start + (end - start) * (position - left), MidpointRounding.AwayFromZero);
    }

    private static double SharedCoolingPosition(IReadOnlyList<SoftwareCoolingPoint> points,
        int cpuTemperature, int gpuTemperature, out int stage)
    {
        double cpuPosition = EvaluateCoolingPosition(points, cpuTemperature, false, out int cpuStage);
        double gpuPosition = EvaluateCoolingPosition(points, gpuTemperature, true, out int gpuStage);
        stage = cpuPosition == gpuPosition ? Math.Max(cpuStage, gpuStage)
            : cpuPosition > gpuPosition ? cpuStage : gpuStage;
        return Math.Max(cpuPosition, gpuPosition);
    }

    private static double EvaluateCoolingPosition(IReadOnlyList<SoftwareCoolingPoint> points,
        int temperature, bool gpu, out int stage)
    {
        stage = 0;
        if (temperature < points[0].Temperature(gpu)) return 0;
        stage = 1;
        while (stage < points.Count && temperature >= points[stage].Temperature(gpu))
            stage++;
        int left = stage - 1;
        if (stage == points.Count) return left;
        int low = points[left].Temperature(gpu);
        return left + (temperature - low) / (double)(points[stage].Temperature(gpu) - low);
    }

    public static int EvaluateCoolingDemandAtTemperature(IReadOnlyList<SoftwareCoolingPoint> points, int temperature, bool gpu) =>
        EvaluateCoolingDemandAtTemperature(points, temperature, gpu, out _);

    private static int EvaluateCoolingDemandAtTemperature(
        IReadOnlyList<SoftwareCoolingPoint> points, int temperature, bool gpu, out int stage)
    {
        stage = 0;
        if (points.Count == 0) return 0;
        if (temperature < points[0].Temperature(gpu)) return points[0].CoolingPercent;

        stage = 1;
        for (int i = 1; i < points.Count; i++)
        {
            var right = points[i];
            if (temperature >= right.Temperature(gpu))
            {
                stage = i + 1;
                continue;
            }
            var left = points[i - 1];
            int offset = temperature - left.Temperature(gpu);
            int width = right.Temperature(gpu) - left.Temperature(gpu);
            double demand = left.CoolingPercent + (right.CoolingPercent - left.CoolingPercent) * (double)offset / width;
            return (int)Math.Round(demand, MidpointRounding.AwayFromZero);
        }
        return points[^1].CoolingPercent;
    }

    /// <summary>
    /// Continuous piecewise-linear interpolation between user-defined curve points with 3°C cooling hysteresis.
    /// Zero-boost segments follow the stepped factory reference with 0% boost, and low-temperature lead-in
    /// respects stage 0. Hysteresis-adjusted <c>effectiveTemp</c> selects the custom target while
    /// <c>actualTemp</c> selects the current factory baseline for EC boost conversion.
    /// </summary>
    public (int CpuPercent, int GpuPercent, int Stage) EvaluateContinuous(
        int cpuTemp, int gpuTemp, FanStage[] stages, FactoryFanTable? factoryTable = null,
        int hysteresisCelsius = CoolingHysteresisCelsius, int delaySeconds = 0, long nowMs = 0,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature)
    {
        if (stages == null || stages.Length == 0) return (0, 0, 0);
        int clampedHyst = Math.Clamp(hysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        long effectiveNow = nowMs > 0 ? nowMs : Environment.TickCount64;

        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        int effectiveCpu = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
        var (excludeGpu, actualGpu) = ResolveGpuChannel(actualCpu, gpuTemp, gpuThermalPolicy);

        int rawCpuBoost = EvaluateSingleContinuous(effectiveCpu, actualCpu, stages, gpu: false, factoryTable, out int cpuStage);
        int rawGpuBoost;
        int gpuStage;
        if (excludeGpu)
        {
            _gpuEffectiveTemp = null;
            rawGpuBoost = EvaluateSingleContinuous(effectiveCpu, actualCpu, stages, gpu: true, factoryTable, out gpuStage);
        }
        else
        {
            int effectiveGpu = UpdateEffectiveTemp(actualGpu, ref _gpuEffectiveTemp, clampedHyst);
            rawGpuBoost = EvaluateSingleContinuous(effectiveGpu, actualGpu, stages, gpu: true, factoryTable, out gpuStage);
        }
        _cpuStage = cpuStage;
        _gpuStage = gpuStage;
        int cpuBoost = ApplyDecreaseDelay(rawCpuBoost, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs);
        int gpuBoost = ApplyDecreaseDelay(rawGpuBoost, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs);
        return (cpuBoost, gpuBoost, Math.Max(cpuStage, gpuStage));
    }

    /// <summary>
    /// Maps a Software GPU thermal policy to an exclude flag and the temperature used for the GPU channel.
    /// Confirmed sleep excludes the GPU channel entirely (caller must not feed CPU into the GPU axis).
    /// </summary>
    internal static (bool ExcludeGpu, int GpuTempC) ResolveGpuChannel(
        int actualCpuTempC,
        int gpuTempC,
        SoftwareGpuThermalPolicy policy)
    {
        if (policy == SoftwareGpuThermalPolicy.ExcludeAsleep)
            return (true, actualCpuTempC);

        if (policy == SoftwareGpuThermalPolicy.UseMeasuredTemperature && gpuTempC is > 0 and <= 125)
            return (false, Math.Clamp(gpuTempC, 0, 125));

        // FallbackToCpuTemperature, or Measured without a usable sample.
        int fallback = gpuTempC is > 0 and <= 125 ? gpuTempC : actualCpuTempC;
        return (false, Math.Clamp(fallback, 0, 125));
    }

    private static int UpdateEffectiveTemp(int currentTemp, ref int? effectiveTemp, int hysteresisCelsius)
    {
        if (!effectiveTemp.HasValue || currentTemp > effectiveTemp.Value)
            effectiveTemp = currentTemp;
        else if (currentTemp <= effectiveTemp.Value - hysteresisCelsius)
            effectiveTemp = currentTemp;
        return effectiveTemp.Value;
    }

    private static int ApplyDecreaseDelay(
        int targetBoost,
        int delaySeconds,
        long nowMs,
        ref int? lastAppliedBoost,
        ref long? pendingSinceMs) =>
        ApplyDecreaseDelay(targetBoost, 0, 100, delaySeconds, nowMs, ref lastAppliedBoost, ref pendingSinceMs);

    private static int ApplyDecreaseDelay(
        int targetValue,
        int minValue,
        int maxValue,
        int delaySeconds,
        long nowMs,
        ref int? lastAppliedValue,
        ref long? pendingSinceMs)
    {
        int clamped = Math.Clamp(targetValue, minValue, maxValue);
        if (!lastAppliedValue.HasValue || clamped >= lastAppliedValue.Value)
        {
            lastAppliedValue = clamped;
            pendingSinceMs = null;
            return clamped;
        }

        if (delaySeconds <= 0)
        {
            lastAppliedValue = clamped;
            pendingSinceMs = null;
            return clamped;
        }

        if (!pendingSinceMs.HasValue)
        {
            pendingSinceMs = nowMs;
            return lastAppliedValue.Value;
        }

        long elapsedMs = nowMs - pendingSinceMs.Value;
        if (elapsedMs >= delaySeconds * 1000L)
        {
            lastAppliedValue = clamped;
            pendingSinceMs = null;
            return clamped;
        }

        return lastAppliedValue.Value;
    }

    private static int EvaluateSingleContinuousPoints(
        int effectiveTemp,
        int actualTemp,
        IReadOnlyList<FanControlPoint> points,
        int leadInBoostPercent,
        bool gpu,
        FactoryFanTable? factoryTable,
        out int nearestStage)
    {
        int leadInBoost = Math.Clamp(leadInBoostPercent, 0, 100);
        if (points.Count == 0)
        {
            nearestStage = 0;
            if (factoryTable is null || leadInBoost == 0)
                return leadInBoost;
            int leadInRpm = factoryTable.EstimateCustomTargetRpm(0, leadInBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(leadInRpm, floor), gpu);
        }

        if (effectiveTemp < points[0].TempC)
        {
            nearestStage = 0;
            int firstBoost = Math.Clamp(points[0].BoostPercent, 0, 100);
            if (factoryTable is null)
                return firstBoost;
            if (firstBoost == 0 && points[0].TargetRpm is null)
                return 0;
            int firstRpm = points[0].TargetRpm ??
                factoryTable.EstimateTargetRpmAtTemperature(points[0].TempC, firstBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(firstRpm, floor), gpu);
        }

        nearestStage = 0;
        for (int i = 0; i < points.Count; i++)
        {
            if (effectiveTemp >= points[i].TempC)
                nearestStage = i + 1;
            else
                break;
        }

        if (effectiveTemp >= points[^1].TempC)
        {
            int lastBoost = Math.Clamp(points[^1].BoostPercent, 0, 100);
            if (factoryTable is null || (lastBoost == 0 && points[^1].TargetRpm is null))
                return lastBoost;
            int tailRpm = points[^1].TargetRpm ??
                factoryTable.EstimateTargetRpmAtTemperature(points[^1].TempC, lastBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(tailRpm, floor), gpu);
        }

        for (int i = 1; i < points.Count; i++)
        {
            if (effectiveTemp > points[i].TempC) continue;
            int t0 = points[i - 1].TempC;
            int t1 = points[i].TempC;
            int b0 = Math.Clamp(points[i - 1].BoostPercent, 0, 100);
            int b1 = Math.Clamp(points[i].BoostPercent, 0, 100);

            int? rpm0 = points[i - 1].TargetRpm;
            int? rpm1 = points[i].TargetRpm;
            if (b0 == 0 && b1 == 0 && rpm0 is null && rpm1 is null)
                return 0;

            double fraction = t1 == t0 ? 0.0 : (effectiveTemp - t0) / (double)(t1 - t0);
            if (factoryTable is null)
            {
                return Math.Clamp((int)Math.Round(b0 + (b1 - b0) * fraction, MidpointRounding.AwayFromZero), 0, 100);
            }

            int headroomR0 = rpm0 ?? factoryTable.EstimateTargetRpmAtTemperature(t0, b0, gpu);
            int headroomR1 = rpm1 ?? factoryTable.EstimateTargetRpmAtTemperature(t1, b1, gpu);
            int headroomRequestedRpm = (int)Math.Round(headroomR0 + (headroomR1 - headroomR0) * fraction, MidpointRounding.AwayFromZero);
            int factoryFloor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(headroomRequestedRpm, factoryFloor), gpu);
        }

        return 0;
    }

    private static bool Cooled(int temperature, int rise, int hysteresisCelsius) =>
        rise >= FanStage.DisabledTripCelsius || (hysteresisCelsius <= 0 ? temperature < rise : temperature <= rise - hysteresisCelsius);

    private static int FollowPoints(int temperature, IReadOnlyList<FanControlPoint> points, int current, int hysteresisCelsius)
    {
        if (points.Count == 0) return 0;
        int stage = Math.Clamp(current, 0, points.Count);
        while (stage < points.Count && temperature >= points[stage].TempC) stage++;
        while (stage > 0 && Cooled(temperature, points[stage - 1].TempC, hysteresisCelsius)) stage--;
        return stage;
    }

    private static int PointBoostForStage(IReadOnlyList<FanControlPoint> points, int stage, int leadInBoostPercent)
    {
        if (points.Count == 0) return Math.Clamp(leadInBoostPercent, 0, 100);
        if (stage <= 0) return Math.Clamp(points[0].BoostPercent, 0, 100);
        int idx = Math.Min(stage - 1, points.Count - 1);
        return Math.Clamp(points[idx].BoostPercent, 0, 100);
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
    private static int Follow(int temperature, FanStage[] stages, bool gpu, int current, int hysteresisCelsius)
    {
        int stage = Math.Clamp(current, 0, stages.Length - 1);
        int Rise(int index) => stages[index].RiseCelsius(gpu);
        while (stage < stages.Length - 1 && Reached(temperature, Rise(stage))) stage++;
        while (stage > 0 && Cooled(temperature, Rise(stage - 1), hysteresisCelsius)) stage--;
        return stage;
    }

    public void Reset()
    {
        _cpuStage = _gpuStage = 0;
        _cpuEffectiveTemp = _gpuEffectiveTemp = null;
        _cpuLastAppliedBoost = _gpuLastAppliedBoost = null;
        _cpuDecreasePendingSinceMs = _gpuDecreasePendingSinceMs = null;
    }
}
