using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Offline-only 11×11 fan-table compiler and validator for Predator PH16-73 (ZPC EC 1.05).
/// Produces 121-byte packed tables (or 132-byte zero-padded snapshots) while preserving Stage 10's
/// verified Custom boost ceiling (6000/6100 RPM) verbatim. Live EC writes remain strictly gated.
/// </summary>
public static class ZpcFanTableCompiler
{
    public const int StageCount = ZpcFanReference.StageCount; // 11
    public const int RecordSize = ZpcFanReference.RecordSize; // 11
    public const int TableSizeBytes = ZpcFanReference.TableSizeBytes; // 121
    public const int SnapshotSizeBytes = ZpcFanReference.SnapshotSizeBytes; // 132
    public const int WritableStageCount = StageCount - 1; // Stages 0..9; Stage 10 is protected Custom ceiling
    public const int WritableStageBytes = WritableStageCount * RecordSize; // 110
    public const int EditablePointCapacity = WritableStageCount - 1; // 9 rising boundaries -> stages 1..9

    /// <summary>
    /// Plans a Turbo RPM-only candidate relative to an exact factory snapshot. Stage 0, stage 10,
    /// and trailing bytes are carried through untouched. This does not authorize a hardware write.
    /// </summary>
    public static bool TryCompileExperimentalRpmCandidate(
        ZpcFanProbeTransaction.Snapshot snapshot,
        IReadOnlyDictionary<int, (int CpuRpm, int GpuRpm)> stageTargets,
        out byte[] candidate132,
        out string? failureReason)
    {
        candidate132 = [];
        if (!TryMatchExperimentalFactory(snapshot, out var factory, out failureReason))
            return false;

        byte[] candidate = snapshot.Snapshot132.ToArray();
        foreach (var (stageIndex, targets) in stageTargets)
        {
            if (stageIndex is <= 0 or >= WritableStageCount)
            {
                failureReason = $"ZPC experimental RPM edits require a normal cooling stage (1–{WritableStageCount - 1}).";
                return false;
            }

            var stage = factory.Stages[stageIndex];
            var next = factory.Stages[stageIndex + 1];
            int cpuMax = Math.Min(next.CpuTargetRpm, stage.CpuTargetRpm + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
            int gpuMax = Math.Min(next.GpuTargetRpm, stage.GpuTargetRpm + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
            if (targets.CpuRpm < stage.CpuTargetRpm || targets.CpuRpm > cpuMax ||
                targets.GpuRpm < stage.GpuTargetRpm || targets.GpuRpm > gpuMax)
            {
                failureReason = $"ZPC stage {stageIndex} permits CPU {stage.CpuTargetRpm}–{cpuMax} and GPU {stage.GpuTargetRpm}–{gpuMax} RPM.";
                return false;
            }

            int record = stageIndex * RecordSize;
            BinaryPrimitives.WriteUInt16BigEndian(candidate.AsSpan(record + 6), (ushort)targets.CpuRpm);
            BinaryPrimitives.WriteUInt16BigEndian(candidate.AsSpan(record + 8), (ushort)targets.GpuRpm);
        }

        if (!TryValidateCompiledTable(candidate.AsSpan(0, TableSizeBytes), factory, out failureReason))
            return false;

        candidate132 = candidate;
        return true;
    }

    /// <summary>Planning estimate for bounded OEM Custom; the measured RPM can differ from the EC target.</summary>
    public readonly record struct ExperimentalWmiTarget(
        int CpuPercent, int GpuPercent, int EstimatedCpuRpm, int EstimatedGpuRpm);

    /// <summary>
    /// Estimates the two OEM WMI percentages for independently observed normal stages in a coherent,
    /// factory-matched Turbo snapshot. Rejects targets outside the currently achievable range.
    /// </summary>
    public static bool TryPlanExperimentalWmiTargets(
        ZpcFanProbeTransaction.Snapshot snapshot,
        int gpuStage,
        int requestedCpuRpm,
        int requestedGpuRpm,
        out ExperimentalWmiTarget target,
        out string? failureReason)
    {
        target = default;
        if (!TryMatchExperimentalFactory(snapshot, out var factory, out failureReason))
            return false;

        int cpuStage = snapshot.ActiveStage;
        if (cpuStage is <= 0 or >= WritableStageCount || gpuStage is <= 0 or >= WritableStageCount)
        {
            failureReason = $"ZPC experimental WMI estimates require observed CPU and GPU stages 1–{WritableStageCount - 1}.";
            return false;
        }

        int cpuBase = factory.Stages[cpuStage].CpuTargetRpm;
        int gpuBase = factory.Stages[gpuStage].GpuTargetRpm;
        if (requestedCpuRpm < cpuBase || requestedCpuRpm > factory.CpuCustomCeilingRpm ||
            requestedGpuRpm < gpuBase || requestedGpuRpm > factory.GpuCustomCeilingRpm)
        {
            failureReason = $"ZPC current stages permit CPU {cpuBase}–{factory.CpuCustomCeilingRpm} and GPU {gpuBase}–{factory.GpuCustomCeilingRpm} RPM via OEM Custom.";
            return false;
        }

        var targets = factory.ToFactoryFanTable("Turbo", snapshot.WmiMode, snapshot.VariantBit, snapshot.Fanm);
        int cpuPercent = targets.EstimateBoostPercent(cpuStage, requestedCpuRpm);
        int gpuPercent = targets.EstimateBoostPercent(gpuStage, requestedGpuRpm, gpu: true);
        target = new(
            cpuPercent, gpuPercent,
            targets.EstimateCustomTargetRpm(cpuStage, cpuPercent),
            targets.EstimateCustomTargetRpm(gpuStage, gpuPercent, gpu: true));
        return true;
    }

    private static bool TryMatchExperimentalFactory(
        ZpcFanProbeTransaction.Snapshot snapshot,
        [NotNullWhen(true)] out ZpcFanTable? factory,
        out string? failureReason)
    {
        factory = null;
        if (snapshot.WmiMode != ZpcFanProbeTransaction.TurboWmiMode ||
            snapshot.Fanm != ZpcFanProbeTransaction.TurboFanmSlot ||
            snapshot.VariantBit is < 0 or > 1 ||
            snapshot.Snapshot132.Length != SnapshotSizeBytes)
        {
            failureReason = "ZPC experimental planning requires a complete Turbo snapshot with a valid variant bit.";
            return false;
        }

        var reference = ZpcFanReference.GetFactoryTable(snapshot.Fanm, snapshot.VariantBit);
        if (!snapshot.Snapshot132.AsSpan(0, TableSizeBytes).SequenceEqual(EncodeTable(reference)))
        {
            failureReason = "ZPC snapshot does not match the exact Turbo factory table.";
            return false;
        }

        factory = reference;
        failureReason = null;
        return true;
    }

    public static byte[] EncodeTable(ZpcFanTable table, bool padToSnapshot132 = false)
    {
        ArgumentNullException.ThrowIfNull(table);
        if (table.Stages.Count != StageCount)
            throw new ArgumentException($"Expected {StageCount} ZPC stages, got {table.Stages.Count}.", nameof(table));

        byte[] bytes = new byte[padToSnapshot132 ? SnapshotSizeBytes : TableSizeBytes];
        for (int i = 0; i < StageCount; i++)
        {
            var s = table.Stages[i];
            WriteStage(bytes, i,
                (byte)s.TransitionCounterRaw,
                (byte)Math.Clamp(s.CpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius),
                (byte)Math.Clamp(s.CpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius),
                (byte)Math.Clamp(s.GpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius),
                (byte)Math.Clamp(s.GpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius),
                (ushort)Math.Clamp(s.CpuTargetRpm, 0, ushort.MaxValue),
                (ushort)Math.Clamp(s.GpuTargetRpm, 0, ushort.MaxValue),
                (byte)(s.FilterFlagRaw == 0 ? 0 : 1));
        }
        return bytes;
    }

    /// <summary>
    /// Returns true only when <paramref name="profile"/> can be compiled faithfully into the offline
    /// 11×11 ZPC table (Custom, Stepped, monotonic non-decreasing, 1..9 boundaries, matching CPU/GPU curves).
    /// </summary>
    public static bool CanRepresentOffline(FanCurveProfile? profile, ZpcFanTable? baseline = null)
    {
        if (profile is null || profile.ControlMode != FanControlMode.Custom)
            return false;
        if (profile.InterpolationMode != FanCurveInterpolationMode.Stepped)
            return false;
        if (baseline is not null && baseline.Stages.Count != StageCount)
            return false;

        var cpu = profile.CpuPoints?.OrderBy(p => p.TempC).ToList() ?? [];
        var gpu = profile.GpuPoints?.OrderBy(p => p.TempC).ToList() ?? [];
        if (cpu.Count == 0 || cpu.Count > EditablePointCapacity)
            return false;

        for (int i = 0; i < cpu.Count; i++)
        {
            if (cpu[i].TempC is < 1 or >= FactoryFanReference.DisabledTransitionCelsius)
                return false;
            if (cpu[i].BoostPercent is < 0 or > 100)
                return false;
            if (i > 0 && (cpu[i].TempC <= cpu[i - 1].TempC || cpu[i].BoostPercent < cpu[i - 1].BoostPercent))
                return false;
        }

        if (gpu.Count > 0)
        {
            if (gpu.Count != cpu.Count)
                return false;
            for (int i = 0; i < cpu.Count; i++)
            {
                if (cpu[i].TempC != gpu[i].TempC || cpu[i].BoostPercent != gpu[i].BoostPercent)
                    return false;
            }
        }

        return true;
    }

    /// <summary>
    /// Offline-compiles a stepped <see cref="FanCurveProfile"/> against a PH16-73 11×11 <see cref="ZpcFanTable"/>
    /// into a 121-byte (or 132-byte zero-padded) table while preserving Stage 10's terminal ceiling verbatim.
    /// </summary>
    public static bool TryCompile(
        FanCurveProfile? profile,
        ZpcFanTable? baseline,
        out byte[] compiledTable,
        out string? failureReason,
        bool padToSnapshot132 = false)
    {
        compiledTable = Array.Empty<byte>();
        failureReason = null;

        if (baseline is null || baseline.Stages.Count != StageCount)
        {
            failureReason = $"Baseline ZPC table must contain {StageCount} stages.";
            return false;
        }
        if (profile is null || !CanRepresentOffline(profile, baseline))
        {
            failureReason = $"Profile must be Custom, Stepped, monotonic, and contain 1..{EditablePointCapacity} matching CPU/GPU points.";
            return false;
        }
        if (profile.HysteresisCelsius is < 0 or > FanCurveProfile.MaxHysteresisCelsius)
        {
            failureReason = $"Hysteresis ({profile.HysteresisCelsius}°C) is outside 0..{FanCurveProfile.MaxHysteresisCelsius}°C.";
            return false;
        }

        var cpu = profile.CpuPoints.OrderBy(p => p.TempC).ToList();
        int hysteresis = profile.HysteresisCelsius;
        byte transitionCounter = profile.DecreaseDelaySeconds <= 0
            ? (byte)0xFF
            : (byte)Math.Clamp(profile.DecreaseDelaySeconds, 1, FanCurveProfile.MaxNativeTransitionCounter);

        byte[] buffer = EncodeTable(baseline, padToSnapshot132);
        int cpuMax = baseline.CpuCustomCeilingRpm;
        int gpuMax = baseline.GpuCustomCeilingRpm;

        var stage0 = baseline.Stages[0];
        int leadCpu = ScalePercent(cpuMax, profile.LeadInCpuBoostPercent);
        int leadGpu = ScalePercent(gpuMax, profile.LeadInGpuBoostPercent);
        int firstRise = Math.Clamp(cpu[0].TempC, 1, FactoryFanReference.DisabledTransitionCelsius - 1);

        WriteStage(buffer, 0,
            (byte)stage0.TransitionCounterRaw,
            (byte)firstRise, (byte)stage0.CpuFallC,
            (byte)firstRise, (byte)stage0.GpuFallC,
            (ushort)leadCpu, (ushort)leadGpu,
            (byte)(stage0.FilterFlagRaw == 0 ? 0 : 1));

        int lastCpuRpm = leadCpu;
        int lastGpuRpm = leadGpu;
        for (int i = 0; i < cpu.Count; i++)
        {
            int stage = i + 1;
            int tempC = Math.Clamp(cpu[i].TempC, 1, FactoryFanReference.DisabledTransitionCelsius - 1);
            int boost = Math.Clamp(cpu[i].BoostPercent, 0, 100);

            int cpuRpm = Math.Clamp(Math.Max(ScalePercent(cpuMax, boost), lastCpuRpm), 0, cpuMax);
            int gpuRpm = Math.Clamp(Math.Max(ScalePercent(gpuMax, boost), lastGpuRpm), 0, gpuMax);
            lastCpuRpm = cpuRpm;
            lastGpuRpm = gpuRpm;

            int nextRise = i + 1 < cpu.Count
                ? Math.Clamp(cpu[i + 1].TempC, 1, FactoryFanReference.DisabledTransitionCelsius - 1)
                : FactoryFanReference.DisabledTransitionCelsius;
            int fall = Math.Clamp(tempC - hysteresis, 0, tempC);
            byte filterFlag = (byte)(baseline.Stages[stage].FilterFlagRaw == 0 ? 0 : 1);

            WriteStage(buffer, stage, transitionCounter,
                (byte)nextRise, (byte)fall,
                (byte)nextRise, (byte)fall,
                (ushort)cpuRpm, (ushort)gpuRpm,
                filterFlag);
        }

        // Pad unused stages (cpu.Count + 1 .. 9) with disabled 127°C sentinels and last reachable RPM.
        for (int stage = cpu.Count + 1; stage < WritableStageCount; stage++)
        {
            WriteStage(buffer, stage, 0xFF,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                (ushort)lastCpuRpm, (ushort)lastGpuRpm,
                filterFlag: 0);
        }

        // Stage 10 (bytes 110..120) remains verbatim from baseline.
        if (!TryValidateCompiledTable(buffer, baseline, out failureReason))
            return false;

        compiledTable = buffer;
        return true;
    }

    /// <summary>
    /// Offline-compiles explicit Stages 0..9 against a PH16-73 <see cref="ZpcFanTable"/> baseline,
    /// preserving Stage 10 verbatim and validating monotonic stages, hysteresis, and transition counters.
    /// </summary>
    public static bool TryCompileStages(
        IReadOnlyList<NativeEcStageConfig>? stages,
        ZpcFanTable? baseline,
        out byte[] compiledTable,
        out string? failureReason,
        bool padToSnapshot132 = false)
    {
        compiledTable = Array.Empty<byte>();
        failureReason = null;

        if (baseline is null || baseline.Stages.Count != StageCount)
        {
            failureReason = $"Baseline ZPC table must contain {StageCount} stages.";
            return false;
        }
        if (stages is null || stages.Count == 0 || stages.Count > WritableStageCount)
        {
            failureReason = $"ZPC offline table must contain between 1 and {WritableStageCount} editable stages (Stages 0..9).";
            return false;
        }

        byte[] buffer = EncodeTable(baseline, padToSnapshot132);
        int cpuMax = baseline.CpuCustomCeilingRpm;
        int gpuMax = baseline.GpuCustomCeilingRpm;
        bool trailingDisabled = false;
        int lastCpuRpm = 0;
        int lastGpuRpm = 0;

        for (int stage = 0; stage < WritableStageCount; stage++)
        {
            var s = stage < stages.Count ? stages[stage] : stages[^1];
            if (s.CpuRiseC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.CpuFallC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.GpuRiseC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.GpuFallC is < 0 or > FactoryFanReference.DisabledTransitionCelsius)
            {
                failureReason = $"Stage {stage} has a temperature threshold outside 0..{FactoryFanReference.DisabledTransitionCelsius}°C.";
                return false;
            }
            if (s.CpuTargetRpm < 0 || s.CpuTargetRpm > cpuMax ||
                s.GpuTargetRpm < 0 || s.GpuTargetRpm > gpuMax)
            {
                failureReason = $"Stage {stage} RPM target ({s.CpuTargetRpm}/{s.GpuTargetRpm}) exceeds terminal ceiling ({cpuMax}/{gpuMax} RPM).";
                return false;
            }
            if (s.TransitionCounter is < 1 or > FanCurveProfile.MaxNativeTransitionCounter)
            {
                failureReason = $"Stage {stage} transition counter ({s.TransitionCounter}) is outside 1..255.";
                return false;
            }

            int cpuRise = s.CpuRiseC;
            int gpuRise = s.GpuRiseC;
            int cpuRpm = s.CpuTargetRpm;
            int gpuRpm = s.GpuTargetRpm;

            if (trailingDisabled)
            {
                cpuRise = FactoryFanReference.DisabledTransitionCelsius;
                gpuRise = FactoryFanReference.DisabledTransitionCelsius;
                cpuRpm = Math.Clamp(Math.Max(cpuRpm, lastCpuRpm), 0, cpuMax);
                gpuRpm = Math.Clamp(Math.Max(gpuRpm, lastGpuRpm), 0, gpuMax);
            }
            else
            {
                lastCpuRpm = Math.Max(lastCpuRpm, cpuRpm);
                lastGpuRpm = Math.Max(lastGpuRpm, gpuRpm);
                if (cpuRise >= FactoryFanReference.DisabledTransitionCelsius &&
                    gpuRise >= FactoryFanReference.DisabledTransitionCelsius)
                {
                    trailingDisabled = true;
                }
            }

            WriteStage(buffer, stage,
                (byte)s.TransitionCounter,
                (byte)cpuRise, (byte)s.CpuFallC,
                (byte)gpuRise, (byte)s.GpuFallC,
                (ushort)cpuRpm, (ushort)gpuRpm,
                s.FilterEnabled ? (byte)1 : (byte)0);
        }

        if (!TryValidateCompiledTable(buffer, baseline, out failureReason))
            return false;

        compiledTable = buffer;
        return true;
    }

    /// <summary>
    /// Validates an offline-compiled 121-byte or 132-byte ZPC table by round-trip decoding, verifying
    /// Stage 10 terminal ceiling preservation, monotonic stages, hysteresis, and transition counters.
    /// </summary>
    public static bool TryValidateCompiledTable(
        ReadOnlySpan<byte> tableBytes,
        ZpcFanTable baseline,
        out string? failureReason)
    {
        failureReason = null;
        if (baseline is null || baseline.Stages.Count != StageCount)
        {
            failureReason = $"Baseline ZPC table must contain {StageCount} stages.";
            return false;
        }

        ZpcFanTable decoded;
        try
        {
            decoded = ZpcFanReference.DecodeTable(tableBytes);
        }
        catch (ArgumentException ex)
        {
            failureReason = ex.Message;
            return false;
        }

        // Verify Stage 10 terminal ceiling record is preserved verbatim.
        if (decoded.Stages[WritableStageCount] != baseline.Stages[WritableStageCount])
        {
            failureReason = "Terminal Stage 10 Custom boost ceiling record was modified.";
            return false;
        }

        int maxCpu = baseline.CpuCustomCeilingRpm;
        int maxGpu = baseline.GpuCustomCeilingRpm;
        int prevCpuRpm = 0, prevGpuRpm = 0;
        int prevCpuRise = 0, prevGpuRise = 0;

        for (int i = 0; i < WritableStageCount; i++)
        {
            var s = decoded.Stages[i];
            if (s.TransitionCounterRaw is < 1 or > FanCurveProfile.MaxNativeTransitionCounter)
            {
                failureReason = $"Stage {i} transition counter ({s.TransitionCounterRaw}) is outside 1..255.";
                return false;
            }
            if (s.CpuTargetRpm < prevCpuRpm || s.GpuTargetRpm < prevGpuRpm ||
                s.CpuTargetRpm > maxCpu || s.GpuTargetRpm > maxGpu)
            {
                failureReason = $"Stage {i} RPM ordering inconsistent ({s.CpuTargetRpm}/{s.GpuTargetRpm} vs ceiling {maxCpu}/{maxGpu}).";
                return false;
            }
            if (s.CpuRiseC < prevCpuRise || s.GpuRiseC < prevGpuRise)
            {
                failureReason = $"Stage {i} rising temperature ordering inconsistent.";
                return false;
            }
            if (i > 0)
            {
                if (prevCpuRise < FactoryFanReference.DisabledTransitionCelsius &&
                    s.CpuFallC < FactoryFanReference.DisabledTransitionCelsius &&
                    s.CpuFallC > prevCpuRise)
                {
                    failureReason = $"Stage {i} CPU fall threshold ({s.CpuFallC}°C) exceeds entering rise ({prevCpuRise}°C).";
                    return false;
                }
                if (prevGpuRise < FactoryFanReference.DisabledTransitionCelsius &&
                    s.GpuFallC < FactoryFanReference.DisabledTransitionCelsius &&
                    s.GpuFallC > prevGpuRise)
                {
                    failureReason = $"Stage {i} GPU fall threshold ({s.GpuFallC}°C) exceeds entering rise ({prevGpuRise}°C).";
                    return false;
                }
            }

            prevCpuRpm = s.CpuTargetRpm;
            prevGpuRpm = s.GpuTargetRpm;
            prevCpuRise = s.CpuRiseC;
            prevGpuRise = s.GpuRiseC;
        }

        return true;
    }

    private static int ScalePercent(int ceilingRpm, int percent)
    {
        int clamped = Math.Clamp(percent, 0, 100);
        return (int)Math.Round(ceilingRpm * clamped / 100.0, MidpointRounding.AwayFromZero);
    }

    private static void WriteStage(
        byte[] buffer,
        int stage,
        byte transitionCounter,
        byte cpuRise,
        byte cpuFall,
        byte gpuRise,
        byte gpuFall,
        ushort cpuRpm,
        ushort gpuRpm,
        byte filterFlag)
    {
        int p = stage * RecordSize;
        buffer[p] = (byte)stage;
        buffer[p + 1] = transitionCounter;
        buffer[p + 2] = cpuRise;
        buffer[p + 3] = cpuFall;
        buffer[p + 4] = gpuRise;
        buffer[p + 5] = gpuFall;
        buffer[p + 6] = (byte)(cpuRpm >> 8);
        buffer[p + 7] = (byte)(cpuRpm & 0xFF);
        buffer[p + 8] = (byte)(gpuRpm >> 8);
        buffer[p + 9] = (byte)(gpuRpm & 0xFF);
        buffer[p + 10] = filterFlag;
    }
}
