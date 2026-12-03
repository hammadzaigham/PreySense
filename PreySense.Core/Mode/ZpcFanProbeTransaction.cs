using System;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Pure, offline-testable bounded single-byte probe planner and self-restoring state machine
/// for Predator PH16-73 (Emira_ARX, ZPC EC 1.05, ITE 0x5570) Turbo (FANM = 0) 11×11 fan tables.
/// </summary>
public static class ZpcFanProbeTransaction
{
    public const ushort TableBaseAddress = 0x0800;
    public const int TableSizeBytes = ZpcFanReference.TableSizeBytes; // 121
    public const int SnapshotSizeBytes = ZpcFanReference.SnapshotSizeBytes; // 132
    public const int RecordSize = ZpcFanReference.RecordSize; // 11
    public const int StageCount = ZpcFanReference.StageCount; // 11
    public const int TerminalStageIndex = StageCount - 1; // 10 (protected 6000/6100 RPM ceiling)
    public const int CpuTargetRpmLowByteOffset = 7; // big-endian u16 at record[6..7]

    public const ushort VariantSelectorAddress = ZpcFanReference.VariantSelectorAddress; // 0x054E
    public const ushort FanmAddress = 0x0554;
    public const ushort FanStageAddress = 0x0555;

    public const byte TurboWmiMode = 0x05;
    public const byte TurboFanmSlot = 0;
    public const int ProbeDeltaRpm = 50;
    public const int MaxSafeTemperatureCelsius = 90;

    public const int MeasurableRpmDeltaThreshold = 25;

    /// <summary>Coherent EC snapshot for a ZPC 132-byte fan table window (121-byte 11×11 table + 11 padding bytes) and selector state.</summary>
    public sealed record Snapshot(byte WmiMode, byte Fanm, int VariantBit, int ActiveStage, byte[] Snapshot132);

    /// <summary>Verified single-byte low-byte CPU RPM probe plan for a non-terminal Turbo stage over the full 132-byte snapshot.</summary>
    public sealed record ProbePlan(
        byte WmiMode,
        byte Fanm,
        int VariantBit,
        int StageIndex,
        ushort Address,
        int TableOffset,
        byte OriginalByte,
        byte ProposedByte,
        int OriginalCpuRpm,
        int ProposedCpuRpm,
        int NextStageCpuRpm,
        byte[] Baseline132,
        byte[] Expected132);

    /// <summary>Summarizes baseline vs modified CPU tachometer response during the bounded probe window.</summary>
    public sealed record RpmResponseSummary(
        int BaselineSampleCount,
        int ModifiedSampleCount,
        int? BaselineMedianCpuRpm,
        int? ModifiedMedianCpuRpm,
        int? BaselinePeakCpuRpm,
        int? ModifiedPeakCpuRpm,
        int? DeltaMedianCpuRpm,
        int? DeltaPeakCpuRpm,
        bool? MeasurableResponse);

    /// <summary>
    /// Outcome of executing a bounded ZPC probe transaction, distinguishing write attempt,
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
        RpmResponseSummary? RpmResponse = null);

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
    /// Computes baseline vs modified CPU tachometer response metrics without guessing when sampling is incomplete.
    /// </summary>
    public static RpmResponseSummary EvaluateRpmResponse(
        IReadOnlyList<int> baselineCpuRpms,
        IReadOnlyList<int> modifiedCpuRpms,
        bool samplingCompleted)
    {
        int? baselineMedian = ComputeMedian(baselineCpuRpms);
        int? modifiedMedian = ComputeMedian(modifiedCpuRpms);
        int? baselinePeak = baselineCpuRpms.Count > 0 ? baselineCpuRpms.Max() : null;
        int? modifiedPeak = modifiedCpuRpms.Count > 0 ? modifiedCpuRpms.Max() : null;
        int? deltaMedian = baselineMedian.HasValue && modifiedMedian.HasValue
            ? modifiedMedian.Value - baselineMedian.Value
            : null;
        int? deltaPeak = baselinePeak.HasValue && modifiedPeak.HasValue
            ? modifiedPeak.Value - baselinePeak.Value
            : null;

        bool? measurable = samplingCompleted && deltaMedian.HasValue
            ? deltaMedian.Value >= MeasurableRpmDeltaThreshold
            : null;

        return new RpmResponseSummary(
            BaselineSampleCount: baselineCpuRpms.Count,
            ModifiedSampleCount: modifiedCpuRpms.Count,
            BaselineMedianCpuRpm: baselineMedian,
            ModifiedMedianCpuRpm: modifiedMedian,
            BaselinePeakCpuRpm: baselinePeak,
            ModifiedPeakCpuRpm: modifiedPeak,
            DeltaMedianCpuRpm: deltaMedian,
            DeltaPeakCpuRpm: deltaPeak,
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
    /// Plans a bounded single-byte (+50 RPM low-byte-only) CPU target probe for the active non-terminal
    /// stage in PH16-73 Turbo (FANM = 0), verifying the complete 132-byte snapshot (121-byte factory table
    /// for variant 0 or 1 plus all 11 trailing padding bytes preserved verbatim) and guaranteeing Stage 10
    /// terminal ceiling invariance.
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
        ZpcFanTable factoryTable = ZpcFanReference.GetFactoryTable(fanm, variantBit);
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

        FactoryFanStage stage = factoryTable.Stages[activeStage];
        FactoryFanStage nextStage = factoryTable.Stages[activeStage + 1];
        if (stage.CpuTargetRpm <= 0)
        {
            failureReason = $"Active stage {activeStage} has non-positive CPU target RPM ({stage.CpuTargetRpm}).";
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
        if (tableOffset < RecordSize || tableOffset >= ZpcFanTableCompiler.WritableStageBytes)
        {
            failureReason = $"Computed probe offset 0x{tableOffset:X2} falls outside protected non-terminal writable bounds.";
            return false;
        }

        byte[] baseline132 = snapshotBytes.ToArray();
        byte originalByte = baseline132[tableOffset];
        byte proposedByte = (byte)(proposedRpm & 0xFF);
        if (originalByte == proposedByte)
        {
            failureReason = "Proposed probe byte equals the original baseline byte.";
            return false;
        }

        byte[] expected132 = baseline132.ToArray();
        expected132[tableOffset] = proposedByte;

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
            WmiMode: wmiMode,
            Fanm: fanm,
            VariantBit: variantBit,
            StageIndex: activeStage,
            Address: (ushort)(TableBaseAddress + tableOffset),
            TableOffset: tableOffset,
            OriginalByte: originalByte,
            ProposedByte: proposedByte,
            OriginalCpuRpm: stage.CpuTargetRpm,
            ProposedCpuRpm: proposedRpm,
            NextStageCpuRpm: nextStage.CpuTargetRpm,
            Baseline132: baseline132,
            Expected132: expected132);
        return true;
    }

    /// <summary>
    /// Runs the bounded single-byte write, immediate readback verification, sampling window,
    /// post-sampling persistence check, RPM response evaluation, and guaranteed exact 132-byte restore.
    /// </summary>
    public static Result Run(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe,
        Func<bool, RpmResponseSummary?>? evaluateRpmResponse = null)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeProposed);
        ArgumentNullException.ThrowIfNull(writeRestore);
        ArgumentNullException.ThrowIfNull(sampleWhileSafe);

        Snapshot? initial = readCoherent();
        if (initial is null)
            return new Result(false, false, false, false, null, false, "Could not capture a coherent initial 132-byte EC snapshot.");

        if (!TryPlanTurboCpuProbe(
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
                rpmResponse = evaluateRpmResponse?.Invoke(samplingCompleted);

                detail = (samplingCompleted, mutationPersisted) switch
                {
                    (true, true) => rpmResponse?.MeasurableResponse switch
                    {
                        true => "Single-byte write verified, mutation persisted across sampling, and measurable CPU RPM response observed.",
                        false => "Single-byte write verified and mutation persisted across sampling, but no measurable CPU RPM delta was observed.",
                        null => "Single-byte write verified and mutation persisted across sampling."
                    },
                    (true, false) => "Single-byte write verified and sampling finished, but the 132-byte mutation did not persist through sampling (EC reverted or modified the table).",
                    _ => "Single-byte write verified, but sampling aborted before completion."
                };
            }
            else
            {
                detail = wrote
                    ? "Single-byte write was attempted, but immediate 132-byte readback did not match the expected mutation."
                    : "Single-byte write attempt failed before readback.";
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
    /// Verifies the complete 132-byte snapshot is already at factory baseline or reverts the exact single-byte
    /// probe mutation and confirms exact 132-byte readback (including all 11 padding bytes). Refuses to overwrite
    /// an unrecognized snapshot state.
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
