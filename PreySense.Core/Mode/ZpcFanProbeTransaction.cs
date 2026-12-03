using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Pure, offline-testable bounded probe planner and self-restoring two-phase state machine
/// for Predator PH16-73 (Emira_ARX, ZPC EC 1.05, ITE 0x5570) Turbo (FANM = 0) 11×11 fan tables:
/// Phase 1 verifies write acceptance and exact 132-byte restoration with a small (+50 RPM, 1-byte) mutation;
/// Phase 2 automatically performs a larger (+500..+1,000 RPM, preferring +1,000 RPM, 2-byte u16) mutation
/// on an eligible active cooling stage to establish measurable physical fan-speed response.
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
    public sealed record Snapshot(byte WmiMode, byte Fanm, int VariantBit, int ActiveStage, byte[] Snapshot132);

    /// <summary>
    /// Verified bounded CPU RPM probe plan (1-byte low-byte write for Phase 1 or 2-byte big-endian u16 write for Phase 2)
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
        byte[] Expected132)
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
                out ZpcFanTable? factoryTable, out FactoryFanStage stage, out FactoryFanStage nextStage, out failureReason) ||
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
            stage.CpuTargetRpm,
            proposedRpm,
            nextStage.CpuTargetRpm,
            out plan,
            out failureReason);
    }

    /// <summary>
    /// Phase 2 planner: bounded 2-byte big-endian u16 CPU target RPM increase (+500..+1,000 RPM,
    /// preferring +1,000 RPM where verified table geometry, adjacent-stage non-decreasing order,
    /// and Stage 10 terminal ceiling permit it) to establish measurable physical fan-speed response.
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
                out ZpcFanTable? factoryTable, out FactoryFanStage stage, out FactoryFanStage nextStage, out failureReason) ||
            factoryTable is null)
        {
            return false;
        }

        // Preserve adjacent-stage non-decreasing order and Stage 10 terminal ceiling.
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
            stage.CpuTargetRpm,
            proposedRpm,
            nextStage.CpuTargetRpm,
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
        out FactoryFanStage stage,
        out FactoryFanStage nextStage,
        out string failureReason)
    {
        factoryTable = null;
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
        int originalCpuRpm,
        int proposedCpuRpm,
        int nextStageCpuRpm,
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

        byte[] expected132 = baseline132.ToArray();
        proposedBytes.CopyTo(expected132, tableOffset);

        // Explicitly guarantee Stage 10 terminal ceiling (bytes 110..120) and trailing 11 padding bytes (121..131)
        // are untouched and the 121-byte table validates cleanly.
        int stage10Offset = TerminalStageIndex * RecordSize;
        string? validationError = null;
        if (!expected132.AsSpan(stage10Offset, RecordSize).SequenceEqual(baseline132.AsSpan(stage10Offset, RecordSize)) ||
            !expected132.AsSpan(TableSizeBytes).SequenceEqual(baseline132.AsSpan(TableSizeBytes)) ||
            !ZpcFanTableCompiler.TryValidateCompiledTable(expected132.AsSpan(0, TableSizeBytes), factoryTable, out validationError))
        {
            failureReason = $"Planned mutation failed ZPC table invariants: {validationError ?? "Stage 10 or padding mismatch."}";
            return false;
        }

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
            Expected132: expected132);
        return true;
    }

    /// <summary>
    /// Runs a single Phase 1 (+50 RPM, 1-byte) bounded probe transaction.
    /// </summary>
    public static Result Run(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null) =>
        RunPlanned(
            readCoherent,
            TryPlanTurboCpuProbe,
            writeProposed,
            writeRestore,
            sampleWhileSafe,
            evaluateRpmResponse,
            sampleAfterRestore);

    /// <summary>
    /// Runs the automated two-phase workflow:
    /// 1) Small bounded write verification (+50 RPM, 1-byte) + exact 132-byte restoration.
    /// 2) If Phase 1 succeeds completely, automatically plans and executes the +500..+1,000 RPM
    ///    (preferring +1,000 RPM) 2-byte response experiment + exact 132-byte restoration.
    /// Aborts Phase 2 if any Phase 1 prerequisite, readback, persistence, or restoration check fails.
    /// </summary>
    public static TwoPhaseResult RunTwoPhase(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<ProbePlan, bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null,
        Func<bool>? samplePrePhase2Baseline = null)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeProposed);
        ArgumentNullException.ThrowIfNull(writeRestore);
        ArgumentNullException.ThrowIfNull(sampleWhileSafe);

        Result phase1 = RunPlanned(
            readCoherent,
            TryPlanTurboCpuProbe,
            writeProposed,
            writeRestore,
            sampleWhileSafe,
            evaluateRpmResponse is null ? null : (plan, completed) => evaluateRpmResponse(plan, completed),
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
            writeProposed,
            writeRestore,
            sampleWhileSafe,
            evaluateRpmResponse is null ? null : (plan, completed) => evaluateRpmResponse(plan, completed),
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
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<bool, RpmResponseSummary?>? evaluateRpmResponse = null,
        Action<ProbePlan>? sampleAfterRestore = null) =>
        RunPlanned(
            readCoherent,
            planner,
            writeProposed,
            writeRestore,
            sampleWhileSafe,
            evaluateRpmResponse is null ? null : (_, completed) => evaluateRpmResponse(completed),
            sampleAfterRestore);

    private static Result RunPlanned(
        Func<Snapshot?> readCoherent,
        TryPlanDelegate planner,
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<ProbePlan, bool, RpmResponseSummary?>? evaluateRpmResponse,
        Action<ProbePlan>? sampleAfterRestore)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(planner);
        ArgumentNullException.ThrowIfNull(writeProposed);
        ArgumentNullException.ThrowIfNull(writeRestore);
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
            bool wrote = writeProposed(plan);
            Snapshot? afterWrite = wrote ? readCoherent() : null;
            writeVerified = wrote && MatchesPlanSnapshot(afterWrite, plan, plan.Expected132);

            if (writeVerified)
            {
                samplingCompleted = sampleWhileSafe(plan);
                Snapshot? afterSample = samplingCompleted ? readCoherent() : null;
                mutationPersisted = samplingCompleted && MatchesPlanSnapshot(afterSample, plan, plan.Expected132);

                detail = (samplingCompleted, mutationPersisted) switch
                {
                    (true, true) => $"Bounded +{plan.DeltaCpuRpm} RPM ({plan.ByteLength}-byte) write verified and mutation persisted across sampling.",
                    (true, false) => $"Bounded +{plan.DeltaCpuRpm} RPM write verified and sampling finished, but the 132-byte mutation did not persist through sampling (EC reverted or modified the table).",
                    _ => $"Bounded +{plan.DeltaCpuRpm} RPM write verified, but sampling aborted before completion."
                };
            }
            else
            {
                detail = wrote
                    ? $"Bounded +{plan.DeltaCpuRpm} RPM write was attempted, but immediate 132-byte readback did not match the expected mutation."
                    : $"Bounded +{plan.DeltaCpuRpm} RPM write attempt failed before readback.";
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
                restored = Restore(readCoherent, writeRestore, plan);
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
    /// Verifies the complete 132-byte snapshot is already at factory baseline or reverts the exact bounded
    /// probe mutation (1-byte or 2-byte) and confirms exact 132-byte readback (including all 11 padding bytes).
    /// Refuses to overwrite an unrecognized snapshot state.
    /// </summary>
    public static bool Restore(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeRestore,
        ProbePlan plan)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeRestore);
        ArgumentNullException.ThrowIfNull(plan);

        Snapshot? current = readCoherent();
        if (current is null ||
            current.WmiMode != plan.WmiMode ||
            current.Fanm != plan.Fanm ||
            current.VariantBit != plan.VariantBit ||
            current.Snapshot132.Length != SnapshotSizeBytes)
        {
            return false;
        }

        if (current.Snapshot132.AsSpan().SequenceEqual(plan.Baseline132))
            return true;

        if (!current.Snapshot132.AsSpan().SequenceEqual(plan.Expected132))
            return false;

        if (!writeRestore(plan))
            return false;

        Snapshot? after = readCoherent();
        return MatchesPlanSnapshot(after, plan, plan.Baseline132);
    }

    private static bool MatchesPlanSnapshot(Snapshot? snapshot, ProbePlan plan, byte[] expectedSnapshot132) =>
        snapshot is not null &&
        snapshot.WmiMode == plan.WmiMode &&
        snapshot.Fanm == plan.Fanm &&
        snapshot.VariantBit == plan.VariantBit &&
        snapshot.Snapshot132.Length == SnapshotSizeBytes &&
        snapshot.Snapshot132.AsSpan().SequenceEqual(expectedSnapshot132);
}
