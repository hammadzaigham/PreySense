using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Pure, offline-testable bounded probe planner and self-restoring two-phase state machine
/// for Predator PH16-73 (Emira_ARX, ZPC EC 1.05, ITE 0x5570) Turbo (FANM = 0) 11×11 fan tables:
/// Phase 1 verifies write acceptance and exact 132-byte restoration with a small (+50 RPM, 1-byte) mutation;
/// Phase 2 automatically performs a larger (+500..+1,000 RPM, preferring +1,000 RPM, 2-byte big-endian u16)
/// mutation using deterministic per-byte steps, intermediate-state verification, and reverse-order restoration.
/// </summary>
public static class ZpcFanProbeTransaction
{
    public const ushort TableBaseAddress = 0x0800;
    public const int TableSizeBytes = ZpcFanReference.TableSizeBytes; // 121
    public const int SnapshotSizeBytes = ZpcFanReference.SnapshotSizeBytes; // 132
    public const int RecordSize = ZpcFanReference.RecordSize; // 11
    public const int StageCount = ZpcFanReference.StageCount; // 11
    public const int TerminalStageIndex = StageCount - 1; // 10 (protected 6000/6100 RPM ceiling)
    public const int CpuTargetRpmHighByteOffset = 6; // big-endian u16 at record[6..7]
    public const int CpuTargetRpmLowByteOffset = 7;

    public const ushort VariantSelectorAddress = ZpcFanReference.VariantSelectorAddress; // 0x054E
    public const ushort FanmAddress = 0x0554;
    public const ushort FanStageAddress = 0x0555;

    public const byte TurboWmiMode = 0x05;
    public const byte TurboFanmSlot = 0;

    public const int ProbeDeltaRpm = 50;
    public const int MinResponseDeltaRpm = 500;
    public const int PreferredResponseDeltaRpm = 1000;
    public const int MaxSafeTemperatureCelsius = 90;
    public const int SmallProbeMeasurableRpmThreshold = 25;
    public const int ResponseProbeMeasurableRpmThreshold = 150;

    /// <summary>Coherent EC snapshot for a ZPC 132-byte fan table window (121-byte 11×11 table + 11 padding bytes) and selector state.</summary>
    public sealed record Snapshot(byte WmiMode, byte Fanm, int VariantBit, int ActiveStage, byte[] Snapshot132)
    {
        internal bool IsZpd { get; init; }
    }

    /// <summary>
    /// One deterministic single-byte XRAM write step in a bounded probe transaction, with its exact expected
    /// 132-byte table state and resulting CPU target RPM verified to stay within permitted stage bounds.
    /// </summary>
    public sealed record ByteWriteStep(
        int StepIndex,
        ushort Address,
        int TableOffset,
        byte OriginalByte,
        byte ProposedByte,
        int ResultingCpuRpm,
        byte[] ExpectedAfter132);

    /// <summary>
    /// Verified bounded CPU RPM probe plan (1 step for Phase 1 or 2 ordered single-byte steps for Phase 2)
    /// over the complete 132-byte snapshot.
    /// </summary>
    public sealed record ProbePlan(
        string PhaseName,
        byte WmiMode,
        byte Fanm,
        int VariantBit,
        int StageIndex,
        ushort Address,
        int TableOffset,
        byte[] OriginalBytes,
        byte[] ProposedBytes,
        int OriginalCpuRpm,
        int ProposedCpuRpm,
        int NextStageCpuRpm,
        byte[] Baseline132,
        byte[] Expected132,
        IReadOnlyList<ByteWriteStep> Steps)
    {
        public int ByteLength => ProposedBytes.Length;
        public int DeltaCpuRpm => ProposedCpuRpm - OriginalCpuRpm;
        public byte OriginalByte => OriginalBytes[^1];
        public byte ProposedByte => ProposedBytes[^1];
    }

    /// <summary>Summarizes baseline, modified, and restored CPU tachometer response during a bounded probe phase.</summary>
    public sealed record RpmResponseSummary(
        int BaselineSampleCount,
        int ModifiedSampleCount,
        int RestoredSampleCount,
        int? BaselineMedianCpuRpm,
        int? ModifiedMedianCpuRpm,
        int? RestoredMedianCpuRpm,
        int? BaselinePeakCpuRpm,
        int? ModifiedPeakCpuRpm,
        int? RestoredPeakCpuRpm,
        int? DeltaMedianCpuRpm,
        int? DeltaPeakCpuRpm,
        int? RestoredDeltaFromBaselineCpuRpm,
        int MeasurableThresholdRpm,
        bool? MeasurableResponse);

    /// <summary>
    /// Outcome of executing a single bounded ZPC probe phase, distinguishing write attempt,
    /// verified immediate readback, post-sampling mutation persistence, measurable RPM response,
    /// and exact 132-byte restoration.
    /// </summary>
    public sealed record Result(
        bool WriteAttempted,
        bool WriteVerified,
        bool MutationPersisted,
        bool SamplingCompleted,
        bool? MeasurableRpmResponse,
        bool Restored,
        string Detail,
        ProbePlan? Plan = null,
        RpmResponseSummary? RpmResponse = null)
    {
        public bool PhaseSucceeded => WriteVerified && MutationPersisted && SamplingCompleted && Restored;
    }

    /// <summary>Consolidated outcome of the automated two-phase PH16-73 validation workflow.</summary>
    public sealed record TwoPhaseResult(
        Result Phase1WriteVerification,
        bool Phase2Attempted,
        string? Phase2SkippedReason,
        Result? Phase2RpmResponse,
        bool AllRestored,
        string Detail);

    /// <summary>Delegate writing one deterministic byte step against a verified expected 132-byte table.</summary>
    public delegate bool WriteStepDelegate(ProbePlan plan, ByteWriteStep step, byte[] expectedBefore132, bool applying);

    /// <summary>
    /// Validates that temperatures are strictly below the 90 °C safety ceiling.
    /// CPU temperature must be present and valid; missing GPU temperature is permitted
    /// ONLY when the dGPU is explicitly confirmed asleep (<paramref name="dgpuActive"/> == <see langword="false"/>).
    /// </summary>
    public static bool IsThermalSafe(int? cpuTempC, int? gpuTempC, bool? dgpuActive = null)
    {
        if (cpuTempC is null or <= 0 or >= MaxSafeTemperatureCelsius)
            return false;

        if (gpuTempC is null)
            return dgpuActive == false;

        return gpuTempC is > 0 and < MaxSafeTemperatureCelsius;
    }

    /// <summary>
    /// Computes baseline, modified, and restored CPU tachometer response metrics without guessing when sampling is incomplete.
    /// </summary>
    public static RpmResponseSummary EvaluateRpmResponse(
        IReadOnlyList<int> baselineCpuRpms,
        IReadOnlyList<int> modifiedCpuRpms,
        bool samplingCompleted,
        IReadOnlyList<int>? restoredCpuRpms = null,
        int measurableThresholdRpm = SmallProbeMeasurableRpmThreshold)
    {
        restoredCpuRpms ??= Array.Empty<int>();
        int? baselineMedian = ComputeMedian(baselineCpuRpms);
        int? modifiedMedian = ComputeMedian(modifiedCpuRpms);
        int? restoredMedian = ComputeMedian(restoredCpuRpms);
        int? baselinePeak = baselineCpuRpms.Count > 0 ? baselineCpuRpms.Max() : null;
        int? modifiedPeak = modifiedCpuRpms.Count > 0 ? modifiedCpuRpms.Max() : null;
        int? restoredPeak = restoredCpuRpms.Count > 0 ? restoredCpuRpms.Max() : null;
        int? deltaMedian = baselineMedian.HasValue && modifiedMedian.HasValue
            ? modifiedMedian.Value - baselineMedian.Value
            : null;
        int? deltaPeak = baselinePeak.HasValue && modifiedPeak.HasValue
            ? modifiedPeak.Value - baselinePeak.Value
            : null;
        int? restoredDeltaFromBaseline = baselineMedian.HasValue && restoredMedian.HasValue
            ? restoredMedian.Value - baselineMedian.Value
            : null;

        bool? measurable = samplingCompleted && deltaMedian.HasValue
            ? deltaMedian.Value >= measurableThresholdRpm
            : null;

        return new RpmResponseSummary(
            BaselineSampleCount: baselineCpuRpms.Count,
            ModifiedSampleCount: modifiedCpuRpms.Count,
            RestoredSampleCount: restoredCpuRpms.Count,
            BaselineMedianCpuRpm: baselineMedian,
            ModifiedMedianCpuRpm: modifiedMedian,
            RestoredMedianCpuRpm: restoredMedian,
            BaselinePeakCpuRpm: baselinePeak,
            ModifiedPeakCpuRpm: modifiedPeak,
            RestoredPeakCpuRpm: restoredPeak,
            DeltaMedianCpuRpm: deltaMedian,
            DeltaPeakCpuRpm: deltaPeak,
            RestoredDeltaFromBaselineCpuRpm: restoredDeltaFromBaseline,
            MeasurableThresholdRpm: measurableThresholdRpm,
            MeasurableResponse: measurable);
    }

    private static int? ComputeMedian(IReadOnlyList<int> values)
    {
        if (values.Count == 0)
            return null;

        int[] sorted = values.ToArray();
        Array.Sort(sorted);
        int mid = sorted.Length / 2;
        return (sorted.Length & 1) == 1
            ? sorted[mid]
            : (sorted[mid - 1] + sorted[mid]) / 2;
    }

    /// <summary>
    /// Phase 1 planner: bounded single-byte (+50 RPM low-byte-only) CPU target write-acceptance probe
    /// for the active non-terminal stage in PH16-73 Turbo (FANM = 0), verifying the complete 132-byte snapshot.
    /// </summary>
    public static bool TryPlanTurboCpuProbe(
        ReadOnlySpan<byte> snapshotBytes,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        out ProbePlan? plan,
        out string failureReason)
    {
        plan = null;
        if (!TryValidateSnapshotAndStage(snapshotBytes, wmiMode, fanm, variantBit, activeStage,
                out ZpcFanTable? factoryTable, out FactoryFanStage prevStage, out FactoryFanStage stage, out FactoryFanStage nextStage, out failureReason) ||
            factoryTable is null)
        {
            return false;
        }

        int proposedRpm = stage.CpuTargetRpm + ProbeDeltaRpm;
        if (proposedRpm > ushort.MaxValue || (proposedRpm >> 8) != (stage.CpuTargetRpm >> 8))
        {
            failureReason = $"Stage {activeStage} (+{ProbeDeltaRpm} RPM from {stage.CpuTargetRpm} to {proposedRpm}) would cross a high-byte boundary and cannot be probed with a single byte.";
            return false;
        }

        if (proposedRpm >= nextStage.CpuTargetRpm || proposedRpm >= factoryTable.CpuCustomCeilingRpm)
        {
            failureReason = $"Stage {activeStage} proposed target ({proposedRpm} RPM) is not strictly below Stage {activeStage + 1} ({nextStage.CpuTargetRpm} RPM) and terminal ceiling ({factoryTable.CpuCustomCeilingRpm} RPM).";
            return false;
        }

        int tableOffset = activeStage * RecordSize + CpuTargetRpmLowByteOffset;
        byte[] baseline132 = snapshotBytes.ToArray();
        byte originalByte = baseline132[tableOffset];
        byte proposedByte = (byte)(proposedRpm & 0xFF);

        return TryFinalizePlan(
            phaseName: "phase1-write-verification",
            baseline132,
            factoryTable,
            wmiMode,
            fanm,
            variantBit,
            activeStage,
            tableOffset,
            [originalByte],
            [proposedByte],
            prevStage.CpuTargetRpm,
            stage.CpuTargetRpm,
            proposedRpm,
            nextStage.CpuTargetRpm,
            writeLowByteFirst: true,
            out plan,
            out failureReason);
    }

    /// <summary>
    /// Phase 2 planner: bounded 2-byte big-endian u16 CPU target RPM increase (+500..+1,000 RPM,
    /// preferring +1,000 RPM where verified table geometry, adjacent-stage non-decreasing order,
    /// and Stage 10 terminal ceiling permit it) with deterministic per-byte steps whose intermediate
    /// RPM target is verified to stay strictly within permitted stage bounds.
    /// </summary>
    public static bool TryPlanTurboCpuResponseProbe(
        ReadOnlySpan<byte> snapshotBytes,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        out ProbePlan? plan,
        out string failureReason)
    {
        plan = null;
        if (!TryValidateSnapshotAndStage(snapshotBytes, wmiMode, fanm, variantBit, activeStage,
                out ZpcFanTable? factoryTable, out FactoryFanStage prevStage, out FactoryFanStage stage, out FactoryFanStage nextStage, out failureReason) ||
            factoryTable is null)
        {
            return false;
        }

        int maxAllowedRpm = Math.Min(nextStage.CpuTargetRpm, factoryTable.CpuCustomCeilingRpm);
        int headroomRpm = maxAllowedRpm - stage.CpuTargetRpm;
        if (headroomRpm < MinResponseDeltaRpm)
        {
            failureReason = $"Active Stage {activeStage} ({stage.CpuTargetRpm} RPM) has only +{headroomRpm} RPM headroom before Stage {activeStage + 1} ({nextStage.CpuTargetRpm} RPM) / ceiling ({factoryTable.CpuCustomCeilingRpm} RPM), below the +{MinResponseDeltaRpm}..+{PreferredResponseDeltaRpm} RPM response range.";
            return false;
        }

        int chosenDelta = Math.Min(PreferredResponseDeltaRpm, headroomRpm);
        int proposedRpm = stage.CpuTargetRpm + chosenDelta;
        int tableOffset = activeStage * RecordSize + CpuTargetRpmHighByteOffset;

        byte[] baseline132 = snapshotBytes.ToArray();
        byte[] originalBytes = [baseline132[tableOffset], baseline132[tableOffset + 1]];
        byte[] proposedBytes = new byte[2];
        BinaryPrimitives.WriteUInt16BigEndian(proposedBytes, (ushort)proposedRpm);

        // Choose a deterministic byte write order whose intermediate big-endian u16 RPM stays
        // strictly within [prevStage.CpuTargetRpm .. maxAllowedRpm].
        // Writing low byte first keeps every PH16-73 Turbo stage (2..6) inside permitted bounds.
        int lowFirstRpm = (originalBytes[0] << 8) | proposedBytes[1];
        int highFirstRpm = (proposedBytes[0] << 8) | originalBytes[1];
        bool lowFirstSafe = lowFirstRpm >= prevStage.CpuTargetRpm && lowFirstRpm <= maxAllowedRpm;
        bool highFirstSafe = highFirstRpm >= prevStage.CpuTargetRpm && highFirstRpm <= maxAllowedRpm;

        if (!lowFirstSafe && !highFirstSafe)
        {
            failureReason = $"Stage {activeStage} ({stage.CpuTargetRpm}->{proposedRpm} RPM) has no safe single-byte intermediate RPM inside [{prevStage.CpuTargetRpm}..{maxAllowedRpm}] (low-first={lowFirstRpm}, high-first={highFirstRpm}).";
            return false;
        }

        // Prefer low-byte-first when safe; if both are safe and high-first stays non-decreasing while low-first dips, prefer high-first.
        bool writeLowByteFirst = lowFirstSafe && !(highFirstSafe && lowFirstRpm < stage.CpuTargetRpm && highFirstRpm >= stage.CpuTargetRpm);

        return TryFinalizePlan(
            phaseName: "phase2-rpm-response",
            baseline132,
            factoryTable,
            wmiMode,
            fanm,
            variantBit,
            activeStage,
            tableOffset,
            originalBytes,
            proposedBytes,
            prevStage.CpuTargetRpm,
            stage.CpuTargetRpm,
            proposedRpm,
            nextStage.CpuTargetRpm,
            writeLowByteFirst,
            out plan,
            out failureReason);
    }

    private static bool TryValidateSnapshotAndStage(
        ReadOnlySpan<byte> snapshotBytes,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        out ZpcFanTable? factoryTable,
        out FactoryFanStage prevStage,
        out FactoryFanStage stage,
        out FactoryFanStage nextStage,
        out string failureReason)
    {
        factoryTable = null;
        prevStage = default!;
        stage = default!;
        nextStage = default!;
        failureReason = string.Empty;

        if (!ZpcFanReference.TryGetVerifiedFanmForWmiMode(wmiMode, out byte expectedFanm) ||
            wmiMode != TurboWmiMode ||
            fanm != expectedFanm)
        {
            failureReason = $"Requires verified Turbo mode (WMI 0x{TurboWmiMode:X2}, FANM {TurboFanmSlot}); observed WMI 0x{wmiMode:X2}, FANM {fanm}.";
            return false;
        }

        if (variantBit is < 0 or > 1)
        {
            failureReason = $"Invalid ZPC variant selector bit {variantBit} (expected 0 or 1 from XRAM 0x{VariantSelectorAddress:X4}).";
            return false;
        }

        if (snapshotBytes.Length != SnapshotSizeBytes)
        {
            failureReason = $"Expected complete {SnapshotSizeBytes}-byte ZPC snapshot (121-byte table + 11 padding bytes), got {snapshotBytes.Length} bytes.";
            return false;
        }

        ReadOnlySpan<byte> table121 = snapshotBytes[..TableSizeBytes];
        factoryTable = ZpcFanReference.GetFactoryTable(fanm, variantBit);
        byte[] expectedFactory121 = ZpcFanTableCompiler.EncodeTable(factoryTable, padToSnapshot132: false);
        if (!table121.SequenceEqual(expectedFactory121))
        {
            failureReason = $"Current 121-byte EC table does not match the exact PH16-73 Turbo factory baseline (variant {variantBit}).";
            return false;
        }

        if (activeStage <= 0 || activeStage >= TerminalStageIndex)
        {
            failureReason = $"Active stage {activeStage} is not a probe-eligible non-terminal cooling stage (requires Stage 1..{TerminalStageIndex - 1}; Stage 0 lead-in and Stage {TerminalStageIndex} ceiling are protected).";
            return false;
        }

        prevStage = factoryTable.Stages[activeStage - 1];
        stage = factoryTable.Stages[activeStage];
        nextStage = factoryTable.Stages[activeStage + 1];
        if (stage.CpuTargetRpm <= 0)
        {
            failureReason = $"Active stage {activeStage} has non-positive CPU target RPM ({stage.CpuTargetRpm}).";
            return false;
        }

        return true;
    }

    private static bool TryFinalizePlan(
        string phaseName,
        byte[] baseline132,
        ZpcFanTable factoryTable,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        int tableOffset,
        byte[] originalBytes,
        byte[] proposedBytes,
        int prevStageCpuRpm,
        int originalCpuRpm,
        int proposedCpuRpm,
        int nextStageCpuRpm,
        bool writeLowByteFirst,
        out ProbePlan? plan,
        out string failureReason)
    {
        plan = null;
        failureReason = string.Empty;

        if (proposedBytes.Length is < 1 or > 2 || originalBytes.Length != proposedBytes.Length)
        {
            failureReason = "Probe mutation must be 1 or 2 bytes.";
            return false;
        }

        if (tableOffset < RecordSize || tableOffset + proposedBytes.Length > ZpcFanTableCompiler.WritableStageBytes)
        {
            failureReason = $"Computed probe offset 0x{tableOffset:X2} (+{proposedBytes.Length} B) falls outside protected non-terminal writable bounds.";
            return false;
        }

        if (originalBytes.AsSpan().SequenceEqual(proposedBytes))
        {
            failureReason = "Proposed probe bytes equal the original baseline bytes.";
            return false;
        }

        // Build ordered single-byte write steps and validate EVERY intermediate & final 132-byte table.
        int[] relativeOrder = proposedBytes.Length == 1
            ? [0]
            : (writeLowByteFirst ? [1, 0] : [0, 1]);

        int stage10Offset = TerminalStageIndex * RecordSize;
        int stageRpmOffset = activeStage * RecordSize + CpuTargetRpmHighByteOffset;
        int maxAllowedRpm = Math.Min(nextStageCpuRpm, factoryTable.CpuCustomCeilingRpm);

        var steps = new List<ByteWriteStep>(proposedBytes.Length);
        byte[] running = baseline132.ToArray();
        int stepNum = 0;

        foreach (int rel in relativeOrder)
        {
            byte orig = originalBytes[rel];
            byte prop = proposedBytes[rel];
            if (orig == prop)
                continue;

            int offset = tableOffset + rel;
            running[offset] = prop;
            int resultingRpm = BinaryPrimitives.ReadUInt16BigEndian(running.AsSpan(stageRpmOffset, 2));

            if (resultingRpm < prevStageCpuRpm || resultingRpm > maxAllowedRpm)
            {
                failureReason = $"Intermediate step {stepNum} produces CPU target {resultingRpm} RPM outside permitted bounds [{prevStageCpuRpm}..{maxAllowedRpm}].";
                return false;
            }

            string? stepValErr = null;
            if (!running.AsSpan(stage10Offset, RecordSize).SequenceEqual(baseline132.AsSpan(stage10Offset, RecordSize)) ||
                !running.AsSpan(TableSizeBytes).SequenceEqual(baseline132.AsSpan(TableSizeBytes)) ||
                !ZpcFanTableCompiler.TryValidateCompiledTable(running.AsSpan(0, TableSizeBytes), factoryTable, out stepValErr))
            {
                failureReason = $"Step {stepNum} failed ZPC table invariants: {stepValErr ?? "Stage 10 or padding mismatch."}";
                return false;
            }

            steps.Add(new ByteWriteStep(
                StepIndex: stepNum,
                Address: (ushort)(TableBaseAddress + offset),
                TableOffset: offset,
                OriginalByte: orig,
                ProposedByte: prop,
                ResultingCpuRpm: resultingRpm,
                ExpectedAfter132: running.ToArray()));
            stepNum++;
        }

        if (steps.Count == 0)
        {
            failureReason = "No byte changes were produced for the probe plan.";
            return false;
        }

        byte[] expected132 = steps[^1].ExpectedAfter132;
        plan = new ProbePlan(
            PhaseName: phaseName,
            WmiMode: wmiMode,
            Fanm: fanm,
            VariantBit: variantBit,
            StageIndex: activeStage,
            Address: (ushort)(TableBaseAddress + tableOffset),
            TableOffset: tableOffset,
            OriginalBytes: originalBytes,
            ProposedBytes: proposedBytes,
            OriginalCpuRpm: originalCpuRpm,
            ProposedCpuRpm: proposedCpuRpm,
            NextStageCpuRpm: nextStageCpuRpm,
            Baseline132: baseline132,
            Expected132: expected132,
            Steps: steps);
        return true;
    }

    /// <summary>
    /// Identifies which deterministic state along <paramref name="plan"/> the given 132-byte snapshot matches:
    /// 0 = <see cref="ProbePlan.Baseline132"/>, 1..N = after step (k-1), or -1 if unrecognized.
    /// </summary>
    public static int MatchPlanStateIndex(Snapshot? snapshot, ProbePlan plan)
    {
        if (snapshot is null ||
            snapshot.WmiMode != plan.WmiMode ||
            snapshot.Fanm != plan.Fanm ||
            snapshot.VariantBit != plan.VariantBit ||
            snapshot.Snapshot132.Length != SnapshotSizeBytes)
        {
            return -1;
        }

        if (snapshot.Snapshot132.AsSpan().SequenceEqual(plan.Baseline132))
            return 0;

        for (int i = 0; i < plan.Steps.Count; i++)
        {
            if (snapshot.Snapshot132.AsSpan().SequenceEqual(plan.Steps[i].ExpectedAfter132))
                return i + 1;
        }

        return -1;
    }

    /// <summary>Runs a single Phase 1 (+50 RPM, 1-byte) bounded probe transaction.</summary>
    public static Result Run(
        Func<Snapshot?> readCoherent,
        WriteStepDelegate writeStep,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null) =>
        RunPlanned(
            readCoherent,
            TryPlanTurboCpuProbe,
            writeStep,
            sampleWhileSafe,
            evaluateRpmResponse is null ? null : (_, completed) => evaluateRpmResponse(completed),
            sampleAfterRestore);

    /// <summary>
    /// Runs the automated two-phase workflow:
    /// 1) Small bounded write verification (+50 RPM, 1-byte) + exact 132-byte restoration.
    /// 2) If Phase 1 succeeds completely, automatically plans and executes the +500..+1,000 RPM
    ///    (preferring +1,000 RPM) multi-byte response experiment with per-byte verification and
    ///    reverse-order restoration.
    /// Aborts Phase 2 if any Phase 1 prerequisite, readback, persistence, or restoration check fails.
    /// </summary>
    public static TwoPhaseResult RunTwoPhase(
        Func<Snapshot?> readCoherent,
        WriteStepDelegate writeStep,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<ProbePlan, bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null,
        Func<bool>? samplePrePhase2Baseline = null)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeStep);
        ArgumentNullException.ThrowIfNull(sampleWhileSafe);

        Result phase1 = RunPlanned(
            readCoherent,
            TryPlanTurboCpuProbe,
            writeStep,
            sampleWhileSafe,
            evaluateRpmResponse,
            sampleAfterRestore);

        if (!phase1.PhaseSucceeded)
        {
            string skipReason = "Phase 1 write verification or exact 132-byte restoration did not succeed; Phase 2 aborted.";
            return new TwoPhaseResult(
                Phase1WriteVerification: phase1,
                Phase2Attempted: false,
                Phase2SkippedReason: skipReason,
                Phase2RpmResponse: null,
                AllRestored: phase1.Restored || !phase1.WriteAttempted,
                Detail: $"{phase1.Detail} {skipReason}");
        }

        if (samplePrePhase2Baseline is not null && !samplePrePhase2Baseline())
        {
            string skipReason = "Phase 2 baseline telemetry check failed; Phase 2 aborted (Phase 1 already restored).";
            return new TwoPhaseResult(
                Phase1WriteVerification: phase1,
                Phase2Attempted: false,
                Phase2SkippedReason: skipReason,
                Phase2RpmResponse: null,
                AllRestored: true,
                Detail: skipReason);
        }

        Snapshot? prePhase2 = readCoherent();
        if (prePhase2 is null)
        {
            string skipReason = "Could not capture a coherent 132-byte snapshot before Phase 2; Phase 2 aborted.";
            return new TwoPhaseResult(
                Phase1WriteVerification: phase1,
                Phase2Attempted: false,
                Phase2SkippedReason: skipReason,
                Phase2RpmResponse: null,
                AllRestored: true,
                Detail: skipReason);
        }

        if (!TryPlanTurboCpuResponseProbe(
                prePhase2.Snapshot132,
                prePhase2.WmiMode,
                prePhase2.Fanm,
                prePhase2.VariantBit,
                prePhase2.ActiveStage,
                out _,
                out string phase2PlanError))
        {
            return new TwoPhaseResult(
                Phase1WriteVerification: phase1,
                Phase2Attempted: false,
                Phase2SkippedReason: phase2PlanError,
                Phase2RpmResponse: null,
                AllRestored: true,
                Detail: $"Phase 1 passed and restored cleanly; Phase 2 skipped: {phase2PlanError}");
        }

        Result phase2 = RunPlanned(
            readCoherent,
            TryPlanTurboCpuResponseProbe,
            writeStep,
            sampleWhileSafe,
            evaluateRpmResponse,
            sampleAfterRestore);

        bool allRestored = phase1.Restored && (phase2.Restored || !phase2.WriteAttempted);
        string summary = phase2.PhaseSucceeded
            ? $"Phase 1 (+{phase1.Plan?.DeltaCpuRpm ?? ProbeDeltaRpm} RPM) and Phase 2 (+{phase2.Plan?.DeltaCpuRpm ?? 0} RPM) completed and restored exact 132-byte baseline. {phase2.Detail}"
            : $"Phase 1 passed; Phase 2 did not complete cleanly: {phase2.Detail}";

        return new TwoPhaseResult(
            Phase1WriteVerification: phase1,
            Phase2Attempted: true,
            Phase2SkippedReason: null,
            Phase2RpmResponse: phase2,
            AllRestored: allRestored,
            Detail: summary);
    }

    public delegate bool TryPlanDelegate(
        ReadOnlySpan<byte> snapshotBytes,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        out ProbePlan? plan,
        out string failureReason);

    public static Result RunPlanned(
        Func<Snapshot?> readCoherent,
        TryPlanDelegate planner,
        WriteStepDelegate writeStep,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<ProbePlan, bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(planner);
        ArgumentNullException.ThrowIfNull(writeStep);
        ArgumentNullException.ThrowIfNull(sampleWhileSafe);

        Snapshot? initial = readCoherent();
        if (initial is null)
            return new Result(false, false, false, false, null, false, "Could not capture a coherent initial 132-byte EC snapshot.");

        if (!planner(
                initial.Snapshot132,
                initial.WmiMode,
                initial.Fanm,
                initial.VariantBit,
                initial.ActiveStage,
                out ProbePlan? plan,
                out string planError) ||
            plan is null)
        {
            return new Result(false, false, false, false, null, false, planError);
        }

        Snapshot? preflight = readCoherent();
        if (!MatchesPlanSnapshot(preflight, plan, plan.Baseline132) || preflight!.ActiveStage != plan.StageIndex)
            return new Result(false, false, false, false, null, false, "Mode, variant, active stage, or 132-byte snapshot changed before the write.", plan);

        bool writeAttempted = false;
        bool writeVerified = false;
        bool samplingCompleted = false;
        bool mutationPersisted = false;
        bool restored = false;
        RpmResponseSummary? rpmResponse = null;
        string detail;

        try
        {
            writeAttempted = true;
            bool allStepsVerified = true;
            int failedStepIndex = -1;
            bool failedStepWrote = false;

            for (int i = 0; i < plan.Steps.Count; i++)
            {
                ByteWriteStep step = plan.Steps[i];
                byte[] expectedBefore = i == 0 ? plan.Baseline132 : plan.Steps[i - 1].ExpectedAfter132;
                bool wrote = writeStep(plan, step, expectedBefore, applying: true);
                Snapshot? afterStep = wrote ? readCoherent() : null;
                bool stepVerified = wrote && MatchesPlanSnapshot(afterStep, plan, step.ExpectedAfter132);
                if (!stepVerified)
                {
                    allStepsVerified = false;
                    failedStepIndex = i;
                    failedStepWrote = wrote;
                    break;
                }
            }

            writeVerified = allStepsVerified;

            if (writeVerified)
            {
                samplingCompleted = sampleWhileSafe(plan);
                Snapshot? afterSample = samplingCompleted ? readCoherent() : null;
                mutationPersisted = samplingCompleted && MatchesPlanSnapshot(afterSample, plan, plan.Expected132);

                detail = (samplingCompleted, mutationPersisted) switch
                {
                    (true, true) => $"Bounded +{plan.DeltaCpuRpm} RPM ({plan.Steps.Count}-step) write verified and mutation persisted across sampling.",
                    (true, false) => $"Bounded +{plan.DeltaCpuRpm} RPM write verified and sampling finished, but the 132-byte mutation did not persist through sampling (EC reverted or modified the table).",
                    _ => $"Bounded +{plan.DeltaCpuRpm} RPM write verified, but sampling aborted before completion."
                };
            }
            else
            {
                detail = failedStepWrote
                    ? $"Bounded +{plan.DeltaCpuRpm} RPM step {failedStepIndex + 1}/{plan.Steps.Count} was attempted, but immediate 132-byte readback did not match the expected state."
                    : $"Bounded +{plan.DeltaCpuRpm} RPM step {failedStepIndex + 1}/{plan.Steps.Count} write attempt failed before readback.";
            }
        }
        catch (Exception ex)
        {
            detail = $"Probe interrupted: {ex.Message}";
        }
        finally
        {
            try
            {
                restored = Restore(readCoherent, writeStep, plan);
            }
            catch (Exception)
            {
                restored = false;
            }
        }

        if (restored && writeVerified && sampleAfterRestore is not null)
        {
            try { sampleAfterRestore(plan); }
            catch (Exception) { /* Post-restore observation must not invalidate verified restoration. */ }
        }

        if (writeVerified)
        {
            rpmResponse = evaluateRpmResponse?.Invoke(plan, samplingCompleted);
            if (samplingCompleted && mutationPersisted && rpmResponse?.MeasurableResponse is bool measurable)
            {
                detail = measurable
                    ? $"Bounded +{plan.DeltaCpuRpm} RPM write verified, mutation persisted across sampling, and measurable CPU RPM response observed (+{rpmResponse.DeltaMedianCpuRpm} RPM median)."
                    : $"Bounded +{plan.DeltaCpuRpm} RPM write verified and mutation persisted across sampling, but no measurable CPU RPM delta was observed ({rpmResponse.DeltaMedianCpuRpm?.ToString() ?? "n/a"} RPM median).";
            }
        }

        return new Result(
            WriteAttempted: writeAttempted,
            WriteVerified: writeVerified,
            MutationPersisted: mutationPersisted,
            SamplingCompleted: samplingCompleted,
            MeasurableRpmResponse: rpmResponse?.MeasurableResponse,
            Restored: restored,
            Detail: restored ? detail : $"{detail} Exact 132-byte restoration could not be verified.",
            Plan: plan,
            RpmResponse: rpmResponse);
    }

    /// <summary>
    /// Recognizes the baseline, ANY deterministic intermediate state, or the complete mutation along
    /// <paramref name="plan"/>, and restores in strict reverse byte order (verifying coherent 132-byte readback
    /// after each byte). Refuses to overwrite an unrecognized snapshot state.
    /// </summary>
    public static bool Restore(
        Func<Snapshot?> readCoherent,
        WriteStepDelegate writeStep,
        ProbePlan plan)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeStep);
        ArgumentNullException.ThrowIfNull(plan);

        Snapshot? current = readCoherent();
        int stateIndex = MatchPlanStateIndex(current, plan);
        if (stateIndex < 0)
            return false;

        if (stateIndex == 0)
            return true;

        // Walk strictly in reverse order from the highest applied step back down to step 0.
        for (int stepIndex = stateIndex - 1; stepIndex >= 0; stepIndex--)
        {
            ByteWriteStep step = plan.Steps[stepIndex];
            byte[] expectedBefore = step.ExpectedAfter132;
            byte[] expectedAfter = stepIndex == 0 ? plan.Baseline132 : plan.Steps[stepIndex - 1].ExpectedAfter132;

            if (!writeStep(plan, step, expectedBefore, applying: false))
                return false;

            Snapshot? after = readCoherent();
            if (!MatchesPlanSnapshot(after, plan, expectedAfter))
                return false;
        }

        return true;
    }

    public sealed record RpmTableByteStep(ushort Address, byte Before, byte After);

    public sealed class RpmTablePlan
    {
        private readonly Snapshot _baseline;
        private readonly List<(RpmTableByteStep Write, byte[] State)> _steps;

        internal RpmTablePlan(Snapshot baseline, List<(RpmTableByteStep Write, byte[] State)> steps)
        {
            _baseline = baseline;
            _steps = steps;
        }

        public int StepCount => _steps.Count;

        public RpmTableByteStep GetWrite(int stepIndex) => _steps[stepIndex].Write;

        public int MatchState(Snapshot? current)
        {
            if (current is null || current.IsZpd != _baseline.IsZpd || current.WmiMode != _baseline.WmiMode ||
                current.Fanm != _baseline.Fanm || current.VariantBit != _baseline.VariantBit)
                return -1;

            if (current.Snapshot132.AsSpan().SequenceEqual(_baseline.Snapshot132))
                return 0;

            for (int i = 0; i < _steps.Count; i++)
            {
                if (current.Snapshot132.AsSpan().SequenceEqual(_steps[i].State))
                    return i + 1;
            }

            return -1;
        }
    }

    /// <summary>Plans bounded RPM-only changes on a coherent factory snapshot without any hardware access.</summary>
    public static bool TryPlanRpmTable(Snapshot baseline, ReadOnlySpan<byte> candidate,
        out RpmTablePlan? plan, out string? detail)
    {
        plan = null;
        if (candidate.Length != SnapshotSizeBytes || baseline.Snapshot132.Length != SnapshotSizeBytes)
        {
            detail = "Requires complete 132-byte snapshots.";
            return false;
        }

        var targets = new Dictionary<int, (int CpuRpm, int GpuRpm)>();
        for (int stage = 1; stage < TerminalStageIndex; stage++)
        {
            int offset = stage * RecordSize + CpuTargetRpmHighByteOffset;
            targets.Add(stage, (BinaryPrimitives.ReadUInt16BigEndian(candidate[offset..]),
                BinaryPrimitives.ReadUInt16BigEndian(candidate[(offset + 2)..])));
        }

        if (!ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(baseline, targets,
                out byte[] checkedCandidate, out detail))
            return false;

        if (!candidate.SequenceEqual(checkedCandidate))
        {
            detail = "Candidate modifies protected stage, non-RPM, or padding bytes.";
            return false;
        }

        byte[] original = baseline.Snapshot132.ToArray();
        byte[] running = original.ToArray();
        var steps = new List<(RpmTableByteStep Write, byte[] State)>();
        // Visit rows in descending index and CPU before GPU for deterministic recovery.
        for (int stage = TerminalStageIndex - 1; stage >= 1; stage--)
        {
            for (int fan = 0; fan < 2; fan++)
            {
                int offset = stage * RecordSize + CpuTargetRpmHighByteOffset + fan * 2;
                int originalRpm = BinaryPrimitives.ReadUInt16BigEndian(original.AsSpan(offset));
                int finalRpm = BinaryPrimitives.ReadUInt16BigEndian(checkedCandidate.AsSpan(offset));
                if (originalRpm == finalRpm)
                    continue;

                int lowFirst = (original[offset] << 8) | checkedCandidate[offset + 1];
                int highFirst = (checkedCandidate[offset] << 8) | original[offset + 1];
                int minimum = Math.Min(originalRpm, finalRpm);
                int maximum = Math.Max(originalRpm, finalRpm);
                bool lowIsSafe = minimum <= lowFirst && lowFirst <= maximum;
                bool highIsSafe = minimum <= highFirst && highFirst <= maximum;
                if (!lowIsSafe && !highIsSafe)
                {
                    detail = $"Stage {stage} has no byte order whose intermediate target stays within {minimum}–{maximum} RPM.";
                    return false;
                }

                int first = lowIsSafe ? offset + 1 : offset;
                int second = lowIsSafe ? offset : offset + 1;
                AddStep(first);
                AddStep(second);
            }
        }

        if (steps.Count == 0)
        {
            detail = "Candidate matches the factory snapshot.";
            return false;
        }

        plan = new(baseline with { Snapshot132 = original }, steps);
        return true;

        void AddStep(int offset)
        {
            byte before = running[offset];
            byte after = checkedCandidate[offset];
            if (before == after)
                return;

            running[offset] = after;
            steps.Add((new((ushort)(TableBaseAddress + offset), before, after), running.ToArray()));
        }
    }

    public static bool TryPlanFirmwareTable(Snapshot baseline, byte[] candidate,
        out RpmTablePlan? plan, out string? detail) =>
        TryPlanFirmwareTransition(baseline, baseline.Snapshot132, candidate, out plan, out detail);

    internal static bool TryPlanFirmwareTransition(Snapshot baseline, byte[] start, byte[] candidate,
        out RpmTablePlan? plan, out string? detail)
    {
        if (!ZpcFanReference.TryMatchFactoryCapture(baseline.WmiMode, baseline.Fanm, baseline.VariantBit,
                baseline.Snapshot132, baseline.Snapshot132, out var factory, zpd: baseline.IsZpd) || factory is null)
        {
            plan = null;
            detail = "Requires an exact selected factory baseline.";
            return false;
        }

        return TryPlanFirmwareTransition(baseline, start, candidate, new ZpcFanTable(factory.Stages), out plan, out detail);
    }

    internal static bool TryPlanFirmwareTransition(Snapshot baseline, byte[] start, byte[] candidate,
        ZpcFanTable reference, out RpmTablePlan? plan, out string? detail)
    {
        plan = null;
        if (candidate.Length != SnapshotSizeBytes || start.Length != SnapshotSizeBytes)
        {
            detail = "Requires complete fan table snapshots.";
            return false;
        }

        byte[] running = start.ToArray();
        if (!candidate.AsSpan(TerminalStageIndex * RecordSize).SequenceEqual(running.AsSpan(TerminalStageIndex * RecordSize)) ||
            !candidate.AsSpan(6, 4).SequenceEqual(running.AsSpan(6, 4)))
        {
            detail = "Candidate modifies the factory lead-in RPM, terminal record, or padding.";
            return false;
        }

        var pending = new List<int>();
        for (int stage = 0; stage < TerminalStageIndex; stage++)
        {
            int row = stage * RecordSize;
            if (candidate[row] != running[row] || candidate[row + 10] > 1)
            {
                detail = $"Invalid structural or filter byte in stage {stage}.";
                return false;
            }
            for (int field = 1; field < RecordSize; field++)
                if (candidate[row + field] != running[row + field])
                    pending.Add(row + field);
        }

        int finalNormalStage = (TerminalStageIndex - 1) * RecordSize;
        if (candidate[finalNormalStage + 2] != running[finalNormalStage + 2] ||
            candidate[finalNormalStage + 4] != running[finalNormalStage + 4])
        {
            detail = "Candidate enables a normal rise into the protected terminal stage.";
            return false;
        }

        if (!ZpcFanTableCompiler.TryValidateCompiledTable(candidate, reference, out detail))
            return false;

        var steps = new List<(RpmTableByteStep Write, byte[] State)>();
        while (pending.Count > 0)
        {
            bool advanced = false;
            for (int index = 0; index < pending.Count; index++)
            {
                int offset = pending[index];
                byte before = running[offset];
                byte after = candidate[offset];
                running[offset] = after;
                int field = offset % RecordSize;
                if ((field is >= 6 and <= 9 && !PreservesRunningTarget(offset - (field % 2))) ||
                    !ZpcFanTableCompiler.TryValidateCompiledTable(running, reference, out _))
                {
                    running[offset] = before;
                    continue;
                }

                steps.Add((new((ushort)(TableBaseAddress + offset), before, after), running.ToArray()));
                pending.RemoveAt(index);
                advanced = true;
                break;
            }

            if (!advanced)
            {
                detail = "No valid intermediate state for the remaining firmware edits.";
                return false;
            }
        }

        plan = new(baseline with { Snapshot132 = start.ToArray() }, steps);
        return true;

        bool PreservesRunningTarget(int wordOffset)
        {
            int original = BinaryPrimitives.ReadUInt16BigEndian(start.AsSpan(wordOffset));
            int final = BinaryPrimitives.ReadUInt16BigEndian(candidate.AsSpan(wordOffset));
            int intermediate = BinaryPrimitives.ReadUInt16BigEndian(running.AsSpan(wordOffset));
            return intermediate > 0 || original == 0 || final == 0;
        }
    }

    public sealed record RpmTableValidationResult(bool ApplyVerified, bool RestoreVerified, int WritesAttempted);

    /// <summary>Exercises acquisition, exact candidate verification and release through a simulated transport.</summary>
    /// <remarks>The caller supplies a transport that compares both selectors and the whole expected table before writing.</remarks>
    public static RpmTableValidationResult ValidateRpmTableOwnership(
        RpmTablePlan plan,
        Func<Snapshot?> read,
        Func<RpmTableByteStep, Snapshot, bool> compareAndWrite,
        Func<RpmTableByteStep, Snapshot, bool> compareAndRestore)
    {
        int attempted = 0;
        bool applied;
        bool restored = false;
        try
        {
            applied = ApplyRpmTable(plan, ReadCoherent, (step, expected) =>
            {
                attempted++;
                return compareAndWrite(step, expected);
            });
        }
        finally
        {
            // A preflight refusal must not restore a recognized state that another owner supplied.
            if (attempted > 0)
                restored = RestoreRpmTable(plan, ReadCoherent, compareAndRestore, attempted);
        }

        return new(applied, restored, attempted);

        Snapshot? ReadCoherent()
        {
            Snapshot? first = read();
            if (first is null || first.Snapshot132.Length != SnapshotSizeBytes)
                return null;

            byte[] firstTable = first.Snapshot132.ToArray();
            Snapshot? second = read();
            return second is not null &&
                second.WmiMode == first.WmiMode &&
                second.Fanm == first.Fanm &&
                second.VariantBit == first.VariantBit &&
                second.Snapshot132.AsSpan().SequenceEqual(firstTable)
                ? second with { Snapshot132 = firstTable }
                : null;
        }
    }

    /// <summary>Restores a recognized prefix in reverse order and verifies each whole-table readback.</summary>
    /// <remarks>The transport must compare the full expected table and selectors immediately before each write.</remarks>
    public static bool RestoreRpmTable(RpmTablePlan plan, Func<Snapshot?> read,
        Func<RpmTableByteStep, Snapshot, bool> compareAndRestore) =>
        RestoreRpmTable(plan, read, compareAndRestore, plan.StepCount);

    internal static bool RestoreRpmTable(RpmTablePlan plan, Func<Snapshot?> read,
        Func<RpmTableByteStep, Snapshot, bool> compareAndRestore, int maxOwnedState)
    {
        Snapshot? current = read();
        int state = plan.MatchState(current);
        if (state < 0 || state > maxOwnedState)
            return false;

        for (; state > 0; state--)
        {
            // A transport failure can still have committed the byte. Exact readback is authoritative.
            compareAndRestore(plan.GetWrite(state - 1), current!);
            current = read();
            if (plan.MatchState(current) != state - 1)
                return false;
        }

        return true;
    }

    /// <summary>Verifies each step of a multi-record plan using a coherent read after each byte.</summary>
    /// <remarks>
    /// The transport must compare the full expected table and selectors immediately before each write.
    /// Call <see cref="RestoreRpmTable"/> after an unsuccessful or interrupted apply. This operation can
    /// leave a partial table and does not itself provide transport atomicity or authorize live EC writes.
    /// </remarks>
    public static bool ApplyRpmTable(RpmTablePlan plan, Func<Snapshot?> read,
        Func<RpmTableByteStep, Snapshot, bool> compareAndWrite)
    {
        Snapshot? current = read();
        if (plan.MatchState(current) != 0)
            return false;

        for (int step = 0; step < plan.StepCount; step++)
        {
            if (!compareAndWrite(plan.GetWrite(step), current!))
                return false;

            current = read();
            if (plan.MatchState(current) != step + 1)
                return false;
        }

        return true;
    }

    private static bool MatchesPlanSnapshot(Snapshot? snapshot, ProbePlan plan, byte[] expectedSnapshot132) =>
        snapshot is not null &&
        snapshot.WmiMode == plan.WmiMode &&
        snapshot.Fanm == plan.Fanm &&
        snapshot.VariantBit == plan.VariantBit &&
        snapshot.Snapshot132.Length == SnapshotSizeBytes &&
        snapshot.Snapshot132.AsSpan().SequenceEqual(expectedSnapshot132);
}
