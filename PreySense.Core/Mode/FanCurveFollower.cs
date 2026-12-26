using System.Collections.Generic;

namespace PreySense.Mode;

public enum SoftwareFanResponseMode
{
    Fast = 0,
    Balanced = 1,
    Smooth = 2
}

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
    public const double DefaultTimeConstantSeconds = 3.5;

    /// <summary>
    /// Default immediate upward raw-tracking ceiling when no verified effective thermal limit is available.
    /// </summary>
    public const int DefaultImmediateRawTempC = 95;

    /// <summary>Backward-compatible alias for <see cref="DefaultImmediateRawTempC"/>.</summary>
    public const int DefaultSafetyOverrideTempC = DefaultImmediateRawTempC;

    public const double RisingQuietTauSeconds = 5.5;
    public const double RisingLoadedTauSeconds = 2.0;
    public const double FallingTauSeconds = 4.5;

    /// <summary>Universal Software rising-tau quiet RAPL breakpoint (calibrated on PHN16S-71; not a per-CPU optimum).</summary>
    public const float QuietPackagePowerWatts = 18f;

    /// <summary>Universal Software rising-tau loaded RAPL breakpoint (calibrated on PHN16S-71; not a per-CPU optimum).</summary>
    public const float LoadedPackagePowerWatts = 35f;

    private readonly int _defaultImmediateRawTempC;
    private SoftwareFanResponseMode _responseMode = SoftwareFanResponseMode.Balanced;
    private double? _smoothedTempC;
    private long _lastTimestampMs;

    public SoftwareCpuTempFilter(
        double timeConstantSeconds = DefaultTimeConstantSeconds,
        int safetyOverrideTempC = DefaultImmediateRawTempC,
        SoftwareFanResponseMode responseMode = SoftwareFanResponseMode.Balanced)
    {
        // timeConstantSeconds retained for call-site compatibility; production uses ResponseMode presets.
        _ = timeConstantSeconds;
        _defaultImmediateRawTempC = safetyOverrideTempC > 0 ? safetyOverrideTempC : DefaultImmediateRawTempC;
        ResponseMode = responseMode;
    }

    public SoftwareFanResponseMode ResponseMode
    {
        get => _responseMode;
        set => _responseMode = Enum.IsDefined(value) ? value : SoftwareFanResponseMode.Balanced;
    }

    public static (double QuietRiseSeconds, double LoadedRiseSeconds, double FallbackRiseSeconds, double FallSeconds) GetResponseTaus(
        SoftwareFanResponseMode mode) => mode switch
    {
        SoftwareFanResponseMode.Fast => (3.0, 1.75, 2.0, FallingTauSeconds),
        SoftwareFanResponseMode.Smooth => (8.0, 5.0, 5.0, FallingTauSeconds),
        _ => (RisingQuietTauSeconds, RisingLoadedTauSeconds, DefaultTimeConstantSeconds, FallingTauSeconds),
    };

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
        var (quietTau, loadedTau, fallbackTau, fallTau) = GetResponseTaus(_responseMode);
        double tau = rising ? ResolveRisingTau(packagePowerWatts, quietTau, loadedTau, fallbackTau) : fallTau;
        double alpha = 1.0 - Math.Exp(-dtSec / tau);
        _smoothedTempC = _smoothedTempC.Value + alpha * (raw - _smoothedTempC.Value);
        _lastTimestampMs = nowMs;

        return (int)Math.Round(_smoothedTempC.Value);
    }

    private static double ResolveRisingTau(
        float? packagePowerWatts,
        double quietTauSeconds,
        double loadedTauSeconds,
        double fallbackTauSeconds)
    {
        if (packagePowerWatts is float power && float.IsFinite(power) && power > 0f)
        {
            double t = Math.Clamp(
                (power - QuietPackagePowerWatts) / (LoadedPackagePowerWatts - QuietPackagePowerWatts),
                0.0,
                1.0);
            return quietTauSeconds + (loadedTauSeconds - quietTauSeconds) * t;
        }

        // Missing/invalid RAPL uses the active preset's conservative fallback rise (never quiet tau).
        return fallbackTauSeconds;
    }
}

/// <summary>
/// Software-only GPU temperature filter. Uses a 2-second EMA across valid measured temperatures
/// with immediate upward raw tracking at or above the safety ceiling (85 °C) and clean resets on
/// sleep or telemetry loss. Displayed GPU temperature is never altered here.
/// </summary>
public sealed class SoftwareGpuTempFilter
{
    public const double TimeConstantSeconds = 2.0;
    public const int DefaultImmediateRawTempC = 85;

    private readonly double _timeConstantSeconds;
    private readonly int _immediateRawTempC;
    private double? _smoothedTempC;
    private long _lastTimestampMs;

    public SoftwareGpuTempFilter(
        double timeConstantSeconds = TimeConstantSeconds,
        int immediateRawTempC = DefaultImmediateRawTempC)
    {
        _timeConstantSeconds = timeConstantSeconds > 0 ? timeConstantSeconds : TimeConstantSeconds;
        _immediateRawTempC = immediateRawTempC > 0 ? immediateRawTempC : DefaultImmediateRawTempC;
    }

    /// <summary>Current internal EMA state (°C), if seeded.</summary>
    public double? SmoothedTempC => _smoothedTempC;

    public void Reset()
    {
        _smoothedTempC = null;
        _lastTimestampMs = 0;
    }

    public int Update(int? rawGpuTempC, long nowMs, bool freezeFalling = false)
    {
        if (rawGpuTempC is not int raw || raw <= 0 || raw > 125)
            return _smoothedTempC.HasValue ? (int)Math.Round(_smoothedTempC.Value) : 0;

        bool immediateZone = raw >= _immediateRawTempC;

        if (!_smoothedTempC.HasValue || _lastTimestampMs <= 0)
        {
            _smoothedTempC = raw;
            _lastTimestampMs = nowMs;
            return raw;
        }

        if (nowMs <= _lastTimestampMs)
        {
            if (immediateZone && raw > _smoothedTempC.Value)
                _smoothedTempC = raw;
            return (int)Math.Round(_smoothedTempC.Value);
        }

        bool rising = raw > _smoothedTempC.Value;
        if (immediateZone && rising)
        {
            _smoothedTempC = raw;
            _lastTimestampMs = nowMs;
            return raw;
        }

        if (freezeFalling && !rising)
        {
            _lastTimestampMs = nowMs;
            return (int)Math.Round(_smoothedTempC.Value);
        }

        double dtSec = Math.Clamp((nowMs - _lastTimestampMs) / 1000.0, 0.0, 30.0);
        double alpha = 1.0 - Math.Exp(-dtSec / _timeConstantSeconds);
        _smoothedTempC = _smoothedTempC.Value + alpha * (raw - _smoothedTempC.Value);
        _lastTimestampMs = nowMs;

        return (int)Math.Round(_smoothedTempC.Value);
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
        if (profile?.SoftwareCoolingPoints is not { Count: > 0 } shared)
            return 0;
        IFanBoostReference? reference = factoryTable?.Layout.UsesFactoryBoost == true ? factoryTable : profile.RomCurve;
        if (!absoluteOfMaxRpm && reference is not null)
            return reference.EstimateBoostPercentAtTemperature(temp, FactoryCurveTarget(shared, reference, temp, gpu), gpu);
        return absoluteOfMaxRpm && factoryTable is not null && shared[0].CpuTargetRpm.HasValue
            ? factoryTable.EstimateAbsoluteBoostPercent(EvaluateTargetRpmAtTemperature(profile, temp, gpu, factoryTable, true), gpu)
            : EvaluateCoolingDemandAtTemperature(shared, temp, gpu);
    }

    /// <summary>Evaluates the target RPM at a single steady temperature using the shared curve rules and factory-headroom formula.</summary>
    public static int EvaluateTargetRpmAtTemperature(
        FanCurveProfile profile,
        int temperatureC,
        bool gpu,
        FactoryFanTable factoryTable,
        bool absoluteOfMaxRpm = false)
    {
        if (profile?.SoftwareCoolingPoints is not { Count: > 0 } shared)
            return 0;
        if (absoluteOfMaxRpm && shared[0].CpuTargetRpm.HasValue)
            return EvaluateSharedTargetRpm(shared, EvaluateCoolingPosition(shared, temperatureC, gpu, out _), gpu, factoryTable.MaxRpm(gpu));

        if (!absoluteOfMaxRpm && factoryTable.Layout.UsesFactoryBoost)
            return FactoryCurveTarget(shared, factoryTable, temperatureC, gpu);
        int demand = EvaluateCoolingDemandAtTemperature(shared, temperatureC, gpu);
        return absoluteOfMaxRpm
            ? factoryTable.EstimateAbsoluteTargetRpm(demand, gpu)
            : factoryTable.EstimateTargetRpmAtTemperature(temperatureC, demand, gpu);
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

        if (profile?.SoftwareCoolingPoints is not { Count: > 0 } shared)
            return (safeMinCpu, safeMinGpu, 0);

        int cpuTempWithHysteresis = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
        int rawCpu, rawGpu, stage;
        if (!shared[0].CpuTargetRpm.HasValue && HasSeparateDemand(shared))
        {
            var demands = EvaluatePairedDemand(shared, cpuTempWithHysteresis, actualGpu, excludeGpu, clampedHyst);
            stage = demands.Stage;
            rawCpu = Math.Clamp((safeMaxCpu * demands.Cpu + 50) / 100, safeMinCpu, safeMaxCpu);
            rawGpu = Math.Clamp((safeMaxGpu * demands.Gpu + 50) / 100, safeMinGpu, safeMaxGpu);
        }
        else if (excludeGpu)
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

    /// <summary>Evaluates coordinated Software cooling.</summary>
    public (int CpuPercent, int GpuPercent, int Stage) EvaluateProfile(
        int cpuTemp,
        int gpuTemp,
        FanCurveProfile profile,
        FactoryFanTable? factoryTable = null,
        long nowMs = 0,
        bool absoluteOfMaxRpm = false,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature)
    {
        if (profile?.SoftwareCoolingPoints is not { Count: > 0 } shared) return (0, 0, 0);
        int clampedHyst = Math.Clamp(profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        int delaySeconds = Math.Clamp(profile.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
        long effectiveNow = nowMs > 0 ? nowMs : Environment.TickCount64;

        int actualCpu = Math.Clamp(cpuTemp, 0, 125);
        var (excludeGpu, actualGpu) = ResolveGpuChannel(actualCpu, gpuTemp, gpuThermalPolicy);

        int cpuTempWithHysteresis = UpdateEffectiveTemp(actualCpu, ref _cpuEffectiveTemp, clampedHyst);
        bool factoryBoost = !absoluteOfMaxRpm && factoryTable?.Layout.UsesFactoryBoost == true;
        if (factoryBoost || profile.RomCurve is not null || (!shared[0].CpuTargetRpm.HasValue && HasSeparateDemand(shared)))
        {
            var (cpu, gpu, point) = EvaluatePairedDemand(shared, cpuTempWithHysteresis, actualGpu, excludeGpu,
                clampedHyst, factoryBoost ? factoryTable : profile.RomCurve);
            _cpuStage = _gpuStage = point;
            return (
                ApplyDecreaseDelay(cpu, delaySeconds, effectiveNow, ref _cpuLastAppliedBoost, ref _cpuDecreasePendingSinceMs),
                ApplyDecreaseDelay(gpu, delaySeconds, effectiveNow, ref _gpuLastAppliedBoost, ref _gpuDecreasePendingSinceMs),
                point);
        }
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

    private static bool HasSeparateDemand(IReadOnlyList<SoftwareCoolingPoint> points)
    {
        for (int i = 0; i < points.Count; i++)
            if (points[i].GpuCoolingPercent.HasValue) return true;
        return false;
    }

    private (int Cpu, int Gpu, int Stage) EvaluatePairedDemand(IReadOnlyList<SoftwareCoolingPoint> points,
        int cpuTemperature, int gpuTemperature, bool excludeGpu, int hysteresis, IFanBoostReference? factory = null)
    {
        if (excludeGpu) _gpuEffectiveTemp = null;
        int stage;
        double position = excludeGpu
            ? EvaluateCoolingPosition(points, cpuTemperature, false, out stage)
            : SharedCoolingPosition(points, cpuTemperature,
                UpdateEffectiveTemp(gpuTemperature, ref _gpuEffectiveTemp, hysteresis), out stage);
        int left = (int)position;
        int right = Math.Min(left + 1, points.Count - 1);
        int Demand(bool gpu)
        {
            if (factory is null)
                return (int)Math.Round(points[left].Demand(gpu) +
                    (points[right].Demand(gpu) - points[left].Demand(gpu)) * (position - left), MidpointRounding.AwayFromZero);

            int temperature = gpu ? _gpuEffectiveTemp ?? cpuTemperature : cpuTemperature;
            int target = FactoryCurveTarget(points, factory, position, temperature, gpu);
            return factory.EstimateBoostPercentAtTemperature(temperature, target, gpu);
        }
        return (Demand(false), Demand(true), stage);
    }

    // Interpolate RPM endpoints first. Interpolating headroom percentages would bend
    // a straight line at every change of the underlying factory stage.
    public static int FactoryCurveTarget(IReadOnlyList<SoftwareCoolingPoint> points, IFanBoostReference table,
        int temperature, bool gpu) =>
        FactoryCurveTarget(points, table, EvaluateCoolingPosition(points, temperature, gpu, out _), temperature, gpu);

    private static int FactoryCurveTarget(IReadOnlyList<SoftwareCoolingPoint> points, IFanBoostReference table,
        double position, int temperature, bool gpu)
    {
        int left = (int)position;
        int right = Math.Min(left + 1, points.Count - 1);
        int floor = table.EstimateTargetRpmAtTemperature(temperature, 0, gpu);
        if (points[left].Demand(gpu) == 0 && (position == left || points[right].Demand(gpu) == 0))
            return floor;

        int Target(int i) => table.EstimateTargetRpmAtTemperature(points[i].Temperature(gpu), points[i].Demand(gpu), gpu);
        int start = Target(left);
        int rpm = (int)Math.Round(start + (Target(right) - start) * (position - left), MidpointRounding.AwayFromZero);
        return Math.Max(floor, rpm);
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
        if (temperature < points[0].Temperature(gpu)) return points[0].Demand(gpu);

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
            double demand = left.Demand(gpu) + (right.Demand(gpu) - left.Demand(gpu)) * (double)offset / width;
            return (int)Math.Round(demand, MidpointRounding.AwayFromZero);
        }
        return points[^1].Demand(gpu);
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

    private static bool Cooled(int temperature, int rise, int hysteresisCelsius) =>
        rise >= FanStage.DisabledTripCelsius || (hysteresisCelsius <= 0 ? temperature < rise : temperature <= rise - hysteresisCelsius);

    private readonly record struct ContinuousPoint(int TempC, int Boost, int StageIndex);

    private static int EvaluateSingleContinuous(
        int effectiveTemp,
        int actualTemp,
        FanStage[] stages,
        bool gpu,
        FactoryFanTable? factoryTable,
        out int nearestStage)
    {
        int maxPoints = stages.Length - 1;
        Span<ContinuousPoint> buffer = maxPoints <= 32
            ? stackalloc ContinuousPoint[maxPoints]
            : new ContinuousPoint[maxPoints];
        int pointCount = 0;
        for (int i = 0; i < maxPoints; i++)
        {
            int rise = stages[i].RiseCelsius(gpu);
            if (rise >= FanStage.DisabledTripCelsius)
                break;
            int clampedTemp = Math.Clamp(rise, 1, FanStage.DisabledTripCelsius - 1);
            if (pointCount > 0 && clampedTemp <= buffer[pointCount - 1].TempC)
                clampedTemp = Math.Min(FanStage.DisabledTripCelsius - 1, buffer[pointCount - 1].TempC + 1);
            buffer[pointCount++] = new(clampedTemp, Math.Clamp(stages[i + 1].BoostPercent(gpu), 0, 100), i + 1);
        }

        ReadOnlySpan<ContinuousPoint> points = buffer[..pointCount];
        int leadInBoost = Math.Clamp(stages[0].BoostPercent(gpu), 0, 100);
        if (points.Length == 0 || effectiveTemp < points[0].TempC)
        {
            nearestStage = 0;
            if (factoryTable is null || leadInBoost == 0)
                return leadInBoost;
            int leadInRpm = factoryTable.EstimateCustomTargetRpm(0, leadInBoost, gpu);
            int floor = factoryTable.GetSelectableRpmRange(actualTemp, gpu).FactoryRpm;
            return factoryTable.EstimateBoostPercentAtTemperature(actualTemp, Math.Max(leadInRpm, floor), gpu);
        }

        nearestStage = 0;
        for (int i = 0; i < points.Length; i++)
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

        for (int i = 1; i < points.Length; i++)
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
