using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Offline 11×11 fan-table compiler for ZPC and ZPD. Preserves the selected factory Stage 10 verbatim.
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
    /// Plans an RPM-only candidate relative to an exact factory snapshot. Stage 0, stage 10,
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
        var (cpuMin, gpuMin) = GetMinimumFactoryNormalRpm(factory);
        foreach (var (stageIndex, targets) in stageTargets)
        {
            if (stageIndex is <= 0 or >= WritableStageCount)
            {
                failureReason = $"ZPC experimental RPM edits require a normal cooling stage (1–{WritableStageCount - 1}).";
                return false;
            }

            var stage = factory.Stages[stageIndex];
            int cpuMax = Math.Min(factory.CpuCustomCeilingRpm, stage.CpuTargetRpm + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
            int gpuMax = Math.Min(factory.GpuCustomCeilingRpm, stage.GpuTargetRpm + ZpcFanProbeTransaction.PreferredResponseDeltaRpm);
            if (targets.CpuRpm < cpuMin || targets.CpuRpm > cpuMax ||
                targets.GpuRpm < gpuMin || targets.GpuRpm > gpuMax)
            {
                failureReason = $"ZPC stage {stageIndex} permits CPU {cpuMin}–{cpuMax} and GPU {gpuMin}–{gpuMax} RPM.";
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

    /// <summary>Lowest positive normal-stage target observed in each factory curve.</summary>
    public static (int CpuRpm, int GpuRpm) GetMinimumFactoryNormalRpm(ZpcFanTable factory)
    {
        var normal = factory.Stages.Skip(1).Take(WritableStageCount - 1);
        return (normal.Where(stage => stage.CpuTargetRpm > 0).Min(stage => stage.CpuTargetRpm),
            normal.Where(stage => stage.GpuTargetRpm > 0).Min(stage => stage.GpuTargetRpm));
    }

    public static byte[] BuildSoftwareTargets(byte fanm, int variant, int cpuRpm, int gpuRpm) =>
        BuildSoftwareTargets(ZpcFanReference.GetFactoryTable(fanm, variant), cpuRpm, gpuRpm);

    public static byte[] BuildSoftwareTargets(FactoryFanTable factory, int cpuRpm, int gpuRpm) =>
        BuildSoftwareTargets(new ZpcFanTable(factory.Stages), cpuRpm, gpuRpm);

    private static byte[] BuildSoftwareTargets(ZpcFanTable reference, int cpuRpm, int gpuRpm)
    {
        byte[] table = EncodeTable(reference, padToSnapshot132: true);

        // Stage 0 can bypass feedback. Enter stage 1 on a valid positive temperature
        // and leave stage 0's factory stop targets and the terminal override intact.
        table[2] = table[4] = 0;
        table[RecordSize + 3] = table[RecordSize + 5] = 0;
        ushort cpuTarget = (ushort)Math.Clamp(cpuRpm, 0, reference.CpuCustomCeilingRpm);
        ushort gpuTarget = (ushort)Math.Clamp(gpuRpm, 0, reference.GpuCustomCeilingRpm);
        for (int stage = 1; stage < WritableStageCount; stage++)
        {
            int offset = stage * RecordSize;
            BinaryPrimitives.WriteUInt16BigEndian(table.AsSpan(offset + 6), cpuTarget);
            BinaryPrimitives.WriteUInt16BigEndian(table.AsSpan(offset + 8), gpuTarget);
        }

        return table;
    }

    /// <summary>Planning estimate for bounded OEM Custom; the measured RPM can differ from the EC target.</summary>
    public readonly record struct ExperimentalWmiTarget(
        int CpuPercent, int GpuPercent, int EstimatedCpuRpm, int EstimatedGpuRpm);

    /// <summary>
    /// Estimates the two OEM WMI percentages for independently observed normal stages in a coherent,
    /// factory-matched snapshot. Rejects targets outside the currently achievable range.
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

        if (snapshot.ActiveStage is < 0 or > byte.MaxValue || gpuStage is < 0 or > byte.MaxValue ||
            !ZpcFanReference.TryDecodeFanStages((byte)snapshot.ActiveStage, (byte)gpuStage, out var stages) ||
            stages.Cpu is 0 or WritableStageCount || stages.Gpu is 0 or WritableStageCount)
        {
            failureReason = $"ZPC experimental WMI estimates require observed CPU and GPU stages 1–{WritableStageCount - 1}.";
            return false;
        }

        int cpuBase = factory.Stages[stages.Cpu].CpuTargetRpm;
        int gpuBase = factory.Stages[stages.Gpu].GpuTargetRpm;
        if (requestedCpuRpm < cpuBase || requestedCpuRpm > factory.CpuCustomCeilingRpm ||
            requestedGpuRpm < gpuBase || requestedGpuRpm > factory.GpuCustomCeilingRpm)
        {
            failureReason = $"ZPC current stages permit CPU {cpuBase}–{factory.CpuCustomCeilingRpm} and GPU {gpuBase}–{factory.GpuCustomCeilingRpm} RPM via OEM Custom.";
            return false;
        }

        var targets = factory.ToFactoryFanTable(FanReferenceResolver.FormatWmiModeName(snapshot.WmiMode), snapshot.WmiMode, snapshot.VariantBit, snapshot.Fanm);
        int cpuPercent = targets.EstimateBoostPercent(stages.Cpu, requestedCpuRpm);
        int gpuPercent = targets.EstimateBoostPercent(stages.Gpu, requestedGpuRpm, gpu: true);
        target = new(
            cpuPercent, gpuPercent,
            targets.EstimateCustomTargetRpm(stages.Cpu, cpuPercent),
            targets.EstimateCustomTargetRpm(stages.Gpu, gpuPercent, gpu: true));
        return true;
    }

    private static bool TryMatchExperimentalFactory(
        ZpcFanProbeTransaction.Snapshot snapshot,
        [NotNullWhen(true)] out ZpcFanTable? factory,
        out string? failureReason)
    {
        factory = null;
        if (snapshot.WmiMode is not (0x00 or 0x01 or 0x04 or 0x05 or 0x06) || snapshot.Fanm > 4 ||
            (ZpcFanReference.TryGetVerifiedFanmForWmiMode(snapshot.WmiMode, out byte knownFanm) && snapshot.Fanm != knownFanm) ||
            snapshot.VariantBit is < 0 or > 1 ||
            snapshot.Snapshot132.Length != SnapshotSizeBytes)
        {
            failureReason = "ZPC experimental planning requires a complete factory snapshot with a valid variant bit.";
            return false;
        }

        var reference = ZpcFanReference.GetFactoryTable(snapshot.Fanm, snapshot.VariantBit);
        if (!snapshot.Snapshot132.AsSpan(0, TableSizeBytes).SequenceEqual(EncodeTable(reference)))
        {
            failureReason = "ZPC snapshot does not match the exact selected factory table.";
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
    /// 11×11 ZPC table (Custom, Stepped, strictly ascending temperature boundaries, with up to nine boundaries per sensor).
    /// </summary>
    public static bool CanRepresentOffline(FanCurveProfile? profile, ZpcFanTable? baseline = null)
    {
        if (profile is null || profile.ControlMode != FanControlMode.Custom)
            return false;
        if (profile.InterpolationMode != FanCurveInterpolationMode.Stepped)
            return false;
        if (baseline is not null && baseline.Stages.Count != StageCount)
            return false;

        var shared = profile.SoftwareCoolingPoints ?? [];
        var cpu = shared.Select(p => new FanControlPoint { TempC = p.CpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        var gpu = shared.Select(p => new FanControlPoint { TempC = p.GpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        return ValidCurve(cpu) && (gpu.Count == 0 || ValidCurve(gpu));

        static bool ValidCurve(IReadOnlyList<FanControlPoint> points)
        {
            if (points.Count is 0 or > EditablePointCapacity)
                return false;

            for (int i = 0; i < points.Count; i++)
            {
                var point = points[i];
                if (point.TempC is < 1 or >= FactoryFanReference.DisabledTransitionCelsius ||
                    point.BoostPercent is < 0 or > 100 ||
                    (i > 0 && point.TempC <= points[i - 1].TempC))
                    return false;
            }

            return true;
        }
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
            failureReason = $"Profile must be Custom, Stepped, and contain 1..{EditablePointCapacity} points per supplied sensor curve.";
            return false;
        }
        if (profile.HysteresisCelsius is < 0 or > FanCurveProfile.MaxHysteresisCelsius)
        {
            failureReason = $"Hysteresis ({profile.HysteresisCelsius}°C) is outside 0..{FanCurveProfile.MaxHysteresisCelsius}°C.";
            return false;
        }

        var shared = profile.SoftwareCoolingPoints ?? [];
        var cpu = shared.Select(p => new FanControlPoint { TempC = p.CpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        var gpuCurve = shared.Select(p => new FanControlPoint { TempC = p.GpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        int hysteresis = profile.HysteresisCelsius;
        int effectiveDelay = profile.DecreaseDelaySeconds > 0
            ? profile.DecreaseDelaySeconds
            : (profile.NativeTransitionCounter > 0 && profile.NativeTransitionCounter < FanCurveProfile.MaxNativeTransitionCounter
                ? profile.NativeTransitionCounter
                : 0);
        byte transitionCounter = effectiveDelay <= 0
            ? (byte)0xFF
            : (byte)Math.Clamp(effectiveDelay, 1, FanCurveProfile.MaxNativeTransitionCounter);

        byte[] buffer = EncodeTable(baseline, padToSnapshot132);
        int cpuMax = baseline.CpuCustomCeilingRpm;
        int gpuMax = baseline.GpuCustomCeilingRpm;

        var stage0 = baseline.Stages[0];
        int leadCpu = 0;
        int leadGpu = 0;

        WriteStage(buffer, 0,
            (byte)stage0.TransitionCounterRaw,
            (byte)cpu[0].TempC, (byte)stage0.CpuFallC,
            (byte)gpuCurve[0].TempC, (byte)stage0.GpuFallC,
            (ushort)leadCpu, (ushort)leadGpu,
            (byte)(stage0.FilterFlagRaw == 0 ? 0 : 1));

        int lastCpuRpm = leadCpu;
        int lastGpuRpm = leadGpu;
        int curveLength = Math.Max(cpu.Count, gpuCurve.Count);
        for (int stage = 1; stage < WritableStageCount; stage++)
        {
            int pointIndex = stage - 1;
            if (pointIndex < cpu.Count)
                lastCpuRpm = ScalePercent(cpuMax, cpu[pointIndex].BoostPercent);
            if (pointIndex < gpuCurve.Count)
                lastGpuRpm = ScalePercent(gpuMax, gpuCurve[pointIndex].BoostPercent);

            WriteStage(buffer, stage, stage <= curveLength ? transitionCounter : (byte)0xFF,
                Rise(cpu, stage), Fall(cpu, pointIndex, hysteresis),
                Rise(gpuCurve, stage), Fall(gpuCurve, pointIndex, hysteresis),
                (ushort)lastCpuRpm, (ushort)lastGpuRpm,
                stage <= curveLength ? (byte)baseline.Stages[stage].FilterFlagRaw : (byte)0);
        }

        static byte Rise(IReadOnlyList<FanControlPoint> points, int index) =>
            (byte)(index < points.Count ? points[index].TempC : FactoryFanReference.DisabledTransitionCelsius);

        static byte Fall(IReadOnlyList<FanControlPoint> points, int index, int hysteresis) =>
            (byte)(index < points.Count ? Math.Max(0, points[index].TempC - hysteresis)
                : FactoryFanReference.DisabledTransitionCelsius);

        // Stage 10 (bytes 110..120) remains verbatim from baseline.
        if (!TryValidateCompiledTable(buffer, baseline, out failureReason))
            return false;

        compiledTable = buffer;
        return true;
    }

    /// <summary>
    /// Offline-compiles explicit Stages 0..9 against a PH16-73 <see cref="ZpcFanTable"/> baseline,
    /// preserving Stage 10 verbatim and validating RPM ceilings, temperature ordering, hysteresis, and transition counters.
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

            WriteStage(buffer, stage,
                (byte)s.TransitionCounter,
                (byte)cpuRise, (byte)s.CpuFallC,
                (byte)gpuRise, (byte)s.GpuFallC,
                (ushort)cpuRpm, (ushort)gpuRpm,
                s.FilterEnabled ? (byte)1 : (byte)0);
        }

        if (!TryValidateCompiledTable(buffer, baseline, out failureReason) ||
            !TryMoveLeadInsIntoFeedback(buffer, out failureReason) ||
            !TryValidateCompiledTable(buffer, baseline, out failureReason))
            return false;

        compiledTable = buffer;
        return true;
    }

    /// <summary>
    /// Routes nonzero Stage 0 lead-in thresholds/RPM into normal feedback stages.
    /// Transition counters and filter flags are shared per physical record: they shift only when
    /// both fans move together. Asymmetric (CPU-only or GPU-only) lead-ins leave shared fields in
    /// their original rows so the other fan's logical stages stay coherent in the Advanced Stage Editor.
    /// </summary>
    private static bool TryMoveLeadInsIntoFeedback(byte[] table, out string? detail)
    {
        detail = null;
        bool cpuMoves = BinaryPrimitives.ReadUInt16BigEndian(table.AsSpan(6)) != 0;
        bool gpuMoves = BinaryPrimitives.ReadUInt16BigEndian(table.AsSpan(8)) != 0;
        if (!cpuMoves && !gpuMoves)
            return true;

        if (cpuMoves && !TryMoveLeadInFanFields(table, threshold: 2, rpm: 6, "CPU", out detail))
            return false;
        if (gpuMoves && !TryMoveLeadInFanFields(table, threshold: 4, rpm: 8, "GPU", out detail))
            return false;

        if (cpuMoves && gpuMoves)
            ShiftSharedLeadInFields(table);

        return true;
    }

    private static bool TryMoveLeadInFanFields(byte[] table, int threshold, int rpm, string fan, out string? detail)
    {
        detail = null;
        int lastNormal = WritableStageCount - 1;
        if (table[(lastNormal - 1) * RecordSize + threshold] != FactoryFanReference.DisabledTransitionCelsius)
        {
            detail = $"{fan} lead-in needs one feedback stage. Disable the final normal transition to make room.";
            return false;
        }

        // With a positive lead-in, route that fan through the normal regulator from
        // the first valid temperature, preserving the logical rise/fall boundaries.
        for (int stage = lastNormal; stage >= 1; stage--)
        {
            int to = stage * RecordSize;
            int from = to - RecordSize;
            table.AsSpan(from + threshold, 2).CopyTo(table.AsSpan(to + threshold, 2));
            table.AsSpan(from + rpm, 2).CopyTo(table.AsSpan(to + rpm, 2));
        }

        table[threshold] = 0;
        table[RecordSize + threshold + 1] = 0;
        table[(lastNormal * RecordSize) + threshold] = FactoryFanReference.DisabledTransitionCelsius;
        table[rpm] = table[rpm + 1] = 0;
        return true;
    }

    private static void ShiftSharedLeadInFields(byte[] table)
    {
        int lastNormal = WritableStageCount - 1;
        for (int stage = lastNormal; stage >= 1; stage--)
        {
            int to = stage * RecordSize;
            int from = to - RecordSize;
            table[to + 1] = table[from + 1];   // transition counter
            table[to + 10] = table[from + 10]; // filter flag
        }
    }

    /// <summary>
    /// Validates an offline-compiled 121-byte or 132-byte ZPC table by round-trip decoding, verifying
    /// Stage 10 terminal ceiling preservation, RPM limits, temperature ordering, hysteresis, and transition counters.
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
        int prevCpuRise = 0, prevGpuRise = 0;

        for (int i = 0; i < WritableStageCount; i++)
        {
            var s = decoded.Stages[i];
            if (s.TransitionCounterRaw is < 1 or > FanCurveProfile.MaxNativeTransitionCounter)
            {
                failureReason = $"Stage {i} transition counter ({s.TransitionCounterRaw}) is outside 1..255.";
                return false;
            }
            if (s.CpuTargetRpm > maxCpu || s.GpuTargetRpm > maxGpu)
            {
                failureReason = $"Stage {i} RPM target ({s.CpuTargetRpm}/{s.GpuTargetRpm}) exceeds terminal ceiling ({maxCpu}/{maxGpu}).";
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
