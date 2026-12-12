using System;
using System.Diagnostics;
using System.Runtime.Intrinsics.X86;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

/// <summary>
/// Authoritative reader for CPU hardware telemetry using low-level MSR driver backends
/// with affinity-aware core sampling and robust counter delta/rollover handling.
/// </summary>
public sealed class CpuTelemetryReader : IDisposable
{
    private readonly ICpuDriverBackend _backend;
    private readonly object _syncLock = new();

    // MSR Addresses
    public const uint MSR_PLATFORM_INFO      = 0x0CE;
    public const uint MSR_IA32_PERF_STATUS   = 0x198;
    public const uint MSR_IA32_THERM_STATUS  = 0x19C;
    public const uint MSR_TEMPERATURE_TARGET = 0x1A2;
    public const uint MSR_PACKAGE_THERM_STAT = 0x1B1;
    public const uint MSR_IA32_TIME_STAMP_COUNTER = 0x010;
    public const uint MSR_IA32_MPERF         = 0x0E7;
    public const uint MSR_IA32_APERF         = 0x0E8;
    public const uint MSR_RAPL_POWER_UNIT    = 0x606;
    public const uint MSR_PKG_ENERGY_STATUS  = 0x611;

    // MSR_IA32_THERM_STATUS (0x19C) / MSR_PACKAGE_THERM_STAT (0x1B1) live status bits (non-sticky)
    public const ulong ThermStatusThermalBit    = 1UL << 0;
    public const ulong ThermStatusProchotBit    = 1UL << 2;
    public const ulong ThermStatusCriticalBit   = 1UL << 4;
    public const ulong ThermStatusThreshold1Bit = 1UL << 6;
    public const ulong ThermStatusThreshold2Bit = 1UL << 8;
    public const ulong ThermStatusPowerLimitBit = 1UL << 10;
    public const ulong ActiveThrottleStatusMask =
        ThermStatusThermalBit | ThermStatusProchotBit | ThermStatusCriticalBit
        | ThermStatusThreshold1Bit | ThermStatusThreshold2Bit | ThermStatusPowerLimitBit;

    // RAPL Energy Unit state
    private bool _raplInitialized;
    private double _energyUnitJoules;
    private uint _lastEnergyStatus;
    private long _lastEnergyTimestamp;

    // Reference clock discovery
    private double? _referenceClockMhz;
    private sealed record TemperatureTargetSample(ulong Raw, long ReadAt, int Generation);
    private TemperatureTargetSample? _temperatureTarget;
    private int _temperatureTargetGeneration;
    private readonly IntelTccTempMasks _tccTempMasks;
    private readonly bool _hasKnownTccOffsetWidth;
    private const int TemperatureTargetRefreshMs = 2000;

    // Per-processor state for APERF/MPERF/TSC tracking
    private sealed class ProcessorFrequencyState
    {
        public ulong LastAperf;
        public ulong LastMperf;
        public ulong LastTsc;
        public long LastTimestamp;

        public void Update(ulong aperf, ulong mperf, ulong tsc, long timestamp)
        {
            LastAperf = aperf;
            LastMperf = mperf;
            LastTsc = tsc;
            LastTimestamp = timestamp;
        }
    }

    private ProcessorFrequencyState?[] _perProcessorState;
    private readonly ProcessorFrequencyState _currentProcessorState = new();

    public readonly record struct FrequencySample(
        int ActiveFrequencyMhz,
        int EffectiveFrequencyMhz,
        double ActiveRatioPercent);

    public bool IsInitialized => _backend.IsInitialized;

    /// <summary>
    /// Number of logical processors detected in the system topology.
    /// </summary>
    public int ProcessorCount => _isECore.Length;

    private readonly bool[] _isECore;

    /// <summary>
    /// Gets the resolved reference clock in MHz, discovered from CPUID Leaf 0x16 or MSR 0xCE PLATFORM_INFO.
    /// Returns null if neither source could provide a valid reference frequency.
    /// </summary>
    public double? ReferenceClockMhz => _referenceClockMhz;

    /// <summary>
    /// Initializes a new CpuTelemetryReader with dynamic reference-clock discovery.
    /// If an explicit referenceClockMhz is passed (> 0), it overrides dynamic discovery.
    /// </summary>
    public CpuTelemetryReader(ICpuDriverBackend backend, double? explicitReferenceClockMhz = null, bool[]? customECoreMap = null)
    {
        _backend = backend ?? throw new ArgumentNullException(nameof(backend));
        _tccTempMasks = IntelTccTempMasks.Default;
        if (IntelTccTempMasks.TryGetIntelFamilyModel(out int family, out int model))
        {
            _tccTempMasks = IntelTccTempMasks.Resolve(family, model);
            _hasKnownTccOffsetWidth = _tccTempMasks != IntelTccTempMasks.Default ||
                IntelTccTempMasks.ResolveWritable(family, model).HasValue;
        }

        _isECore = customECoreMap ?? PreySense.Core.Services.CpuUsageMonitor.BuildECoreMap(Environment.ProcessorCount);
        _perProcessorState = new ProcessorFrequencyState?[Math.Max(1, _isECore.Length)];

        if (explicitReferenceClockMhz.HasValue && explicitReferenceClockMhz.Value > 0)
        {
            _referenceClockMhz = explicitReferenceClockMhz.Value;
        }
        else
        {
            _referenceClockMhz = DiscoverReferenceClockMhz(_backend);
        }
    }

    /// <summary>
    /// Discovers reference base clock (nominal frequency) using CPUID leaf 0x16 or MSR 0xCE PLATFORM_INFO.
    /// Does NOT assume any hardcoded defaults like 2700 MHz.
    /// </summary>
    public static double? DiscoverReferenceClockMhz(ICpuDriverBackend? backend)
    {
        // 1. Try CPUID Leaf 0x16 (Processor Frequency Information Leaf)
        if (X86Base.IsSupported)
        {
            try
            {
                var maxCpuid = X86Base.CpuId(0, 0);
                if ((uint)maxCpuid.Eax >= 0x16)
                {
                    var freqInfo = X86Base.CpuId(0x16, 0);
                    int baseMhz = freqInfo.Eax & 0xFFFF;
                    if (baseMhz > 100 && baseMhz < 10000)
                    {
                        return baseMhz;
                    }
                }
            }
            catch
            {
                // Intrinsics failure fallback
            }
        }

        // 2. Try MSR 0xCE (PLATFORM_INFO) bits [15:8] (Maximum Non-Turbo Ratio) * 100 MHz bus clock
        if (backend != null && backend.IsInitialized)
        {
            if (backend.ReadMsr(MSR_PLATFORM_INFO, out ulong platformInfo))
            {
                int maxNonTurboRatio = (int)((platformInfo >> 8) & 0xFF);
                if (maxNonTurboRatio is > 0 and <= 100)
                {
                    return maxNonTurboRatio * 100.0;
                }
            }
        }

        return null;
    }

    /// <summary>
    /// Reads instantaneous CPU Package Power in Watts using RAPL MSR 0x611 and MSR 0x606.
    /// Handles 32-bit counter rollover and detect resets safely.
    /// </summary>
    public float? ReadPackagePowerWatts()
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized) return null;

            if (!_raplInitialized)
            {
                if (!_backend.ReadMsr(MSR_RAPL_POWER_UNIT, out ulong unitRaw))
                    return null;

                int esu = (int)((unitRaw >> 8) & 0x1F); // Energy status units, bits [12:8]
                _energyUnitJoules = 1.0 / (1UL << esu);
                _raplInitialized = true;
            }

            if (!_backend.ReadMsr(MSR_PKG_ENERGY_STATUS, out ulong energyRaw))
                return null;

            uint currentEnergy = (uint)(energyRaw & 0xFFFFFFFF);
            long currentTimestamp = Stopwatch.GetTimestamp();

            if (_lastEnergyTimestamp == 0)
            {
                _lastEnergyStatus = currentEnergy;
                _lastEnergyTimestamp = currentTimestamp;
                return null;
            }

            double elapsedSeconds = (double)(currentTimestamp - _lastEnergyTimestamp) / Stopwatch.Frequency;
            if (elapsedSeconds < 0.05) // Minimum 50ms window
                return null;

            // Handle sleep/suspend or massive timestamp jump (> 60s without poll)
            if (elapsedSeconds > 60.0)
            {
                _lastEnergyStatus = currentEnergy;
                _lastEnergyTimestamp = currentTimestamp;
                return null;
            }

            // 32-bit wrap-around handling via unchecked subtraction
            uint energyDelta = unchecked(currentEnergy - _lastEnergyStatus);
            double joules = energyDelta * _energyUnitJoules;

            _lastEnergyStatus = currentEnergy;
            _lastEnergyTimestamp = currentTimestamp;

            // Reject zero/stuck counters and non-finite or out-of-range power. No arbitrary universal PL.
            if (energyDelta == 0)
                return null;

            float watts = (float)Math.Round(joules / elapsedSeconds, 1);
            if (!float.IsFinite(watts) || watts <= 0f || watts >= 500f)
                return null;
            return watts;
        }
    }

    /// <summary>
    /// Live internal package thermal (bit 0) and critical (bit 4) status for Software smoothing bypass.
    /// External PROCHOT (bit 2), power-limit, and threshold bits stay in diagnostic reporting only.
    /// </summary>
    public const ulong SoftwareSmoothingThermalStatusMask =
        ThermStatusThermalBit | ThermStatusCriticalBit;

    /// <summary>Deprecated alias — prefer <see cref="SoftwareSmoothingThermalStatusMask"/>.</summary>
    public const ulong ActiveThermalStatusMask = SoftwareSmoothingThermalStatusMask;

    /// <summary>
    /// Reads package temperature, live throttle bits, TjMax, and verified PROCHOT activation (°C)
    /// from one fresh 0x1B1 pass plus cached 0x1A2 (refreshed after <see cref="InvalidateTemperatureTargetCache"/>).
    /// </summary>
    public (int? TemperatureC, ulong? ThrottleReasons, int? TjMaxC, int? EffectiveThermalLimitC) ReadPackageThermalStatus()
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized) return (null, null, null, null);

            ulong? thermalRaw = _backend.ReadMsr(MSR_PACKAGE_THERM_STAT, out ulong raw) ? raw : null;
            ulong? throttleReasons = thermalRaw is ulong status ? DecodePackageThrottleReasons(status) : null;

            // Recheck during existing telemetry demand so external TCC changes reach Software Custom.
            int generation = Volatile.Read(ref _temperatureTargetGeneration);
            var target = Volatile.Read(ref _temperatureTarget);
            if (target is null || target.Generation != generation ||
                Environment.TickCount64 - target.ReadAt >= TemperatureTargetRefreshMs)
            {
                if (!_backend.ReadMsr(MSR_TEMPERATURE_TARGET, out ulong readTargetRaw))
                {
                    Volatile.Write(ref _temperatureTarget, null);
                    return (null, throttleReasons, null, null);
                }
                target = new(readTargetRaw, Environment.TickCount64, generation);
                Volatile.Write(ref _temperatureTarget, target);
            }

            if (generation != Volatile.Read(ref _temperatureTargetGeneration))
                return (null, throttleReasons, null, null);

            ulong targetRaw = target.Raw;
            int? tjMax = IntelCpuTemperature.DecodeTjMaxCelsius(targetRaw);
            int? effectiveLimit = DecodeEffectiveThermalLimit(targetRaw);
            int? pkgTemp = thermalRaw is ulong thermal ? IntelCpuTemperature.DecodePackageTemperature(targetRaw, thermal, _tccTempMasks) : null;
            return (pkgTemp, throttleReasons, tjMax, effectiveLimit);
        }
    }

    /// <summary>
    /// Reads CPU package temperature (°C) via MSR 0x1A2 (TJMax) and MSR 0x1B1 (Package Thermal Status),
    /// returning unavailable when package thermal status cannot be read.
    /// </summary>
    public int? ReadPackageTemperature() => ReadPackageThermal(true, false).Temperature;


    /// <summary>Cached TjMax from MSR 0x1A2 when a prior package thermal read populated it.</summary>
    public int? TryGetCachedTjMaxCelsius() =>
        ReadCachedTemperatureTarget() is { } target ? IntelCpuTemperature.DecodeTjMaxCelsius(target.Raw) : null;

    /// <summary>Cached verified TCC activation temperature (TjMax − offset) from the last 0x1A2 read.</summary>
    public int? TryGetCachedEffectiveThermalLimitCelsius() =>
        ReadCachedTemperatureTarget() is { } target ? DecodeEffectiveThermalLimit(target.Raw) : null;

    /// <summary>Forces the next package thermal read to refresh 0x1A2.</summary>
    public void InvalidateTemperatureTargetCache() => Interlocked.Increment(ref _temperatureTargetGeneration);

    public void UpdateTemperatureTargetCache(ulong? raw)
    {
        lock (_syncLock)
        {
            Volatile.Write(ref _temperatureTarget, raw is ulong verified
                ? new TemperatureTargetSample(verified, Environment.TickCount64, Volatile.Read(ref _temperatureTargetGeneration))
                : null);
        }
    }

    internal T WithTemperatureTargetLock<T>(Func<T> operation)
    {
        lock (_syncLock)
            return operation();
    }

    private TemperatureTargetSample? ReadCachedTemperatureTarget()
    {
        var sample = Volatile.Read(ref _temperatureTarget);
        return sample?.Generation == Volatile.Read(ref _temperatureTargetGeneration) ? sample : null;
    }

    private int? DecodeEffectiveThermalLimit(ulong raw)
    {
        int? activation = CpuProchotReadback.TryDecode(raw, _tccTempMasks)?.ActivationTemperatureCelsius;
        // An unqualified default width can mistake a reserved bit for a large offset.
        return !_hasKnownTccOffsetWidth && activation is < 70 ? null : activation;
    }

    /// <summary>Extracts live (non-sticky) package throttle status bits from IA32_PACKAGE_THERM_STATUS (0x1B1).</summary>
    public static ulong DecodePackageThrottleReasons(ulong packageThermStatusRaw) =>
        packageThermStatusRaw & ActiveThrottleStatusMask;

    /// <summary>True when live internal thermal or critical status should bypass Software rising smoothing.</summary>
    public static bool HasActiveThermalStatus(ulong? throttleReasons) =>
        throttleReasons is ulong reasons && (reasons & SoftwareSmoothingThermalStatusMask) != 0;

    public ulong? ReadPackageThrottleReasons() => ReadPackageThermal(false, true).ThrottleReasons;

    /// <summary>Decodes both requested values from one fresh package thermal register sample.</summary>
    public (int? Temperature, ulong? ThrottleReasons) ReadPackageThermal(bool temperature, bool throttleReasons)
    {
        lock (_syncLock)
        {
            if ((!temperature && !throttleReasons) || !_backend.IsInitialized)
                return default;

            var target = temperature ? ReadCachedTemperatureTarget() : null;
            if (temperature && target is null)
            {
                int generation = Volatile.Read(ref _temperatureTargetGeneration);
                if (_backend.ReadMsr(MSR_TEMPERATURE_TARGET, out ulong targetRaw))
                {
                    Volatile.Write(ref _temperatureTarget, new TemperatureTargetSample(targetRaw, Environment.TickCount64, generation));
                    target = ReadCachedTemperatureTarget();
                }
            }

            if ((!throttleReasons && target is null) ||
                !_backend.ReadMsr(MSR_PACKAGE_THERM_STAT, out ulong raw))
                return default;

            return (target is not null
                    ? IntelCpuTemperature.DecodePackageTemperature(target.Raw, raw, _tccTempMasks) : null,
                throttleReasons ? DecodePackageThrottleReasons(raw) : null);
        }
    }

    /// <summary>
    /// Reads CPU requested Core Voltage (VID) explicitly via IA32_PERF_STATUS (MSR 0x198 bits [47:32]), scaled by 1/8192V.
    /// Can target a specific logical core via affinity pinning if provided.
    /// </summary>
    public float? ReadCoreVoltageVid(int? logicalProcessorIndex = null)
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized) return null;

            using (new ThreadAffinityScope(logicalProcessorIndex))
            {
                if (!_backend.ReadMsr(MSR_IA32_PERF_STATUS, out ulong perfRaw))
                    return null;

                return IntelCpuVoltage.DecodePerfStatus(perfRaw);
            }
        }
    }

    /// <summary>
    /// Reads measured motherboard Vcore. Because reading measured Vcore directly from VRM / SVID / EC
    /// requires a verified platform-specific telemetry interface not supported by MSR backends alone,
    /// this explicitly returns NaN / unsupported rather than guessing or conflating with VID.
    /// </summary>
    public float ReadMeasuredVcore() => float.NaN;

    /// <summary>
    /// Reads requested core multiplier / clock ratio via IA32_PERF_STATUS (MSR 0x198 bits [15:8] or [7:0])
    /// and calculates requested frequency based on discovered bus/reference clock or standard 100 MHz.
    /// </summary>
    public (int? TargetRatio, int? TargetMhz) ReadTargetFrequency(int? logicalProcessorIndex = null)
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized) return (null, null);

            using (new ThreadAffinityScope(logicalProcessorIndex))
            {
                if (!_backend.ReadMsr(MSR_IA32_PERF_STATUS, out ulong perfRaw))
                    return (null, null);

                // Ratio is typically bits [15:8] (current performance state ratio)
                int ratio = (int)((perfRaw >> 8) & 0xFF);

                if (ratio is > 0 and <= 100)
                {
                    return (ratio, ratio * 100);
                }

                return (null, null);
            }
        }
    }

    /// <summary>
    /// Samples CPU frequency over a delta window, distinguishing:
    /// - Active Frequency: (Delta APERF / Delta MPERF) * RefClock when unhalted (C0 busy frequency).
    /// - Wall-time Effective Frequency: Active Frequency * C0 residency, taking idle/sleep into account.
    /// Returns null if reference clock is undiscovered, delta window is insufficient, or counters reset.
    /// </summary>
    /// <param name="logicalProcessorIndex">Specific logical core to sample. If null, samples the current or package context.</param>
    public FrequencySample? SampleFrequency(int? logicalProcessorIndex = null) =>
        SampleFrequencyCore(logicalProcessorIndex, includeEffective: true);

    private FrequencySample? SampleFrequencyCore(int? logicalProcessorIndex, bool includeEffective)
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized) return null;

            // Ensure reference clock is discovered
            if (!_referenceClockMhz.HasValue)
            {
                _referenceClockMhz = DiscoverReferenceClockMhz(_backend);
                if (!_referenceClockMhz.HasValue) return null;
            }

            double refClock = _referenceClockMhz.Value;
            if (refClock <= 0) return null;

            ulong aperf, mperf;
            ulong tsc = 0;
            long now = Stopwatch.GetTimestamp();

            using (var affinity = new ThreadAffinityScope(logicalProcessorIndex))
            {
                if (logicalProcessorIndex.HasValue && !affinity.IsPinned) return null;
                if (!_backend.ReadMsr(MSR_IA32_APERF, out aperf) ||
                    !_backend.ReadMsr(MSR_IA32_MPERF, out mperf))
                {
                    return null;
                }

                // Read TSC (MSR 0x10) if possible, for precise wall-cycle C0 measurement
                if (includeEffective) _backend.ReadMsr(MSR_IA32_TIME_STAMP_COUNTER, out tsc);
            }

            // All state access is protected by _syncLock, so no concurrent collection is needed.
            var state = _currentProcessorState;
            if (logicalProcessorIndex is int processorIndex && processorIndex >= 0)
            {
                if (processorIndex >= _perProcessorState.Length)
                    Array.Resize(ref _perProcessorState, processorIndex + 1);
                state = _perProcessorState[processorIndex] ??= new ProcessorFrequencyState();
            }

            if (state.LastTimestamp == 0)
            {
                state.Update(aperf, mperf, tsc, now);
                return null;
            }

            double elapsedSec = (double)(now - state.LastTimestamp) / Stopwatch.Frequency;
            if (elapsedSec < 0.05) // Minimum 50ms window
                return null;

            // Detect sleep/suspend or massive gap
            if (elapsedSec > 30.0)
            {
                state.Update(aperf, mperf, tsc, now);
                return null;
            }

            // Check for counter reset / rollover (both APERF and MPERF reset to 0 simultaneously per Intel SDM)
            if (aperf < state.LastAperf || mperf < state.LastMperf)
            {
                state.Update(aperf, mperf, tsc, now);
                return null;
            }

            ulong deltaAperf = aperf - state.LastAperf;
            ulong deltaMperf = mperf - state.LastMperf;

            ulong deltaTsc = (tsc >= state.LastTsc && state.LastTsc > 0) ? (tsc - state.LastTsc) : 0;

            state.Update(aperf, mperf, tsc, now);

            if (!includeEffective)
            {
                int active = deltaMperf == 0 ? 0 : (int)Math.Clamp(Math.Round(refClock * deltaAperf / deltaMperf), 0, 10000);
                // Effective is not requested; topology masks this field rather than reporting an invented value.
                return new FrequencySample(active, 0, 0);
            }
            return ComputeFrequencySample(deltaAperf, deltaMperf, deltaTsc, elapsedSec, refClock);
        }
    }

    /// <summary>
    /// Pure calculation helper for frequency sampling, computing Active Frequency,
    /// Wall-time Effective Frequency, and Active C0 ratio.
    /// Distinguishes invariant reference frequency from unhalted active cycle counts.
    /// </summary>
    public static FrequencySample? ComputeFrequencySample(
        ulong deltaAperf,
        ulong deltaMperf,
        ulong deltaTsc,
        double elapsedSec,
        double referenceClockMhz)
    {
        if (referenceClockMhz <= 0 || elapsedSec <= 0) return null;

        // If core spent 0 cycles unhalted during the window (deep sleep / suspended)
        if (deltaMperf == 0)
        {
            return new FrequencySample(
                ActiveFrequencyMhz: 0,
                EffectiveFrequencyMhz: 0,
                ActiveRatioPercent: 0.0);
        }

        // Active unhalted frequency = (Delta APERF / Delta MPERF) * RefClock
        // Delta APERF = actual unhalted core clock cycles
        // Delta MPERF = unhalted reference clock cycles (increments at invariant reference clock rate when core is C0)
        double activeRatio = (double)deltaAperf / deltaMperf;
        int activeMhz = (int)Math.Round(referenceClockMhz * activeRatio);

        // Determine C0 active residency (fraction of wall time core was active)
        // deltaTsc = invariant TSC delta (increments at invariant TSC frequency regardless of sleep/frequency)
        // deltaMperf = invariant reference cycles unhalted (C0 only)
        // On modern Intel hybrid (Raptor Lake), invariant TSC frequency equals reference clock frequency.
        // Therefore, C0 residency = Delta MPERF / Delta TSC.
        double c0Residency;
        if (deltaTsc > 0)
        {
            c0Residency = Math.Clamp((double)deltaMperf / deltaTsc, 0.0, 1.0);
        }
        else
        {
            // Without a valid wall-cycle counter, do not substitute a timing estimate.
            return null;
        }

        // Wall-time effective frequency taking C-states into account
        int effectiveMhz = (int)Math.Round(activeMhz * c0Residency);

        return new FrequencySample(
            ActiveFrequencyMhz: Math.Clamp(activeMhz, 0, 10000),
            EffectiveFrequencyMhz: Math.Clamp(effectiveMhz, 0, 10000),
            ActiveRatioPercent: Math.Round(c0Residency * 100.0, 2));
    }

    /// <summary>
    /// Samples all logical cores with processor affinity pinning and aggregates distinct
    /// Performance-core (P-Core) and Efficiency-core (E-Core) active and wall-time effective clocks.
    /// Returns (PCoreActiveMhz, ECoreActiveMhz, PCoreEffectiveMhz, ECoreEffectiveMhz).
    /// </summary>
    public (int? PCoreActiveMhz, int? ECoreActiveMhz, int? PCoreEffectiveMhz, int? ECoreEffectiveMhz) SampleTopologyClocks(bool includeEffective = true)
    {
        lock (_syncLock)
        {
            if (!_backend.IsInitialized || _isECore.Length == 0)
                return (null, null, null, null);

            int performanceActiveMaximum = 0, performanceEffectiveMaximum = 0;
            int efficiencyActiveMaximum = 0, efficiencyEffectiveMaximum = 0;
            bool hasPerformanceSample = false, hasEfficiencySample = false;

            for (int core = 0; core < _isECore.Length; core++)
            {
                var sample = SampleFrequencyCore(core, includeEffective);
                if (!sample.HasValue) continue;

                bool isEfficiency = _isECore[core];
                if (isEfficiency)
                {
                    hasEfficiencySample = true;
                    if (sample.Value.ActiveFrequencyMhz > efficiencyActiveMaximum) efficiencyActiveMaximum = sample.Value.ActiveFrequencyMhz;
                    if (sample.Value.EffectiveFrequencyMhz > efficiencyEffectiveMaximum) efficiencyEffectiveMaximum = sample.Value.EffectiveFrequencyMhz;
                }
                else
                {
                    hasPerformanceSample = true;
                    if (sample.Value.ActiveFrequencyMhz > performanceActiveMaximum) performanceActiveMaximum = sample.Value.ActiveFrequencyMhz;
                    if (sample.Value.EffectiveFrequencyMhz > performanceEffectiveMaximum) performanceEffectiveMaximum = sample.Value.EffectiveFrequencyMhz;
                }
            }

            return (
                hasPerformanceSample ? performanceActiveMaximum : null,
                hasEfficiencySample ? efficiencyActiveMaximum : null,
                includeEffective && hasPerformanceSample ? performanceEffectiveMaximum : null,
                includeEffective && hasEfficiencySample ? efficiencyEffectiveMaximum : null
            );
        }
    }

    public void Dispose()
    {
        lock (_syncLock)
        {
            _raplInitialized = false;
            Volatile.Write(ref _temperatureTarget, null);
            _lastEnergyTimestamp = 0;
            Array.Clear(_perProcessorState, 0, _perProcessorState.Length);
            _currentProcessorState.LastTimestamp = 0;
        }
    }
}
