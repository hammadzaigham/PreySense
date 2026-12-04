using System.Buffers.Binary;

namespace PreySense.Mode;

/// <summary>
/// Compiles, validates, and plans safe multi-byte writes for PHN16-71 (ZGRJ) 11-stage, 10-byte
/// native EC fan tables (110 meaningful bytes at 0x0800..0x086D; 22 trailing bytes in 132-byte
/// snapshots preserved verbatim).
/// </summary>
public static class CompassFanTableCompiler
{
    public const int SnapshotSizeBytes = CompassFanReference.SnapshotSizeBytes;

    public static byte[] Compile(IReadOnlyList<CompassFanStage> stages)
    {
        ArgumentNullException.ThrowIfNull(stages);
        if (stages.Count != CompassFanReference.StageCount)
            throw new ArgumentException("Expected eleven ZGRJ stages.", nameof(stages));

        var table = new byte[CompassFanReference.TableSizeBytes];
        for (int index = 0; index < stages.Count; index++)
        {
            CompassFanStage stage = stages[index];
            if (stage.Index != index || stage.TransitionCounter is < 0 or > byte.MaxValue ||
                !AreThresholdsEncodable(stage) ||
                stage.CpuTargetRpm is < 0 or > ushort.MaxValue || stage.GpuTargetRpm is < 0 or > ushort.MaxValue)
                throw new ArgumentException($"Invalid ZGRJ stage {index}.", nameof(stages));

            Span<byte> record = table.AsSpan(index * CompassFanReference.RecordSize, CompassFanReference.RecordSize);
            record[0] = (byte)stage.Index;
            record[1] = (byte)stage.TransitionCounter;
            record[2] = (byte)stage.CpuRise;
            record[3] = (byte)stage.CpuFall;
            record[4] = (byte)stage.GpuRise;
            record[5] = (byte)stage.GpuFall;
            BinaryPrimitives.WriteUInt16BigEndian(record[6..8], (ushort)stage.CpuTargetRpm);
            BinaryPrimitives.WriteUInt16BigEndian(record[8..10], (ushort)stage.GpuTargetRpm);
        }
        return table;
    }

    public static bool ValidateCandidateStages(IReadOnlyList<CompassFanStage>? stages, out string? failureReason)
    {
        failureReason = null;
        if (stages is null || stages.Count != CompassFanReference.StageCount)
        {
            failureReason = $"ZGRJ firmware fan table must contain exactly {CompassFanReference.StageCount} stages (0..{CompassFanReference.StageCount - 1}).";
            return false;
        }

        for (int i = 0; i < stages.Count; i++)
        {
            var s = stages[i];
            if (s.Index != i)
            {
                failureReason = $"Stage {i} has mismatched index {s.Index}.";
                return false;
            }
            if (s.TransitionCounter is < 0 or > byte.MaxValue)
            {
                failureReason = $"Stage {i} transition counter ({s.TransitionCounter}) is outside 0–255.";
                return false;
            }
            if (!AreThresholdsEncodable(s))
            {
                failureReason = $"Stage {i} has a temperature threshold outside 0–{FactoryFanReference.DisabledTransitionCelsius}°C.";
                return false;
            }
            if (s.CpuRise < FactoryFanReference.DisabledTransitionCelsius && s.CpuFall > s.CpuRise)
            {
                failureReason = $"Stage {i} CPU falling threshold ({s.CpuFall}°C) exceeds rising threshold ({s.CpuRise}°C).";
                return false;
            }
            if (s.GpuRise < FactoryFanReference.DisabledTransitionCelsius && s.GpuFall > s.GpuRise)
            {
                failureReason = $"Stage {i} GPU falling threshold ({s.GpuFall}°C) exceeds rising threshold ({s.GpuRise}°C).";
                return false;
            }
            // The factory CPU lead-in is the only qualified zero target.
            bool factoryCpuLeadIn = i == 0 && s.CpuTargetRpm == CompassFanReference.MinFactoryCpuRpm;
            if (!factoryCpuLeadIn &&
                s.CpuTargetRpm is < CompassFanReference.MinNonZeroFactoryCpuRpm or > CompassFanReference.MaxDefensibleCpuRpm)
            {
                failureReason = $"Stage {i} CPU target ({s.CpuTargetRpm} RPM) is outside {CompassFanReference.MinNonZeroFactoryCpuRpm}–{CompassFanReference.MaxDefensibleCpuRpm} RPM. Only the factory CPU lead-in can use 0 RPM.";
                return false;
            }
            if (s.GpuTargetRpm is < CompassFanReference.MinFactoryGpuRpm or > CompassFanReference.MaxDefensibleGpuRpm)
            {
                failureReason = $"Stage {i} GPU target ({s.GpuTargetRpm} RPM) is outside {CompassFanReference.MinFactoryGpuRpm}–{CompassFanReference.MaxDefensibleGpuRpm} RPM.";
                return false;
            }
        }

        return true;
    }

    public static bool TryCompile(IReadOnlyList<CompassFanStage>? stages, out byte[] table110, out string? failureReason)
    {
        table110 = Array.Empty<byte>();
        if (!ValidateCandidateStages(stages, out failureReason))
            return false;

        table110 = Compile(stages!);
        return true;
    }

    public static bool TryCompileFromNativeStages(IReadOnlyList<NativeEcStageConfig>? stages, out byte[] table110, out string? failureReason)
    {
        table110 = Array.Empty<byte>();
        if (stages is null || stages.Count != CompassFanReference.StageCount)
        {
            failureReason = $"ZGRJ firmware fan table requires {CompassFanReference.StageCount} stages (0..{CompassFanReference.StageCount - 1}).";
            return false;
        }

        var mapped = new CompassFanStage[CompassFanReference.StageCount];
        for (int i = 0; i < stages.Count; i++)
        {
            var s = stages[i];
            if (s.TransitionCounter is < 1 or > byte.MaxValue)
            {
                failureReason = $"Stage {i} transition delay counter ({s.TransitionCounter}) is outside 1–255.";
                return false;
            }
            mapped[i] = new CompassFanStage(
                i,
                s.TransitionCounter,
                s.CpuRiseC,
                s.CpuFallC,
                s.GpuRiseC,
                s.GpuFallC,
                s.CpuTargetRpm,
                s.GpuTargetRpm);
        }

        return TryCompile(mapped, out table110, out failureReason);
    }

    public static List<NativeEcStageConfig> ToNativeStages(IReadOnlyList<CompassFanStage> stages)
    {
        ArgumentNullException.ThrowIfNull(stages);
        var result = new List<NativeEcStageConfig>(stages.Count);
        foreach (var s in stages)
        {
            result.Add(new NativeEcStageConfig
            {
                CpuRiseC = s.CpuRise,
                CpuFallC = s.CpuFall,
                GpuRiseC = s.GpuRise,
                GpuFallC = s.GpuFall,
                CpuTargetRpm = s.CpuTargetRpm,
                GpuTargetRpm = s.GpuTargetRpm,
                TransitionCounter = s.TransitionCounter == 0 ? 0xFF : s.TransitionCounter,
                FilterEnabled = false
            });
        }
        return result;
    }

    public static bool TryCompileProfile(FanCurveProfile? profile, byte activeWmiMode, out byte[] table110, out string? failureReason)
    {
        _ = activeWmiMode;
        table110 = Array.Empty<byte>();
        if (profile is null || profile.ControlMode != FanControlMode.Custom)
        {
            failureReason = "A Custom fan profile is required.";
            return false;
        }

        if (profile.NativeStages is { Count: CompassFanReference.StageCount } nativeStages)
            return TryCompileFromNativeStages(nativeStages, out table110, out failureReason);

        var cpuPts = (profile.CpuPoints ?? []).OrderBy(p => p.TempC).ToList();
        var gpuPts = (profile.GpuPoints is { Count: > 0 } gp ? gp : cpuPts).OrderBy(p => p.TempC).ToList();
        if (cpuPts.Count > CompassFanReference.StageCount - 1 || gpuPts.Count > CompassFanReference.StageCount - 1)
        {
            failureReason = $"ZGRJ firmware fan table supports at most {CompassFanReference.StageCount - 1} rising transitions (stages 1..10).";
            return false;
        }

        int hyst = Math.Clamp(profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        int counter = profile.DecreaseDelaySeconds <= 0
            ? 0xFF
            : Math.Clamp(profile.DecreaseDelaySeconds, 1, FanCurveProfile.MaxNativeTransitionCounter);

        int leadCpuRpm = BoostPercentToRpm(profile.LeadInCpuBoostPercent, gpu: false);
        int leadGpuRpm = BoostPercentToRpm(profile.LeadInGpuBoostPercent, gpu: true);

        var stages = new CompassFanStage[CompassFanReference.StageCount];
        int cpuStage0Rise = cpuPts.Count > 0 ? Math.Clamp(cpuPts[0].TempC, 0, 126) : FactoryFanReference.DisabledTransitionCelsius;
        int gpuStage0Rise = gpuPts.Count > 0 ? Math.Clamp(gpuPts[0].TempC, 0, 126) : FactoryFanReference.DisabledTransitionCelsius;
        stages[0] = new CompassFanStage(0, counter, cpuStage0Rise, 0, gpuStage0Rise, 0, leadCpuRpm, leadGpuRpm);

        int lastCpuRpm = leadCpuRpm;
        int lastGpuRpm = leadGpuRpm;
        int prevCpuRise = cpuStage0Rise;
        int prevGpuRise = gpuStage0Rise;

        for (int s = 1; s < CompassFanReference.StageCount; s++)
        {
            int idx = s - 1;
            int cpuRpm = idx < cpuPts.Count ? PointToRpm(cpuPts[idx], gpu: false) : lastCpuRpm;
            int gpuRpm = idx < gpuPts.Count ? PointToRpm(gpuPts[idx], gpu: true) : lastGpuRpm;
            lastCpuRpm = cpuRpm;
            lastGpuRpm = gpuRpm;

            int cpuRise = idx + 1 < cpuPts.Count
                ? Math.Clamp(cpuPts[idx + 1].TempC, 0, 126)
                : FactoryFanReference.DisabledTransitionCelsius;
            int gpuRise = idx + 1 < gpuPts.Count
                ? Math.Clamp(gpuPts[idx + 1].TempC, 0, 126)
                : FactoryFanReference.DisabledTransitionCelsius;

            int cpuFall = idx < cpuPts.Count && prevCpuRise < FactoryFanReference.DisabledTransitionCelsius
                ? Math.Clamp(prevCpuRise - hyst, 0, cpuRise < FactoryFanReference.DisabledTransitionCelsius ? cpuRise : prevCpuRise)
                : FactoryFanReference.DisabledTransitionCelsius;
            int gpuFall = idx < gpuPts.Count && prevGpuRise < FactoryFanReference.DisabledTransitionCelsius
                ? Math.Clamp(prevGpuRise - hyst, 0, gpuRise < FactoryFanReference.DisabledTransitionCelsius ? gpuRise : prevGpuRise)
                : FactoryFanReference.DisabledTransitionCelsius;

            stages[s] = new CompassFanStage(s, counter, cpuRise, cpuFall, gpuRise, gpuFall, cpuRpm, gpuRpm);
            prevCpuRise = cpuRise;
            prevGpuRise = gpuRise;
        }

        return TryCompile(stages, out table110, out failureReason);
    }

    public static byte[] ApplyToSnapshot(ReadOnlySpan<byte> baselineSnapshot132, ReadOnlySpan<byte> table110)
    {
        if (baselineSnapshot132.Length != SnapshotSizeBytes)
            throw new ArgumentException($"Expected {SnapshotSizeBytes}-byte snapshot.", nameof(baselineSnapshot132));
        if (table110.Length != CompassFanReference.TableSizeBytes)
            throw new ArgumentException($"Expected {CompassFanReference.TableSizeBytes}-byte ZGRJ table.", nameof(table110));

        byte[] combined = new byte[SnapshotSizeBytes];
        table110.CopyTo(combined.AsSpan(0, CompassFanReference.TableSizeBytes));
        baselineSnapshot132[CompassFanReference.TableSizeBytes..].CopyTo(combined.AsSpan(CompassFanReference.TableSizeBytes));
        return combined;
    }

    /// <summary>
    /// Plans minimal, safe multi-byte writes for 0x0800..0x086D:
    /// inactive stages are updated before the active CPU stage, and 16-bit big-endian RPM targets
    /// write high-byte-first when increasing RPM or low-byte-first when decreasing RPM so
    /// intermediate EC ticks never observe an inverted word tear.
    /// </summary>
    public static IReadOnlyList<(ushort Address, byte Value)> BuildSafeWriteOrder(
        ReadOnlySpan<byte> currentTable110,
        ReadOnlySpan<byte> targetTable110,
        int activeCpuStage = -1)
    {
        if (currentTable110.Length != CompassFanReference.TableSizeBytes)
            throw new ArgumentException($"Expected {CompassFanReference.TableSizeBytes}-byte ZGRJ table.", nameof(currentTable110));
        if (targetTable110.Length != CompassFanReference.TableSizeBytes)
            throw new ArgumentException($"Expected {CompassFanReference.TableSizeBytes}-byte ZGRJ table.", nameof(targetTable110));

        var writes = new List<(ushort Address, byte Value)>();

        for (int stage = 0; stage < CompassFanReference.StageCount; stage++)
        {
            if (stage != activeCpuStage)
                AppendStageWrites(writes, stage, currentTable110, targetTable110);
        }

        if (activeCpuStage is >= 0 and < CompassFanReference.StageCount)
            AppendStageWrites(writes, activeCpuStage, currentTable110, targetTable110);

        return writes;
    }

    private static void AppendStageWrites(
        List<(ushort Address, byte Value)> writes,
        int stage,
        ReadOnlySpan<byte> currentTable110,
        ReadOnlySpan<byte> targetTable110)
    {
        int off = stage * CompassFanReference.RecordSize;
        ushort baseAddr = (ushort)(CompassFanReference.TableBaseAddress + off);

        for (int field = 0; field <= 5; field++)
        {
            byte next = targetTable110[off + field];
            if (currentTable110[off + field] != next)
                writes.Add(((ushort)(baseAddr + field), next));
        }

        AppendWordWrites(writes, (ushort)(baseAddr + 6), currentTable110.Slice(off + 6, 2), targetTable110.Slice(off + 6, 2));
        AppendWordWrites(writes, (ushort)(baseAddr + 8), currentTable110.Slice(off + 8, 2), targetTable110.Slice(off + 8, 2));
    }

    private static void AppendWordWrites(
        List<(ushort Address, byte Value)> writes,
        ushort wordAddr,
        ReadOnlySpan<byte> oldWord,
        ReadOnlySpan<byte> newWord)
    {
        bool hiChanged = oldWord[0] != newWord[0];
        bool loChanged = oldWord[1] != newWord[1];
        if (!hiChanged && !loChanged) return;

        ushort oldVal = BinaryPrimitives.ReadUInt16BigEndian(oldWord);
        ushort newVal = BinaryPrimitives.ReadUInt16BigEndian(newWord);

        if (newVal >= oldVal)
        {
            if (hiChanged) writes.Add((wordAddr, newWord[0]));
            if (loChanged) writes.Add(((ushort)(wordAddr + 1), newWord[1]));
        }
        else
        {
            if (loChanged) writes.Add(((ushort)(wordAddr + 1), newWord[1]));
            if (hiChanged) writes.Add((wordAddr, newWord[0]));
        }
    }

    public static bool MatchesFactorySnapshot(ReadOnlySpan<byte> snapshot, byte mode)
    {
        if (snapshot.Length != SnapshotSizeBytes ||
            snapshot[CompassFanReference.TableSizeBytes..].IndexOfAnyExcept((byte)0) >= 0)
            return false;

        var factory = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(mode)];
        return snapshot[..CompassFanReference.TableSizeBytes].SequenceEqual(Compile(factory));
    }

    private static int PointToRpm(FanControlPoint point, bool gpu) =>
        point.TargetRpm is int rpm
            ? Math.Clamp(rpm, 0, gpu ? CompassFanReference.MaxDefensibleGpuRpm : CompassFanReference.MaxDefensibleCpuRpm)
            : BoostPercentToRpm(point.BoostPercent, gpu);

    private static int BoostPercentToRpm(int percent, bool gpu)
    {
        int max = gpu ? CompassFanReference.MaxDefensibleGpuRpm : CompassFanReference.MaxDefensibleCpuRpm;
        return (int)Math.Round(Math.Clamp(percent, 0, 100) / 100.0 * max);
    }

    private static bool AreThresholdsEncodable(CompassFanStage stage) =>
        stage.CpuRise is >= 0 and <= 127 && stage.CpuFall is >= 0 and <= 127 &&
        stage.GpuRise is >= 0 and <= 127 && stage.GpuFall is >= 0 and <= 127;
}
